//! A generic payment can make room for a mana trigger on the only pip source.

use super::*;
use ManaColor::{G, R, U};

#[path = "craft_material.rs"]
mod craft_material;
#[path = "payment_order.rs"]
mod payment_order;
#[path = "tap_cost_mana.rs"]
mod tap_cost_mana;

fn growth_mountain(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
    enchant_with_growth(&mut state, actor, mountain);
    (state, mountain)
}

fn from_priority(mut live: GameState, actor: PlayerId, check: impl Fn(&mut GameState, usize)) {
    let menu = next(&mut live);
    assert!(matches!(menu, Decision::CastSpellOrPass { player, .. } if player == actor));
    let mut loaded = reload_mana_game(&live);
    let start = live.engine.event_history.len();
    for state in [&mut live, &mut loaded] {
        assert_eq!(next(state), menu);
        check(state, start);
    }
    assert_eq!(live.state_hash(), loaded.state_hash());
    assert_eq!(live, loaded);
}

fn payment_events(state: &GameState, start: usize) -> Vec<CommittedEvent> {
    state
        .engine
        .event_history
        .range_v2(start..)
        .iter()
        .filter(|event| {
            matches!(
                event,
                CommittedEvent::Tap { .. } | CommittedEvent::ManaAdded { .. }
            )
        })
        .cloned()
        .collect()
}

fn check_growth(state: &GameState, actor: PlayerId, start: usize, mountain: ObjectId) {
    assert!(state.objects.get(mountain).tapped);
    assert_eq!(
        payment_events(state, start),
        [
            CommittedEvent::Tap { object: mountain },
            added(actor, R),
            added(actor, G),
        ]
    );
}

fn check_cast(state: &mut GameState, spell: ObjectId, total: u16) {
    check_cast_receipt(state, spell, total, true);
}

fn check_cast_receipt(state: &mut GameState, spell: ObjectId, total: u16, colored: bool) {
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.stack.last().unwrap().source, spell);
    let receipt = state
        .eternal_v1
        .as_ref()
        .unwrap()
        .vintage
        .cast_mana
        .iter()
        .find(|record| record.spell.object == spell)
        .unwrap();
    assert_eq!(
        receipt.spell.zone_change_count,
        state.objects.get(spell).zone_change_count
    );
    assert_eq!(receipt.total, total);
    assert_eq!(receipt.colored, colored);
}

#[test]
fn breach_spends_green_only_when_black_would_strand_the_cast() {
    for actor in [P0, P1] {
        let (mut state, mountain) = growth_mountain(actor);
        let breach = put(&mut state, actor, "Underworld Breach", Zone::Hand);
        let cost = &CARD_DEFS[usize::from(state.objects.get(breach).card_def)].cost;
        for (black, green, pay_black) in [(1, 255, 0), (1, 254, 1), (0, 255, 0)] {
            state.players[actor.index()].mana_pool = [0, 0, black, 0, green, 0];
            from_priority(state.clone(), actor, |game, start| {
                assert!(castable(game, breach));
                let plan = mana::can_pay_spell(cost, 0, actor, game, false).unwrap();
                assert_eq!(plan.taps, [(mountain, R)]);
                assert!(plan.granted_taps.is_empty());
                assert!(plan.restricted_pool_used.is_empty());
                assert_eq!(plan.pool_used, [0, 0, pay_black, 0, 1 - pay_black, 0]);
                assert_eq!(plan.tap_bonus_needs_wide_commit, green == 255);
                assert_eq!(
                    mana::can_pay_combined_spell(&[cost], 0, actor, game, false),
                    Some(plan)
                );
                cast(game, breach, &[]);
                check_cast(game, breach, 2);
                check_growth(game, actor, start, mountain);
                let paid = &game.players[actor.index()];
                assert_eq!(paid.mana_pool, [0, 0, black - pay_black, 0, 255, 0]);
                assert!(paid.restricted_mana_pool.0.is_empty());
            });
        }
    }
}

#[test]
fn a_red_pip_alone_cannot_free_a_green_slot() {
    for actor in [P0, P1] {
        let (mut state, mountain) = growth_mountain(actor);
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        let cost = &CARD_DEFS[usize::from(state.objects.get(bolt).card_def)].cost;
        state.players[actor.index()].mana_pool = [0, 0, 1, 0, 255, 0];
        from_priority(state, actor, |game, start| {
            assert!(!castable(game, bolt));
            assert!(mana::can_pay_spell(cost, 0, actor, game, false).is_none());
            reject_tap(game, Action::CastSpell(bolt));
            assert!(!game.objects.get(mountain).tapped);
            assert!(payment_events(game, start).is_empty());
        });
    }
}

#[test]
fn two_full_colors_need_two_generic_debits_before_the_same_tap() {
    for actor in [P0, P1] {
        let (mut state, mountain) = growth_mountain(actor);
        put(
            &mut state,
            actor.opponent(),
            "Yavimaya, Cradle of Growth",
            Zone::Battlefield,
        );
        enchant_with_sprawl(&mut state, actor, mountain, ManaColor::W);
        let breach = put(&mut state, actor, "Underworld Breach", Zone::Hand);
        let feral = put(&mut state, actor, "Stormshriek Feral", Zone::Battlefield);
        let full = [255, 0, 2, 0, 255, 0];
        state.players[actor.index()].mana_pool = full;
        from_priority(state.clone(), actor, |game, start| {
            assert!(!castable(game, breach));
            assert!(!first_ability_offered(game, feral));
            reject_tap(game, Action::CastSpell(breach));
            reject_tap(game, Action::ActivateAbility(feral, 0));
            assert!(payment_events(game, start).is_empty());
        });

        // The tax supplies the second generic cost, only for the spell.
        put(
            &mut state,
            actor.opponent(),
            "Sphere of Resistance",
            Zone::Battlefield,
        );
        from_priority(state, actor, |game, start| {
            assert!(!first_ability_offered(game, feral));
            cast(game, breach, &[]);
            check_cast(game, breach, 3);
            assert_eq!(
                payment_events(game, start),
                [
                    CommittedEvent::Tap { object: mountain },
                    added(actor, R),
                    added(actor, G),
                    added(actor, ManaColor::W),
                ]
            );
            assert_eq!(game.players[actor.index()].mana_pool, full);
        });
    }
}

#[test]
fn taxed_earthquake_keeps_zero_and_the_full_x_menu() {
    for actor in [P0, P1] {
        let (mut state, mountain) = growth_mountain(actor);
        put(
            &mut state,
            actor.opponent(),
            "Sphere of Resistance",
            Zone::Battlefield,
        );
        let quake = put(&mut state, actor, "Earthquake", Zone::Hand);
        state.players[actor.index()].mana_pool = [0, 0, 1, 0, 255, 0];
        for (x, black, green) in [(0, 1, 255), (1, 0, 255), (255, 0, 1)] {
            from_priority(state.clone(), actor, |game, start| {
                cast(game, quake, &[]);
                assert!(matches!(
                    next(game),
                    Decision::ChooseEffectOption {
                        option_count: 256,
                        ..
                    }
                ));
                reject_tap(game, Action::ChooseEffectOption(256));
                act(game, Action::ChooseEffectOption(x));
                check_cast(game, quake, x + 2);
                assert_eq!(game.stack.last().unwrap().v4.x_value, x);
                check_growth(game, actor, start, mountain);
                assert_eq!(
                    game.players[actor.index()].mana_pool,
                    [0, 0, black, 0, green, 0]
                );
            });
        }
    }
}

#[test]
fn a_successful_capped_quote_still_beats_redirecting_the_wide_balance() {
    for actor in [P0, P1] {
        let (mut state, mountain) = growth_mountain(actor);
        float_chandra_blue(&mut state, actor);
        for _ in 0..2 {
            put(
                &mut state,
                actor.opponent(),
                "Sphere of Resistance",
                Zone::Battlefield,
            );
        }
        let quake = put(&mut state, actor, "Earthquake", Zone::Hand);
        // X=255 plus two taxes. The wide balance spends 256 blue and W,
        // leaving no room. The capped quote spends 255 blue, W and G.
        // Redirecting the wide quote instead would leave W rather than U.
        state.players[actor.index()].mana_pool = [1, 255, 0, 0, 255, 0];
        from_priority(state, actor, |game, start| {
            cast(game, quake, &[]);
            act(game, Action::ChooseEffectOption(255));
            check_cast(game, quake, 258);
            assert_eq!(game.stack.last().unwrap().v4.x_value, 255);
            check_growth(game, actor, start, mountain);
            let paid = &game.players[actor.index()];
            assert!(paid.restricted_mana_pool.0.is_empty());
            assert_eq!(paid.mana_pool, [0, 1, 0, 0, 255, 0]);
        });
    }
}

