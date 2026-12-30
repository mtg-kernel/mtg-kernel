//! A removal spell must remember the creature it targeted even after the
//! stolen copy leaves as its owner's Phyrexian Metamorph.

use super::{act, cast, id, life, mana, next, pool, put, settle, settled, zone, CARD_DEFS, P0, P1};
use mtg_kernel::card_def::CardType;
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor::{C, U, W};
use mtg_kernel::state::{CastMethodV4, GameState, StackTargetContractV4, Step, Target, Zone};

fn up_to_one(player: PlayerId, source: ObjectId, cards: &[ObjectId]) -> Decision {
    Decision::ChooseEffectTargets {
        player,
        source,
        selected_count: 0,
        min_targets: 0,
        max_targets: 1,
        legal_targets: cards.iter().copied().map(Target::Object).collect(),
        can_finish: true,
    }
}

fn cast_and_steal(state: &mut GameState, owner: PlayerId, donor: ObjectId) -> ObjectId {
    let thief = owner.opponent();
    let copy = put(state, owner, "Phyrexian Metamorph", Zone::Hand);
    let dominate = put(state, thief, "Dominate", Zone::Hand);
    // Reserve {1}{W} for removal and give the opponent a choice of X = 2 or 3.
    pool(state, owner, &[U, W], 4);
    pool(state, thief, &[U, U], 4);
    cast(state, copy, &[]);
    assert_eq!(settle(state), Some(up_to_one(owner, copy, &[donor])));
    assert_eq!((mana(state, owner, U), mana(state, owner, C)), (0, 1));
    assert_eq!((mana(state, owner, W), life(state, owner)), (1, 20));
    act(state, Action::ChooseEffectTarget(Target::Object(donor)));
    settled(state);
    let host = state.objects.get(copy);
    assert_eq!((host.zone, host.controller), (Zone::Battlefield, owner));
    assert_eq!(host.card_def, id("Wild Mongrel"));
    assert!(engine::object_has_type(state, copy, CardType::Creature));
    assert!(engine::object_has_type(state, copy, CardType::Artifact));
    assert_eq!(engine::object_mana_value(state, copy), 2);
    let generation = host.zone_change_count;

    act(state, Action::Pass);
    cast(state, dominate, &[Target::Object(copy)]);
    assert_eq!(
        next(state),
        Decision::ChooseEffectOption {
            player: thief,
            source: dominate,
            option_count: 2,
        }
    );
    act(state, Action::ChooseEffectOption(0));
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.stack[0].v4.x_value, 2);
    settled(state);
    assert_eq!(zone(state, dominate), Zone::Graveyard);
    assert_eq!((state.step, state.priority_player), (Step::Main1, owner));
    let stolen = state.objects.get(copy);
    assert_eq!((stolen.owner, stolen.controller), (owner, thief));
    assert_eq!(stolen.zone_change_count, generation);
    assert_eq!(stolen.card_def, id("Wild Mongrel"));
    assert!(state.players[thief.index()].battlefield.contains(&copy));
    let [record] = state.eternal_v1.as_ref().unwrap().vintage.copies.as_slice() else {
        panic!("expected one active Metamorph copy");
    };
    assert_eq!(record.host.object, copy);
    assert_eq!(record.host.zone_change_count, generation);
    assert_eq!(record.card_def, id("Phyrexian Metamorph"));
    copy
}

// The first game plays straight through. Keep each earlier reload going
// when a later decision adds another independent JSON checkpoint.
fn checkpoint(games: &mut Vec<GameState>, decision: &Decision) {
    let live = &games[0];
    for game in &games[1..] {
        assert_eq!(game, live);
    }
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(live).unwrap()).unwrap();
    assert_eq!(&restored, live);
    assert_eq!(&next(&mut restored), decision);
    assert_eq!(&restored, live);
    games.push(restored);
}

fn finish(mut games: Vec<GameState>, answer: Action, owner: PlayerId) -> GameState {
    for game in &mut games {
        act(game, answer.clone());
        assert!(matches!(
            next(game),
            Decision::CastSpellOrPass { player, .. } if player == owner
        ));
        assert_eq!((game.active_player, game.step), (owner, Step::Main1));
        assert!(game.stack.is_empty());
        assert!(game.engine.pending_effect.is_none());
        assert!(game.engine.pending_triggers.is_empty());
    }
    let mut games = games.into_iter();
    let live = games.next().unwrap();
    for restored in games {
        assert_eq!(restored, live);
    }
    live
}

