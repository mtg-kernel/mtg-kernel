//! Costs the automatic payment used to refuse although the player could pay.

use super::*;
use ManaColor::{B, C, W};

/// Answers the choice `source` is waiting on with `option`, in the game as
/// played and in a copy saved and loaded at that choice.
fn answer_choice(game: &mut GameState, actor: PlayerId, source: ObjectId, option: u16) {
    assert!(matches!(
        settle(game),
        Some(Decision::ChooseEffectOption {
            player,
            source: chooser,
            option_count: 2,
        }) if player == actor && chooser == source
    ));
    let mut loaded = reload_mana_game(game);
    for branch in [&mut *game, &mut loaded] {
        act(branch, Action::ChooseEffectOption(option));
        settled(branch);
    }
    assert_eq!(game.state_hash(), loaded.state_hash());
    assert_eq!(*game, loaded);
}

/// Avalanche Riders with its echo on the stack in `actor`'s upkeep, and a
/// Mountain under Wild Growth as the only red source.
fn riders_echo(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let mut state = game(actor);
    // Riders enters before there is a land for its trigger to destroy.
    let riders = cast_from_pool(&mut state, actor, "Avalanche Riders", &[R], 3, &[]);
    let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
    enchant_with_growth(&mut state, actor, mountain);
    next_own_upkeep(&mut state, actor);
    assert_eq!(state.stack.last().unwrap().source, riders);
    (state, riders, mountain)
}

#[test]
fn issue1411_echo_spends_one_green_to_make_room_for_wild_growth() {
    for actor in [P0, P1] {
        let (mut state, riders, mountain) = riders_echo(actor);
        // With one green slot free the three black still pay the generic.
        for (green, black_left) in [(254, 0), (255, 1)] {
            state.players[actor.index()].mana_pool = [0, 0, 3, 0, green, 0];
            from_priority(state.clone(), actor, |game, start| {
                answer_choice(game, actor, riders, 0);
                assert_eq!(game.objects.get(riders).zone, Zone::Battlefield);
                check_growth(game, actor, start, mountain);
                assert_eq!(
                    game.players[actor.index()].mana_pool,
                    [0, 0, black_left, 0, 255, 0]
                );
                // Echo is paid once.
                let mut later = game.clone();
                next_own_upkeep(&mut later, actor);
                assert!(later.stack.is_empty());
                assert_eq!(later.objects.get(riders).zone, Zone::Battlefield);
            });
        }
    }
}

#[test]
fn issue1411_echo_still_sacrifices_riders_if_declined_or_without_red() {
    for actor in [P0, P1] {
        let (mut state, riders, mountain) = riders_echo(actor);
        let floating = [0, 0, 3, 0, 255, 0];
        state.players[actor.index()].mana_pool = floating;
        for (tapped, option) in [(false, 1), (true, 0), (true, 1)] {
            state.objects.get_mut(mountain).tapped = tapped;
            from_priority(state.clone(), actor, |game, start| {
                answer_choice(game, actor, riders, option);
                assert_eq!(game.objects.get(riders).zone, Zone::Graveyard);
                assert_eq!(game.objects.get(mountain).tapped, tapped);
                assert!(payment_events(game, start).is_empty());
                assert_eq!(game.players[actor.index()].mana_pool, floating);
            });
        }
    }
}

#[test]
fn issue1411_guides_echo_uses_a_treasure_before_spending_green() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let guide = cast_from_pool(&mut state, actor, "Karmic Guide", &[W, W], 3, &[]);
        let double = put(&mut state, actor, "Plains", Zone::Battlefield);
        let single = put(&mut state, actor, "Plains", Zone::Battlefield);
        for land in [double, double, single] {
            enchant_with_growth(&mut state, actor, land);
        }
        next_own_upkeep(&mut state, actor);
        assert_eq!(state.stack.last().unwrap().source, guide);
        state.players[actor.index()].mana_pool = [0, 0, 3, 0, 253, 0];
        // Both Plains add three green, one more than the pool can hold.
        for with_treasure in [true, false] {
            let mut branch = state.clone();
            let treasure = with_treasure.then(|| {
                let treasure = put(&mut branch, actor, "Treasure Token", Zone::Battlefield);
                branch.objects.get_mut(treasure).v4.is_token = true;
                treasure
            });
            from_priority(branch, actor, |game, start| {
                answer_choice(game, actor, guide, 0);
                assert_eq!(game.objects.get(guide).zone, Zone::Battlefield);
                let first = [
                    CommittedEvent::Tap { object: double },
                    added(actor, W),
                    CommittedEvent::ManaAdded {
                        player: actor,
                        colors: vec![G, G],
                    },
                ];
                let paid = &game.players[actor.index()];
                let (events, black) = if let Some(treasure) = treasure {
                    // This payment already worked and keeps all the green.
                    assert!(!paid.battlefield.contains(&treasure));
                    assert!(!game.objects.get(single).tapped);
                    let mut events =
                        vec![CommittedEvent::Tap { object: treasure }, added(actor, W)];
                    events.extend(first);
                    (events, 0)
                } else {
                    let mut events = first.to_vec();
                    events.extend([
                        CommittedEvent::Tap { object: single },
                        added(actor, W),
                        added(actor, G),
                    ]);
                    (events, 1)
                };
                assert_eq!(payment_events(game, start), events);
                assert_eq!(paid.mana_pool, [0, 0, black, 0, 255, 0]);
            });
        }
    }
}

#[test]
fn issue1411_resolution_quotes_keep_academys_blue_grant_at_one_life() {
    for actor in [P0, P1] {
        let (mut state, academy) = academy_with_blue_grant(actor);
        for generic in [0, 1] {
            let cost = mana::Cost {
                pips: &[mana::Pip::Phyrexian(U)],
                generic,
                x_count: 0,
            };
            let floating = [0, 0, generic, 0, 0, 0];
            state.players[actor.index()].mana_pool = floating;
            for life in [1, 2, 3] {
                state.players[actor.index()].life = life;
                from_priority(state.clone(), actor, |game, start| {
                    // The printed tap leaves 254 blue, too many for the two
                    // Sprawls. Paying life comes first when it is affordable.
                    let expected = Some(if life == 1 {
                        mana::PaymentPlan {
                            taps: vec![(academy, U)],
                            granted_taps: vec![academy],
                            pool_used: floating,
                            ..Default::default()
                        }
                    } else {
                        mana::PaymentPlan {
                            pool_used: floating,
                            life_paid: 2,
                            ..Default::default()
                        }
                    });
                    assert_eq!(mana::can_pay(&cost, 0, actor, game), expected);
                    assert_eq!(
                        mana::can_pay_owned(cost.pips, cost.generic, actor, game),
                        expected
                    );
                    assert!(payment_events(game, start).is_empty());
                    assert_eq!(game.players[actor.index()].life, life);
                    assert!(!game.objects.get(academy).tapped);
                });
            }
        }
    }
}

/// Checks `plan` was offered for `cost` alone and as part of a spell.
fn check_quotes(
    cost: &mana::Cost,
    actor: PlayerId,
    game: &GameState,
    creature: bool,
    plan: Option<&mana::PaymentPlan>,
) {
    assert_eq!(
        mana::can_pay_spell(cost, 0, actor, game, creature).as_ref(),
        plan
    );
    assert_eq!(
        mana::can_pay_combined_spell(&[cost], 0, actor, game, creature).as_ref(),
        plan
    );
}

