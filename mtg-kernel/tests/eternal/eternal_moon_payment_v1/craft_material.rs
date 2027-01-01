//! What a craft ability exiles may be tapped for the ability's mana first
//! (#1556). Mana abilities are activated before the rest of a cost is paid.

use super::*;
use ManaColor::{B, W};

fn offered(state: &mut GameState, source: ObjectId, index: u8) -> bool {
    let Decision::CastSpellOrPass {
        activatable_abilities,
        ..
    } = next(state)
    else {
        panic!("expected priority");
    };
    activatable_abilities.contains(&(source, index))
}

/// One use of ability `index` of `source`, which exiles `material`.
struct Craft<'a> {
    actor: PlayerId,
    source: ObjectId,
    index: u8,
    /// What the player may exile, in order. A single choice is not asked for.
    menu: &'a [ObjectId],
    material: ObjectId,
    /// What is tapped for mana, in any order.
    payers: &'a [ObjectId],
    /// What the cost exiles, in order.
    exiled: &'a [ObjectId],
}

impl Craft<'_> {
    /// Activates and resolves the ability, also from copies saved and loaded
    /// at the menu and after the payment. Returns the mana added.
    fn resolve(&self, game: &mut GameState) -> Vec<ManaColor> {
        let start = game.engine.event_history.len();
        let expected = self
            .exiled
            .iter()
            .map(|&object| (object, game.objects.get(object).zone))
            .collect::<Vec<_>>();
        assert!(offered(game, self.source, self.index));
        act(game, Action::ActivateAbility(self.source, self.index));
        if self.menu.len() > 1 {
            assert_eq!(
                next(game),
                Decision::ChooseCostTargets {
                    player: self.actor,
                    source: self.source,
                    cost_kind: engine::CostKind::ExileCraftMaterial,
                    remaining: 1,
                    candidates: self.menu.to_vec(),
                }
            );
            let others = game
                .players
                .iter()
                .flat_map(|seat| seat.battlefield.iter().chain(seat.graveyard.iter()))
                .copied()
                .filter(|object| !self.menu.contains(object))
                .collect::<Vec<_>>();
            for other in others {
                reject_tap(game, Action::ChooseCostTarget(other));
            }
            let mut loaded = reload_mana_game(game);
            for branch in [&mut *game, &mut loaded] {
                act(branch, Action::ChooseCostTarget(self.material));
                next(branch);
            }
            assert_eq!(*game, loaded);
        }
        assert!(matches!(
            next(game),
            Decision::CastSpellOrPass { player, .. } if player == self.actor
        ));
        assert_eq!(game.stack.last().unwrap().source, self.source);
        assert_eq!(game.players[self.actor.index()].mana_pool, [0; 6]);

        let mut taps = Vec::new();
        let mut made = Vec::new();
        let mut exiled = Vec::new();
        for event in game.engine.event_history.range_v2(start..).iter() {
            match event {
                CommittedEvent::Tap { object } => {
                    assert!(exiled.is_empty(), "all mana comes before the exile");
                    taps.push(*object);
                }
                CommittedEvent::ManaAdded { player, colors } => {
                    assert!(exiled.is_empty(), "all mana comes before the exile");
                    assert_eq!(*player, self.actor);
                    made.extend(colors.iter().copied());
                }
                CommittedEvent::ZoneChange {
                    object,
                    from,
                    to: Zone::Exile,
                    ..
                } => exiled.push((*object, *from)),
                _ => {}
            }
        }
        let mut payers = self.payers.to_vec();
        payers.sort();
        taps.sort();
        assert_eq!(taps, payers);
        assert_eq!(exiled, expected);

        let mut loaded = reload_mana_game(game);
        settled(game);
        settled(&mut loaded);
        assert_eq!(*game, loaded);
        made
    }
}

fn count(made: &[ManaColor], color: ManaColor) -> usize {
    made.iter().filter(|&&added| added == color).count()
}

fn check_transformed(game: &GameState, card: ObjectId) {
    let live = game.objects.get(card);
    assert_eq!(live.zone, Zone::Battlefield);
    assert_eq!(live.v4.face_index, 1);
}