// Chandra's U can pay for Breach, Gwenna's GG can pay for the Dragon's
// ability, and Rockface Village's red can pay for neither red pip.
fn mixed_tags(state: &mut GameState, actor: PlayerId) {
    use mtg_kernel::card_def::ManaSpendRestrictionDef::*;
    float_chandra_blue(state, actor);
    let village = put(state, actor, "Rockface Village", Zone::Battlefield);
    act(state, Action::ActivateManaAbilityChoice(village, R));
    let gwenna = put(state, actor, "Gwenna, Eyes of Gaea", Zone::Battlefield);
    act(state, Action::ActivateAbility(gwenna, 14));
    let tags = &state.players[actor.index()].restricted_mana_pool.0;
    assert_eq!(tags.len(), 4);
    assert_eq!(
        (tags[0].color, tags[0].restriction),
        (U, NoncreatureSpellV1)
    );
    assert_eq!((tags[1].color, tags[1].restriction), (R, CreatureSpell));
    assert_eq!(tags[1].source.object, village);
    assert!(tags[2..].iter().all(|unit| unit.source.object == gwenna
        && unit.color == G
        && unit.restriction == CreatureSpellOrCreatureAbility));
}

#[test]
fn breach_preserves_the_eligible_blue_unit_when_only_ordinary_green_makes_room() {
    for actor in [P0, P1] {
        let (mut state, mountain) = growth_mountain(actor);
        mixed_tags(&mut state, actor);
        let breach = put(&mut state, actor, "Underworld Breach", Zone::Hand);
        for green in [254, 255] {
            state.players[actor.index()].mana_pool = [0, 0, 0, 0, green, 0];
            let mut left = state.players[actor.index()].restricted_mana_pool.0.clone();
            if green == 254 {
                left.remove(0);
            }
            from_priority(state.clone(), actor, |game, start| {
                cast(game, breach, &[]);
                check_cast(game, breach, 2);
                check_growth(game, actor, start, mountain);
                let paid = &game.players[actor.index()];
                assert_eq!(paid.restricted_mana_pool.0, left);
                assert_eq!(paid.mana_pool, [0, 0, 0, 0, 255, 0]);
            });
        }
    }
}

#[test]
fn feral_activation_frees_an_ordinary_slot_even_with_eligible_tagged_green() {
    for actor in [P0, P1] {
        let (mut state, mountain) = growth_mountain(actor);
        let feral = put(&mut state, actor, "Stormshriek Feral", Zone::Battlefield);
        for tagged in [false, true] {
            if tagged {
                mixed_tags(&mut state, actor);
            }
            for (black, green) in [(1, 255), (1, 254), (0, 254), (0, 255)] {
                let mut branch = state.clone();
                branch.players[actor.index()].mana_pool = [0, 0, black, 0, green, 0];
                let mut left = branch.players[actor.index()].restricted_mana_pool.0.clone();
                let spend_tag = tagged && black == 0 && green == 254;
                if spend_tag {
                    left.remove(2);
                }
                from_priority(branch, actor, |game, start| {
                    assert!(first_ability_offered(game, feral));
                    act(game, Action::ActivateAbility(feral, 0));
                    assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
                    assert_eq!(game.stack.last().unwrap().source, feral);
                    check_growth(game, actor, start, mountain);
                    let paid = &game.players[actor.index()];
                    assert_eq!(paid.restricted_mana_pool.0, left);
                    let black_left = if green == 255 { black } else { 0 };
                    let green_left = if black == 0 && !spend_tag { green } else { 255 };
                    assert_eq!(paid.mana_pool, [0, 0, black_left, 0, green_left, 0]);
                    settled(game);
                    assert_eq!(engine::effective_power(game, feral), 4);
                });
            }
        }
    }
}

#[test]
fn a_plain_mountain_still_pays_before_redirecting_the_generic() {
    for actor in [P0, P1] {
        let (mut state, enchanted) = growth_mountain(actor);
        let plain = put(&mut state, actor, "Mountain", Zone::Battlefield);
        let breach = put(&mut state, actor, "Underworld Breach", Zone::Hand);
        state.players[actor.index()].mana_pool = [0, 0, 1, 0, 255, 0];
        from_priority(state, actor, |game, start| {
            cast(game, breach, &[]);
            check_cast(game, breach, 2);
            assert!(!game.objects.get(enchanted).tapped);
            assert!(game.objects.get(plain).tapped);
            assert_eq!(
                payment_events(game, start),
                [CommittedEvent::Tap { object: plain }, added(actor, R)]
            );
            assert_eq!(game.players[actor.index()].mana_pool, [0, 0, 0, 0, 255, 0]);
        });
    }
}

#[test]
fn meeting_keeps_the_elf_as_a_convoker_when_green_makes_room() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, island);
        let elf = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        state.players[actor.index()].mana_pool = [0, 0, 3, 0, 255, 0];
        let start = state.engine.event_history.len();
        let mut paid = convoke_meeting_after_reload(&mut state, actor, elf);
        let spell = paid.stack.last().unwrap().source;
        check_cast(&mut paid, spell, 3);
        assert_eq!(
            payment_events(&paid, start),
            [
                CommittedEvent::Tap { object: elf },
                CommittedEvent::Tap { object: island },
                added(actor, U),
                added(actor, G),
            ]
        );
        assert_eq!(paid.players[actor.index()].mana_pool, [0, 0, 2, 0, 255, 0]);
    }
}

#[test]
fn meeting_keeps_an_earlier_grant_before_a_later_generic_redirect() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
        let (academy, myr) = add_academy_with_blue_sprawls(&mut state, actor, 3);
        state.objects.get_mut(myr).tapped = true;
        let faerie = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
        state.players[actor.index()].mana_pool = [0, 0, 1, 0, 0, 0];
        // Faerie pays U. Mountain, B and the green grant pay three generic.
        // Assigning Faerie to generic instead could now spend two Academy
        // credits on {2}{U}, leaving B and 255 blue. Keep the first payment.
        let start = state.engine.event_history.len();
        let mut paid = convoke_meeting_after_reload(&mut state, actor, faerie);
        let spell = paid.stack.last().unwrap().source;
        check_cast(&mut paid, spell, 3);
        assert!(paid.objects.get(mountain).tapped);
        assert!(paid.objects.get(academy).tapped);
        assert_eq!(paid.players[actor.index()].mana_pool, [0, 3, 0, 0, 0, 0]);
        assert_eq!(
            payment_events(&paid, start),
            [
                CommittedEvent::Tap { object: faerie },
                CommittedEvent::Tap { object: mountain },
                added(actor, R),
                CommittedEvent::Tap { object: academy },
                added(actor, G),
                CommittedEvent::ManaAdded {
                    player: actor,
                    colors: vec![U; 3],
                },
            ]
        );
    }
}

#[test]
fn cruise_spends_green_without_exiling_a_card() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, island);
        let cruise = put(&mut state, actor, "Treasure Cruise", Zone::Hand);
        let fuel = put(&mut state, actor, "Forest", Zone::Graveyard);
        let cost = &CARD_DEFS[usize::from(state.objects.get(cruise).card_def)].cost;
        state.players[actor.index()].mana_pool = [0, 0, 7, 0, 255, 0];
        from_priority(state, actor, |game, start| {
            let (plan, exiled) = mana::delve_payment_plan(cost, 0, actor, game, false).unwrap();
            assert!(exiled.is_empty());
            assert_eq!(plan.pool_used, [0, 0, 6, 0, 1, 0]);
            assert_eq!(plan.taps, [(island, U)]);
            cast(game, cruise, &[]);
            check_cast(game, cruise, 8);
            let paid = &game.players[actor.index()];
            assert_eq!(paid.graveyard, [fuel]);
            assert_eq!(paid.mana_pool, [0, 0, 1, 0, 255, 0]);
            assert_eq!(
                payment_events(game, start),
                [
                    CommittedEvent::Tap { object: island },
                    added(actor, U),
                    added(actor, G)
                ]
            );
        });
    }
}