#[test]
fn issue1413_voidwalker_skips_the_swamp_that_leaves_no_room_for_another() {
    for actor in [P0, P1] {
        // How many Wild Growths each Swamp has, in payment order, and the
        // two Swamps to tap at 252 and at 253 green.
        for (growths, at_252, at_253) in [
            ([2, 1, 1], [0, 1], [1, 2]),
            ([1, 2, 1], [0, 1], [0, 2]),
            ([1, 1, 2], [0, 1], [0, 1]),
        ] {
            let mut state = game(actor);
            let swamps = growths.map(|_| put(&mut state, actor, "Swamp", Zone::Battlefield));
            for (&swamp, count) in swamps.iter().zip(growths) {
                for _ in 0..count {
                    enchant_with_growth(&mut state, actor, swamp);
                }
            }
            let walker = put(&mut state, actor, "Dauthi Voidwalker", Zone::Hand);
            let cost = &CARD_DEFS[usize::from(state.objects.get(walker).card_def)].cost;
            for (green, payers) in [(252, Some(at_252)), (253, Some(at_253)), (254, None)] {
                state.players[actor.index()].mana_pool = [0, 0, 0, 0, green, 0];
                from_priority(state.clone(), actor, |game, start| {
                    let Some(payers) = payers else {
                        check_quotes(cost, actor, game, true, None);
                        assert!(!castable(game, walker));
                        reject_tap(game, Action::CastSpell(walker));
                        return;
                    };
                    let plan = mana::PaymentPlan {
                        taps: payers.map(|index| (swamps[index], B)).to_vec(),
                        ..Default::default()
                    };
                    check_quotes(cost, actor, game, true, Some(&plan));
                    cast(game, walker, &[]);
                    check_cast(game, walker, 2);
                    let mut events = Vec::new();
                    let mut total = green;
                    for index in payers {
                        events.extend([
                            CommittedEvent::Tap {
                                object: swamps[index],
                            },
                            added(actor, B),
                            CommittedEvent::ManaAdded {
                                player: actor,
                                colors: vec![G; growths[index]],
                            },
                        ]);
                        total += u8::try_from(growths[index]).unwrap();
                    }
                    assert_eq!(payment_events(game, start), events);
                    for (index, &swamp) in swamps.iter().enumerate() {
                        assert_eq!(game.objects.get(swamp).tapped, payers.contains(&index));
                    }
                    let paid = &game.players[actor.index()];
                    assert_eq!(paid.mana_pool, [0, 0, 0, 0, total, 0]);
                    assert!(paid.restricted_mana_pool.0.is_empty());
                });
            }
        }
    }
}

#[test]
fn issue1413_one_replicate_finds_the_only_three_islands_that_fit() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        put(
            &mut state,
            actor.opponent(),
            "Yavimaya, Cradle of Growth",
            Zone::Battlefield,
        );
        let islands = [(); 5].map(|()| put(&mut state, actor, "Island", Zone::Battlefield));
        for island in [islands[0], islands[0], islands[3]] {
            enchant_with_growth(&mut state, actor, island);
        }
        for (island, color) in [(islands[1], W), (islands[2], R), (islands[2], R)] {
            enchant_with_sprawl(&mut state, actor, island, color);
        }
        let stream = put(&mut state, actor, "Stream of Thought", Zone::Hand);
        let printed = &CARD_DEFS[usize::from(state.objects.get(stream).card_def)].cost;
        let replicate = mtg_kernel::eternal_cards_v1::replicate_cost("Stream of Thought").unwrap();
        let full = [255, 0, 2, 255, 255, 0];
        state.players[actor.index()].mana_pool = full;
        from_priority(state, actor, |game, start| {
            // One white and one green pay the generic mana, then the two
            // triggers put them back. Any other three Islands need more.
            let plan = Some(mana::PaymentPlan {
                taps: vec![(islands[1], U), (islands[3], U), (islands[4], U)],
                pool_used: [1, 0, 0, 0, 1, 0],
                tap_bonus_needs_wide_commit: true,
                ..Default::default()
            });
            let total = mana::Cost {
                pips: &[mana::Pip::Colored(U); 3],
                ..replicate
            };
            assert_eq!(mana::can_pay_spell(&total, 0, actor, game, false), plan);
            assert_eq!(
                mana::can_pay_combined_spell(&[printed, &replicate], 0, actor, game, false),
                plan
            );
            cast(game, stream, &[Target::Player(actor.opponent())]);
            assert_eq!(
                next(game),
                Decision::ChooseEffectOption {
                    player: actor,
                    source: stream,
                    option_count: 2,
                }
            );
            reject_tap(game, Action::ChooseEffectOption(2));
            let mut loaded = reload_mana_game(game);
            for branch in [&mut *game, &mut loaded] {
                act(branch, Action::ChooseEffectOption(1));
                check_cast(branch, stream, 5);
                assert_eq!(
                    payment_events(branch, start),
                    [
                        CommittedEvent::Tap { object: islands[1] },
                        added(actor, U),
                        added(actor, W),
                        CommittedEvent::Tap { object: islands[3] },
                        added(actor, U),
                        added(actor, G),
                        CommittedEvent::Tap { object: islands[4] },
                        added(actor, U),
                    ]
                );
                assert_eq!(branch.players[actor.index()].mana_pool, full);
            }
            assert_eq!(*game, loaded);
        });
    }
}

#[test]
fn issue1413_cruise_still_exiles_one_card_before_skipping_an_island() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let islands = [(); 6].map(|()| put(&mut state, actor, "Island", Zone::Battlefield));
        enchant_with_growth(&mut state, actor, islands[0]);
        let (academy, _) = add_academy_with_blue_sprawls(&mut state, actor, 3);
        let cruise = put(&mut state, actor, "Treasure Cruise", Zone::Hand);
        let fuel = ["Mountain", "Forest"].map(|name| put(&mut state, actor, name, Zone::Graveyard));
        from_priority(state, actor, |game, _| {
            // Without the first Island, Academy could pay three and leave
            // room for its Sprawls. The payment with one exile came first.
            cast(game, cruise, &[]);
            check_cast_receipt(game, cruise, 7, true);
            assert!(islands.iter().all(|&id| game.objects.get(id).tapped));
            assert!(game.objects.get(academy).tapped);
            assert_eq!(game.objects.get(fuel[0]).zone, Zone::Exile);
            let paid = &game.players[actor.index()];
            assert_eq!(paid.graveyard.as_slice(), &fuel[1..]);
            assert_eq!(paid.mana_pool, [0, 3, 0, 0, 1, 0]);
        });
    }
}

#[test]
fn issue1413_voidwalker_reaches_two_single_growths_past_many_double_ones() {
    use mtg_kernel::state::ObjectLinkV4;
    for actor in [P0, P1] {
        let mut state = game(actor);
        let swamps = (0..102)
            .map(|index| {
                let swamp = put(&mut state, actor, "Swamp", Zone::Battlefield);
                for _ in 0..if index < 100 { 2 } else { 1 } {
                    let growth = put(&mut state, actor, "Wild Growth", Zone::Battlefield);
                    let host = ObjectLinkV4 {
                        object: swamp,
                        zone_change_count: state.objects.get(swamp).zone_change_count,
                    };
                    state.objects.get_mut(growth).v4.attached_to = Some(host);
                    state.objects.get_mut(swamp).attachments.push(growth);
                }
                swamp
            })
            .collect::<Vec<_>>();
        let walker = put(&mut state, actor, "Dauthi Voidwalker", Zone::Hand);
        for (green, payers) in [(251, [0, 1]), (253, [100, 101])] {
            state.players[actor.index()].mana_pool = [0, 0, 0, 0, green, 0];
            from_priority(state.clone(), actor, |game, _| {
                cast(game, walker, &[]);
                check_cast(game, walker, 2);
                for (index, &swamp) in swamps.iter().enumerate() {
                    assert_eq!(game.objects.get(swamp).tapped, payers.contains(&index));
                }
                assert_eq!(game.players[actor.index()].mana_pool, [0, 0, 0, 0, 255, 0]);
            });
        }
    }
}

