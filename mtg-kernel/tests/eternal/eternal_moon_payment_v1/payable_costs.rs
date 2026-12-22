//! Costs the automatic payment used to refuse although the player could pay.

use super::*;
use ManaColor::W;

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
