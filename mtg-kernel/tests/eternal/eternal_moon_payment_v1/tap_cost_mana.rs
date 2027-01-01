//! A cost that taps creatures only offers those that the mana for the same
//! spell can do without (#1555). A creature tapped for mana is no longer an
//! untapped creature, so it can't do both. Trinisphere asks for three mana.

use super::*;

/// Puts `count` cards named `name` onto the battlefield.
fn put_all(state: &mut GameState, player: PlayerId, name: &str, count: usize) -> Vec<ObjectId> {
    (0..count)
        .map(|_| put(state, player, name, Zone::Battlefield))
        .collect()
}

/// The player must choose from exactly `menu`, and every other permanent is
/// refused without changing the game.
fn check_menu(
    game: &mut GameState,
    actor: PlayerId,
    spell: ObjectId,
    remaining: u8,
    menu: &[ObjectId],
) {
    assert_eq!(
        next(game),
        Decision::ChooseCostTargets {
            player: actor,
            source: spell,
            cost_kind: engine::CostKind::TapPermanents,
            remaining,
            candidates: menu.to_vec(),
        }
    );
    let others = game
        .players
        .iter()
        .flat_map(|seat| seat.battlefield.iter())
        .copied()
        .filter(|object| !menu.contains(object))
        .collect::<Vec<_>>();
    for other in others {
        reject_tap(game, Action::ChooseCostTarget(other));
    }
}

/// Chooses `pick`, also in a copy saved and loaded at the menu.
fn choose(game: &mut GameState, pick: ObjectId) {
    let mut loaded = reload_mana_game(game);
    for branch in [&mut *game, &mut loaded] {
        act(branch, Action::ChooseCostTarget(pick));
        next(branch);
    }
    assert_eq!(*game, loaded);
}

/// `spell` was cast by tapping `picks` in that order, after `due` other
/// permanents were each tapped for one mana.
fn check_paid(
    game: &mut GameState,
    actor: PlayerId,
    spell: ObjectId,
    start: usize,
    picks: &[ObjectId],
    due: usize,
) {
    assert!(matches!(
        next(game),
        Decision::CastSpellOrPass { player, .. } if player == actor
    ));
    assert_eq!(game.stack.last().unwrap().source, spell);
    assert_eq!(game.objects.get(spell).zone, Zone::Stack);
    assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
    let mut taps = Vec::new();
    let mut made = 0;
    for event in payment_events(game, start) {
        match event {
            CommittedEvent::Tap { object } => taps.push(object),
            CommittedEvent::ManaAdded { player, colors } => {
                assert_eq!(player, actor);
                made += colors.len();
            }
            _ => unreachable!("only taps and mana are listed"),
        }
    }
    assert_eq!(made, due);
    assert_eq!(taps.len(), due + picks.len());
    let (payers, tapped) = taps.split_at(due);
    assert!(payers.iter().all(|payer| !picks.contains(payer)));
    assert_eq!(tapped, picks);
}

/// Casts `spell`, whose other cost taps one creature of `menu`, with each of
/// them in turn. Then `resolve` checks the result.
fn cast_with_each(
    state: &GameState,
    actor: PlayerId,
    spell: ObjectId,
    menu: &[ObjectId],
    due: usize,
    resolve: impl Fn(&mut GameState),
) {
    for &pick in menu {
        from_priority(state.clone(), actor, |game, start| {
            assert!(castable(game, spell));
            act(game, Action::CastSpell(spell));
            // With four mana Rally's printed cost can be paid instead.
            if let Decision::ChooseCastMode { options, .. } = next(game) {
                assert!(options.contains(&engine::CastMode::Alternative));
                act(game, Action::ChooseCastMode(engine::CastMode::Alternative));
            }
            // A single choice is not asked for.
            if menu.len() > 1 {
                check_menu(game, actor, spell, 1, menu);
                choose(game, pick);
            }
            check_paid(game, actor, spell, start, &[pick], due);
            resolve(game);
        });
    }
}