#[test]
fn echo_keeps_the_existing_treasure_payment_on_the_second_resolution_pass() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        // Let Riders enter before there is a land for its trigger to destroy.
        let riders = cast_from_pool(&mut state, actor, "Avalanche Riders", &[R], 3, &[]);
        let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, mountain);
        let treasure = put(&mut state, actor, "Treasure Token", Zone::Battlefield);
        state.objects.get_mut(treasure).v4.is_token = true;
        next_own_upkeep(&mut state, actor);
        assert_eq!(state.stack.last().unwrap().source, riders);
        state.players[actor.index()].mana_pool = [0, 0, 3, 0, 255, 0];
        from_priority(state, actor, |game, start| {
            assert!(matches!(
                settle(game),
                Some(Decision::ChooseEffectOption {
                    option_count: 2,
                    ..
                })
            ));
            act(game, Action::ChooseEffectOption(0));
            settled(game);
            assert_eq!(game.objects.get(riders).zone, Zone::Battlefield);
            assert!(!game.objects.get(mountain).tapped);
            let paid = &game.players[actor.index()];
            assert!(!paid.battlefield.contains(&treasure));
            assert_eq!(paid.mana_pool, [0, 0, 0, 0, 255, 0]);
            assert_eq!(
                payment_events(game, start),
                [CommittedEvent::Tap { object: treasure }, added(actor, R)]
            );
        });
    }
}

#[test]
fn academy_keeps_the_blue_grant_and_redirects_only_if_the_grant_also_overflows() {
    for actor in [P0, P1] {
        let (mut state, academy, _) = academy_with_blue_sprawls(actor, 2);
        cast_from_pool(
            &mut state,
            actor,
            "Abundant Growth",
            &[G],
            0,
            &[Target::Object(academy)],
        );
        let cost = mana::Cost {
            pips: &[mana::Pip::Colored(U)],
            generic: 1,
            x_count: 0,
        };
        // Spending a printed blue credit would also fit the two Sprawls.
        // With Wild Growth too, only the grant plus a green debit fits.
        for green in [0, 255] {
            let mut branch = state.clone();
            let mut events = vec![CommittedEvent::Tap { object: academy }, added(actor, U)];
            if green == 255 {
                enchant_with_growth(&mut branch, actor, academy);
                events.push(added(actor, G));
            }
            events.push(CommittedEvent::ManaAdded {
                player: actor,
                colors: vec![U, U],
            });
            put(
                &mut branch,
                actor.opponent(),
                "Sphere of Resistance",
                Zone::Battlefield,
            );
            let ponder = put(&mut branch, actor, "Ponder", Zone::Hand);
            branch.players[actor.index()].mana_pool = [0, 0, 1, 0, green, 0];
            from_priority(branch, actor, |game, start| {
                let plan = mana::can_pay_spell(&cost, 0, actor, game, false).unwrap();
                let redirect = u8::from(green == 255);
                assert_eq!(plan.granted_taps, [academy]);
                assert_eq!(plan.pool_used, [0, 0, 1 - redirect, 0, redirect, 0]);
                cast(game, ponder, &[]);
                check_cast(game, ponder, 2);
                assert_eq!(payment_events(game, start), events);
                assert_eq!(
                    game.players[actor.index()].mana_pool,
                    [0, 2, redirect, 0, green, 0]
                );
            });
        }
    }
}

#[test]
fn chandra_spends_an_academy_credit_when_her_tag_already_paid_a_blue_pip() {
    for actor in [P0, P1] {
        for count in [1, 2, 3] {
            let (mut state, academy, _) = academy_with_blue_sprawls(actor, count);
            float_chandra_blue(&mut state, actor);
            let chandra = put(
                &mut state,
                actor,
                "Chandra, Chill of Compliance",
                Zone::Hand,
            );
            let cost = &CARD_DEFS[usize::from(state.objects.get(chandra).card_def)].cost;
            state.players[actor.index()].mana_pool = [0, 0, 1, 0, 0, 0];
            from_priority(state, actor, |game, start| {
                let quote = mana::can_pay_combined_spell(&[cost], 0, actor, game, false);
                if count == 3 {
                    assert!(quote.is_none());
                    assert!(!castable(game, chandra));
                    reject_tap(game, Action::CastSpell(chandra));
                    return;
                }
                // With no ordinary blue to exchange for the tag, the second
                // Sprawl needs a real debit from the 254 Academy credits.
                let credit = u8::from(count == 2);
                let plan = quote.unwrap();
                assert_eq!(plan.taps, [(academy, U)]);
                assert!(plan.granted_taps.is_empty());
                assert!(plan.extra_spent.is_empty());
                assert_eq!(plan.restricted_pool_used, [0]);
                assert_eq!(plan.surplus, [0, 254, 0, 0, 0, 0]);
                assert_eq!(plan.pool_used, [0, credit, 1 - credit, 0, 0, 0]);
                assert!(plan.tap_bonus_needs_wide_commit);
                cast(game, chandra, &[]);
                check_cast(game, chandra, 3);
                assert!(game.objects.get(academy).tapped);
                assert_eq!(
                    payment_events(game, start),
                    [
                        CommittedEvent::Tap { object: academy },
                        added(actor, U),
                        CommittedEvent::ManaAdded {
                            player: actor,
                            colors: vec![U; count]
                        },
                        CommittedEvent::ManaAdded {
                            player: actor,
                            colors: vec![U; 254]
                        },
                    ]
                );
                let paid = &game.players[actor.index()];
                assert_eq!(paid.mana_pool, [0, 255, credit, 0, 0, 0]);
                assert!(paid.restricted_mana_pool.0.is_empty());
            });
        }
    }
}

#[test]
fn redirecting_green_keeps_the_blue_credit_already_charged_to_academy() {
    for actor in [P0, P1] {
        let (mut state, academy, _) = academy_with_blue_sprawls(actor, 2);
        enchant_with_growth(&mut state, actor, academy);
        float_chandra_blue(&mut state, actor);
        let spell = put(&mut state, actor, "Stream of Thought", Zone::Hand);
        state.players[actor.index()].mana_pool = [0, 255, 255, 0, 255, 0];
        let replicate = mtg_kernel::eternal_cards_v1::replicate_cost("Stream of Thought").unwrap();
        let mut costs = vec![&CARD_DEFS[usize::from(state.objects.get(spell).card_def)].cost];
        costs.extend(std::iter::repeat_n(&replicate, 128));
        from_priority(state, actor, |game, start| {
            // The 257 blue pips exhaust the tag and ordinary blue, then
            // tap Academy. Of 256 generic, one must use an Academy credit
            // for the two Sprawls and another must free a green slot.
            let plan = mana::can_pay_combined_spell(&costs, 0, actor, game, false).unwrap();
            assert_eq!(plan.taps, [(academy, U)]);
            assert_eq!(plan.extra_spent, [(academy, 1)]);
            assert_eq!(plan.restricted_pool_used, [0]);
            assert_eq!(plan.surplus, [0, 253, 0, 0, 0, 0]);
            assert_eq!(plan.pool_used, [0, 255, 254, 0, 1, 0]);
            cast(game, spell, &[Target::Player(actor.opponent())]);
            assert!(matches!(
                next(game),
                Decision::ChooseEffectOption {
                    option_count: 256,
                    ..
                }
            ));
            act(game, Action::ChooseEffectOption(128));
            check_cast(game, spell, 513);
            let blue_pair = CommittedEvent::ManaAdded {
                player: actor,
                colors: vec![U, U],
            };
            assert_eq!(
                payment_events(game, start),
                [
                    CommittedEvent::Tap { object: academy },
                    blue_pair.clone(),
                    added(actor, G),
                    blue_pair,
                    CommittedEvent::ManaAdded {
                        player: actor,
                        colors: vec![U; 253]
                    },
                ]
            );
            let paid = &game.players[actor.index()];
            assert_eq!(paid.mana_pool, [0, 255, 1, 0, 255, 0]);
            assert!(paid.restricted_mana_pool.0.is_empty());
        });
    }
}

