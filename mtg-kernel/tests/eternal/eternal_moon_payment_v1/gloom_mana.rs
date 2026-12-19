//! Gloom taxes a white enchantment land's mana abilities, including
//! Rain of Filth's sacrifice. Triggers from other permanents are free.

use super::*;

fn paint_white(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let painter = put(state, actor, "Painter's Servant", Zone::Hand);
    pool(state, actor, &[], 2);
    cast(state, painter, &[]);
    settled_choosing_first(state);
    assert_eq!(
        state.objects.get(painter).v4.chosen_color,
        Some(ManaColor::W)
    );
    painter
}

fn saga_host(actor: PlayerId, copy: bool) -> (GameState, ObjectId) {
    if copy {
        let (mut state, stage) = stage_waiting_for_chapter_two(actor);
        finish_saga_chapter(&mut state, actor, false);
        return (state, stage);
    }
    let mut state = game(actor);
    let saga = put(&mut state, actor, "Urza's Saga", Zone::Hand);
    act(&mut state, Action::PlayLand(saga));
    settled(&mut state);
    assert_eq!(state.objects.get(saga).counters.lore, 1);
    (state, saga)
}

fn check_untaxed(state: &mut GameState, actor: PlayerId, saga: ObjectId, island: ObjectId) {
    let Decision::CastSpellOrPass { mana_abilities, .. } = next(state) else {
        panic!("expected priority");
    };
    assert_eq!(mana_abilities, [saga, island]);
    assert_eq!(land_taps(state, saga), [Action::ActivateManaAbility(saga)]);
    let cost = mana::Cost {
        pips: &[mana::Pip::Colored(ManaColor::C)],
        generic: 1,
        x_count: 0,
    };
    let plan = mana::can_pay(&cost, 0, actor, state).unwrap();
    assert_eq!(plan.taps, [(saga, ManaColor::C), (island, ManaColor::U)]);
    assert!(plan.granted_taps.is_empty());
    let mut loaded = reload_mana_game(state);
    act(&mut loaded, Action::ActivateManaAbility(saga));
    assert_eq!(mana(&loaded, actor, ManaColor::C), 1);
    assert!(!loaded.objects.get(island).tapped);
    assert!(loaded.stack.is_empty());
}

#[test]
fn painter_alone_preserves_saga_and_stage_offers_and_payment_order() {
    for actor in [P0, P1] {
        for copy in [false, true] {
            let (mut state, saga) = saga_host(actor, copy);
            let island = put(&mut state, actor, "Island", Zone::Battlefield);
            check_untaxed(&mut state, actor, saga, island);
            let painter = paint_white(&mut state, actor);
            check_untaxed(&mut state, actor, saga, island);
            put(&mut state, actor.opponent(), "Gloom", Zone::Battlefield);
            assert!(land_taps(&mut state, saga).is_empty());
            assert!(planned(&state, actor, saga).is_none());
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(painter, Zone::Graveyard),
            );
            settled(&mut state);
            check_untaxed(&mut state, actor, saga, island);
        }
    }
}

#[test]
fn saga_and_stage_pay_each_gloom_once_before_tapping_and_never_fund_themselves() {
    for actor in [P0, P1] {
        for copy in [false, true] {
            let (mut state, saga) = saga_host(actor, copy);
            paint_white(&mut state, actor);
            let first = put(&mut state, actor.opponent(), "Gloom", Zone::Battlefield);
            for price in [3, 6] {
                if price == 6 {
                    put(&mut state, actor, "Gloom", Zone::Battlefield);
                }
                let mut game = reload_mana_game(&state);
                pool(&mut game, actor, &[], price - 1);
                assert!(land_taps(&mut game, saga).is_empty());
                assert!(planned(&game, actor, saga).is_none());
                reject_tap(&game, Action::ActivateManaAbility(saga));
                pool(&mut game, actor, &[], 1);
                assert_eq!(
                    land_taps(&mut game, saga),
                    [Action::ActivateManaAbility(saga)]
                );
                assert!(planned(&game, actor, saga).is_none());
                let mut loaded = reload_mana_game(&game);
                act(&mut loaded, Action::ActivateManaAbility(saga));
                assert_eq!(loaded.players[actor.index()].mana_pool, [0, 0, 0, 0, 0, 1]);
                assert!(loaded.objects.get(saga).tapped);
                assert!(loaded.stack.is_empty());
                assert_eq!(loaded.priority_player, actor);
                if price == 3 {
                    let mut cleared = state.clone();
                    event::propose_and_commit(
                        &mut cleared,
                        ProposedEvent::zone_change(first, Zone::Graveyard),
                    );
                    settled(&mut cleared);
                    assert_offers(&mut cleared, saga, &[ManaColor::C], "Gloom left");
                }
            }
        }
    }
}