/// Tithing Blade ("Craft with creature {4}{B}"), a Llanowar Elves that can
/// tap, and `swamps` Swamps.
fn blade_and_elves(
    actor: PlayerId,
    swamps: usize,
) -> (GameState, ObjectId, ObjectId, Vec<ObjectId>) {
    let mut state = game(actor);
    let blade = put(&mut state, actor, "Tithing Blade", Zone::Battlefield);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let swamps = (0..swamps)
        .map(|_| put(&mut state, actor, "Swamp", Zone::Battlefield))
        .collect();
    (state, blade, elves, swamps)
}

#[test]
fn issue1556_the_elves_pay_for_the_blade_and_are_then_exiled() {
    for actor in [P0, P1] {
        let (state, blade, elves, swamps) = blade_and_elves(actor, 4);
        let payers = [swamps.as_slice(), &[elves]].concat();
        from_priority(state, actor, |game, _| {
            let made = Craft {
                actor,
                source: blade,
                index: 0,
                menu: &[elves],
                material: elves,
                payers: &payers,
                exiled: &[blade, elves],
            }
            .resolve(game);
            assert_eq!((count(&made, B), count(&made, G), made.len()), (4, 1, 5));
            assert_eq!(game.objects.get(elves).zone, Zone::Exile);
            check_transformed(game, blade);
        });
    }
}

/// The Elves pay in every case. The player still chooses what to exile.
#[test]
fn issue1556_the_blade_can_exile_the_elves_or_a_second_creature() {
    for actor in [P0, P1] {
        for zone in [Zone::Battlefield, Zone::Graveyard] {
            let (mut state, blade, elves, swamps) = blade_and_elves(actor, 4);
            let mongrel = put(&mut state, actor, "Wild Mongrel", zone);
            let payers = [swamps.as_slice(), &[elves]].concat();
            for (material, kept, kept_zone) in
                [(mongrel, elves, Zone::Battlefield), (elves, mongrel, zone)]
            {
                from_priority(state.clone(), actor, |game, _| {
                    let made = Craft {
                        actor,
                        source: blade,
                        index: 0,
                        menu: &[elves, mongrel],
                        material,
                        payers: &payers,
                        exiled: &[blade, material],
                    }
                    .resolve(game);
                    assert_eq!((count(&made, B), count(&made, G), made.len()), (4, 1, 5));
                    assert_eq!(game.objects.get(material).zone, Zone::Exile);
                    assert_eq!(game.objects.get(kept).zone, kept_zone);
                    check_transformed(game, blade);
                });
            }
        }
    }
}

#[test]
fn issue1556_a_player_can_tap_the_elves_by_hand_before_the_blade() {
    for actor in [P0, P1] {
        let (state, blade, elves, swamps) = blade_and_elves(actor, 4);
        from_priority(state, actor, |game, _| {
            act(game, Action::ActivateManaAbility(elves));
            assert_eq!(game.players[actor.index()].mana_pool, [0, 0, 0, 0, 1, 0]);
            let made = Craft {
                actor,
                source: blade,
                index: 0,
                menu: &[elves],
                material: elves,
                payers: &swamps,
                exiled: &[blade, elves],
            }
            .resolve(game);
            assert_eq!((count(&made, B), made.len()), (4, 4));
            check_transformed(game, blade);
        });
    }
}

/// Elves that can't tap yet make no mana. A fifth Swamp pays without them,
/// and then Elves that could tap are not tapped either.
#[test]
fn issue1556_elves_that_cannot_tap_need_a_fifth_swamp() {
    for actor in [P0, P1] {
        let (mut state, blade, elves, _) = blade_and_elves(actor, 4);
        state.objects.get_mut(elves).summoning_sick = true;
        from_priority(state, actor, |game, _| {
            assert!(!offered(game, blade, 0));
            reject_tap(game, Action::ActivateAbility(blade, 0));
            reject_tap(game, Action::ActivateManaAbility(elves));
        });
        for sick in [true, false] {
            let (mut state, blade, elves, swamps) = blade_and_elves(actor, 5);
            state.objects.get_mut(elves).summoning_sick = sick;
            from_priority(state, actor, |game, _| {
                let made = Craft {
                    actor,
                    source: blade,
                    index: 0,
                    menu: &[elves],
                    material: elves,
                    payers: &swamps,
                    exiled: &[blade, elves],
                }
                .resolve(game);
                assert_eq!((count(&made, B), made.len()), (5, 5));
                check_transformed(game, blade);
            });
        }
    }
}