#[test]
fn chandra_keeps_a_payable_growth_island_when_the_other_island_still_overflows() {
    for actor in [P0, P1] {
        for two_red in [true, false] {
            let mut state = game(actor);
            let first = put(&mut state, actor, "Island", Zone::Battlefield);
            enchant_with_growth(&mut state, actor, first);
            let second = put(&mut state, actor, "Island", Zone::Battlefield);
            let (growth, skipped) = if two_red {
                put(
                    &mut state,
                    actor.opponent(),
                    "Yavimaya, Cradle of Growth",
                    Zone::Battlefield,
                );
                for _ in 0..2 {
                    enchant_with_sprawl(&mut state, actor, second, R);
                }
                (first, second)
            } else {
                // Both can be saved separately. Keep the first successful
                // redirect from the original search, which drops Island one.
                enchant_with_growth(&mut state, actor, second);
                (second, first)
            };
            let chandra = put(
                &mut state,
                actor,
                "Chandra, Chill of Compliance",
                Zone::Hand,
            );
            let cost = &CARD_DEFS[usize::from(state.objects.get(chandra).card_def)].cost;
            let full = [0, 0, 1, 255, 255, 0];
            state.players[actor.index()].mana_pool = full;
            from_priority(state.clone(), actor, |game, _| {
                assert!(!castable(game, chandra));
                reject_tap(game, Action::CastSpell(chandra));
            });
            let plain = put(&mut state, actor, "Island", Zone::Battlefield);
            from_priority(state, actor, |game, start| {
                let plan = mana::can_pay_spell(cost, 0, actor, game, false).unwrap();
                assert_eq!(plan.taps, [(growth, U), (plain, U)]);
                assert_eq!(plan.pool_used, [0, 0, 0, 0, 1, 0]);
                assert!(plan.granted_taps.is_empty());
                assert!(plan.tap_bonus_needs_wide_commit);
                assert_eq!(
                    mana::can_pay_combined_spell(&[cost], 0, actor, game, false),
                    Some(plan)
                );
                cast(game, chandra, &[]);
                check_cast(game, chandra, 3);
                assert!(game.objects.get(growth).tapped);
                assert!(!game.objects.get(skipped).tapped);
                assert!(game.objects.get(plain).tapped);
                assert_eq!(
                    payment_events(game, start),
                    [
                        CommittedEvent::Tap { object: growth },
                        added(actor, U),
                        added(actor, G),
                        CommittedEvent::Tap { object: plain },
                        added(actor, U),
                    ]
                );
                assert_eq!(game.players[actor.index()].mana_pool, full);
            });
        }
    }
}

#[test]
fn phyrexian_spell_quotes_agree_on_whether_life_can_replace_a_growth_tap() {
    let cost = mana::Cost {
        pips: &[mana::Pip::Phyrexian(R)],
        generic: 1,
        x_count: 0,
    };
    for actor in [P0, P1] {
        let (mut state, mountain) = growth_mountain(actor);
        state.players[actor.index()].mana_pool = [0, 0, 1, 0, 255, 0];
        for life in [1, 2, 3] {
            state.players[actor.index()].life = life;
            from_priority(state.clone(), actor, |game, start| {
                let expected = if life == 1 {
                    mana::PaymentPlan {
                        taps: vec![(mountain, R)],
                        pool_used: [0, 0, 0, 0, 1, 0],
                        tap_bonus_needs_wide_commit: true,
                        ..Default::default()
                    }
                } else {
                    mana::PaymentPlan {
                        pool_used: [0, 0, 1, 0, 0, 0],
                        life_paid: 2,
                        ..Default::default()
                    }
                };
                assert_eq!(
                    mana::can_pay_spell(&cost, 0, actor, game, false).unwrap(),
                    expected
                );
                assert_eq!(
                    mana::can_pay_combined_spell(&[&cost], 0, actor, game, false).unwrap(),
                    expected
                );
                // Neither noncast planner can redirect the generic payment.
                let other = (life >= 2).then_some(expected);
                assert_eq!(mana::can_pay(&cost, 0, actor, game), other);
                assert_eq!(
                    mana::can_pay_owned(cost.pips, cost.generic, actor, game),
                    other
                );
                assert!(payment_events(game, start).is_empty());
            });
        }
    }
}

#[test]
fn taxed_gut_shot_can_keep_red_for_generic_on_both_quotes() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        put(
            &mut state,
            actor.opponent(),
            "Sphere of Resistance",
            Zone::Battlefield,
        );
        let shot = put(&mut state, actor, "Gut Shot", Zone::Hand);
        let printed = CARD_DEFS[usize::from(state.objects.get(shot).card_def)].cost;
        assert_eq!(printed.pips, &[mana::Pip::Phyrexian(R)]);
        assert_eq!(printed.generic, 0);
        let tax = mana::Cost {
            generic: 1,
            ..mana::Cost::zero()
        };
        let total = mana::Cost {
            generic: 1,
            ..printed
        };
        for (red, life) in [(1, 1), (1, 2), (1, 3), (2, 3)] {
            let pool = [0, 0, 0, red, 0, 0];
            state.players[actor.index()].mana_pool = pool;
            state.players[actor.index()].life = life;
            from_priority(state.clone(), actor, |game, start| {
                let life_paid = if red == 1 { 2 } else { 0 };
                let expected = (life >= life_paid).then_some(mana::PaymentPlan {
                    pool_used: pool,
                    life_paid,
                    ..Default::default()
                });
                assert_eq!(mana::can_pay_spell(&total, 0, actor, game, false), expected);
                assert_eq!(
                    mana::can_pay_combined_spell(&[&printed, &tax], 0, actor, game, false),
                    expected
                );
                assert_eq!(castable(game, shot), expected.is_some());
                if expected.is_none() {
                    reject_tap(game, Action::CastSpell(shot));
                    return;
                }
                cast(game, shot, &[Target::Player(actor.opponent())]);
                if life == life_paid {
                    assert_eq!(
                        next(game),
                        Decision::GameOver {
                            winner: Some(actor.opponent())
                        }
                    );
                } else {
                    check_cast(game, shot, u16::from(red));
                }
                assert_eq!(game.players[actor.index()].life, life - life_paid);
                assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
                assert!(payment_events(game, start).is_empty());
                if life > life_paid {
                    settled(game);
                    assert_eq!(game.players[actor.opponent().index()].life, 19);
                    assert_eq!(game.objects.get(shot).zone, Zone::Graveyard);
                }
            });
        }
    }
}

#[test]
fn direct_quote_keeps_a_recovered_academy_grant_ahead_of_new_life_payment() {
    let cost = mana::Cost {
        pips: &[mana::Pip::Phyrexian(U)],
        generic: 1,
        x_count: 0,
    };
    for actor in [P0, P1] {
        let (mut state, academy) = academy_with_blue_grant(actor);
        enchant_with_sprawl(&mut state, actor, academy, U);
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        state.players[actor.index()].life = 3;
        from_priority(state, actor, |game, start| {
            // The printed 255 plus three bonuses overflows after paying two.
            // Without Academy the Island alone runs short. Direct payment
            // already recovered the grant before trying life for this case.
            let grant = mana::PaymentPlan {
                taps: vec![(academy, U), (island, U)],
                granted_taps: vec![academy],
                ..Default::default()
            };
            assert_eq!(
                mana::can_pay_spell(&cost, 0, actor, game, false),
                Some(grant)
            );
            // The combined search has always tried life with the Island
            // before restoring Academy. Preserve each planner's first success.
            assert_eq!(
                mana::can_pay_combined_spell(&[&cost], 0, actor, game, false),
                Some(mana::PaymentPlan {
                    life_paid: 2,
                    taps: vec![(island, U)],
                    ..Default::default()
                })
            );
            assert!(payment_events(game, start).is_empty());
            assert_eq!(game.players[actor.index()].life, 3);
        });
    }
}

fn add_academy_with_abundant_growth(
    state: &mut GameState,
    actor: PlayerId,
    artifacts: u8,
) -> ObjectId {
    let academy = put(state, actor, "Tolarian Academy", Zone::Battlefield);
    for _ in 0..artifacts {
        let myr = put(state, actor, "Myr Enforcer", Zone::Battlefield);
        state.objects.get_mut(myr).tapped = true;
    }
    cast_from_pool(
        state,
        actor,
        "Abundant Growth",
        &[G],
        0,
        &[Target::Object(academy)],
    );
    let sources = mana::gather_sources(actor, state);
    let source = sources.iter().find(|source| source.id == academy).unwrap();
    assert_eq!(source.yield_per_tap, artifacts);
    assert_eq!(source.choices.first(), Some(&U));
    for color in [G, ManaColor::W] {
        assert!(source.choices.contains(&color));
        assert_ne!(source.granted_colors & (1 << color.pool_index()), 0);
    }
    academy
}