#[test]
fn automatic_payment_skips_a_taxed_saga_even_when_its_tap_is_payable() {
    for actor in [P0, P1] {
        let (mut state, saga) = saga_host(actor, false);
        paint_white(&mut state, actor);
        put(&mut state, actor.opponent(), "Gloom", Zone::Battlefield);
        let ring = put(&mut state, actor, "Sol Ring", Zone::Hand);
        pool(&mut state, actor, &[], 3);
        // Painter makes Sol Ring white too. Its total cost is four.
        assert_eq!(
            land_taps(&mut state, saga),
            [Action::ActivateManaAbility(saga)]
        );
        assert!(!castable(&mut state, ring));
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        let mut loaded = reload_mana_game(&state);
        cast(&mut loaded, ring, &[]);
        settled(&mut loaded);
        assert_eq!(loaded.objects.get(ring).zone, Zone::Battlefield);
        assert!(loaded.objects.get(island).tapped);
        assert!(!loaded.objects.get(saga).tapped);
        assert_eq!(loaded.players[actor.index()].mana_pool, [0; 6]);
    }
}

#[test]
fn lair_and_a_saga_under_seas_pay_the_tax_for_granted_colors() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let lair = put(&mut state, actor, "Valgavoth's Lair", Zone::Hand);
        act(&mut state, Action::PlayLand(lair));
        act(&mut state, Action::ChooseEffectOption(2));
        assert_eq!(state.objects.get(lair).v4.chosen_color, Some(ManaColor::B));
        next_own_upkeep(&mut state, actor);
        pass_until(&mut state, |s| s.step == Step::Main1);
        paint_white(&mut state, actor);
        put(&mut state, actor.opponent(), "Gloom", Zone::Battlefield);
        assert!(land_taps(&mut state, lair).is_empty());
        assert!(planned(&state, actor, lair).is_none());
        pool(&mut state, actor, &[], 3);
        let mut loaded = reload_mana_game(&state);
        act(&mut loaded, Action::ActivateManaAbility(lair));
        assert_eq!(mana(&loaded, actor, ManaColor::B), 1);
        assert_eq!(mana(&loaded, actor, ManaColor::C), 0);

        let (mut state, saga) = saga_host(actor, false);
        cast_from_pool(
            &mut state,
            actor,
            "Spreading Seas",
            &[ManaColor::U],
            1,
            &[Target::Object(saga)],
        );
        paint_white(&mut state, actor);
        assert_offers(
            &mut state,
            saga,
            &[ManaColor::U, ManaColor::C],
            "two grants",
        );
        put(&mut state, actor.opponent(), "Gloom", Zone::Battlefield);
        assert!(land_taps(&mut state, saga).is_empty());
        pool(&mut state, actor, &[], 3);
        assert!(planned(&state, actor, saga).is_none());
        let taps = land_taps(&mut state, saga);
        assert_eq!(taps.len(), 2);
        for color in [ManaColor::C, ManaColor::U] {
            let action = Action::ActivateManaAbilityChoice(saga, color);
            assert!(taps.contains(&action));
            let mut branch = reload_mana_game(&state);
            act(&mut branch, action);
            assert_eq!(mana(&branch, actor, color), 1);
            assert_eq!(
                branch.players[actor.index()].mana_pool.iter().sum::<u8>(),
                1
            );
        }
    }
}

#[test]
fn gloom_spends_before_the_replaced_output_and_the_growth_trigger() {
    for actor in [P0, P1] {
        let (mut state, saga) = saga_host(actor, false);
        enchant_with_growth(&mut state, actor, saga);
        paint_white(&mut state, actor);
        put(&mut state, actor.opponent(), "Gloom", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Contamination",
            Zone::Battlefield,
        );
        assert!(land_taps(&mut state, saga).is_empty());
        pool(&mut state, actor, &[], 3);
        for full in [false, true] {
            let mut branch = state.clone();
            if full {
                for color in [ManaColor::B, ManaColor::G] {
                    branch.players[actor.index()].mana_pool[color.pool_index()] = u8::MAX;
                }
            }
            assert_eq!(
                land_taps(&mut branch, saga),
                [Action::ActivateManaAbility(saga)]
            );
            let mut loaded = reload_mana_game(&branch);
            act(&mut loaded, Action::ActivateManaAbility(saga));
            let expected = if full { 255 } else { 1 };
            assert_eq!(mana(&loaded, actor, ManaColor::B), expected);
            assert_eq!(mana(&loaded, actor, ManaColor::G), expected);
            assert_eq!(mana(&loaded, actor, ManaColor::C), if full { 2 } else { 0 });
            assert!(loaded.objects.get(saga).tapped);
            assert!(loaded.stack.is_empty());
        }
    }
}