/// Ramosian Rally in hand, Plains, a Llanowar Elves and `others` creatures
/// that make no mana.
fn rally_board(
    actor: PlayerId,
    plains: usize,
    others: usize,
) -> (GameState, ObjectId, Vec<ObjectId>) {
    let mut state = game(actor);
    let rally = put(&mut state, actor, "Ramosian Rally", Zone::Hand);
    put_all(&mut state, actor, "Plains", plains);
    let mut creatures = put_all(&mut state, actor, "Llanowar Elves", 1);
    creatures.extend(put_all(&mut state, actor, "Myr Enforcer", others));
    (state, rally, creatures)
}

fn rally_resolves(actor: PlayerId, rally: ObjectId, elves: ObjectId) -> impl Fn(&mut GameState) {
    move |game| {
        settled(game);
        assert_eq!(game.objects.get(rally).zone, Zone::Graveyard);
        assert!(!game.players[actor.index()].hand.contains(&rally));
        assert_eq!(engine::effective_power(game, elves), 2);
    }
}

#[test]
fn issue1555_rally_taps_no_creature_whose_mana_it_needs() {
    for actor in [P0, P1] {
        // With one Enforcer there is nothing to choose.
        for enforcers in [1, 2] {
            let (mut state, rally, creatures) = rally_board(actor, 2, enforcers);
            put_all(&mut state, actor.opponent(), "Trinisphere", 1);
            let elves = creatures[0];
            cast_with_each(
                &state,
                actor,
                rally,
                &creatures[1..],
                3,
                rally_resolves(actor, rally, elves),
            );
        }
    }
}

#[test]
fn issue1555_with_a_third_plains_rally_can_tap_either_creature() {
    for actor in [P0, P1] {
        let (mut state, rally, creatures) = rally_board(actor, 3, 1);
        put_all(&mut state, actor.opponent(), "Trinisphere", 1);
        let elves = creatures[0];
        cast_with_each(
            &state,
            actor,
            rally,
            &creatures,
            3,
            rally_resolves(actor, rally, elves),
        );
    }
}

/// With no Trinisphere Rally costs no mana, so any creature will do.
#[test]
fn issue1555_rally_without_a_tax_can_tap_any_creature() {
    for actor in [P0, P1] {
        let (state, rally, creatures) = rally_board(actor, 1, 2);
        let elves = creatures[0];
        cast_with_each(
            &state,
            actor,
            rally,
            &creatures,
            0,
            rally_resolves(actor, rally, elves),
        );
    }
}

/// Katilda, Dawnhart Prime is a Human. It gives itself and the Inspector
/// a mana ability. All of these creatures are white. The Hawks make no mana.
fn white_creatures(state: &mut GameState, actor: PlayerId, hawks: usize) -> Vec<ObjectId> {
    let mut creatures = put_all(state, actor, "Katilda, Dawnhart Prime", 1);
    creatures.extend(put_all(state, actor, "Thraben Inspector", 1));
    creatures.extend(put_all(state, actor, "Squadron Hawk", hawks));
    creatures
}

/// The flashback cost of Prismatic Strands taps a white creature.
#[test]
fn issue1555_strands_taps_no_creature_whose_mana_it_needs() {
    for actor in [P0, P1] {
        // One Plains and both Humans make the three mana. With a second
        // Plains one of the Humans can be tapped instead.
        for (plains, first) in [(1, 2), (2, 0)] {
            let mut state = game(actor);
            put_all(&mut state, actor.opponent(), "Trinisphere", 1);
            put_all(&mut state, actor, "Plains", plains);
            let creatures = white_creatures(&mut state, actor, 2);
            let strands = put(&mut state, actor, "Prismatic Strands", Zone::Graveyard);
            cast_with_each(&state, actor, strands, &creatures[first..], 3, |_| {});
        }
    }
}

/// The flashback of Battle Screech, which taps three white creatures.
struct Screech {
    actor: PlayerId,
    screech: ObjectId,
    start: usize,
    /// Two that make mana, then three that don't.
    creatures: Vec<ObjectId>,
    /// How many of those two the mana can do without.
    spare: usize,
    due: usize,
}