#[test]
fn wide_direct_quote_saves_academys_printed_blue_for_generic() {
    use mtg_kernel::mana::Pip::{Colored, Phyrexian};
    let cost = mana::Cost {
        pips: &[Phyrexian(G), Colored(G), Colored(G), Colored(G)],
        generic: 1,
        x_count: 1,
    };
    for actor in [P0, P1] {
        let mut state = game(actor);
        let academy = add_academy_with_abundant_growth(&mut state, actor, 2);
        let mut taps = (0..258)
            .map(|_| (put(&mut state, actor, "Forest", Zone::Battlefield), G))
            .collect::<Vec<_>>();
        state.players[actor.index()].life = 2;
        // Any grant for a green symbol leaves only 255 for generic.
        // The first four Forests pay the symbols, then Academy pays two.
        taps.insert(4, (academy, U));
        let expected = Some(mana::PaymentPlan {
            taps,
            extra_spent: vec![(academy, 1)],
            ..Default::default()
        });
        from_priority(state, actor, |game, _| {
            assert_eq!(
                mana::can_pay_spell(&cost, 255, actor, game, false),
                expected
            );
        });
    }
}

#[test]
fn wide_direct_quote_needs_the_white_grant_after_all_green_symbols() {
    use mtg_kernel::mana::Pip::{Colored, Phyrexian};
    use ManaColor::W;
    let cost = mana::Cost {
        pips: &[Phyrexian(G), Colored(G), Colored(G), Colored(G), Colored(W)],
        generic: 1,
        x_count: 1,
    };
    for actor in [P0, P1] {
        for (forests, artifacts) in [(258, 3), (259, 2)] {
            let mut state = game(actor);
            let mut taps = (0..forests)
                .map(|_| (put(&mut state, actor, "Forest", Zone::Battlefield), G))
                .collect::<Vec<_>>();
            let academy = add_academy_with_abundant_growth(&mut state, actor, artifacts);
            state.players[actor.index()].life = 2;
            // Printed capacity is 261 either way. White forces the grant,
            // leaving the Forests to cover GGG and all 256 generic.
            taps.insert(3, (academy, W));
            let expected = (forests == 259).then_some(mana::PaymentPlan {
                taps,
                granted_taps: vec![academy],
                life_paid: 2,
                ..Default::default()
            });
            from_priority(state, actor, |game, _| {
                assert_eq!(
                    mana::can_pay_spell(&cost, 255, actor, game, false),
                    expected
                );
            });
        }
    }
}

fn cookie_and_food(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let mut state = game(actor);
    let cookie = cast_from_pool(&mut state, actor, "Tough Cookie", &[G], 1, &[]);
    let &[first, food] = state.players[actor.index()].battlefield.as_slice() else {
        panic!("expected just Tough Cookie and its Food");
    };
    assert_eq!(first, cookie);
    assert_eq!(
        CARD_DEFS[usize::from(state.objects.get(food).card_def)].name,
        "Food Token"
    );
    (state, cookie, food)
}

fn enchant_with_abundant_growth(state: &mut GameState, actor: PlayerId, land: ObjectId) {
    cast_from_pool(
        state,
        actor,
        "Abundant Growth",
        &[G],
        0,
        &[Target::Object(land)],
    );
}

#[test]
fn tough_cookie_saves_academys_printed_blue_only_when_the_green_grant_falls_short() {
    use mtg_kernel::card_def::{CardType, CostComponent};
    use mtg_kernel::state::StackItemKind;
    let cost = mana::Cost {
        pips: &[mana::Pip::Colored(G)],
        generic: 2,
        x_count: 0,
    };
    for actor in [P0, P1] {
        for (forest_first, enchanted, black) in [
            (false, true, 0),
            (false, true, 1),
            (true, true, 0),
            (false, false, 0),
        ] {
            let (mut state, cookie, food) = cookie_and_food(actor);
            let def = &CARD_DEFS[usize::from(state.objects.get(cookie).card_def)];
            assert_eq!(
                def.activated_abilities[0].cost,
                &[CostComponent::Mana(cost)]
            );
            let (academy, forest) = if forest_first {
                let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
                (
                    put(&mut state, actor, "Tolarian Academy", Zone::Battlefield),
                    forest,
                )
            } else {
                let academy = put(&mut state, actor, "Tolarian Academy", Zone::Battlefield);
                (academy, put(&mut state, actor, "Forest", Zone::Battlefield))
            };
            if enchanted {
                enchant_with_abundant_growth(&mut state, actor, academy);
            }
            let floating = [0, 0, black, 0, 0, 0];
            state.players[actor.index()].mana_pool = floating;
            let life = state.players[actor.index()].life;
            let expected = if black == 1 {
                mana::PaymentPlan {
                    taps: vec![(academy, G), (forest, G)],
                    granted_taps: vec![academy],
                    pool_used: floating,
                    ..Default::default()
                }
            } else {
                mana::PaymentPlan {
                    taps: vec![(forest, G), (academy, U)],
                    extra_spent: vec![(academy, 1)],
                    ..Default::default()
                }
            };
            from_priority(state, actor, |game, start| {
                let sources = mana::gather_sources(actor, game);
                assert_eq!(sources.len(), 2);
                assert_eq!(sources[usize::from(forest_first)].id, academy);
                assert_eq!(sources[usize::from(forest_first)].yield_per_tap, 2);
                assert_eq!(sources[usize::from(!forest_first)].id, forest);
                assert_eq!(
                    mana::can_pay_spell(&cost, 0, actor, game, false).as_ref(),
                    Some(&expected)
                );
                assert_eq!(
                    mana::can_pay_combined_spell(&[&cost], 0, actor, game, false).as_ref(),
                    Some(&expected)
                );
                // Both resolution quotes retain the original choice of payer.
                let other = (forest_first || !enchanted || black == 1).then_some(&expected);
                assert_eq!(mana::can_pay(&cost, 0, actor, game).as_ref(), other);
                assert_eq!(
                    mana::can_pay_owned(cost.pips, cost.generic, actor, game).as_ref(),
                    other
                );

                let Decision::CastSpellOrPass {
                    activatable_abilities,
                    ..
                } = next(game)
                else {
                    panic!("expected priority");
                };
                assert_eq!(
                    activatable_abilities
                        .iter()
                        .filter(|&&a| a == (cookie, 0))
                        .count(),
                    1
                );
                let target = Target::Object(food);
                act(game, Action::ActivateAbility(cookie, 0));
                assert_eq!(
                    next(game),
                    Decision::ChooseTargets {
                        player: actor,
                        spell: cookie,
                        remaining: 1,
                        legal_targets: vec![target],
                        can_finish: false,
                    }
                );
                act(game, Action::ChooseTarget(target));
                assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
                let [item] = game.stack.as_slice() else {
                    panic!("expected one activation");
                };
                assert_eq!(item.kind, StackItemKind::ActivatedAbility);
                assert_eq!((item.source, item.controller), (cookie, actor));
                assert_eq!(item.v4.activated_ability_index, Some(0));
                assert_eq!(item.targets, [target]);
                let paid = &game.players[actor.index()];
                assert_eq!(paid.mana_pool, [0; 6]);
                assert!(paid.restricted_mana_pool.0.is_empty());
                assert_eq!(paid.life, life);
                assert!(game.objects.get(academy).tapped && game.objects.get(forest).tapped);
                assert!(!engine::object_has_type(game, food, CardType::Creature));
                settled(game);
                assert_eq!(game.objects.get(food).zone, Zone::Battlefield);
                assert!(engine::object_has_type(game, food, CardType::Artifact));
                assert!(engine::object_has_type(game, food, CardType::Creature));
                assert_eq!(engine::effective_power(game, food), 4);
                assert_eq!(engine::effective_toughness(game, food), 4);
                assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
                assert!(!game.player_lost_life_this_turn_v1(actor));
                assert!(!game
                    .engine
                    .event_history
                    .range_v2(start..)
                    .iter()
                    .any(|event| matches!(event, CommittedEvent::LifeLoss { .. })));
                let events = if black == 1 {
                    [
                        CommittedEvent::Tap { object: academy },
                        added(actor, G),
                        CommittedEvent::Tap { object: forest },
                        added(actor, G),
                    ]
                } else {
                    [
                        CommittedEvent::Tap { object: forest },
                        added(actor, G),
                        CommittedEvent::Tap { object: academy },
                        CommittedEvent::ManaAdded {
                            player: actor,
                            colors: vec![U, U],
                        },
                    ]
                };
                assert_eq!(payment_events(game, start), events);
            });
        }
    }
}

#[test]
fn tough_cookie_cannot_use_both_abilities_of_the_same_academy() {
    for actor in [P0, P1] {
        let (mut state, cookie, _) = cookie_and_food(actor);
        let academy = put(&mut state, actor, "Tolarian Academy", Zone::Battlefield);
        enchant_with_abundant_growth(&mut state, actor, academy);
        from_priority(state, actor, |game, start| {
            assert!(!first_ability_offered(game, cookie));
            reject_tap(game, Action::ActivateAbility(cookie, 0));
            assert!(!game.objects.get(academy).tapped);
            assert!(payment_events(game, start).is_empty());
        });
    }
}