/// Craft with artifact: {3}{W} for Sawblades and {1}{U} for Braided Net,
/// whose craft is its second ability.
#[test]
fn issue1556_an_artifact_pays_for_the_craft_that_exiles_it() {
    for actor in [P0, P1] {
        for (name, index, land, lands, maker, total) in [
            ("Spring-Loaded Sawblades", 0, "Plains", 2, "Sol Ring", 4),
            ("Braided Net", 1, "Island", 1, "Mox Pearl", 2),
        ] {
            let mut state = game(actor);
            let source = put(&mut state, actor, name, Zone::Battlefield);
            let maker = put(&mut state, actor, maker, Zone::Battlefield);
            let mut payers = vec![maker];
            for _ in 0..lands {
                payers.push(put(&mut state, actor, land, Zone::Battlefield));
            }
            // Sawblades' cost exiles the material first.
            let exiled = if index == 0 {
                [maker, source]
            } else {
                [source, maker]
            };
            from_priority(state, actor, |game, _| {
                let made = Craft {
                    actor,
                    source,
                    index,
                    menu: &[maker],
                    material: maker,
                    payers: &payers,
                    exiled: &exiled,
                }
                .resolve(game);
                assert_eq!(made.len(), total);
                assert_eq!(game.objects.get(maker).zone, Zone::Exile);
                check_transformed(game, source);
            });
        }
    }
}

#[test]
fn issue1556_an_artifact_card_in_the_graveyard_makes_no_mana() {
    for actor in [P0, P1] {
        for lands in [3, 4] {
            let mut state = game(actor);
            let blades = put(
                &mut state,
                actor,
                "Spring-Loaded Sawblades",
                Zone::Battlefield,
            );
            let ring = put(&mut state, actor, "Sol Ring", Zone::Graveyard);
            let plains = (0..lands)
                .map(|_| put(&mut state, actor, "Plains", Zone::Battlefield))
                .collect::<Vec<_>>();
            from_priority(state, actor, |game, _| {
                if lands == 3 {
                    assert!(!offered(game, blades, 0));
                    reject_tap(game, Action::ActivateAbility(blades, 0));
                    return;
                }
                let made = Craft {
                    actor,
                    source: blades,
                    index: 0,
                    menu: &[ring],
                    material: ring,
                    payers: &plains,
                    exiled: &[ring, blades],
                }
                .resolve(game);
                assert_eq!((count(&made, W), made.len()), (4, 4));
                assert_eq!(game.objects.get(ring).zone, Zone::Exile);
                check_transformed(game, blades);
            });
        }
    }
}

/// Curie, Emergent Intelligence exiles another nontoken artifact creature
/// for {1}{U}. Under Mycosynth Lattice the Elves are one.
#[test]
fn issue1556_curie_copies_the_creature_that_paid_for_the_ability() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        put(
            &mut state,
            actor.opponent(),
            "Mycosynth Lattice",
            Zone::Battlefield,
        );
        let curie = put(
            &mut state,
            actor,
            "Curie, Emergent Intelligence",
            Zone::Battlefield,
        );
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        from_priority(state, actor, |game, _| {
            let made = Craft {
                actor,
                source: curie,
                index: 0,
                menu: &[elves],
                material: elves,
                payers: &[island, elves],
                exiled: &[elves],
            }
            .resolve(game);
            assert_eq!((count(&made, U), count(&made, G), made.len()), (1, 1, 2));
            assert_eq!(game.objects.get(elves).zone, Zone::Exile);
            assert_eq!(game.objects.get(curie).zone, Zone::Battlefield);
            assert_eq!(
                game.objects.get(curie).card_def,
                card_id_by_name("Llanowar Elves").unwrap()
            );
        });
    }
}

/// How often `name` can be tapped before it is sacrificed, and how.
fn tap_by_hand(name: &str, land: ObjectId) -> (u8, Action) {
    match name {
        "Gemstone Mine" => (3, Action::ActivateManaAbilityChoice(land, W)),
        "Hickory Woodlot" => (2, Action::ActivateManaAbility(land)),
        other => panic!("{other} has no counters"),
    }
}