fn coat_saga_under_gloom(state: &mut GameState, actor: PlayerId, saga: ObjectId) {
    paint_white(state, actor);
    let coating = put(state, actor, "Liquimetal Coating", Zone::Battlefield);
    act(state, Action::ActivateAbility(coating, 0));
    act(state, Action::ChooseTarget(Target::Object(saga)));
    settled(state);
    put(state, actor, "Zirda, the Dawnwaker", Zone::Battlefield);
    put(state, actor.opponent(), "Gloom", Zone::Battlefield);
}

#[test]
fn gloom_taxes_the_white_saga_before_gadgeteer_but_zirda_skips_its_mana_ability() {
    for actor in [P0, P1] {
        let (mut state, saga) = saga_host(actor, false);
        coat_saga_under_gloom(&mut state, actor, saga);
        for (count, price) in [(0, 3), (1, 2), (3, 1)] {
            let mut game = state.clone();
            for _ in 0..count {
                put(&mut game, actor, "Forensic Gadgeteer", Zone::Battlefield);
            }
            pool(&mut game, actor, &[], price - 1);
            assert!(land_taps(&mut game, saga).is_empty());
            reject_tap(&game, Action::ActivateManaAbility(saga));
            pool(&mut game, actor, &[], 1);
            assert!(planned(&game, actor, saga).is_none());
            let mut loaded = reload_mana_game(&game);
            act(&mut loaded, Action::ActivateManaAbility(saga));
            assert_eq!(loaded.players[actor.index()].mana_pool, [0, 0, 0, 0, 0, 1]);
            assert!(loaded.objects.get(saga).tapped);
            assert!(loaded.stack.is_empty());
        }
    }
}

#[test]
fn gloom_rejects_the_tap_before_payment_if_its_triggers_still_cannot_fit() {
    for actor in [P0, P1] {
        let (mut state, saga) = saga_host(actor, false);
        for count in 1..=4 {
            enchant_with_growth(&mut state, actor, saga);
            if count < 3 {
                continue;
            }
            let mut game = state.clone();
            paint_white(&mut game, actor);
            put(&mut game, actor.opponent(), "Gloom", Zone::Battlefield);
            game.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = u8::MAX;
            pool(&mut game, actor, &[], 3);
            let action = Action::ActivateManaAbility(saga);
            if count == 4 {
                assert!(land_taps(&mut game, saga).is_empty());
                reject_tap(&game, action);
            } else {
                let mut loaded = reload_mana_game(&game);
                act(&mut loaded, action);
                assert_eq!(mana(&loaded, actor, ManaColor::G), 255);
                assert_eq!(mana(&loaded, actor, ManaColor::C), 4);
                assert!(loaded.objects.get(saga).tapped);
            }
        }
    }
}

#[test]
fn gloom_keeps_other_payers_ahead_of_an_overflowing_academys_forest_tap() {
    use ManaColor::{C, U};
    for actor in [P0, P1] {
        let (mut state, saga) = saga_host(actor, false);
        put(
            &mut state,
            actor.opponent(),
            "Yavimaya, Cradle of Growth",
            Zone::Battlefield,
        );
        for count in [1, 2] {
            enchant_with_sprawl(&mut state, actor, saga, U);
            let mut board = state.clone();
            paint_white(&mut board, actor);
            put(&mut board, actor.opponent(), "Gloom", Zone::Battlefield);
            let academy = put(&mut board, actor, "Tolarian Academy", Zone::Battlefield);
            // Painter is the first artifact. Academy can pay the last
            // generic with 255 blue or the Forest grant's one green.
            for _ in 1..255 {
                put(&mut board, actor, "Myr Enforcer", Zone::Battlefield);
            }
            pool(&mut board, actor, &[], 2);
            for alternate in [false, true] {
                let mut game = board.clone();
                let mountain =
                    alternate.then(|| put(&mut game, actor, "Mountain", Zone::Battlefield));
                let action = Action::ActivateManaAbilityChoice(saga, C);
                assert!(land_taps(&mut game, saga).contains(&action));
                let mut loaded = reload_mana_game(&game);
                act(&mut loaded, action);
                let use_mountain = count == 2 && alternate;
                if let Some(id) = mountain {
                    assert_eq!(loaded.objects.get(id).tapped, use_mountain);
                }
                assert_eq!(loaded.objects.get(academy).tapped, !use_mountain);
                assert!(loaded.objects.get(saga).tapped);
                let blue = if count == 1 { 255 } else { 2 };
                assert_eq!(
                    loaded.players[actor.index()].mana_pool,
                    [0, blue, 0, 0, 0, 1]
                );
                assert!(loaded.stack.is_empty());
            }
        }
    }
}