#[test]
fn saved_academy_yield_counts_village_mana_only_for_a_creature_spell() {
    let cost = mana::Cost {
        pips: &[mana::Pip::Colored(G)],
        generic: 3,
        x_count: 0,
    };
    for actor in [P0, P1] {
        let (mut state, cookie, food) = cookie_and_food(actor);
        let academy = put(&mut state, actor, "Tolarian Academy", Zone::Battlefield);
        enchant_with_abundant_growth(&mut state, actor, academy);
        let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
        let village = put(&mut state, actor, "Rockface Village", Zone::Battlefield);
        act(&mut state, Action::ActivateManaAbilityChoice(village, R));
        let tags = state.players[actor.index()].restricted_mana_pool.0.clone();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].source.object, village);
        from_priority(state, actor, |game, start| {
            let expected = Some(mana::PaymentPlan {
                taps: vec![(forest, G), (academy, U)],
                extra_spent: vec![(academy, 1)],
                restricted_pool_used: vec![0],
                ..Default::default()
            });
            assert_eq!(mana::can_pay_spell(&cost, 0, actor, game, true), expected);
            assert_eq!(mana::can_pay_spell(&cost, 0, actor, game, false), None);
            // The activation costs one less but cannot use Village's red.
            act(game, Action::ActivateAbility(cookie, 0));
            act(game, Action::ChooseTarget(Target::Object(food)));
            settled(game);
            assert_eq!(game.players[actor.index()].restricted_mana_pool.0, tags);
            assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
            assert_eq!(
                payment_events(game, start),
                [
                    CommittedEvent::Tap { object: forest },
                    added(actor, G),
                    CommittedEvent::Tap { object: academy },
                    CommittedEvent::ManaAdded {
                        player: actor,
                        colors: vec![U, U]
                    },
                ]
            );
        });
    }
}

#[test]
fn wide_green_quote_keeps_the_first_grant_that_leaves_enough_for_x() {
    use ManaColor::C;
    let cost = mana::Cost {
        pips: &[mana::Pip::Colored(G)],
        generic: 1,
        x_count: 1,
    };
    for actor in [P0, P1] {
        let mut state = game(actor);
        let tower = put(&mut state, actor, "Urza's Tower", Zone::Battlefield);
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        let mine = put(&mut state, actor, "Urza's Mine", Zone::Battlefield);
        let plant = put(&mut state, actor, "Urza's Power Plant", Zone::Battlefield);
        for land in [tower, mine] {
            enchant_with_abundant_growth(&mut state, actor, land);
        }
        let mut printed = vec![(tower, C), (island, U), (mine, C), (plant, C)];
        for _ in 0..124 {
            printed.push((put(&mut state, actor, "Island", Zone::Battlefield), U));
            printed.push((put(&mut state, actor, "Mountain", Zone::Battlefield), R));
        }
        // 257 mana at printed yields. Green from Tower costs two units
        // of capacity, Mine costs one, and a final Forest costs none.
        for (name, color) in [("Forest", G), ("Island", U)] {
            let mut board = state.clone();
            let last = put(&mut board, actor, name, Zone::Battlefield);
            from_priority(board, actor, |game, _| {
                for (x, payer) in [(253, tower), (254, mine), (255, last)] {
                    let expected = (payer != last || color == G).then(|| {
                        let mut taps = vec![(payer, G)];
                        taps.extend(printed.iter().copied().filter(|&(id, _)| id != payer));
                        if payer != last {
                            taps.push((last, color));
                        }
                        mana::PaymentPlan {
                            taps,
                            granted_taps: if payer == last { vec![] } else { vec![payer] },
                            extra_spent: [(tower, 2), (mine, 1), (plant, 1)]
                                .into_iter()
                                .filter(|&(id, _)| id != payer)
                                .collect(),
                            ..Default::default()
                        }
                    });
                    assert_eq!(mana::can_pay_spell(&cost, x, actor, game, false), expected);
                    assert_eq!(
                        mana::can_pay_combined_spell(&[&cost], x, actor, game, false),
                        expected
                    );
                }
            });
        }
    }
}

#[test]
fn polukranos_can_keep_academys_two_blue_even_at_one_life() {
    use ManaColor::{B, W};
    for actor in [P0, P1] {
        let mut state = game(actor);
        let hydra = put(&mut state, actor, "Polukranos Reborn", Zone::Battlefield);
        let academy = add_academy_with_abundant_growth(&mut state, actor, 2);
        let plains = put(&mut state, actor, "Plains", Zone::Battlefield);
        let mut swamps = Vec::new();
        for _ in 0..4 {
            swamps.push(put(&mut state, actor, "Swamp", Zone::Battlefield));
        }
        for spare in [false, true] {
            // With a fifth Swamp the first grant already pays in full.
            let mut events = if spare {
                swamps.push(put(&mut state, actor, "Swamp", Zone::Battlefield));
                vec![
                    CommittedEvent::Tap { object: academy },
                    added(actor, W),
                    CommittedEvent::Tap { object: plains },
                    added(actor, W),
                ]
            } else {
                vec![
                    CommittedEvent::Tap { object: plains },
                    added(actor, W),
                    CommittedEvent::Tap { object: academy },
                    CommittedEvent::ManaAdded {
                        player: actor,
                        colors: vec![U, U],
                    },
                ]
            };
            for &object in &swamps {
                events.extend([CommittedEvent::Tap { object }, added(actor, B)]);
            }
            for life in [1, 2] {
                state.players[actor.index()].life = life;
                from_priority(state.clone(), actor, |game, start| {
                    assert!(first_ability_offered(game, hydra));
                    assert!(!game.player_lost_life_this_turn_v1(actor));
                    assert!(!game.player_lost_life_this_turn_v1(actor.opponent()));
                    act(game, Action::ActivateAbility(hydra, 0));
                    assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
                    assert_eq!(game.stack.len(), 1);
                    assert_eq!(game.stack[0].source, hydra);
                    assert_eq!(game.stack[0].v4.activated_ability_index, Some(0));
                    assert_eq!(payment_events(game, start), events);
                    let paid = &game.players[actor.index()];
                    assert_eq!(paid.mana_pool, [0; 6]);
                    assert!(paid.restricted_mana_pool.0.is_empty());
                    assert_eq!(paid.life, life);
                    assert!(!game.player_lost_life_this_turn_v1(actor));
                    assert!(!game.player_lost_life_this_turn_v1(actor.opponent()));
                    assert!(!game
                        .engine
                        .event_history
                        .range_v2(start..)
                        .iter()
                        .any(|event| matches!(event, CommittedEvent::LifeLoss { .. })));
                    settled(game);
                    let transformed = game.objects.get(hydra);
                    assert_eq!(transformed.v4.face_index, 1);
                    assert_eq!(transformed.name, "Polukranos, Engine of Ruin");
                });
            }
        }
    }
}