/// Plays `name` and taps it until the next tap for its own mana takes the
/// last counter, which sacrifices it.
fn land_on_its_last_counter(state: &mut GameState, actor: PlayerId, name: &str) -> ObjectId {
    use mtg_kernel::eternal_pauper_e8b_v1::depletion_counters;
    use mtg_kernel::eternal_premodern_p1a_v1::statics::mining_counters;
    let land = put(state, actor, name, Zone::Hand);
    act(state, Action::PlayLand(land));
    settled(state);
    let (taps, tap) = tap_by_hand(name, land);
    for _ in 1..taps {
        state.objects.get_mut(land).tapped = false;
        act(state, tap.clone());
    }
    state.objects.get_mut(land).tapped = false;
    state.players[actor.index()].mana_pool = [0; 6];
    let counters = if name == "Gemstone Mine" {
        mining_counters(state, land)
    } else {
        depletion_counters(state, land)
    };
    assert_eq!(counters, 1);
    land
}

/// Under Mycosynth Lattice every land is an artifact. A Mine that must pay
/// with its last counter is gone before anything can be exiled. The Plains
/// that pay are still there.
#[test]
fn issue1556_a_mine_is_no_material_while_its_last_counter_must_pay() {
    for actor in [P0, P1] {
        for lands in [3, 4] {
            let mut state = game(actor);
            let mine = land_on_its_last_counter(&mut state, actor, "Gemstone Mine");
            let blades = put(
                &mut state,
                actor,
                "Spring-Loaded Sawblades",
                Zone::Battlefield,
            );
            let plains = (0..lands)
                .map(|_| put(&mut state, actor, "Plains", Zone::Battlefield))
                .collect::<Vec<_>>();
            put(
                &mut state,
                actor.opponent(),
                "Mycosynth Lattice",
                Zone::Battlefield,
            );
            let mut all = vec![mine];
            all.extend(&plains);
            // The fourth Plains pays in place of the Mine.
            let (menu, material, payers, mine_ends_in) = if lands == 3 {
                (&plains, plains[0], &all, Zone::Graveyard)
            } else {
                (&all, mine, &plains, Zone::Exile)
            };
            from_priority(state, actor, |game, _| {
                let made = Craft {
                    actor,
                    source: blades,
                    index: 0,
                    menu,
                    material,
                    payers,
                    exiled: &[material, blades],
                }
                .resolve(game);
                assert_eq!(made.len(), 4);
                assert_eq!(game.objects.get(material).zone, Zone::Exile);
                assert_eq!(game.objects.get(mine).zone, mine_ends_in);
                check_transformed(game, blades);
            });
        }
    }
}

/// Sawblades, `name` on its last counter and the opponent's Mycosynth
/// Lattice. That land is the only artifact to exile.
fn only_a_last_counter(actor: PlayerId, name: &str) -> (GameState, ObjectId, ObjectId) {
    let mut state = game(actor);
    let land = land_on_its_last_counter(&mut state, actor, name);
    let blades = put(
        &mut state,
        actor,
        "Spring-Loaded Sawblades",
        Zone::Battlefield,
    );
    put(
        &mut state,
        actor.opponent(),
        "Mycosynth Lattice",
        Zone::Battlefield,
    );
    (state, blades, land)
}

#[test]
fn issue1556_no_craft_is_offered_if_its_only_material_leaves_to_pay() {
    for actor in [P0, P1] {
        // Mine adds one mana and Woodlot two.
        for (name, adds) in [("Gemstone Mine", 1), ("Hickory Woodlot", 2)] {
            let (mut state, blades, land) = only_a_last_counter(actor, name);
            state.players[actor.index()].mana_pool = [1, 0, 0, 0, 0, 3 - adds];
            from_priority(state.clone(), actor, |game, _| {
                assert!(!offered(game, blades, 0));
                reject_tap(game, Action::ActivateAbility(blades, 0));
                // By hand there is enough mana, but nothing left to exile.
                act(game, tap_by_hand(name, land).1);
                assert_eq!(game.objects.get(land).zone, Zone::Graveyard);
                let floating = game.players[actor.index()].mana_pool;
                assert_eq!(floating.iter().sum::<u8>(), 4);
                assert!(!offered(game, blades, 0));
            });
            // With all the mana already there, the land can be exiled.
            state.players[actor.index()].mana_pool = [1, 0, 0, 0, 0, 3];
            from_priority(state, actor, |game, _| {
                let made = Craft {
                    actor,
                    source: blades,
                    index: 0,
                    menu: &[land],
                    material: land,
                    payers: &[],
                    exiled: &[land, blades],
                }
                .resolve(game);
                assert!(made.is_empty());
                check_transformed(game, blades);
            });
        }
    }
}