pub(crate) fn check(name: &str, destination: Zone) {
    for owner in [P0, P1] {
        let searcher = owner.opponent();
        let library = [
            id("Plateau"),
            id("Plains"),
            id("Lightning Bolt"),
            id("Swamp"),
        ];
        let mut live = GameState::new_from_libraries_with_starting_player_v1(
            &library,
            &library,
            |card| CARD_DEFS[card as usize].object_name.into(),
            0x945,
            owner,
        );
        live.step = Step::Main1;
        let other_library = live.players[owner.index()].library.clone();
        let before = live.players[searcher.index()].library.clone();
        let plains = before[1];
        let swamp = before[3];
        let donor = put(&mut live, owner, "Wild Mongrel", Zone::Battlefield);
        let original = live.objects.get(donor).clone();
        let removal = put(&mut live, owner, name, Zone::Hand);
        let copy = cast_and_steal(&mut live, owner, donor);
        let generation = live.objects.get(copy).zone_change_count;
        let target = StackTargetContractV4::Object {
            object: copy,
            card_def: id("Wild Mongrel"),
            owner,
            controller: searcher,
            zone: Zone::Battlefield,
            zone_change_count: generation,
            spell_copy_origin: None,
        };
        cast(&mut live, removal, &[Target::Object(copy)]);
        assert!(matches!(next(&mut live), Decision::CastSpellOrPass { .. }));
        let [spell] = live.stack.as_slice() else {
            panic!("expected only {name} on the stack");
        };
        assert_eq!((spell.source, spell.controller), (removal, owner));
        assert_eq!(spell.v4.cast_method, Some(CastMethodV4::Normal));
        assert_eq!(spell.targets, [Target::Object(copy)]);
        assert_eq!(spell.v4.target_contracts, [target]);
        let stack_id = spell.v4.stack_item_id;
        let rng = *live.legacy_rng().unwrap();

        let departed = |game: &GameState| {
            let card = game.objects.get(copy);
            assert_eq!(
                (card.zone, card.owner, card.controller),
                (destination, owner, owner)
            );
            assert_eq!(card.card_def, id("Phyrexian Metamorph"));
            assert_eq!(card.zone_change_count, generation + 1);
            assert!(game
                .eternal_v1
                .as_ref()
                .is_none_or(|e| e.vintage.copies.is_empty()));
            assert!(!game.players[searcher.index()].battlefield.contains(&copy));
            if destination == Zone::Exile {
                assert_eq!(game.exile, [copy]);
            } else {
                assert!(game.players[owner.index()].graveyard.contains(&copy));
                assert!(!game.players[searcher.index()].graveyard.contains(&copy));
            }
            assert_eq!(game.objects.get(donor), &original);
            assert_eq!(game.players[owner.index()].battlefield, [donor]);
            assert_eq!(game.players[owner.index()].library, other_library);
        };
        let suspended = |game: &GameState| {
            departed(game);
            assert_eq!(game.players[searcher.index()].library, before);
            assert_eq!(game.legacy_rng(), Some(&rng));
            let pending = game.engine.pending_effect.as_ref().unwrap();
            assert_eq!(pending.resolving_item.v4.stack_item_id, stack_id);
            assert_eq!(pending.resolving_item.v4.target_contracts, [target]);
            assert_eq!(pending.ctx.source, removal);
            assert_eq!(pending.ctx.target_contracts, [target]);
        };
        let first = settle(&mut live).expect("expected a search decision");
        // The dual and the nonland are excluded. Pick the second legal basic.
        let select = up_to_one(searcher, removal, &[plains, swamp]);
        let mut games = vec![live];
        if name == "Winds of Abandon" {
            // Normal Winds requires the search, but the player may find nothing.
            assert_eq!(first, select);
        } else {
            assert_eq!(
                first,
                Decision::ChooseEffectOption {
                    player: searcher,
                    source: removal,
                    option_count: 2,
                }
            );
            suspended(&games[0]);
            checkpoint(&mut games, &first);
            let declined = finish(games.clone(), Action::ChooseEffectOption(0), owner);
            departed(&declined);
            assert_eq!(zone(&declined, removal), Zone::Graveyard);
            assert_eq!(declined.players[searcher.index()].library, before);
            assert!(declined.players[searcher.index()].battlefield.is_empty());
            assert_eq!(declined.legacy_rng(), Some(&rng));
            for game in &mut games {
                act(game, Action::ChooseEffectOption(1));
                assert_eq!(next(game), select);
            }
        }
        suspended(&games[0]);
        checkpoint(&mut games, &select);

        let empty = finish(games.clone(), Action::FinishEffectSelection, owner);
        let found = finish(
            games,
            Action::ChooseEffectTarget(Target::Object(swamp)),
            owner,
        );
        for (game, took_land) in [(&empty, false), (&found, true)] {
            departed(game);
            assert_eq!(zone(game, removal), Zone::Graveyard);
            assert_ne!(
                *game.legacy_rng().unwrap(),
                rng,
                "a search shuffles even when empty"
            );
            let mut expected = before.clone();
            if took_land {
                expected.retain(|&card| card != swamp);
            }
            let mut actual = game.players[searcher.index()].library.clone();
            actual.sort_unstable();
            expected.sort_unstable();
            assert_eq!(actual, expected);
        }
        assert!(empty.players[searcher.index()].battlefield.is_empty());
        assert_eq!(zone(&empty, swamp), Zone::Library);
        let fetched = found.objects.get(swamp);
        assert_eq!(
            (fetched.zone, fetched.controller),
            (Zone::Battlefield, searcher)
        );
        assert!(fetched.tapped);
        assert_eq!(found.players[searcher.index()].battlefield, [swamp]);
    }
}
