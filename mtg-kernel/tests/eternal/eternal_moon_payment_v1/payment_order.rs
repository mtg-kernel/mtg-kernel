//! A source that counts artifacts is tapped before a Treasure leaves in the
//! same payment (#1516).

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

/// Springheart Nantuko on a Wild Mongrel, a Treasure, the permanents `names`,
/// and a fetch land in hand. The Mongrel makes no mana.
fn nantuko_board(
    actor: PlayerId,
    names: &[&str],
) -> (GameState, ObjectId, ObjectId, ObjectId, Vec<ObjectId>) {
    let mut state = game(actor);
    let host = put(&mut state, actor, "Wild Mongrel", Zone::Battlefield);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    pool(&mut state, actor, &[G], 1);
    assert!(castable(&mut state, nantuko));
    act(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next(&mut state),
        Decision::ChooseSpellMode { legal_modes, .. } if legal_modes.contains(&1)
    ));
    act(&mut state, Action::ChooseSpellMode(1));
    assert!(matches!(next(&mut state), Decision::ChooseTargets { .. }));
    act(&mut state, Action::ChooseTarget(Target::Object(host)));
    settled(&mut state);
    assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
    assert_eq!(
        state.objects.get(nantuko).v4.attached_to.unwrap().object,
        host
    );
    // The Treasure comes first, so its place on the battlefield can't be what
    // puts it after the other source.
    let treasure = put(&mut state, actor, "Treasure Token", Zone::Battlefield);
    state.objects.get_mut(treasure).v4.is_token = true;
    let others = names
        .iter()
        .map(|name| put(&mut state, actor, name, Zone::Battlefield))
        .collect();
    let fetch = put(&mut state, actor, "Polluted Delta", Zone::Hand);
    (state, nantuko, treasure, fetch, others)
}

/// Plays the fetch land and pays {1}{G} for the copy of the Mongrel.
fn pay_nantuko(
    game: &mut GameState,
    actor: PlayerId,
    nantuko: ObjectId,
    treasure: ObjectId,
    fetch: ObjectId,
) {
    let mongrels = |game: &GameState| {
        let mongrel = card_id_by_name("Wild Mongrel").unwrap();
        let seat = &game.players[actor.index()];
        seat.battlefield
            .iter()
            .filter(|&&id| game.objects.get(id).card_def == mongrel)
            .count()
    };
    assert_eq!(mongrels(game), 1);
    act(game, Action::PlayLand(fetch));
    answer_choice(game, actor, nantuko, 0);
    assert_eq!(mongrels(game), 2);
    let seat = &game.players[actor.index()];
    assert!(!seat.battlefield.contains(&treasure));
}

/// Puts `growths` Wild Growths on `land`.
fn grow(state: &mut GameState, actor: PlayerId, land: ObjectId, growths: usize) {
    for _ in 0..growths {
        let growth = put(state, actor, "Wild Growth", Zone::Battlefield);
        let link = mtg_kernel::state::ObjectLinkV4 {
            object: land,
            zone_change_count: state.objects.get(land).zone_change_count,
        };
        state.objects.get_mut(growth).v4.attached_to = Some(link);
        state.objects.get_mut(land).attachments.push(growth);
    }
}

/// Lurrus as the companion, which costs {3}, then `treasures` Treasures and
/// the permanents `names`.
fn companion_board(
    actor: PlayerId,
    treasures: usize,
    names: &[&str],
) -> (GameState, ObjectId, Vec<ObjectId>, Vec<ObjectId>) {
    let mut state = game(actor);
    let mut companions = [None; 2];
    companions[actor.index()] = card_id_by_name("Lurrus of the Dream-Den");
    mtg_kernel::eternal_lurrus_v1::add_companions(&mut state, companions);
    let companion = *state.exile.last().unwrap();
    let treasures = (0..treasures)
        .map(|_| {
            let treasure = put(&mut state, actor, "Treasure Token", Zone::Battlefield);
            state.objects.get_mut(treasure).v4.is_token = true;
            treasure
        })
        .collect();
    let others = names
        .iter()
        .map(|name| put(&mut state, actor, name, Zone::Battlefield))
        .collect();
    (state, companion, treasures, others)
}

/// A Gemstone Mine that has used all but the last of its three counters.
fn mine_on_its_last_counter(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let mine = put(state, actor, "Gemstone Mine", Zone::Hand);
    act(state, Action::PlayLand(mine));
    for _ in 0..2 {
        state.objects.get_mut(mine).tapped = false;
        act(state, Action::ActivateManaAbilityChoice(mine, W));
    }
    state.objects.get_mut(mine).tapped = false;
    let left = mtg_kernel::eternal_premodern_p1a_v1::statics::mining_counters(state, mine);
    assert_eq!(left, 1);
    state.players[actor.index()].mana_pool = [0; 6];
    mine
}

/// A copy of the game in which the player used the Treasure by hand.
fn treasure_used_first(game: &GameState, treasure: ObjectId) -> GameState {
    let mut used = game.clone();
    act(&mut used, Action::ActivateManaAbilityChoice(treasure, W));
    next(&mut used);
    used
}