/// Yavimaya, Cradle of Growth makes the land a Forest too. Tapping it as a
/// Forest takes no counter, so it stays and can be exiled.
#[test]
fn issue1556_a_last_counter_land_can_pay_as_a_forest_and_be_exiled() {
    for actor in [P0, P1] {
        for name in ["Gemstone Mine", "Hickory Woodlot"] {
            let (mut state, blades, land) = only_a_last_counter(actor, name);
            put(
                &mut state,
                actor.opponent(),
                "Yavimaya, Cradle of Growth",
                Zone::Battlefield,
            );
            state.players[actor.index()].mana_pool = [1, 0, 0, 0, 0, 2];
            from_priority(state, actor, |game, _| {
                let made = Craft {
                    actor,
                    source: blades,
                    index: 0,
                    menu: &[land],
                    material: land,
                    payers: &[land],
                    exiled: &[land, blades],
                }
                .resolve(game);
                assert_eq!(made, [G]);
                check_transformed(game, blades);
            });
        }
    }
}

/// A Treasure is sacrificed for its mana. Paying for an ability never uses
/// one on its own, so the player uses it by hand first or exiles it.
#[test]
fn issue1556_a_treasure_makes_mana_or_is_exiled_but_not_both() {
    for actor in [P0, P1] {
        for (lands, with_enforcer) in [(3, false), (3, true), (4, false)] {
            let mut state = game(actor);
            let blades = put(
                &mut state,
                actor,
                "Spring-Loaded Sawblades",
                Zone::Battlefield,
            );
            let treasure = put(&mut state, actor, "Treasure Token", Zone::Battlefield);
            state.objects.get_mut(treasure).v4.is_token = true;
            let enforcer =
                with_enforcer.then(|| put(&mut state, actor, "Myr Enforcer", Zone::Battlefield));
            let plains = (0..lands)
                .map(|_| put(&mut state, actor, "Plains", Zone::Battlefield))
                .collect::<Vec<_>>();
            from_priority(state, actor, |game, _| {
                let mut material = treasure;
                if lands == 3 {
                    assert!(!offered(game, blades, 0));
                    reject_tap(game, Action::ActivateAbility(blades, 0));
                    act(game, Action::ActivateManaAbilityChoice(treasure, W));
                    assert_eq!(game.players[actor.index()].mana_pool, [1, 0, 0, 0, 0, 0]);
                    let Some(enforcer) = enforcer else {
                        assert!(!offered(game, blades, 0));
                        return;
                    };
                    material = enforcer;
                }
                let made = Craft {
                    actor,
                    source: blades,
                    index: 0,
                    menu: &[material],
                    material,
                    payers: &plains,
                    exiled: &[material, blades],
                }
                .resolve(game);
                assert_eq!((count(&made, W), made.len()), (lands, lands));
                check_transformed(game, blades);
            });
        }
    }
}

/// The Mine is an artifact under Mycosynth Lattice, so Tolarian Academy makes
/// three blue mana only while the Mine is still there. Academy is tapped
/// first. The Mine is sacrificed when its last counter is taken.
#[test]
fn issue1556_academy_is_tapped_before_a_mine_that_leaves() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let mine = land_on_its_last_counter(&mut state, actor, "Gemstone Mine");
        let academy = put(&mut state, actor, "Tolarian Academy", Zone::Battlefield);
        let blades = put(
            &mut state,
            actor,
            "Spring-Loaded Sawblades",
            Zone::Battlefield,
        );
        put(
            &mut state,
            actor.opponent(),
            "Mycosynth Lattice",
            Zone::Battlefield,
        );
        from_priority(state, actor, |game, start| {
            let made = Craft {
                actor,
                source: blades,
                index: 0,
                menu: &[academy],
                material: academy,
                payers: &[mine, academy],
                exiled: &[academy, blades],
            }
            .resolve(game);
            assert_eq!(made.len(), 4);
            let taps = payment_events(game, start)
                .into_iter()
                .filter_map(|event| match event {
                    CommittedEvent::Tap { object } => Some(object),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(taps, [academy, mine]);
            assert_eq!(game.objects.get(mine).zone, Zone::Graveyard);
            check_transformed(game, blades);
        });
    }
}