impl Screech {
    /// Tries every way to go on from `chosen`. Each one must be payable.
    fn finish(&self, game: &mut GameState, chosen: &[ObjectId]) {
        let makers = &self.creatures[..2];
        let used = chosen.iter().filter(|pick| makers.contains(pick)).count();
        let menu = self
            .creatures
            .iter()
            .copied()
            .filter(|creature| !chosen.contains(creature))
            .filter(|creature| used < self.spare || !makers.contains(creature))
            .collect::<Vec<_>>();
        let remaining = 3 - chosen.len();
        if remaining > 1 || (remaining == 1 && menu.len() > 1) {
            let left = u8::try_from(remaining).unwrap();
            check_menu(game, self.actor, self.screech, left, &menu);
            for &pick in &menu {
                let mut branch = game.clone();
                choose(&mut branch, pick);
                self.finish(&mut branch, &[chosen, &[pick]].concat());
            }
            return;
        }
        // The last pick is not asked for if there is only one.
        let mut picks = chosen.to_vec();
        if remaining > 0 {
            picks.extend(menu);
        }
        assert_eq!(picks.len(), 3);
        check_paid(game, self.actor, self.screech, self.start, &picks, self.due);
        let before = game.players[self.actor.index()].battlefield.len();
        settled(game);
        assert_eq!(game.objects.get(self.screech).zone, Zone::Exile);
        assert_eq!(
            game.players[self.actor.index()].battlefield.len(),
            before + 2,
            "two Birds"
        );
    }
}

fn check_every_screech(plains: usize, taxed: bool, spare: usize) {
    for actor in [P0, P1] {
        let mut state = game(actor);
        if taxed {
            put_all(&mut state, actor.opponent(), "Trinisphere", 1);
        }
        put_all(&mut state, actor, "Plains", plains);
        let creatures = white_creatures(&mut state, actor, 3);
        let screech = put(&mut state, actor, "Battle Screech", Zone::Graveyard);
        from_priority(state, actor, |game, start| {
            assert!(castable(game, screech));
            act(game, Action::CastSpell(screech));
            let cast = Screech {
                actor,
                screech,
                start,
                creatures: creatures.clone(),
                spare,
                due: if taxed { 3 } else { 0 },
            };
            cast.finish(game, &[]);
        });
    }
}

#[test]
fn issue1555_every_screech_choice_leaves_a_way_to_finish() {
    // Both Humans must make mana, so only the three Hawks can be tapped.
    check_every_screech(1, true, 0);
    // Either Human can be tapped, but not both.
    check_every_screech(2, true, 1);
}

#[test]
fn issue1555_screech_can_tap_any_three_if_the_mana_allows_it() {
    check_every_screech(3, true, 2);
    check_every_screech(0, false, 2);
}

/// The player picks the three creatures one by one, and they are tapped in
/// that order. That stays so if only three can be tapped.
#[test]
fn issue1555_the_player_still_orders_the_only_three_that_can_be_tapped() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        put_all(&mut state, actor.opponent(), "Trinisphere", 1);
        put_all(&mut state, actor, "Plains", 1);
        let creatures = white_creatures(&mut state, actor, 3);
        let screech = put(&mut state, actor, "Battle Screech", Zone::Graveyard);
        let (a, b, c) = (creatures[2], creatures[3], creatures[4]);
        for order in [[c, b, a], [b, a, c], [a, c, b]] {
            from_priority(state.clone(), actor, |game, start| {
                act(game, Action::CastSpell(screech));
                for (index, pick) in order.into_iter().enumerate() {
                    match next(game) {
                        Decision::ChooseCostTargets { candidates, .. } => {
                            assert!(candidates.contains(&pick));
                            choose(game, pick);
                        }
                        // The last one may not be asked for.
                        other => assert_eq!(index, 2, "{other:?}"),
                    }
                }
                check_paid(game, actor, screech, start, &order, 3);
                settled(game);
                assert_eq!(game.objects.get(screech).zone, Zone::Exile);
            });
        }
    }
}

