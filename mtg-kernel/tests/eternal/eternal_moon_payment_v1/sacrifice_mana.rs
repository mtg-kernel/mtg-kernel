//! A replacement can start applying while Tower or Quarry pays its cost.
use super::*;
use ManaColor::{B, C, G, R, U, W};

fn sting(state: &mut GameState, actor: PlayerId, target: ObjectId, generic: u8) -> ObjectId {
    let wasp = put(state, actor, "The Wondrous Wasp", Zone::Hand);
    pool(state, actor, &[U], generic);
    cast(state, wasp, &[]);
    let target = Target::Object(target);
    match settle(state) {
        Some(Decision::ChooseEffectTargets { legal_targets, .. }) => {
            assert!(legal_targets.contains(&target));
            act(state, Action::ChooseEffectTarget(target));
        }
        Some(Decision::ChooseTargets { legal_targets, .. }) => {
            assert!(legal_targets.contains(&target));
            act(state, Action::ChooseTarget(target));
        }
        other => panic!("expected Wasp's target, got {other:?}"),
    }
    settled_choosing_first(state);
    assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
    wasp
}

fn check_tower(mut state: GameState, actor: PlayerId, sphere: ObjectId, restores: ObjectId) {
    let returns = state.objects.get(sphere).zone == Zone::Exile;
    let tower = put(&mut state, actor, "Phyrexian Tower", Zone::Battlefield);
    let other = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
    let pay = |id| Action::ActivateManaAbilityWithCostTarget(tower, B, id);
    let free = Action::ActivateManaAbilityChoice(tower, C);
    assert_eq!(planned(&state, actor, tower).unwrap().choices, [C]);
    for (black, colorless) in [(0, 0), (255, 254), (253, 255), (254, 255)] {
        state.players[actor.index()].mana_pool = [0, 0, black, 0, 0, colorless];
        let mut expected = Vec::new();
        if colorless < 255 {
            expected.extend([free.clone(), pay(restores)]);
        }
        if black <= 253 {
            expected.push(pay(other));
        }
        assert_eq!(land_taps(&mut state, tower), expected);
        let mut loaded = reload_mana_game(&state);
        assert_eq!(land_taps(&mut loaded, tower), expected);
        reject_tap(&loaded, pay(sphere));
        reject_tap(
            &loaded,
            Action::ActivateManaAbilityWithCostTarget(tower, C, restores),
        );
        for (victim, survivor) in [(restores, other), (other, restores)] {
            if !expected.contains(&pay(victim)) {
                reject_tap(&loaded, pay(victim));
                continue;
            }
            let mut chosen = loaded.clone();
            let events = tap_events(&mut chosen, pay(victim));
            assert_eq!(events[0], CommittedEvent::Tap { object: tower });
            let marker = events
                .iter()
                .position(
                    |e| matches!(e, CommittedEvent::Sacrificed { object, .. } if *object == victim),
                )
                .unwrap();
            let left = events.iter().position(|e| {
                matches!(e, CommittedEvent::ZoneChange { object, to: Zone::Graveyard, .. } if *object == victim)
            }).unwrap();
            assert!(marker < left);
            assert_eq!(chosen.objects.get(victim).zone, Zone::Graveyard);
            assert_eq!(chosen.objects.get(survivor).zone, Zone::Battlefield);
            if returns {
                let returned = events.iter().position(|e| {
                    matches!(e, CommittedEvent::ZoneChange { object, from: Zone::Exile, to: Zone::Battlefield, .. } if *object == sphere)
                });
                if victim == restores {
                    assert!(returned.is_some_and(|i| left < i && i < events.len() - 1));
                    assert_eq!(chosen.objects.get(sphere).zone, Zone::Battlefield);
                } else {
                    assert!(returned.is_none());
                    assert_eq!(chosen.objects.get(sphere).zone, Zone::Exile);
                }
            }
            let (colors, pool) = if victim == restores {
                (vec![C], [0, 0, black, 0, 0, colorless + 1])
            } else {
                (vec![B, B], [0, 0, black + 2, 0, 0, colorless])
            };
            assert_eq!(
                events.last(),
                Some(&CommittedEvent::ManaAdded {
                    player: actor,
                    colors
                })
            );
            assert_eq!(chosen.players[actor.index()].mana_pool, pool);
            assert!(chosen.objects.get(tower).tapped);
        }
    }
}