/// An animated Mishra's Factory is an artifact creature, but Curie does not
/// become a copy of it yet. So it doesn't pay for the ability that exiles it.
#[test]
fn issue1556_an_animated_factory_does_not_pay_for_curie() {
    for actor in [P0, P1] {
        for islands in [1, 2] {
            let mut state = game(actor);
            let curie = put(
                &mut state,
                actor,
                "Curie, Emergent Intelligence",
                Zone::Battlefield,
            );
            let factory = put(&mut state, actor, "Mishra's Factory", Zone::Battlefield);
            for _ in 0..islands {
                put(&mut state, actor, "Island", Zone::Battlefield);
            }
            state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 1;
            act(&mut state, Action::ActivateAbility(factory, 0));
            settled(&mut state);
            assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
            assert!(engine::object_has_type(
                &state,
                factory,
                mtg_kernel::card_def::CardType::Creature
            ));
            assert!(!state.objects.get(factory).tapped);
            from_priority(state, actor, |game, _| {
                assert_eq!(offered(game, curie, 0), islands == 2);
                if islands == 1 {
                    reject_tap(game, Action::ActivateAbility(curie, 0));
                }
            });
        }
    }
}

/// Under Mycosynth Lattice, Dryad Arbor and a Thespian's Stage that copied one
/// are artifact creatures that tap for mana. In exile the Stage is a Stage
/// again, which Curie does not copy yet, so only the real Arbor pays.
#[test]
fn issue1556_a_land_that_copies_a_creature_does_not_pay_for_curie() {
    for actor in [P0, P1] {
        for (copied, islands) in [(true, 1), (true, 2), (false, 1)] {
            let (mut state, land) = if copied {
                stage_copy_in_main(actor, "Dryad Arbor")
            } else {
                let mut state = game(actor);
                let arbor = put(&mut state, actor, "Dryad Arbor", Zone::Battlefield);
                (state, arbor)
            };
            put(
                &mut state,
                actor.opponent(),
                "Mycosynth Lattice",
                Zone::Battlefield,
            );
            let curie = put(
                &mut state,
                actor,
                "Curie, Emergent Intelligence",
                Zone::Battlefield,
            );
            let mut payers = vec![land];
            for _ in 0..islands {
                payers.push(put(&mut state, actor, "Island", Zone::Battlefield));
            }
            let arbor = card_id_by_name("Dryad Arbor").unwrap();
            assert_eq!(state.objects.get(land).card_def, arbor);
            assert!(!state.objects.get(land).tapped);
            from_priority(state, actor, |game, _| {
                if copied {
                    assert_eq!(offered(game, curie, 0), islands == 2);
                    if islands == 1 {
                        reject_tap(game, Action::ActivateAbility(curie, 0));
                    }
                    return;
                }
                let made = Craft {
                    actor,
                    source: curie,
                    index: 0,
                    menu: &[land],
                    material: land,
                    payers: &payers,
                    exiled: &[land],
                }
                .resolve(game);
                assert_eq!((count(&made, U), count(&made, G), made.len()), (1, 1, 2));
                assert_eq!(game.objects.get(curie).card_def, arbor);
            });
        }
    }
}

/// Agatha's Soul Cauldron gives Curie's ability to a Wild Mongrel. Mox Pearl
/// is no creature, so it must not pay for the ability and then be exiled. The
/// Mongrel can still exile a Myr Enforcer while Pearl pays.
#[test]
fn issue1556_a_mox_does_not_pay_for_a_borrowed_curie_ability_that_exiles_it() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let mongrel = put(&mut state, actor, "Wild Mongrel", Zone::Battlefield);
        borrow_abilities(&mut state, actor, mongrel, "Curie, Emergent Intelligence");
        let pearl = put(&mut state, actor, "Mox Pearl", Zone::Battlefield);
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        let enforcers = [(); 2].map(|()| put(&mut state, actor, "Myr Enforcer", Zone::Battlefield));
        from_priority(state, actor, |game, _| {
            let Decision::CastSpellOrPass {
                activatable_abilities,
                ..
            } = next(game)
            else {
                panic!("expected priority");
            };
            // Ability 0 is the Mongrel's own.
            let (_, borrowed) = activatable_abilities
                .into_iter()
                .find(|&(source, index)| source == mongrel && index != 0)
                .expect("the borrowed ability is offered");
            act(game, Action::ActivateAbility(mongrel, borrowed));
            let Decision::ChooseCostTargets { candidates, .. } = next(game) else {
                panic!("expected a choice of material");
            };
            assert!(!candidates.contains(&pearl));
            assert!(enforcers.iter().all(|id| candidates.contains(id)));
            reject_tap(game, Action::ChooseCostTarget(pearl));
            let mut loaded = reload_mana_game(game);
            for branch in [&mut *game, &mut loaded] {
                act(branch, Action::ChooseCostTarget(enforcers[1]));
                settled(branch);
                assert!(branch.objects.get(pearl).tapped);
                assert!(branch.objects.get(island).tapped);
                assert_eq!(branch.objects.get(pearl).zone, Zone::Battlefield);
                assert_eq!(branch.objects.get(enforcers[1]).zone, Zone::Exile);
                assert_eq!(
                    branch.objects.get(mongrel).card_def,
                    card_id_by_name("Myr Enforcer").unwrap()
                );
            }
            assert_eq!(*game, loaded);
        });
    }
}