#[test]
fn polukranos_can_reserve_the_last_white_for_generic() {
    use mtg_kernel::card_def::CostComponent;
    use mtg_kernel::state::StackItemKind;

    for actor in [P0, P1] {
        let mut state = game(actor);
        let hydra = put(&mut state, actor, "Polukranos Reborn", Zone::Battlefield);
        let def = &CARD_DEFS[usize::from(state.objects.get(hydra).card_def)];
        assert_eq!(
            def.activated_abilities[0].cost,
            &[CostComponent::Mana(mana::Cost {
                pips: &[mana::Pip::Phyrexian(ManaColor::W)],
                generic: 6,
                x_count: 0,
            })]
        );
        for (life, black, expected_life) in [
            (3, 5, Some(1)),
            (2, 5, Some(0)),
            (1, 5, None),
            (3, 4, None),
            (3, 6, Some(3)),
            (1, 6, Some(1)),
        ] {
            let player = &mut state.players[actor.index()];
            player.life = life;
            player.mana_pool = [1, 0, black, 0, 0, 0];
            from_priority(state.clone(), actor, |game, start| {
                let Decision::CastSpellOrPass {
                    activatable_abilities,
                    ..
                } = next(game)
                else {
                    panic!("expected priority");
                };
                let offers = activatable_abilities
                    .iter()
                    .filter(|&&ability| ability == (hydra, 0))
                    .count();
                assert!(!game.player_lost_life_this_turn_v1(actor));
                assert!(!game.player_lost_life_this_turn_v1(actor.opponent()));
                let action = Action::ActivateAbility(hydra, 0);
                let Some(after) = expected_life else {
                    assert_eq!(offers, 0);
                    reject_tap(game, action);
                    return;
                };
                assert_eq!(offers, 1);
                act(game, action);
                let decision = next(game);
                let [item] = game.stack.as_slice() else {
                    panic!("expected one activation");
                };
                assert_eq!(item.kind, StackItemKind::ActivatedAbility);
                assert_eq!((item.source, item.controller), (hydra, actor));
                assert_eq!(item.v4.activated_ability_index, Some(0));
                let paid = &game.players[actor.index()];
                assert_eq!(paid.life, after);
                assert_eq!(paid.mana_pool, [0; 6]);
                assert!(paid.restricted_mana_pool.0.is_empty());
                assert!(payment_events(game, start).is_empty());
                let losses = game
                    .engine
                    .event_history
                    .range_v2(start..)
                    .iter()
                    .filter(|event| matches!(event, CommittedEvent::LifeLoss { .. }))
                    .cloned()
                    .collect::<Vec<_>>();
                if black == 5 {
                    assert_eq!(
                        losses,
                        [CommittedEvent::LifeLoss {
                            player: actor,
                            amount: 2
                        }]
                    );
                    assert!(game.player_lost_life_this_turn_v1(actor));
                } else {
                    assert!(losses.is_empty());
                    assert!(!game.player_lost_life_this_turn_v1(actor));
                }
                assert!(!game.player_lost_life_this_turn_v1(actor.opponent()));
                assert_eq!(game.objects.get(hydra).v4.face_index, 0);
                if after == 0 {
                    assert_eq!(
                        decision,
                        Decision::GameOver {
                            winner: Some(actor.opponent())
                        }
                    );
                } else {
                    assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
                    settled(game);
                    let transformed = game.objects.get(hydra);
                    assert_eq!(transformed.v4.face_index, 1);
                    assert_eq!(transformed.name, "Polukranos, Engine of Ruin");
                }
            });
        }
    }
}

#[test]
fn polukranos_life_payment_uses_only_ability_eligible_tags() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        mixed_tags(&mut state, actor);
        let hydra = put(&mut state, actor, "Polukranos Reborn", Zone::Battlefield);
        let spell_only = state.players[actor.index()].restricted_mana_pool.0[..2].to_vec();
        state.players[actor.index()].life = 3;
        for black in [2, 3] {
            state.players[actor.index()].mana_pool = [1, 0, black, 0, 0, 0];
            from_priority(state.clone(), actor, |game, start| {
                let action = Action::ActivateAbility(hydra, 0);
                if black == 2 {
                    assert!(!first_ability_offered(game, hydra));
                    reject_tap(game, action);
                    return;
                }
                assert!(first_ability_offered(game, hydra));
                act(game, action);
                assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
                let paid = &game.players[actor.index()];
                assert_eq!(paid.life, 1);
                assert_eq!(paid.mana_pool, [0; 6]);
                assert_eq!(paid.restricted_mana_pool.0, spell_only);
                assert!(payment_events(game, start).is_empty());
                settled(game);
                assert_eq!(game.objects.get(hydra).v4.face_index, 1);
            });
        }
    }
}

#[test]
fn polukranos_uses_growth_only_when_the_phyrexian_life_payment_is_unaffordable() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let plains = put(&mut state, actor, "Plains", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, plains);
        let hydra = put(&mut state, actor, "Polukranos Reborn", Zone::Battlefield);
        state.players[actor.index()].mana_pool = [0, 0, 6, 0, 255, 0];
        for life in [1, 3] {
            state.players[actor.index()].life = life;
            from_priority(state.clone(), actor, |game, start| {
                assert!(first_ability_offered(game, hydra));
                act(game, Action::ActivateAbility(hydra, 0));
                assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
                assert_eq!(game.stack.last().unwrap().source, hydra);
                let paid = &game.players[actor.index()];
                assert_eq!(paid.life, 1);
                assert_eq!(paid.mana_pool, [0, 0, u8::from(life == 1), 0, 255, 0]);
                assert_eq!(game.objects.get(plains).tapped, life == 1);
                let losses = game
                    .engine
                    .event_history
                    .range_v2(start..)
                    .iter()
                    .filter(|event| matches!(event, CommittedEvent::LifeLoss { .. }))
                    .cloned()
                    .collect::<Vec<_>>();
                if life == 1 {
                    assert!(losses.is_empty());
                    assert_eq!(
                        payment_events(game, start),
                        [
                            CommittedEvent::Tap { object: plains },
                            added(actor, ManaColor::W),
                            added(actor, G),
                        ]
                    );
                } else {
                    assert_eq!(
                        losses,
                        [CommittedEvent::LifeLoss {
                            player: actor,
                            amount: 2
                        }]
                    );
                    assert!(payment_events(game, start).is_empty());
                }
                settled(game);
                let transformed = game.objects.get(hydra);
                assert_eq!(transformed.v4.face_index, 1);
                assert_eq!(transformed.name, "Polukranos, Engine of Ruin");
            });
        }
    }
}

#[test]
fn chandra_can_spend_green_naturally_after_skipping_academys_red_sprawls() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let growth = put(&mut state, actor, "Island", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, growth);
        let academy = put(&mut state, actor, "Tolarian Academy", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Yavimaya, Cradle of Growth",
            Zone::Battlefield,
        );
        for _ in 0..2 {
            put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
            enchant_with_sprawl(&mut state, actor, academy, R);
        }
        let chandra = put(
            &mut state,
            actor,
            "Chandra, Chill of Compliance",
            Zone::Hand,
        );
        let cost = &CARD_DEFS[usize::from(state.objects.get(chandra).card_def)].cost;
        state.players[actor.index()].mana_pool = [0, 0, 0, 255, 255, 0];
        from_priority(state.clone(), actor, |game, _| {
            assert!(!castable(game, chandra));
            reject_tap(game, Action::CastSpell(chandra));
        });
        let plain = put(&mut state, actor, "Island", Zone::Battlefield);
        for red in [253, 255] {
            state.players[actor.index()].mana_pool[R.pool_index()] = red;
            from_priority(state.clone(), actor, |game, start| {
                // With red room, skipping Growth lets Academy pay both pips.
                // Otherwise skip Academy. Without its blue credit the usual
                // generic order already spends the green Growth needs.
                let islands = red == 255;
                let expected = if islands {
                    mana::PaymentPlan {
                        taps: vec![(growth, U), (plain, U)],
                        pool_used: [0, 0, 0, 0, 1, 0],
                        tap_bonus_needs_wide_commit: true,
                        ..Default::default()
                    }
                } else {
                    mana::PaymentPlan {
                        taps: vec![(academy, U)],
                        pool_used: [0, 1, 0, 0, 1, 0],
                        surplus: [0, 1, 0, 0, 0, 0],
                        ..Default::default()
                    }
                };
                assert_eq!(
                    mana::can_pay_spell(cost, 0, actor, game, false).unwrap(),
                    expected
                );
                assert_eq!(
                    mana::can_pay_combined_spell(&[cost], 0, actor, game, false).unwrap(),
                    expected
                );
                cast(game, chandra, &[]);
                check_cast(game, chandra, 3);
                assert_eq!(game.objects.get(growth).tapped, islands);
                assert_eq!(game.objects.get(plain).tapped, islands);
                assert_eq!(game.objects.get(academy).tapped, !islands);
                let events = if islands {
                    vec![
                        CommittedEvent::Tap { object: growth },
                        added(actor, U),
                        added(actor, G),
                        CommittedEvent::Tap { object: plain },
                        added(actor, U),
                    ]
                } else {
                    vec![
                        CommittedEvent::Tap { object: academy },
                        added(actor, U),
                        CommittedEvent::ManaAdded {
                            player: actor,
                            colors: vec![R, R],
                        },
                        added(actor, U),
                    ]
                };
                assert_eq!(payment_events(game, start), events);
                let paid = &game.players[actor.index()];
                assert_eq!(paid.mana_pool, [0, 0, 0, 255, 254 + u8::from(islands), 0]);
                assert!(paid.restricted_mana_pool.0.is_empty());
            });
        }
    }
}

fn academy_with_blue_grant(actor: PlayerId) -> (GameState, ObjectId) {
    let (mut state, academy, _) = academy_with_blue_sprawls(actor, 2);
    cast_from_pool(
        &mut state,
        actor,
        "Abundant Growth",
        &[G],
        0,
        &[Target::Object(academy)],
    );
    (state, academy)
}