#[test]
fn rain_prices_a_tapped_saga_and_stage_before_the_sacrifice() {
    for actor in [P0, P1] {
        for (copy, slot) in [(false, 1), (true, RAIN_WITH_GRANT)] {
            let (mut state, land) = saga_host(actor, copy);
            cast_rain(&mut state, actor);
            let painter = paint_white(&mut state, actor);
            act(&mut state, Action::ActivateManaAbility(land));
            assert!(state.objects.get(land).tapped);
            assert_eq!(mana(&state, actor, ManaColor::C), 1);
            let gloom = put(&mut state, actor.opponent(), "Gloom", Zone::Battlefield);
            pool(&mut state, actor, &[], 1);
            let sacrifice = Action::ActivateAbility(land, slot);

            // The black mana about to be produced cannot be the third payment.
            let mut short = reload_mana_game(&state);
            rain_slots(&mut short, land, &[]);
            reject_tap(&short, sacrifice.clone());
            for removed in [painter, gloom] {
                let mut free = short.clone();
                event::propose_and_commit(
                    &mut free,
                    ProposedEvent::zone_change(removed, Zone::Graveyard),
                );
                settled(&mut free);
                rain_slots(&mut free, land, &[slot]);
                act(&mut free, sacrifice.clone());
                assert_eq!(free.objects.get(land).zone, Zone::Graveyard);
                assert_eq!(free.players[actor.index()].mana_pool, [0, 0, 1, 0, 0, 2]);
            }

            pool(&mut state, actor, &[], 1);
            rain_slots(&mut state, land, &[slot]);
            let mut paid = reload_mana_game(&state);
            rain_slots(&mut paid, land, &[slot]);
            act(&mut paid, sacrifice);
            assert_eq!(paid.objects.get(land).zone, Zone::Graveyard);
            assert_eq!(paid.players[actor.index()].mana_pool, [0, 0, 1, 0, 0, 0]);
            assert!(paid.stack.is_empty());
            assert_eq!(paid.priority_player, actor);
        }
    }
}

#[test]
fn rain_spends_black_only_when_the_sacrifice_needs_the_room() {
    for actor in [P0, P1] {
        let (mut state, saga) = saga_host(actor, false);
        cast_rain(&mut state, actor);
        paint_white(&mut state, actor);
        pool(&mut state, actor, &[], 3);
        state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 255;
        let sacrifice = Action::ActivateAbility(saga, 1);
        rain_slots(&mut state, saga, &[]);
        reject_tap(&state, sacrifice.clone());
        put(&mut state, actor.opponent(), "Gloom", Zone::Battlefield);
        for (black, after, colorless) in [(254, 255, 0), (255, 253, 3)] {
            let mut game = reload_mana_game(&state);
            game.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = black;
            rain_slots(&mut game, saga, &[1]);
            act(&mut game, sacrifice.clone());
            assert_eq!(game.objects.get(saga).zone, Zone::Graveyard);
            assert_eq!(
                game.players[actor.index()].mana_pool,
                [0, 0, after, 0, 0, colorless]
            );
        }
    }
}

#[test]
fn rain_ignores_peacekeeper_and_zirda_but_gadgeteer_can_reduce_the_tax() {
    for actor in [P0, P1] {
        let (mut state, saga) = saga_host(actor, false);
        cast_rain(&mut state, actor);
        enchant_with_growth(&mut state, actor, saga);
        // One Peacekeeper's tax would cancel Zirda's reduction if the
        // sacrifice were incorrectly classified as a nonmana ability.
        for _ in 0..2 {
            name_source(&mut state, actor, "Anointed Peacekeeper", "Urza's Saga");
        }
        coat_saga_under_gloom(&mut state, actor, saga);
        for (count, price) in [(0, 3), (1, 2), (3, 1)] {
            let mut game = state.clone();
            for _ in 0..count {
                put(&mut game, actor, "Forensic Gadgeteer", Zone::Battlefield);
            }
            pool(&mut game, actor, &[], price - 1);
            rain_slots(&mut game, saga, &[]);
            reject_tap(&game, Action::ActivateAbility(saga, 1));
            pool(&mut game, actor, &[], 1);
            rain_slots(&mut game, saga, &[1]);
            act(&mut game, Action::ActivateAbility(saga, 1));
            assert_eq!(game.objects.get(saga).zone, Zone::Graveyard);
            // Even an untapped enchanted land gives no Wild Growth bonus here.
            assert_eq!(game.players[actor.index()].mana_pool, [0, 0, 1, 0, 0, 0]);
        }
    }
}