#[test]
fn sacrificing_wasp_to_tower_restores_the_animated_sphere_before_production() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let karn = cast_from_pool(&mut state, actor, "Karn, the Great Creator", &[], 4, &[]);
        let sphere = put(
            &mut state,
            actor.opponent(),
            "Damping Sphere",
            Zone::Battlefield,
        );
        act(&mut state, Action::ActivateAbility(karn, 0));
        act(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(sphere)),
        );
        settled(&mut state);
        // The Sphere still taxes the second spell of the turn.
        let wasp = sting(&mut state, actor, sphere, 2);
        assert!(state.objects.get(sphere).tapped);
        check_tower(state, actor, sphere, wasp);
    }
}

#[test]
fn sacrificing_lockdown_to_tower_returns_the_sphere_before_production() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let sphere = put(
            &mut state,
            actor.opponent(),
            "Damping Sphere",
            Zone::Battlefield,
        );
        let lockdown = cast_from_pool(&mut state, actor, "Temporary Lockdown", &[W, W], 1, &[]);
        assert_eq!(state.objects.get(sphere).zone, Zone::Exile);
        cast_from_pool(&mut state, actor, "Opalescence", &[W, W], 2, &[]);
        check_tower(state, actor, sphere, lockdown);
    }
}

#[test]
fn tower_without_a_replacement_needs_two_black_slots_only_for_its_creature_cost() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let tower = put(&mut state, actor, "Phyrexian Tower", Zone::Battlefield);
        let victim = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
        let pay = Action::ActivateManaAbilityWithCostTarget(tower, B, victim);
        // With two permanents, 251 is the last automatic fit. A closer
        // check at 252 and 253 must give the same actions in the same order.
        for black in [0, 251, 252, 253, 254, 255] {
            state.players[actor.index()].mana_pool[B.pool_index()] = black;
            let taps = land_taps(&mut state, tower);
            if black <= 253 {
                assert_eq!(
                    taps,
                    [Action::ActivateManaAbilityChoice(tower, C), pay.clone()]
                );
                let mut paid = reload_mana_game(&state);
                act(&mut paid, pay.clone());
                assert_eq!(paid.objects.get(victim).zone, Zone::Graveyard);
                assert_eq!(
                    paid.players[actor.index()].mana_pool,
                    [0, 0, black + 2, 0, 0, 0]
                );
            } else {
                assert_eq!(taps, [Action::ActivateManaAbility(tower)]);
                reject_tap(&state, pay.clone());
            }
            let mut free = state.clone();
            act(&mut free, taps[0].clone());
            assert_eq!(
                free.players[actor.index()].mana_pool,
                [0, 0, black, 0, 0, 1]
            );
            assert_eq!(free.objects.get(victim).zone, Zone::Battlefield);
        }
        state.players[actor.index()].mana_pool = [0; 6];
        let ritual = put(&mut state, actor, "Dark Ritual", Zone::Hand);
        assert!(!castable(&mut state, ritual));
        let ring = put(&mut state, actor, "Sol Ring", Zone::Hand);
        cast(&mut state, ring, &[]);
        settled(&mut state);
        assert!(state.objects.get(tower).tapped);
        assert_eq!(state.objects.get(victim).zone, Zone::Battlefield);
        assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
    }
}

#[test]
fn quarry_checks_each_selected_color_together_with_wild_growth() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let quarry = put(&mut state, actor, "Lazotep Quarry", Zone::Battlefield);
        let victim = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, quarry);
        let pay = |color| Action::ActivateManaAbilityWithCostTarget(quarry, color, victim);
        assert_eq!(planned(&state, actor, quarry).unwrap().choices, [C]);
        for green in [253, 254, 255] {
            let before = [0, 0, 0, 255, green, 0];
            state.players[actor.index()].mana_pool = before;
            let mut expected = Vec::new();
            if green < 255 {
                expected.extend([
                    Action::ActivateManaAbilityChoice(quarry, C),
                    pay(W),
                    pay(U),
                    pay(B),
                ]);
            }
            if green == 253 {
                expected.push(pay(G));
            }
            assert_eq!(land_taps(&mut state, quarry), expected);
            let mut loaded = reload_mana_game(&state);
            assert_eq!(land_taps(&mut loaded, quarry), expected);
            for color in [W, U, B, R, G] {
                if !expected.contains(&pay(color)) {
                    reject_tap(&loaded, pay(color));
                    continue;
                }
                let mut paid = loaded.clone();
                let events = tap_events(&mut paid, pay(color));
                assert!(events.ends_with(&[added(actor, color), added(actor, G)]));
                assert_eq!(paid.objects.get(victim).zone, Zone::Graveyard);
                let mut pool = before;
                pool[color.pool_index()] += 1;
                pool[G.pool_index()] += 1;
                assert_eq!(paid.players[actor.index()].mana_pool, pool);
            }
        }
    }
}