/// Saheeli, Sublime Artificer turns Clay-Fired Bricks into a copy of Braided
/// Net until end of turn. In exile it is Bricks again. So Mox Pearl doesn't
/// pay for the copy's craft and is then exiled for it. The real Net is still
/// there in the first case, and can be exiled while Pearl pays.
#[test]
fn issue1556_a_mox_does_not_pay_for_the_craft_of_a_copy_that_exiles_it() {
    for actor in [P0, P1] {
        for (net_stays, islands) in [(true, 1), (false, 1), (false, 2)] {
            let mut state = game(actor);
            let saheeli = cast_from_pool(
                &mut state,
                actor,
                "Saheeli, Sublime Artificer",
                &[U, ManaColor::R],
                1,
                &[],
            );
            let bricks = put(&mut state, actor, "Clay-Fired Bricks", Zone::Battlefield);
            let net = put(&mut state, actor, "Braided Net", Zone::Battlefield);
            act(&mut state, Action::ActivateAbility(saheeli, 0));
            for target in [bricks, net] {
                act(&mut state, Action::ChooseTarget(Target::Object(target)));
            }
            settled(&mut state);
            assert_eq!(
                state.objects.get(bricks).card_def,
                card_id_by_name("Braided Net").unwrap()
            );
            if !net_stays {
                event::propose_and_commit(&mut state, ProposedEvent::zone_change(net, Zone::Exile));
                settled(&mut state);
            }
            let pearl = put(&mut state, actor, "Mox Pearl", Zone::Battlefield);
            for _ in 0..islands {
                put(&mut state, actor, "Island", Zone::Battlefield);
            }
            from_priority(state, actor, |game, _| {
                assert_eq!(offered(game, bricks, 1), net_stays || islands == 2);
                if net_stays {
                    // The Net is the only choice, so the player isn't asked.
                    act(game, Action::ActivateAbility(bricks, 1));
                    assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
                    assert_eq!(game.objects.get(net).zone, Zone::Exile);
                    let live = game.objects.get(pearl);
                    assert_eq!((live.zone, live.tapped), (Zone::Battlefield, true));
                } else if islands == 1 {
                    reject_tap(game, Action::ActivateAbility(bricks, 1));
                }
            });
        }
    }
}

/// A token doesn't come back from exile. So Mox Pearl doesn't pay for the
/// craft of a token that is a Braided Net, and is then exiled for it. Three
/// Steps Ahead makes such a token.
#[test]
fn issue1556_a_mox_does_not_pay_for_the_craft_of_a_token_that_exiles_it() {
    for actor in [P0, P1] {
        for (token, islands) in [(true, 1), (true, 2), (false, 1)] {
            let mut state = game(actor);
            let net = put(&mut state, actor, "Braided Net", Zone::Battlefield);
            state.objects.get_mut(net).v4.is_token = token;
            put(&mut state, actor, "Mox Pearl", Zone::Battlefield);
            for _ in 0..islands {
                put(&mut state, actor, "Island", Zone::Battlefield);
            }
            from_priority(state, actor, |game, _| {
                let payable = !token || islands == 2;
                assert_eq!(offered(game, net, 1), payable);
                if !payable {
                    reject_tap(game, Action::ActivateAbility(net, 1));
                }
            });
        }
    }
}