#[test]
fn issue1415_academy_pays_the_last_two_blue_of_128_replicates() {
    for actor in [P0, P1] {
        // The lands besides the floating mana, the artifacts, and how many
        // replicates the player can pay.
        for (lands, artifacts, most) in [
            (&["Tolarian Academy"][..], 2, 128),
            (&["Tolarian Academy"][..], 1, 127),
            (&["Island", "Island"][..], 0, 128),
        ] {
            let mut state = game(actor);
            let lands = lands
                .iter()
                .map(|name| put(&mut state, actor, name, Zone::Battlefield))
                .collect::<Vec<_>>();
            for _ in 0..artifacts {
                put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
            }
            let stream = put(&mut state, actor, "Stream of Thought", Zone::Hand);
            let printed = &CARD_DEFS[usize::from(state.objects.get(stream).card_def)].cost;
            let replicate =
                mtg_kernel::eternal_cards_v1::replicate_cost("Stream of Thought").unwrap();
            let floating = [0, 255, 255, 0, 0, 1];
            state.players[actor.index()].mana_pool = floating;
            from_priority(state, actor, |game, start| {
                let quote = |count| {
                    let mut costs = vec![printed];
                    costs.extend(std::iter::repeat_n(&replicate, count));
                    mana::can_pay_combined_spell(&costs, 0, actor, game, false)
                };
                // 128 replicates cost 257 blue and 256 generic mana. The
                // pool covers all but two blue.
                let whole_pool = (most == 128).then(|| mana::PaymentPlan {
                    taps: lands.iter().map(|&land| (land, U)).collect(),
                    extra_spent: if artifacts == 2 {
                        vec![(lands[0], 1)]
                    } else {
                        vec![]
                    },
                    pool_used: floating,
                    ..Default::default()
                });
                assert_eq!(quote(128), whole_pool);
                assert_eq!(quote(129), None);
                assert_eq!(
                    quote(127),
                    Some(mana::PaymentPlan {
                        pool_used: [0, 255, 253, 0, 0, 1],
                        ..Default::default()
                    })
                );

                cast(game, stream, &[Target::Player(actor.opponent())]);
                assert_eq!(
                    next(game),
                    Decision::ChooseEffectOption {
                        player: actor,
                        source: stream,
                        option_count: most + 1,
                    }
                );
                reject_tap(game, Action::ChooseEffectOption(most + 1));
                for (count, spent, left) in [(127, 509, 2), (128, 513, 0)] {
                    if count > most {
                        continue;
                    }
                    let mut played = game.clone();
                    let mut loaded = reload_mana_game(game);
                    for branch in [&mut played, &mut loaded] {
                        act(branch, Action::ChooseEffectOption(count));
                        check_cast(branch, stream, spent);
                        let mut events = Vec::new();
                        if count == 128 {
                            for &land in &lands {
                                events.extend([
                                    CommittedEvent::Tap { object: land },
                                    CommittedEvent::ManaAdded {
                                        player: actor,
                                        colors: vec![U; 2 / lands.len()],
                                    },
                                ]);
                            }
                        }
                        assert_eq!(payment_events(branch, start), events);
                        for &land in &lands {
                            assert_eq!(branch.objects.get(land).tapped, count == 128);
                        }
                        let paid = &branch.players[actor.index()];
                        assert_eq!(paid.mana_pool, [0, 0, left, 0, 0, 0]);
                        assert!(paid.restricted_mana_pool.0.is_empty());
                    }
                    assert_eq!(played, loaded);
                }
            });
        }
    }
}

#[test]
fn issue1431_polukranos_can_tap_mana_vault_before_a_full_workshop() {
    let tap = |object, actor, amounts: &[usize]| {
        let mut events = vec![CommittedEvent::Tap { object }];
        events.extend(amounts.iter().map(|&amount| CommittedEvent::ManaAdded {
            player: actor,
            colors: vec![C; amount],
        }));
        events
    };
    for actor in [P0, P1] {
        // Mana Vault's place in payment order, the tapped Towers besides
        // Workshop, and the player's life.
        for (vault_first, towers, life) in [
            (Some(true), 254, 3),
            (Some(true), 254, 1),
            (Some(true), 253, 3),
            (Some(false), 254, 3),
            (None, 254, 1),
        ] {
            let mut state = game(actor);
            let hydra = put(&mut state, actor, "Polukranos Reborn", Zone::Battlefield);
            for name in [
                "Mycosynth Lattice",
                "Forensic Gadgeteer",
                "Zirda, the Dawnwaker",
            ] {
                put(&mut state, actor, name, Zone::Battlefield);
            }
            let first = (vault_first == Some(true))
                .then(|| put(&mut state, actor, "Mana Vault", Zone::Battlefield));
            let workshop = put(&mut state, actor, "Urza's Workshop", Zone::Battlefield);
            if vault_first == Some(false) {
                put(&mut state, actor, "Mana Vault", Zone::Battlefield);
            }
            for _ in 0..towers {
                let tower = put(&mut state, actor, "Urza's Tower", Zone::Battlefield);
                state.objects.get_mut(tower).tapped = true;
            }
            state.players[actor.index()].life = life;
            from_priority(state, actor, |game, start| {
                // The reductions leave {3}{W/P}, and the Lattice lets
                // colorless mana pay all of it.
                let cost = mana::Cost {
                    pips: &[mana::Pip::Phyrexian(W)],
                    generic: 3,
                    x_count: 0,
                };
                let (plan, events, left) = match (first, towers) {
                    // Vault pays three. Workshop pays one and leaves 254.
                    (Some(vault), 254) => {
                        let mut events = tap(vault, actor, &[3]);
                        events.extend(tap(workshop, actor, &[1, 254]));
                        let plan = mana::PaymentPlan {
                            taps: vec![(vault, C), (workshop, C)],
                            extra_spent: vec![(vault, 2)],
                            surplus: [0, 0, 0, 0, 0, 254],
                            ..Default::default()
                        };
                        (plan, events, 254)
                    }
                    // The same taps already fit when Workshop makes 254.
                    (Some(vault), _) => {
                        let mut events = tap(vault, actor, &[1]);
                        events.extend(tap(workshop, actor, &[1, 255]));
                        let plan = mana::PaymentPlan {
                            taps: vec![(vault, C), (workshop, C)],
                            surplus: [0, 0, 0, 0, 0, 255],
                            pool_used: [0, 0, 0, 0, 0, 2],
                            ..Default::default()
                        };
                        (plan, events, 253)
                    }
                    (None, _) => {
                        let plan = mana::PaymentPlan {
                            taps: vec![(workshop, C)],
                            surplus: [0, 0, 0, 0, 0, 254],
                            pool_used: [0, 0, 0, 0, 0, 3],
                            ..Default::default()
                        };
                        (plan, tap(workshop, actor, &[1, 254]), 251)
                    }
                };
                assert_eq!(
                    mana::can_pay_spell(&cost, 0, actor, game, false),
                    Some(plan)
                );
                let Decision::CastSpellOrPass {
                    activatable_abilities,
                    ..
                } = next(game)
                else {
                    panic!("expected priority");
                };
                let offers = activatable_abilities
                    .iter()
                    .filter(|&&ability| ability == (hydra, 0));
                assert_eq!(offers.count(), 1);
                act(game, Action::ActivateAbility(hydra, 0));
                assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
                assert_eq!(game.stack.len(), 1);
                assert_eq!(game.stack[0].source, hydra);
                assert_eq!(payment_events(game, start), events);
                let paid = &game.players[actor.index()];
                assert_eq!(paid.mana_pool, [0, 0, 0, 0, 0, left]);
                assert_eq!(paid.life, life);
                assert!(!game.player_lost_life_this_turn_v1(actor));
                settled(game);
                let transformed = game.objects.get(hydra);
                assert_eq!(transformed.v4.face_index, 1);
                assert_eq!(transformed.name, "Polukranos, Engine of Ruin");
            });
        }
    }
}