#[test]
fn issue1516_nantuko_taps_academy_before_the_treasure_leaves() {
    for actor in [P0, P1] {
        let (state, nantuko, treasure, fetch, others) = nantuko_board(actor, &["Tolarian Academy"]);
        let academy = others[0];
        from_priority(state, actor, |game, start| {
            // The Treasure is the only artifact.
            assert_eq!(tapped_for(game, academy, U), Some(1));
            let used = treasure_used_first(game, treasure);
            assert_eq!(tapped_for(&used, academy, U), None);

            pay_nantuko(game, actor, nantuko, treasure, fetch);
            assert_eq!(
                payment_events(game, start),
                [
                    CommittedEvent::Tap { object: academy },
                    added(actor, U),
                    CommittedEvent::Tap { object: treasure },
                    added(actor, G),
                ]
            );
            assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
        });
    }
}

/// With a second artifact, Academy makes two blue if it is tapped first and
/// one if it is tapped last. The player keeps the second one.
#[test]
fn issue1516_academy_makes_two_while_the_treasure_is_still_there() {
    for actor in [P0, P1] {
        let (state, nantuko, treasure, fetch, others) =
            nantuko_board(actor, &["Tolarian Academy", "Myr Enforcer"]);
        let academy = others[0];
        from_priority(state, actor, |game, start| {
            assert_eq!(tapped_for(game, academy, U), Some(2));
            let used = treasure_used_first(game, treasure);
            assert_eq!(tapped_for(&used, academy, U), Some(1));

            pay_nantuko(game, actor, nantuko, treasure, fetch);
            let events = payment_events(game, start);
            let taps = events
                .iter()
                .filter(|event| matches!(event, CommittedEvent::Tap { .. }))
                .cloned()
                .collect::<Vec<_>>();
            assert_eq!(
                taps,
                [
                    CommittedEvent::Tap { object: academy },
                    CommittedEvent::Tap { object: treasure },
                ]
            );
            let made = events
                .into_iter()
                .filter_map(|event| match event {
                    CommittedEvent::ManaAdded { colors, .. } => Some(colors),
                    _ => None,
                })
                .flatten()
                .collect::<Vec<_>>();
            assert_eq!(made.len(), 3);
            assert_eq!(made.iter().filter(|&&color| color == U).count(), 2);
            assert_eq!(made.iter().filter(|&&color| color == G).count(), 1);
            assert_eq!(
                game.players[actor.index()].mana_pool,
                [0, 1, 0, 0, 0, 0],
                "the second blue stays"
            );
        });
    }
}

#[test]
fn issue1516_mox_opal_is_tapped_while_the_treasure_is_its_third_artifact() {
    for actor in [P0, P1] {
        let (state, nantuko, treasure, fetch, others) =
            nantuko_board(actor, &["Mox Opal", "Myr Enforcer"]);
        let opal = others[0];
        from_priority(state, actor, |game, start| {
            assert_eq!(tapped_for(game, opal, G), Some(1));
            let used = treasure_used_first(game, treasure);
            assert_eq!(tapped_for(&used, opal, G), None);

            pay_nantuko(game, actor, nantuko, treasure, fetch);
            assert_eq!(
                payment_events(game, start),
                [
                    CommittedEvent::Tap { object: opal },
                    added(actor, G),
                    CommittedEvent::Tap { object: treasure },
                    added(actor, W),
                ]
            );
            assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
        });
    }
}

/// An Island counts nothing, so this payment keeps the order it always had.
#[test]
fn issue1516_a_treasure_still_comes_before_an_island() {
    for actor in [P0, P1] {
        let (state, nantuko, treasure, fetch, others) = nantuko_board(actor, &["Island"]);
        let island = others[0];
        from_priority(state, actor, |game, start| {
            pay_nantuko(game, actor, nantuko, treasure, fetch);
            assert_eq!(
                payment_events(game, start),
                [
                    CommittedEvent::Tap { object: treasure },
                    added(actor, G),
                    CommittedEvent::Tap { object: island },
                    added(actor, U),
                ]
            );
            assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
        });
    }
}

/// Academy needs the Treasure, so both lands come before it. The Island would
/// not have to, but the lands are paid together.
#[test]
fn issue1516_all_lands_come_before_the_treasure_if_one_counts_it() {
    for actor in [P0, P1] {
        let (state, companion, treasures, others) =
            companion_board(actor, 1, &["Island", "Tolarian Academy"]);
        from_priority(state, actor, |game, start| {
            assert!(first_ability_offered(game, companion));
            act(game, Action::ActivateAbility(companion, 0));
            assert_eq!(
                payment_events(game, start),
                [
                    CommittedEvent::Tap { object: others[0] },
                    added(actor, U),
                    CommittedEvent::Tap { object: others[1] },
                    added(actor, U),
                    CommittedEvent::Tap {
                        object: treasures[0]
                    },
                    added(actor, W),
                ]
            );
            assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
            assert_eq!(game.objects.get(companion).zone, Zone::Hand);
        });
    }
}