#[test]
fn quarry_counts_only_cubs_that_remain_after_the_sacrifice() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let land = put(&mut state, actor, "Lazotep Quarry", Zone::Battlefield);
        let cub = put(&mut state, actor, "Badgermole Cub", Zone::Hand);
        pool(&mut state, actor, &[G], 1);
        cast(&mut state, cub, &[]);
        settled_choosing_first(&mut state);
        let other = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
        state.players[actor.index()].mana_pool[G.pool_index()] = 255;
        let pay = |id| Action::ActivateManaAbilityWithCostTarget(land, R, id);
        let taps = land_taps(&mut state, land);
        assert!(taps.contains(&pay(cub)));
        assert!(!taps.contains(&pay(other)));
        reject_tap(&state, pay(other));
        let mut paid = reload_mana_game(&state);
        let events = tap_events(&mut paid, pay(cub));
        assert_eq!(events.last(), Some(&added(actor, R)));
        assert_eq!(paid.players[actor.index()].mana_pool, [0, 0, 0, 1, 255, 0]);
        assert_eq!(paid.objects.get(cub).zone, Zone::Graveyard);
    }
}

#[test]
fn restoring_contamination_collapses_only_the_wasp_sacrifice_on_quarry() {
    for actor in [P0, P1] {
        let (mut state, contamination) = animated_contamination(actor);
        let wasp = sting(&mut state, actor, contamination, 1);
        let land = put(&mut state, actor, "Lazotep Quarry", Zone::Battlefield);
        let other = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
        let pay = |color, id| Action::ActivateManaAbilityWithCostTarget(land, color, id);
        for black in [254, 255] {
            state.players[actor.index()].mana_pool[B.pool_index()] = black;
            let taps = land_taps(&mut state, land);
            for color in [W, U, B, R, G] {
                assert_eq!(taps.contains(&pay(color, other)), color != B || black < 255);
                if color == W && black < 255 {
                    assert!(taps.contains(&pay(color, wasp)));
                    let mut paid = reload_mana_game(&state);
                    let events = tap_events(&mut paid, pay(color, wasp));
                    assert_eq!(events.last(), Some(&added(actor, B)));
                    assert_eq!(paid.players[actor.index()].mana_pool, [0, 0, 255, 0, 0, 0]);
                } else {
                    assert!(!taps.contains(&pay(color, wasp)));
                    reject_tap(&state, pay(color, wasp));
                }
            }
        }
    }
}

#[test]
fn lumberjack_keeps_its_forest_choices_and_cradle_counts_both_creatures() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let jack = put(&mut state, actor, "Orcish Lumberjack", Zone::Battlefield);
        let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
        let cradle = put(&mut state, actor, "Gaea's Cradle", Zone::Battlefield);
        put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
        let pay = |color| Action::ActivateManaAbilityWithCostTarget(jack, color, forest);
        let expected = [pay(R), pay(G), pay(W), pay(U)];
        assert_eq!(land_taps(&mut state, jack), expected);

        // Cradle's count is evaluated on an explicit tap. Use a separate
        // game for the baseline so it stays untapped for each sacrifice.
        let mut before = state.clone();
        act(&mut before, Action::ActivateManaAbility(cradle));
        assert!(before.objects.get(cradle).tapped);
        assert_eq!(before.players[actor.index()].mana_pool, [0, 0, 0, 0, 2, 0]);

        for (color, red, green) in [(R, 3, 0), (G, 0, 3), (W, 2, 1), (U, 1, 2)] {
            let mut paid = reload_mana_game(&state);
            assert_eq!(land_taps(&mut paid, jack), expected);
            act(&mut paid, pay(color));
            assert_eq!(paid.objects.get(forest).zone, Zone::Graveyard);
            assert!(paid.objects.get(jack).tapped);
            assert_eq!(
                paid.players[actor.index()].mana_pool,
                [0, 0, 0, red, green, 0]
            );
            act(&mut paid, Action::ActivateManaAbility(cradle));
            assert!(paid.objects.get(cradle).tapped);
            assert_eq!(
                paid.players[actor.index()].mana_pool,
                [0, 0, 0, red, green + 2, 0]
            );
        }
    }
}