#[test]
fn issue1431_two_workshops_pay_257_symbols_under_lattice() {
    let symbol = mana::Cost {
        pips: &[mana::Pip::Colored(U)],
        ..mana::Cost::zero()
    };
    for actor in [P0, P1] {
        // Each Workshop makes one mana for each Urza's land.
        for (towers, first_extra) in [(198, 199), (126, 0)] {
            let mut state = game(actor);
            put(&mut state, actor, "Mycosynth Lattice", Zone::Battlefield);
            let workshops =
                [(); 2].map(|()| put(&mut state, actor, "Urza's Workshop", Zone::Battlefield));
            for _ in 0..towers {
                let tower = put(&mut state, actor, "Urza's Tower", Zone::Battlefield);
                state.objects.get_mut(tower).tapped = true;
            }
            let quote = |symbols| {
                let costs = vec![&symbol; symbols];
                mana::can_pay_combined_spell(&costs, 0, actor, &state, false)
            };
            let made = towers + 2;
            let plan = if first_extra == 0 {
                // Both extras fit in the record: 127 and 127.
                mana::PaymentPlan {
                    taps: workshops.map(|land| (land, C)).to_vec(),
                    surplus: [0, 0, 0, 0, 0, 254],
                    pool_used: [0, 0, 0, 0, 0, 253],
                    ..Default::default()
                }
            } else {
                // The first Workshop is spent completely. The second one
                // pays 57 and leaves 143.
                mana::PaymentPlan {
                    taps: workshops.map(|land| (land, C)).to_vec(),
                    extra_spent: vec![(workshops[0], first_extra)],
                    surplus: [0, 0, 0, 0, 0, 199],
                    pool_used: [0, 0, 0, 0, 0, 56],
                    ..Default::default()
                }
            };
            let symbols = if first_extra == 0 { 255 } else { 257 };
            assert_eq!(quote(symbols), Some(plan));
            assert_eq!(quote(2 * made + 1), None);
        }
    }
}

#[test]
fn issue1440_cookie_pays_everything_with_academys_blue_under_lattice() {
    use mtg_kernel::card_def::CardType;
    let cost = mana::Cost {
        pips: &[mana::Pip::Colored(G)],
        generic: 2,
        x_count: 0,
    };
    for actor in [P0, P1] {
        let (mut state, cookie, food) = cookie_and_food(actor);
        put(&mut state, actor, "Mycosynth Lattice", Zone::Battlefield);
        let academy = put(&mut state, actor, "Tolarian Academy", Zone::Battlefield);
        enchant_with_abundant_growth(&mut state, actor, academy);
        let life = state.players[actor.index()].life;
        from_priority(state, actor, |game, start| {
            // All five permanents are artifacts. Blue can pay for green, but
            // no mana here can pay a colorless symbol.
            let plan = mana::PaymentPlan {
                taps: vec![(academy, U)],
                surplus: [0, 4, 0, 0, 0, 0],
                pool_used: [0, 2, 0, 0, 0, 0],
                ..Default::default()
            };
            check_quotes(&cost, actor, game, false, Some(&plan));
            let colorless = mana::Cost {
                pips: &[mana::Pip::Colored(C)],
                ..cost
            };
            check_quotes(&colorless, actor, game, false, None);
            assert!(first_ability_offered(game, cookie));
            act(game, Action::ActivateAbility(cookie, 0));
            assert!(matches!(
                next(game),
                Decision::ChooseTargets { player, spell, .. }
                    if player == actor && spell == cookie
            ));
            let mut loaded = reload_mana_game(game);
            for branch in [&mut *game, &mut loaded] {
                act(branch, Action::ChooseTarget(Target::Object(food)));
                assert!(matches!(next(branch), Decision::CastSpellOrPass { .. }));
                assert_eq!(branch.stack.len(), 1);
                assert_eq!(branch.stack[0].source, cookie);
                assert_eq!(
                    payment_events(branch, start),
                    [
                        CommittedEvent::Tap { object: academy },
                        added(actor, U),
                        CommittedEvent::ManaAdded {
                            player: actor,
                            colors: vec![U; 4],
                        },
                    ]
                );
                settled(branch);
                assert!(engine::object_has_type(branch, food, CardType::Creature));
                assert_eq!(engine::effective_power(branch, food), 4);
                assert_eq!(engine::effective_toughness(branch, food), 4);
                let paid = &branch.players[actor.index()];
                assert_eq!(paid.mana_pool, [0, 2, 0, 0, 0, 0]);
                assert_eq!(paid.life, life);
            }
            assert_eq!(*game, loaded);
        });
    }
}

#[test]
fn issue1440_taxed_figure_pays_its_hybrid_with_forest_and_saves_academy() {
    use mtg_kernel::card_def::Subtype;
    for actor in [P0, P1] {
        for (taxed, forest_first, enchanted) in [
            (true, false, true),
            (true, true, true),
            (true, false, false),
            (false, false, true),
        ] {
            let opponent = actor.opponent();
            let mut state = game(if taxed { opponent } else { actor });
            if taxed {
                name_source(
                    &mut state,
                    opponent,
                    "Anointed Peacekeeper",
                    "Figure of Fable",
                );
                pass_until(&mut state, |state| {
                    state.active_player == actor && state.step == Step::Main1
                });
            }
            let figure = put(&mut state, actor, "Figure of Fable", Zone::Battlefield);
            for _ in 0..2 {
                put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
            }
            let mut lands = ["Tolarian Academy", "Forest"];
            if forest_first {
                lands.reverse();
            }
            let mut lands = lands.map(|name| put(&mut state, actor, name, Zone::Battlefield));
            if forest_first {
                lands.reverse();
            }
            let [academy, forest] = lands;
            if enchanted {
                enchant_with_abundant_growth(&mut state, actor, academy);
            }
            let life = state.players[actor.index()].life;
            from_priority(state, actor, |game, start| {
                let cost = mana::Cost {
                    pips: &[mana::Pip::Hybrid(G, W)],
                    generic: if taxed { 2 } else { 0 },
                    x_count: 0,
                };
                let (plan, events) = if taxed {
                    (
                        mana::PaymentPlan {
                            taps: vec![(forest, G), (academy, U)],
                            extra_spent: vec![(academy, 1)],
                            ..Default::default()
                        },
                        vec![
                            CommittedEvent::Tap { object: forest },
                            added(actor, G),
                            CommittedEvent::Tap { object: academy },
                            CommittedEvent::ManaAdded {
                                player: actor,
                                colors: vec![U, U],
                            },
                        ],
                    )
                } else {
                    // The first matching grant still pays without the tax.
                    (
                        mana::PaymentPlan {
                            taps: vec![(academy, G)],
                            granted_taps: vec![academy],
                            ..Default::default()
                        },
                        vec![CommittedEvent::Tap { object: academy }, added(actor, G)],
                    )
                };
                check_quotes(&cost, actor, game, false, Some(&plan));
                assert!(first_ability_offered(game, figure));
                act(game, Action::ActivateAbility(figure, 0));
                assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
                assert_eq!(game.stack.len(), 1);
                assert_eq!(game.stack[0].source, figure);
                assert_eq!(payment_events(game, start), events);
                assert_eq!(game.objects.get(forest).tapped, taxed);
                let paid = &game.players[actor.index()];
                assert_eq!(paid.mana_pool, [0; 6]);
                assert_eq!(paid.life, life);
                settled(game);
                assert_eq!(engine::effective_power(game, figure), 2);
                assert_eq!(engine::effective_toughness(game, figure), 3);
                for subtype in [Subtype::Kithkin, Subtype::Scout] {
                    assert!(engine::has_effective_subtype(game, figure, subtype));
                }
            });
        }
    }
}