fn cast_probe(
    game: &mut GameState,
    actor: PlayerId,
    start: usize,
    probe: ObjectId,
    academy: ObjectId,
    life: i32,
    mana_spent: u16,
) {
    cast(game, probe, &[Target::Player(actor.opponent())]);
    if life == 2 {
        assert_eq!(
            next(game),
            Decision::GameOver {
                winner: Some(actor.opponent())
            }
        );
    } else {
        check_cast_receipt(game, probe, mana_spent, mana_spent != 0);
    }
    let paid = &game.players[actor.index()];
    assert!(paid.restricted_mana_pool.0.is_empty());
    assert_eq!(game.objects.get(academy).tapped, life == 1);
    let losses = game
        .engine
        .event_history
        .range_v2(start..)
        .iter()
        .filter(|event| matches!(event, CommittedEvent::LifeLoss { .. }))
        .cloned()
        .collect::<Vec<_>>();
    if life == 1 {
        assert_eq!(paid.life, 1);
        assert!(losses.is_empty());
    } else {
        assert_eq!(paid.life, life - 2);
        assert_eq!(
            losses,
            [CommittedEvent::LifeLoss {
                player: actor,
                amount: 2
            }]
        );
        assert!(payment_events(game, start).is_empty());
    }
}

#[test]
fn taxed_probe_retries_academys_blue_grant_when_life_cannot_pay_the_pip() {
    for actor in [P0, P1] {
        let (mut state, academy) = academy_with_blue_grant(actor);
        enchant_with_growth(&mut state, actor, academy);
        put(
            &mut state,
            actor.opponent(),
            "Sphere of Resistance",
            Zone::Battlefield,
        );
        put(&mut state, actor.opponent(), "Island", Zone::Hand);
        let probe = put(&mut state, actor, "Gitaxian Probe", Zone::Hand);
        let printed = CARD_DEFS[usize::from(state.objects.get(probe).card_def)].cost;
        let tax = mana::Cost {
            generic: 1,
            ..mana::Cost::zero()
        };
        let total = mana::Cost {
            generic: 1,
            ..printed
        };
        state.players[actor.index()].mana_pool = [0, 0, 1, 0, 255, 0];
        for life in [1, 2, 3] {
            state.players[actor.index()].life = life;
            from_priority(state.clone(), actor, |game, start| {
                // The printed tap needs two generic debits, one blue and
                // one green. The separate one-blue tap needs only green.
                let expected = if life == 1 {
                    mana::PaymentPlan {
                        taps: vec![(academy, U)],
                        granted_taps: vec![academy],
                        pool_used: [0, 0, 0, 0, 1, 0],
                        tap_bonus_needs_wide_commit: true,
                        ..Default::default()
                    }
                } else {
                    mana::PaymentPlan {
                        pool_used: [0, 0, 1, 0, 0, 0],
                        life_paid: 2,
                        ..Default::default()
                    }
                };
                assert_eq!(
                    mana::can_pay_spell(&total, 0, actor, game, false).unwrap(),
                    expected
                );
                assert_eq!(
                    mana::can_pay_combined_spell(&[&printed, &tax], 0, actor, game, false).unwrap(),
                    expected
                );
                let other = (life >= 2).then_some(expected);
                assert_eq!(mana::can_pay(&total, 0, actor, game), other);
                assert_eq!(
                    mana::can_pay_owned(total.pips, total.generic, actor, game),
                    other
                );
                cast_probe(
                    game,
                    actor,
                    start,
                    probe,
                    academy,
                    life,
                    if life == 1 { 2 } else { 1 },
                );
                let paid = &game.players[actor.index()];
                if life == 1 {
                    assert_eq!(paid.mana_pool, [0, 2, 1, 0, 255, 0]);
                    assert_eq!(
                        payment_events(game, start),
                        [
                            CommittedEvent::Tap { object: academy },
                            added(actor, U),
                            added(actor, G),
                            CommittedEvent::ManaAdded {
                                player: actor,
                                colors: vec![U, U]
                            },
                        ]
                    );
                } else {
                    assert_eq!(paid.mana_pool, [0, 0, 0, 0, 255, 0]);
                }
            });
        }
    }
}

#[test]
fn unaffordable_phyrexian_life_cannot_drop_the_mountain_before_academys_grant() {
    let cost = mana::Cost {
        pips: &[mana::Pip::Phyrexian(U), mana::Pip::Colored(R)],
        generic: 1,
        x_count: 0,
    };
    for actor in [P0, P1] {
        let (mut state, academy) = academy_with_blue_grant(actor);
        let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, mountain);
        state.players[actor.index()].mana_pool = [0, 0, 1, 0, 255, 0];
        for life in [1, 2, 3] {
            state.players[actor.index()].life = life;
            from_priority(state.clone(), actor, |game, start| {
                let expected = if life == 1 {
                    // The printed tap needs both blue and green room.
                    // Restore the blue grant while Mountain can still pay red.
                    mana::PaymentPlan {
                        taps: vec![(academy, U), (mountain, R)],
                        granted_taps: vec![academy],
                        pool_used: [0, 0, 0, 0, 1, 0],
                        tap_bonus_needs_wide_commit: true,
                        ..Default::default()
                    }
                } else {
                    // Paying life lets Academy's red grant avoid the green
                    // trigger entirely. This beats a redirected payment.
                    mana::PaymentPlan {
                        taps: vec![(academy, R)],
                        granted_taps: vec![academy],
                        pool_used: [0, 0, 1, 0, 0, 0],
                        life_paid: 2,
                        ..Default::default()
                    }
                };
                assert_eq!(
                    mana::can_pay_spell(&cost, 0, actor, game, false).unwrap(),
                    expected
                );
                assert_eq!(
                    mana::can_pay_combined_spell(&[&cost], 0, actor, game, false).unwrap(),
                    expected
                );
                let other = (life >= 2).then_some(expected);
                assert_eq!(mana::can_pay(&cost, 0, actor, game), other);
                assert_eq!(
                    mana::can_pay_owned(cost.pips, cost.generic, actor, game),
                    other
                );
                assert_eq!(game.players[actor.index()].life, life);
                assert_eq!(game.players[actor.index()].mana_pool, [0, 0, 1, 0, 255, 0]);
                assert!(!game.objects.get(academy).tapped);
                assert!(!game.objects.get(mountain).tapped);
                assert!(payment_events(game, start).is_empty());
            });
        }
    }
}

#[test]
fn untaxed_probe_recovers_academys_blue_grant_at_one_life() {
    for actor in [P0, P1] {
        let (mut state, academy) = academy_with_blue_grant(actor);
        put(&mut state, actor.opponent(), "Island", Zone::Hand);
        let probe = put(&mut state, actor, "Gitaxian Probe", Zone::Hand);
        let cost = &CARD_DEFS[usize::from(state.objects.get(probe).card_def)].cost;
        assert_eq!(cost.generic, 0);
        assert_eq!(cost.pips, &[mana::Pip::Phyrexian(U)]);
        for life in [1, 2, 3] {
            state.players[actor.index()].life = life;
            from_priority(state.clone(), actor, |game, start| {
                assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
                let expected = if life == 1 {
                    mana::PaymentPlan {
                        taps: vec![(academy, U)],
                        granted_taps: vec![academy],
                        ..Default::default()
                    }
                } else {
                    mana::PaymentPlan {
                        life_paid: 2,
                        ..Default::default()
                    }
                };
                assert_eq!(
                    mana::can_pay_spell(cost, 0, actor, game, false).unwrap(),
                    expected
                );
                assert_eq!(
                    mana::can_pay_combined_spell(&[cost], 0, actor, game, false).unwrap(),
                    expected
                );
                let other = (life >= 2).then_some(expected);
                assert_eq!(mana::can_pay(cost, 0, actor, game), other);
                assert_eq!(
                    mana::can_pay_owned(cost.pips, cost.generic, actor, game),
                    other
                );
                cast_probe(
                    game,
                    actor,
                    start,
                    probe,
                    academy,
                    life,
                    u16::from(life == 1),
                );
                let paid = &game.players[actor.index()];
                if life == 1 {
                    assert_eq!(paid.mana_pool, [0, 2, 0, 0, 0, 0]);
                    assert_eq!(
                        payment_events(game, start),
                        [
                            CommittedEvent::Tap { object: academy },
                            added(actor, U),
                            CommittedEvent::ManaAdded {
                                player: actor,
                                colors: vec![U, U]
                            },
                        ]
                    );
                } else {
                    assert_eq!(paid.mana_pool, [0; 6]);
                }
            });
        }
    }
}