/// Before #1555 the menu offered every white creature. So a game may have been
/// saved after the player chose one whose mana the cast needs. It still loads,
/// and the cast is undone as it was then.
#[test]
fn issue1555_an_old_save_that_taps_a_needed_creature_undoes_the_cast() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        put_all(&mut state, actor.opponent(), "Trinisphere", 1);
        // The Plains and both Humans must make the three mana.
        put_all(&mut state, actor, "Plains", 1);
        let creatures = white_creatures(&mut state, actor, 4);
        let screech = put(&mut state, actor, "Battle Screech", Zone::Graveyard);
        let (humans, hawks) = creatures.split_at(2);
        from_priority(state, actor, |game, _| {
            act(game, Action::CastSpell(screech));
            let menu = next(game);
            assert!(matches!(
                menu,
                Decision::ChooseCostTargets { remaining: 3, .. }
            ));
            // Saved at the second pick, then at the third.
            for chosen in [
                vec![humans[0]],
                vec![humans[1]],
                vec![humans[0], humans[1]],
                vec![humans[0], hawks[0]],
                vec![hawks[0], humans[1]],
            ] {
                let mut saved = game.clone();
                let pending = saved.engine.pending_cast.as_mut().unwrap();
                assert!(pending.sacrifice_chosen.is_empty());
                pending.sacrifice_chosen = chosen;
                let mut loaded = reload_mana_game(&saved);
                // The old game asked for the other picks first.
                while let Decision::ChooseCostTargets { candidates, .. } = next(&mut loaded) {
                    act(&mut loaded, Action::ChooseCostTarget(candidates[0]));
                }
                assert!(castable(&mut loaded, screech));
                assert_eq!(loaded.priority_player, actor);
                assert!(loaded.stack.is_empty());
                assert!(loaded.engine.pending_cast.is_none());
                assert_eq!(loaded.objects.get(screech).zone, Zone::Graveyard);
                let seat = &loaded.players[actor.index()];
                assert!(seat.graveyard.contains(&screech));
                assert_eq!(seat.mana_pool, [0; 6]);
                for player in &loaded.players {
                    for &permanent in &player.battlefield {
                        assert!(!loaded.objects.get(permanent).tapped);
                    }
                }
                // The player can cast it again and tap three Hawks this time.
                let start = loaded.engine.event_history.len();
                act(&mut loaded, Action::CastSpell(screech));
                while let Decision::ChooseCostTargets { candidates, .. } = next(&mut loaded) {
                    let hawk = hawks.iter().find(|hawk| candidates.contains(hawk));
                    act(&mut loaded, Action::ChooseCostTarget(*hawk.unwrap()));
                }
                check_paid(&mut loaded, actor, screech, start, &hawks[..3], 3);
                settled(&mut loaded);
                assert_eq!(loaded.objects.get(screech).zone, Zone::Exile);
            }
        });
    }
}

#[test]
fn issue1555_a_saved_rally_answer_is_refused_before_anything_is_tapped() {
    for actor in [P0, P1] {
        let (mut state, rally, creatures) = rally_board(actor, 2, 1);
        put_all(&mut state, actor.opponent(), "Trinisphere", 1);
        act(&mut state, Action::CastSpell(rally));
        // The old driver selected the only mode, then offered both creatures.
        let cast = state.engine.pending_cast.as_mut().unwrap();
        cast.cast_mode = Some(engine::CastMode::Alternative);
        assert!(cast.sacrifice_chosen.is_empty());
        let mut loaded = reload_mana_game(&state);
        let answer = Action::ChooseCostTarget(creatures[1]);
        let error = engine::step(&mut loaded, answer).unwrap_err();
        assert!(error.contains("advance the driver first"), "{error}");
        assert_eq!(loaded, state, "refusal must not pay any part of the cost");
        let start = loaded.engine.event_history.len();
        check_paid(&mut loaded, actor, rally, start, &creatures[1..], 3);
    }
}