#[test]
fn issue1440_figures_last_ability_saves_the_land_that_makes_two() {
    for actor in [P0, P1] {
        // The automatic payment can tap Academy for two. It never taps
        // Ancient Tomb for two, because that costs life.
        for (name, life) in [("Tolarian Academy", 20), ("Ancient Tomb", 18)] {
            let mut state = game(actor);
            let figure = put(&mut state, actor, "Figure of Fable", Zone::Battlefield);
            let double = put(&mut state, actor, name, Zone::Battlefield);
            let lands = ["Yavimaya, Cradle of Growth", "Forest", "Forest", "Forest"]
                .map(|name| put(&mut state, actor, name, Zone::Battlefield));
            for _ in 0..2 {
                put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
            }
            // Become a Scout, then a Soldier, with floating mana.
            for (ability, green) in [(0, 1), (1, 3)] {
                state.players[actor.index()].mana_pool = [0, 0, 0, 0, green, 0];
                act(&mut state, Action::ActivateAbility(figure, ability));
                settled(&mut state);
                assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
            }
            let last = |game: &mut GameState| match next(game) {
                Decision::CastSpellOrPass {
                    activatable_abilities,
                    ..
                } => activatable_abilities.contains(&(figure, 2)),
                other => panic!("expected priority, got {other:?}"),
            };
            from_priority(state, actor, |game, start| {
                if name == "Ancient Tomb" {
                    // Yavimaya's green is the only mana it gives by itself.
                    assert!(!last(game));
                    let tapped = [
                        Action::ActivateManaAbilityChoice(double, C),
                        Action::ActivateManaAbility(double),
                    ]
                    .into_iter()
                    .find_map(|action| {
                        let mut tapped = game.clone();
                        engine::step(&mut tapped, action).ok()?;
                        (mana(&tapped, actor, C) == 2).then_some(tapped)
                    });
                    *game = tapped.unwrap();
                }
                assert!(last(game));
                act(game, Action::ActivateAbility(figure, 2));
                assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
                assert_eq!(game.stack.last().unwrap().source, figure);
                assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
                if name == "Tolarian Academy" {
                    let mut events = Vec::new();
                    // Three hybrid symbols, then three generic mana.
                    for land in [lands[0], lands[1], lands[2], double, lands[3]] {
                        events.push(CommittedEvent::Tap { object: land });
                        events.push(if land == double {
                            CommittedEvent::ManaAdded {
                                player: actor,
                                colors: vec![U, U],
                            }
                        } else {
                            added(actor, G)
                        });
                    }
                    assert_eq!(payment_events(game, start), events);
                }
                settled(game);
                assert_eq!(engine::effective_power(game, figure), 7);
                assert_eq!(engine::effective_toughness(game, figure), 8);
                assert_eq!(game.players[actor.index()].life, life);
            });
        }
    }
}

#[test]
fn issue1413_stream_offers_two_replicates_when_one_leaves_no_room() {
    for actor in [P0, P1] {
        // The Island with two Sprawls comes before the other lands, where
        // paying for two replicates must skip it, or after them.
        for sprawled_first in [true, false] {
            let mut state = game(actor);
            put(
                &mut state,
                actor.opponent(),
                "Yavimaya, Cradle of Growth",
                Zone::Battlefield,
            );
            let mut land = |name| put(&mut state, actor, name, Zone::Battlefield);
            let before = sprawled_first.then(|| land("Island"));
            let [grown, plain, academy] = ["Island", "Island", "Tolarian Academy"].map(&mut land);
            let sprawled = before.unwrap_or_else(|| land("Island"));
            for _ in 0..2 {
                enchant_with_sprawl(&mut state, actor, sprawled, G);
            }
            for host in [grown, academy, academy, academy] {
                enchant_with_growth(&mut state, actor, host);
            }
            for _ in 0..3 {
                put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
            }
            let stream = put(&mut state, actor, "Stream of Thought", Zone::Hand);
            let full = [0, 0, 0, 0, 255, 0];
            state.players[actor.index()].mana_pool = full;
            from_priority(state, actor, |game, start| {
                cast(game, stream, &[Target::Player(actor.opponent())]);
                // One replicate needs three blue, so at least three green
                // triggers, but its generic mana frees only two green slots.
                // Two replicates free four slots for four triggers.
                let menu = Decision::ChooseEffectOption {
                    player: actor,
                    source: stream,
                    option_count: 2,
                };
                assert_eq!(next(game), menu);
                for (option, replicates, taps) in [
                    (0, 0, &[(plain, 0)][..]),
                    (1, 2, &[(grown, 1), (plain, 0), (academy, 3)][..]),
                ] {
                    let mut played = game.clone();
                    let mut loaded = reload_mana_game(game);
                    for branch in [&mut played, &mut loaded] {
                        // A third option is refused and the choice stays open.
                        assert_eq!(next(branch), menu);
                        let before = branch.state_hash();
                        assert!(engine::step(branch, Action::ChooseEffectOption(2)).is_err());
                        assert_eq!(branch.state_hash(), before);
                        assert_eq!(next(branch), menu);

                        act(branch, Action::ChooseEffectOption(option));
                        check_cast(branch, stream, 1 + 4 * replicates);
                        assert_eq!(branch.stack[0].source, stream);
                        assert_eq!(branch.stack[0].v4.x_value, replicates);
                        let mut events = Vec::new();
                        for &(land, green) in taps {
                            events.push(CommittedEvent::Tap { object: land });
                            events.push(added(actor, U));
                            if green > 0 {
                                events.push(CommittedEvent::ManaAdded {
                                    player: actor,
                                    colors: vec![G; green],
                                });
                            }
                        }
                        if replicates == 2 {
                            events.push(CommittedEvent::ManaAdded {
                                player: actor,
                                colors: vec![U; 2],
                            });
                        }
                        assert_eq!(payment_events(branch, start), events);
                        assert_eq!(branch.players[actor.index()].mana_pool, full);
                    }
                    assert_eq!(played, loaded);
                }
            });
        }
    }
}