/// Mox Opal needs both Treasures as its second and third artifact.
#[test]
fn issue1516_mox_opal_is_tapped_before_two_treasures_leave() {
    for actor in [P0, P1] {
        let (state, companion, treasures, others) = companion_board(actor, 2, &["Mox Opal"]);
        from_priority(state, actor, |game, start| {
            let used = treasure_used_first(game, treasures[0]);
            assert_eq!(tapped_for(&used, others[0], W), None);
            assert!(first_ability_offered(game, companion));
            act(game, Action::ActivateAbility(companion, 0));
            let paid = [others[0], treasures[0], treasures[1]];
            assert_eq!(
                payment_events(game, start),
                paid.map(|object| [CommittedEvent::Tap { object }, added(actor, W)])
                    .concat()
            );
            assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
            assert_eq!(game.objects.get(companion).zone, Zone::Hand);
        });
    }
}

/// Academy's Wild Growths fill the pool with green before the Treasure makes
/// one more. One of them pays, and the Treasure's green takes its place.
#[test]
fn issue1516_the_treasure_can_make_a_color_that_is_already_full() {
    for actor in [P0, P1] {
        let (mut state, nantuko, treasure, fetch, others) =
            nantuko_board(actor, &["Tolarian Academy"]);
        let academy = others[0];
        grow(&mut state, actor, academy, 255);
        from_priority(state, actor, |game, start| {
            pay_nantuko(game, actor, nantuko, treasure, fetch);
            assert_eq!(
                payment_events(game, start),
                [
                    CommittedEvent::Tap { object: academy },
                    added(actor, U),
                    CommittedEvent::ManaAdded {
                        player: actor,
                        colors: vec![G; 255],
                    },
                    CommittedEvent::Tap { object: treasure },
                    added(actor, G),
                ]
            );
            assert_eq!(game.players[actor.index()].mana_pool, [0, 0, 0, 0, 255, 0]);
        });
    }
}

/// Turning Flourishing Bloom-Kin face up costs {4}{G}. The Treasure became a
/// creature this turn, and only Mine as a Mountain lets Anger give it haste.
/// So the Treasure has to go before Mine, as it always did, although Academy
/// counts it. The order Academy, Treasure, Mine would be right for both.
#[test]
fn issue1516_a_creature_treasure_is_used_before_mine_takes_its_haste() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let mine = mine_on_its_last_counter(&mut state, actor);
        // Tezzeret's emblem makes the Treasure a creature.
        let tezzeret = cast_from_pool(&mut state, actor, "Tezzeret, Cruel Captain", &[], 3, &[]);
        mtg_kernel::planeswalker_v1::change_loyalty(&mut state, tezzeret, 3);
        act(&mut state, Action::ActivateAbility(tezzeret, 2));
        settled(&mut state);
        assert_eq!(state.objects.get(tezzeret).zone, Zone::Graveyard);
        put(&mut state, actor, "Anger", Zone::Graveyard);
        let academy = put(&mut state, actor, "Tolarian Academy", Zone::Battlefield);
        put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let treasure = put(&mut state, actor, "Treasure Token", Zone::Battlefield);
        state.objects.get_mut(treasure).v4.is_token = true;
        state.objects.get_mut(treasure).summoning_sick = true;
        let kin = put(
            &mut state,
            actor,
            "Flourishing Bloom-Kin",
            Zone::Battlefield,
        );
        state.objects.get_mut(kin).v4.face_down_v1 = Some(mtg_kernel::state::FaceDownV1 {
            disguised: true,
            lookers: 1 << actor.index(),
            hidden_by: None,
            hidden_by_source: None,
        });
        compass_makes_a_mountain(&mut state, actor, mine);
        pass_until(&mut state, |state| state.step == Step::BeginCombat);
        let target = Target::Object(treasure);
        assert!(matches!(
            next(&mut state),
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&target)
        ));
        act(&mut state, Action::ChooseTarget(target));
        settled(&mut state);
        pass_until(&mut state, |state| state.step == Step::Main2);

        from_priority(state, actor, |game, start| {
            // Compass, Enforcer and the Treasure.
            assert_eq!(tapped_for(game, academy, U), Some(3));
            assert_eq!(tapped_for(game, treasure, W), Some(1));
            let mut mine_first = game.clone();
            act(&mut mine_first, Action::ActivateManaAbilityChoice(mine, G));
            next(&mut mine_first);
            reject_tap(&mine_first, Action::ActivateManaAbilityChoice(treasure, W));

            assert!(matches!(
                next(game),
                Decision::CastSpellOrPass { activatable_abilities, .. }
                    if activatable_abilities.contains(&(kin, 255))
            ));
            act(game, Action::ActivateAbility(kin, 255));
            assert!(game.objects.get(kin).v4.face_down_v1.is_none());
            assert_eq!(
                payment_events(game, start),
                [
                    CommittedEvent::Tap { object: treasure },
                    added(actor, W),
                    CommittedEvent::Tap { object: mine },
                    added(actor, G),
                    CommittedEvent::Tap { object: academy },
                    CommittedEvent::ManaAdded {
                        player: actor,
                        colors: vec![U; 3],
                    },
                ]
            );
            assert_eq!(game.objects.get(mine).zone, Zone::Graveyard);
            assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
        });
    }
}