/// Before #1556 the menu listed every material, also one that must leave to pay
/// for the craft. So a game may have been saved there, or after the choice,
/// although nothing can be exiled and paid for. It stops, as it did when it
/// came to the payment, and nothing is tapped or exiled. The same save with
/// enough mana goes on.
#[test]
fn issue1556_an_old_save_with_an_unpayable_craft_stops_unpaid() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        put(
            &mut state,
            actor.opponent(),
            "Mycosynth Lattice",
            Zone::Battlefield,
        );
        let first = land_on_its_last_counter(&mut state, actor, "Gemstone Mine");
        state.players[actor.index()].lands_played_this_turn = 0;
        let second = land_on_its_last_counter(&mut state, actor, "Gemstone Mine");
        let net = put(&mut state, actor, "Braided Net", Zone::Battlefield);
        // The craft costs {1}{U}. With one mana floating, either Mine can be
        // exiled while the other pays.
        state.players[actor.index()].mana_pool[U.pool_index()] = 1;
        from_priority(state, actor, |game, _| {
            assert!(offered(game, net, 1));
            act(game, Action::ActivateAbility(net, 1));
            let menu = next(game);
            assert!(matches!(
                menu,
                Decision::ChooseCostTargets { ref candidates, .. }
                    if *candidates == [first, second]
            ));
            for chosen in [None, Some(first), Some(second)] {
                let mut saved = game.clone();
                let binding = chosen.map(|object| mtg_kernel::effect::EffectObjectBinding {
                    object,
                    expected_zone: Zone::Battlefield,
                    expected_zone_change_count: saved.objects.get(object).zone_change_count,
                });
                let pending = saved.engine.pending_activation.as_mut().unwrap();
                assert!(pending.object_cost_chosen.is_empty());
                pending.object_cost_chosen.extend(binding);

                let mut loaded = reload_mana_game(&saved);
                if chosen.is_none() {
                    assert_eq!(next(&mut loaded), menu);
                    act(&mut loaded, Action::ChooseCostTarget(first));
                }
                let (material, payer) = if chosen == Some(second) {
                    (second, first)
                } else {
                    (first, second)
                };
                assert!(matches!(
                    next(&mut loaded),
                    Decision::CastSpellOrPass { player, .. } if player == actor
                ));
                assert_eq!(loaded.stack.last().unwrap().source, net);
                assert_eq!(loaded.objects.get(material).zone, Zone::Exile);
                assert_eq!(loaded.objects.get(payer).zone, Zone::Graveyard);

                // The old game got here without the floating mana.
                saved.players[actor.index()].mana_pool = [0; 6];
                let mut loaded = reload_mana_game(&saved);
                let start = loaded.engine.event_history.len();
                assert_eq!(
                    engine::advance_until_decision(&mut loaded),
                    Decision::Halted {
                        mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
                        source: net,
                    }
                );
                assert_eq!(loaded.engine.event_history.len(), start);
                for permanent in [first, second, net] {
                    let live = loaded.objects.get(permanent);
                    assert_eq!((live.zone, live.tapped), (Zone::Battlefield, false));
                }
            }
        });
    }
}

#[test]
fn issue1556_a_saved_net_answer_is_refused_before_anything_is_exiled() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let mine = land_on_its_last_counter(&mut state, actor, "Gemstone Mine");
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        let net = put(&mut state, actor, "Braided Net", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Mycosynth Lattice",
            Zone::Battlefield,
        );
        act(&mut state, Action::ActivateManaAbility(island));
        assert!(offered(&mut state, net, 1));
        act(&mut state, Action::ActivateAbility(net, 1));
        // The old driver offered both lands before paying for craft.
        assert!(state
            .engine
            .pending_activation
            .as_ref()
            .unwrap()
            .object_cost_chosen
            .is_empty());
        let mut loaded = reload_mana_game(&state);
        let error = engine::step(&mut loaded, Action::ChooseCostTarget(island)).unwrap_err();
        assert!(error.contains("advance the driver first"), "{error}");
        assert_eq!(loaded, state, "refusal must not pay any part of the cost");
        assert!(matches!(
            next(&mut loaded),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(loaded.objects.get(mine).zone, Zone::Graveyard);
        for card in [island, net] {
            assert_eq!(loaded.objects.get(card).zone, Zone::Exile);
        }
    }
}