#[test]
fn issue1413_known_limitation_counterspell_does_not_skip_a_plain_island() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let mut state = game(actor);
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        let (academy, _) = add_academy_with_blue_sprawls(&mut state, actor, 2);
        let counterspell = put(&mut state, actor, "Counterspell", Zone::Hand);
        let cost = &CARD_DEFS[usize::from(state.objects.get(counterspell).card_def)].cost;
        let bolt = put(&mut state, opponent, "Lightning Bolt", Zone::Hand);
        state.active_player = opponent;
        state.priority_player = opponent;
        pool(&mut state, opponent, &[R], 0);
        cast(&mut state, bolt, &[Target::Player(actor)]);
        act(&mut state, Action::Pass);
        for island_tapped in [false, true] {
            state.objects.get_mut(island).tapped = island_tapped;
            from_priority(state.clone(), actor, |game, _| {
                if !island_tapped {
                    // Known limitation (#1518), not correct play: Academy
                    // alone can pay, as below, so Counterspell should be
                    // offered. The payment taps the Island first, so
                    // Academy's other 254 blue and its two triggers need one
                    // slot too many. The last try only skips lands that add
                    // extra mana, so it keeps the Island. A wider search
                    // should change this.
                    check_quotes(cost, actor, game, false, None);
                    assert!(!castable(game, counterspell));
                    reject_tap(game, Action::CastSpell(counterspell));
                    return;
                }
                cast(game, counterspell, &[Target::Object(bolt)]);
                check_cast(game, counterspell, 2);
                assert!(game.objects.get(academy).tapped);
                assert_eq!(game.players[actor.index()].mana_pool, [0, 255, 0, 0, 0, 0]);
            });
        }
    }
}

#[test]
fn issue1440_figure_taps_academy_before_mine_leaves_with_its_last_counter() {
    use mtg_kernel::eternal_premodern_p1a_v1::statics::mining_counters;
    for actor in [P0, P1] {
        let mut state = game(actor);
        let mine = put(&mut state, actor, "Gemstone Mine", Zone::Hand);
        act(&mut state, Action::PlayLand(mine));
        for _ in 0..2 {
            state.objects.get_mut(mine).tapped = false;
            act(&mut state, Action::ActivateManaAbilityChoice(mine, W));
        }
        state.objects.get_mut(mine).tapped = false;
        assert_eq!(mining_counters(&state, mine), 1);
        let figure = put(&mut state, actor, "Figure of Fable", Zone::Battlefield);
        state.players[actor.index()].mana_pool = [0, 0, 0, 0, 1, 0];
        act(&mut state, Action::ActivateAbility(figure, 0));
        settled(&mut state);
        assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
        put(&mut state, actor, "Mycosynth Lattice", Zone::Battlefield);
        let academy = put(&mut state, actor, "Tolarian Academy", Zone::Battlefield);
        enchant_with_abundant_growth(&mut state, actor, academy);
        let life = state.players[actor.index()].life;
        from_priority(state, actor, |game, start| {
            // All five permanents are artifacts, until Mine is sacrificed.
            assert_eq!(tapped_for(game, academy, U), Some(5));
            let mut mine_first = game.clone();
            act(&mut mine_first, Action::ActivateManaAbilityChoice(mine, B));
            assert_eq!(mine_first.objects.get(mine).zone, Zone::Graveyard);
            next(&mut mine_first);
            assert_eq!(tapped_for(&mine_first, academy, U), Some(4));

            act(game, Action::ActivateAbility(figure, 1));
            assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
            assert_eq!(game.stack.last().unwrap().source, figure);
            assert_eq!(
                payment_events(game, start),
                [
                    CommittedEvent::Tap { object: academy },
                    added(actor, U),
                    CommittedEvent::Tap { object: mine },
                    added(actor, B),
                    // The rest of Academy's five blue.
                    CommittedEvent::ManaAdded {
                        player: actor,
                        colors: vec![U; 4],
                    },
                ]
            );
            assert_eq!(game.objects.get(mine).zone, Zone::Graveyard);
            assert_eq!(game.players[actor.index()].mana_pool, [0, 3, 0, 0, 0, 0]);
            assert_eq!(game.players[actor.index()].life, life);
            settled(game);
            assert_eq!(engine::effective_power(game, figure), 4);
            assert_eq!(engine::effective_toughness(game, figure), 5);
        });
    }
}

#[test]
fn issue1411_shanna_offers_no_amount_that_leaves_no_room() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        state.step = Step::Main2;
        let shanna = put(
            &mut state,
            actor,
            "Shanna, Purifying Blade",
            Zone::Battlefield,
        );
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        let (academy, _) = add_academy_with_blue_sprawls(&mut state, actor, 4);
        enchant_with_sprawl(&mut state, actor, island, U);
        event::propose_and_commit(&mut state, ProposedEvent::life_gain(actor, 6));
        pass_until(&mut state, |s| {
            s.step == Step::End && s.stack.last().is_some_and(|item| item.source == shanna)
        });
        // Known limitation (#1517), not correct play: the player can pay all
        // six, as Academy's green comes with four blue from its Sprawls. The
        // payment does not count those four. Three mana then needs Academy's
        // blue, and its triggers do not fit. Four would fit without the
        // Island, but this menu has no gaps, so it still stops at two.
        assert_eq!(
            settle(&mut state),
            Some(Decision::ChooseEffectOption {
                player: actor,
                source: shanna,
                option_count: 3,
            })
        );
        // For two mana, Academy makes one green with Yavimaya.
        for (amount, blue_left) in [(0, 0), (1, 1), (2, 5)] {
            let mut played = state.clone();
            let mut loaded = reload_mana_game(&state);
            for branch in [&mut played, &mut loaded] {
                reject_tap(branch, Action::ChooseEffectOption(3));
                act(branch, Action::ChooseEffectOption(amount));
                settled(branch);
                let paid = &branch.players[actor.index()];
                assert_eq!(paid.hand.len(), usize::from(amount));
                assert_eq!(paid.mana_pool, [0, blue_left, 0, 0, 0, 0]);
                assert_eq!(branch.objects.get(island).tapped, amount > 0);
                assert_eq!(branch.objects.get(academy).tapped, amount == 2);
            }
            assert_eq!(played, loaded);
        }
    }
}

#[test]
fn issue1411_companion_never_counts_a_treasure_that_already_left() {
    use mtg_kernel::state::ObjectLinkV4;
    for actor in [P0, P1] {
        // Both lands make two mana here, but only Academy needs the Treasure
        // for that. Neither fits after the Island and its two green.
        for name in ["Tolarian Academy", "Urza's Mine"] {
            let mut state = game(actor);
            let mut companions = [None; 2];
            companions[actor.index()] = card_id_by_name("Lurrus of the Dream-Den");
            mtg_kernel::eternal_lurrus_v1::add_companions(&mut state, companions);
            let companion = *state.exile.last().unwrap();
            let island = put(&mut state, actor, "Island", Zone::Battlefield);
            let land = put(&mut state, actor, name, Zone::Battlefield);
            if name == "Urza's Mine" {
                for other in ["Urza's Power Plant", "Urza's Tower"] {
                    let other = put(&mut state, actor, other, Zone::Battlefield);
                    state.objects.get_mut(other).tapped = true;
                }
            }
            for (host, growths) in [(island, 2), (land, 254)] {
                for _ in 0..growths {
                    let growth = put(&mut state, actor, "Wild Growth", Zone::Battlefield);
                    let link = ObjectLinkV4 {
                        object: host,
                        zone_change_count: state.objects.get(host).zone_change_count,
                    };
                    state.objects.get_mut(growth).v4.attached_to = Some(link);
                    state.objects.get_mut(host).attachments.push(growth);
                }
            }
            let treasure = put(&mut state, actor, "Treasure Token", Zone::Battlefield);
            state.objects.get_mut(treasure).v4.is_token = true;
            put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
            let companion_action = Action::ActivateAbility(companion, 0);
            from_priority(state, actor, |game, start| {
                let controls = |game: &GameState, id| {
                    let seat = &game.players[actor.index()];
                    seat.battlefield.contains(&id)
                };
                if name == "Urza's Mine" {
                    assert!(first_ability_offered(game, companion));
                    act(game, companion_action.clone());
                    assert_eq!(
                        payment_events(game, start),
                        [
                            CommittedEvent::Tap { object: treasure },
                            added(actor, W),
                            CommittedEvent::Tap { object: land },
                            CommittedEvent::ManaAdded {
                                player: actor,
                                colors: vec![C; 2],
                            },
                            CommittedEvent::ManaAdded {
                                player: actor,
                                colors: vec![G; 254],
                            },
                        ]
                    );
                    assert!(!controls(game, treasure));
                    assert_eq!(game.players[actor.index()].mana_pool, [0, 0, 0, 0, 254, 0]);
                } else {
                    assert_eq!(tapped_for(game, land, U), Some(2));
                    let mut treasure_first = game.clone();
                    act(
                        &mut treasure_first,
                        Action::ActivateManaAbilityChoice(treasure, W),
                    );
                    next(&mut treasure_first);
                    assert_eq!(tapped_for(&treasure_first, land, U), Some(1));

                    // Known limitation (#1516), not correct play: the player
                    // could tap Academy, then the Treasure. The automatic
                    // payment uses the Treasure first and would still count
                    // two blue, so for now it does not offer this.
                    assert!(!first_ability_offered(game, companion));
                    reject_tap(game, companion_action.clone());

                    // Tapping Academy by hand first pays for it.
                    act(game, Action::ActivateManaAbility(land));
                    assert!(first_ability_offered(game, companion));
                    act(game, companion_action.clone());
                    assert!(controls(game, treasure));
                    assert_eq!(game.players[actor.index()].mana_pool, [0, 0, 0, 0, 253, 0]);
                }
                assert!(!game.objects.get(island).tapped);
                assert_eq!(game.objects.get(companion).zone, Zone::Hand);
            });
        }
    }
}

/// Puts a Wild Growth on `land` without casting it.
fn attach_growth(state: &mut GameState, actor: PlayerId, land: ObjectId) {
    attach_aura(state, actor, land, "Wild Growth");
}

fn attach_blue_sprawl(state: &mut GameState, actor: PlayerId, land: ObjectId) {
    let sprawl = attach_aura(state, actor, land, "Utopia Sprawl");
    state.objects.get_mut(sprawl).v4.chosen_color = Some(U);
}

fn attach_aura(state: &mut GameState, actor: PlayerId, land: ObjectId, name: &str) -> ObjectId {
    let aura = put(state, actor, name, Zone::Battlefield);
    state.objects.get_mut(aura).v4.attached_to = Some(mtg_kernel::state::ObjectLinkV4 {
        object: land,
        zone_change_count: 0,
    });
    state.objects.get_mut(land).attachments.push(aura);
    aura
}

/// Ramosian Rally taps a creature instead of paying its mana cost, and
/// Trinisphere still asks for three mana. The creature is chosen after the
/// offer, and nothing checks that the other permanents can pay without it.
#[test]
fn issue1413_rally_offers_no_creature_whose_mana_it_needs() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let rally = put(&mut state, actor, "Ramosian Rally", Zone::Hand);
        put(
            &mut state,
            actor.opponent(),
            "Trinisphere",
            Zone::Battlefield,
        );
        let plains = [254, 2, 2].map(|growths| {
            let land = put(&mut state, actor, "Plains", Zone::Battlefield);
            for _ in 0..growths {
                attach_growth(&mut state, actor, land);
            }
            land
        });
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        // Only the last two Plains and the Elves leave room for all the
        // green, so a player who taps the Elves could not pay any more.
        from_priority(state.clone(), actor, |game, _| {
            assert!(!castable(game, rally));
            reject_tap(game, Action::CastSpell(rally));
        });
        // The usual search finds those three once the first Plains is tapped.
        // Then Rally is offered as before, and tapping the Enforcer works.
        state.objects.get_mut(plains[0]).tapped = true;
        from_priority(state, actor, |game, _| {
            act(game, Action::CastSpell(rally));
            match next(game) {
                Decision::ChooseCostTargets { candidates, .. } => {
                    assert!(candidates.contains(&enforcer));
                }
                other => panic!("expected a creature to tap, got {other:?}"),
            }
            act(game, Action::ChooseCostTarget(enforcer));
            assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
            assert_eq!(game.stack.last().unwrap().source, rally);
            for paid in [plains[1], plains[2], elves, enforcer] {
                assert!(game.objects.get(paid).tapped);
            }
        });
    }
}

/// The offer of a cast with convoke or improvise lets Tolarian Academy pay
/// all the generic mana it can. After the player has chosen what to tap, the
/// Mountain pays before Academy, and one more blue stays in the pool.
#[test]
fn issue1413_convoke_and_improvise_are_offered_only_if_they_can_finish() {
    use engine::CastMode;
    for (name, basic, others) in [
        ("Knight-Errant of Eos", "Plains", 4),
        ("Kappa Cannoneer", "Island", 5),
    ] {
        for actor in [P0, P1] {
            for sprawls in [254, 253] {
                let mut state = game(actor);
                let opponent = actor.opponent();
                // Yavimaya makes each land a Forest. If Academy only adds one
                // green, the Sphere makes the spell cost too much.
                for name in ["Yavimaya, Cradle of Growth", "Sphere of Resistance"] {
                    put(&mut state, opponent, name, Zone::Battlefield);
                }
                let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
                let grown = put(&mut state, actor, basic, Zone::Battlefield);
                attach_blue_sprawl(&mut state, actor, grown);
                let plain = put(&mut state, actor, basic, Zone::Battlefield);
                let academy = put(&mut state, actor, "Tolarian Academy", Zone::Battlefield);
                for _ in 0..sprawls {
                    attach_blue_sprawl(&mut state, actor, academy);
                }
                let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
                for _ in 0..others {
                    let other = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
                    state.objects.get_mut(other).tapped = true;
                }
                let spell = put(&mut state, actor, name, Zone::Hand);
                from_priority(state, actor, |game, _| {
                    cast(game, spell, &[]);
                    // With 254 Sprawls there is room for one blue, but two
                    // would stay if the Enforcer paid. So the player is not
                    // asked, and mana alone pays for the spell.
                    if sprawls == 253 {
                        assert!(matches!(
                            next(game),
                            Decision::ChooseCastMode { player, options, .. }
                                if player == actor
                                    && options == [CastMode::Normal, CastMode::Alternative]
                        ));
                        act(game, Action::ChooseCastMode(CastMode::Alternative));
                        assert!(matches!(
                            next(game),
                            Decision::ChooseEffectTargets { legal_targets, can_finish: false, .. }
                                if legal_targets == [Target::Object(enforcer)]
                        ));
                        act(game, Action::ChooseEffectTarget(Target::Object(enforcer)));
                        act(game, Action::FinishEffectSelection);
                    }
                    assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
                    assert_eq!(game.stack.last().unwrap().source, spell);
                    assert_eq!(game.objects.get(enforcer).tapped, sprawls == 253);
                    for land in [mountain, plain, academy] {
                        assert!(game.objects.get(land).tapped);
                    }
                    assert!(!game.objects.get(grown).tapped);
                    assert_eq!(game.players[actor.index()].mana_pool, [0, 255, 0, 0, 0, 0]);
                });
            }
        }
    }
}

#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1413_known_limitation_march_never_skips_a_land_that_fills_the_pool() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let march = put(&mut state, actor, "March of Otherworldly Light", Zone::Hand);
        let library = put(
            &mut state,
            actor.opponent(),
            "Sylvan Library",
            Zone::Battlefield,
        );
        let plains = [128, 64, 64, 64].map(|growths| {
            let land = put(&mut state, actor, "Plains", Zone::Battlefield);
            for _ in 0..growths {
                attach_growth(&mut state, actor, land);
            }
            land
        });
        let offers_library = |game: &mut GameState| {
            act(game, Action::CastSpell(march));
            match next(game) {
                Decision::ChooseTargets { legal_targets, .. } => {
                    legal_targets.contains(&Target::Object(library))
                }
                other => panic!("expected March's targets, got {other:?}"),
            }
        };
        // Library needs X to be two, so three mana. The first Plains and any
        // two others add 256 green. The last three would fit, but a spell
        // with so many values of X never tries that.
        from_priority(state.clone(), actor, |game, _| {
            assert!(!offers_library(game));
        });
        // The usual search finds those three once the first one is tapped.
        state.objects.get_mut(plains[0]).tapped = true;
        from_priority(state, actor, |game, _| assert!(offers_library(game)));
    }
}

/// Tranquil Frillback asks how much green to pay, with 253 red floating. The
/// Forests add two, one, one and no red when tapped, so the first one leaves
/// room only for the last. The other three fit together, which only a last
/// try finds. Returns the game at that question, saved and loaded.
fn frillback_question(actor: PlayerId, last_tapped: bool) -> (GameState, ObjectId, [ObjectId; 4]) {
    let mut state = game(actor);
    let forests = [2, 1, 1, 0].map(|sprawls| {
        let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
        for _ in 0..sprawls {
            enchant_with_sprawl(&mut state, actor, forest, R);
        }
        forest
    });
    state.objects.get_mut(forests[3]).tapped = last_tapped;
    let frillback = put(&mut state, actor, "Tranquil Frillback", Zone::Hand);
    pool(&mut state, actor, &[G], 2);
    cast(&mut state, frillback, &[]);
    next(&mut state);
    state.players[actor.index()].mana_pool = [0, 0, 0, 253, 0, 0];
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectOption { player, source, .. })
            if player == actor && source == frillback
    ));
    (reload_mana_game(&state), frillback, forests)
}

/// The same save with `amounts` as the list that was offered.
fn frillback_save(state: &GameState, amounts: &[u8]) -> GameState {
    use mtg_kernel::effect::{EffectOp, PendingEffectChoice};
    use mtg_kernel::standard_creature_choices_v1::CreatureChoiceV1;
    let mut save = state.clone();
    let pending = save.engine.pending_effect.as_mut().unwrap();
    let Some(PendingEffectChoice::ChooseOption { options, .. }) = &mut pending.choice else {
        panic!("expected the payment question");
    };
    *options = amounts
        .iter()
        .map(|&answer| EffectOp::CreatureChoiceAnswerV1 {
            kind: CreatureChoiceV1::FrillbackPayment,
            answer,
        })
        .collect();
    reload_mana_game(&save)
}

#[test]
fn issue1411_frillback_loads_a_save_from_before_the_last_try() {
    for actor in [P0, P1] {
        for (last_tapped, before, now) in [(false, &[0, 1, 2][..], 4), (true, &[0, 1][..], 3)] {
            let (state, frillback, forests) = frillback_question(actor, last_tapped);
            let asks = |option_count| Decision::ChooseEffectOption {
                player: actor,
                source: frillback,
                option_count,
            };
            assert_eq!(next(&mut state.clone()), asks(now));
            // The full list is the one that is saved now.
            let full = (0..u8::try_from(now).unwrap()).collect::<Vec<_>>();
            assert_eq!(frillback_save(&state, &full), state);
            for amounts in [before, &full[..]] {
                let save = frillback_save(&state, amounts);
                let count = u16::try_from(amounts.len()).unwrap();
                for paid in 0..count {
                    let mut game = save.clone();
                    assert_eq!(next(&mut game), asks(count));
                    let start = game.engine.event_history.len();
                    act(&mut game, Action::ChooseEffectOption(paid));
                    let taps = match (paid, last_tapped) {
                        (0, _) => vec![],
                        (1, _) => vec![0],
                        (2, false) => vec![0, 3],
                        (2, true) => vec![1, 2],
                        _ => vec![1, 2, 3],
                    };
                    if paid > 0 {
                        // Gaining 4 life alone is the fourth way to choose
                        // up to one mode, and the fifth with more.
                        let mode = if paid == 1 { 3 } else { 4 };
                        assert!(matches!(
                            next(&mut game),
                            Decision::ChooseTriggerMode { player, legal_modes, .. }
                                if player == actor && legal_modes.contains(&mode)
                        ));
                        act(&mut game, Action::ChooseTriggerMode(mode));
                    }
                    settled(&mut game);
                    let tapped = payment_events(&game, start)
                        .into_iter()
                        .filter_map(|event| match event {
                            CommittedEvent::Tap { object } => Some(object),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    let forests = taps.iter().map(|&i: &usize| forests[i]);
                    assert_eq!(tapped, forests.collect::<Vec<_>>());
                    let seat = &game.players[actor.index()];
                    let red = if paid == 0 { 253 } else { 255 };
                    assert_eq!(seat.mana_pool, [0, 0, 0, red, 0, 0]);
                    assert_eq!(seat.life, if paid == 0 { 20 } else { 24 });
                }
            }
        }
    }
}

#[test]
fn issue1411_frillback_still_refuses_a_save_with_a_wrong_list() {
    for actor in [P0, P1] {
        for (last_tapped, lists) in [
            (
                false,
                &[
                    // The usual search finds one and two green.
                    &[0, 1][..],
                    &[0, 2],
                    &[0, 1, 3],
                    &[0, 2, 3],
                    &[1, 2],
                    // Changed order, twice the same, too much.
                    &[0, 2, 1],
                    &[0, 1, 2, 2],
                    &[0, 1, 2, 4],
                    // With nothing to pay there was no question.
                    &[0],
                    &[],
                ][..],
            ),
            // With the last Forest tapped, three green were never payable.
            (true, &[&[0, 1, 2, 3][..], &[0, 1, 3], &[0, 2], &[0]][..]),
        ] {
            let (state, ..) = frillback_question(actor, last_tapped);
            for amounts in lists {
                let mut save = frillback_save(&state, amounts);
                assert_eq!(
                    mtg_kernel::effect::validate_pending_effect_choice(&save),
                    Err("creature choice options changed".to_string()),
                    "{amounts:?}"
                );
                assert!(matches!(
                    engine::advance_until_decision(&mut save),
                    Decision::Halted {
                        mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
                        ..
                    }
                ));
            }
        }
    }
}
