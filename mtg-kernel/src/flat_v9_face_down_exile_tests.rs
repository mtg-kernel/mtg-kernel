//! Issue #1745: cards exiled face down keep their real `arena_id` in the raw
//! observation, which only a trusted adapter may read
//! (`docs/contracts/AGENT_BRIDGE_V1.md`). These tests play the same game
//! twice. The two games differ only in which hidden card was exiled. The
//! other player's FlatV9 tensors and human prompt must be equal.
//!
//! The starting zones and the mana are synthetic. Every cast, choice, special
//! action and priority pass uses the Cube engine-windows session.

use super::*;
use crate::human_bo3_v1::{HumanDecisionProjectorV1, HumanDecisionV1};

const ELVES: &str = "Llanowar Elves";
const BEHOLD: &str = "Behold the Multiverse";

/// What a player gets at a decision: the SHA-256 of all FlatV9 tensors, and
/// the human view with its menu.
#[derive(Debug, PartialEq)]
struct Seen {
    tensors: String,
    prompt: HumanDecisionV1,
}

fn seen(game: &FastActorSessionV1) -> Seen {
    let (tensor, pairs) = encode_v1(game).unwrap_or_else(|refusal| panic!("{refusal:?}"));
    let d = decision_v1(game);
    Seen {
        tensors: tensor_digest_v1(&tensor, &pairs),
        prompt: HumanDecisionProjectorV1::new_v4(d.acting_player)
            .project_current(game, d)
            .unwrap(),
    }
}

fn reloaded(game: &FastActorSessionV1) -> FastActorSessionV1 {
    let bytes = serde_json::to_vec(game.game_state()).unwrap();
    imported_session_v1(game, serde_json::from_slice(&bytes).unwrap(), &[])
}

/// The numbers of the exiled cards in the raw observation.
fn raw_exile(game: &FastActorSessionV1) -> Vec<u32> {
    let _scope = crate::flat_policy_v6::v9_scope_v1();
    let raw = game
        .flat_policy_observation_raw_v4(decision_v1(game))
        .unwrap();
    let exile = &raw.projection.surface.exile;
    exile.iter().map(|card| card.stable.arena_id).collect()
}

fn live_menu(game: &FastActorSessionV1) -> Vec<ActionSemanticV1> {
    game.diagnostic_current_action_semantics().unwrap()
}

fn answer(game: &mut FastActorSessionV1, index: usize) {
    let d = decision_v1(game);
    game.step(d.episode_id, d.step, u32::try_from(index).unwrap())
        .unwrap();
}

#[track_caller]
fn take(game: &mut FastActorSessionV1, pick: impl Fn(&ActionSemanticV1) -> bool) {
    let menu = live_menu(game);
    match menu.iter().position(pick) {
        Some(index) => answer(game, index),
        None => panic!("the row is not in the live menu {menu:#?}"),
    }
}

/// Passes priority until `ready` accepts the acting player and the menu.
#[track_caller]
fn pass_until(
    game: &mut FastActorSessionV1,
    ready: impl Fn(PlayerId, &[ActionSemanticV1]) -> bool,
) {
    for _ in 0..8 {
        let actor = player_of_v1(decision_v1(game).acting_player);
        if ready(actor, &live_menu(game)) {
            return;
        }
        take(game, is_pass_v1);
    }
    panic!("the decision never came");
}

/// Resolves the stack. A choice takes the first card of `wanted` that it
/// offers, else its first row.
#[track_caller]
fn settle(game: &mut FastActorSessionV1, wanted: &[ObjectId]) {
    for _ in 0..32 {
        let menu = live_menu(game);
        let pass = menu.iter().position(is_pass_v1);
        let state = game.game_state();
        if pass.is_some()
            && state.stack.is_empty()
            && state.engine.pending_effect.is_none()
            && state.engine.pending_triggers.is_empty()
        {
            return;
        }
        let index = wanted
            .iter()
            .find_map(|&card| menu.iter().position(object_target_v1(card)))
            .or(pass)
            .unwrap_or(0);
        answer(game, index);
    }
    panic!("the stack did not settle");
}

/// `exiled` holds, for each game, a card that only this game exiled. The raw
/// observations of `observer` show the difference. What `observer` gets does
/// not, before and after a reload.
#[track_caller]
fn assert_twins(
    mut games: [FastActorSessionV1; 2],
    observer: PlayerId,
    exiled: [Option<ObjectId>; 2],
) {
    for game in &mut games {
        pass_until(game, |actor, _| actor == observer);
    }
    let raw = games.each_ref().map(raw_exile);
    assert_eq!(raw[0].len(), raw[1].len());
    for (world, card) in exiled.into_iter().enumerate() {
        if let Some(card) = card {
            assert!(raw[world].contains(&card.0));
            assert!(!raw[1 - world].contains(&card.0));
        }
    }
    let live = games.each_ref().map(seen);
    assert_eq!(live[0], live[1]);
    let loaded = games.each_ref().map(|game| seen(&reloaded(game)));
    assert_eq!(loaded, live);
}

fn assert_opponent_knows(game: &FastActorSessionV1, owner: PlayerId, card: ObjectId) {
    let state = game.game_state();
    assert_eq!(state.objects.get(card).zone, Zone::Hand);
    let known = state.known_hand_cards(owner.opponent(), owner);
    assert!(known.iter().any(|row| row.object == card));
}

/// The play from the issue. Everyone sees Snap return Llanowar Elves to
/// `owner`'s hand. Brainstorm then puts back two Islands, or (`returned`) the
/// Elves and one Island. Memory Jar exiles both hands face down, and `owner`
/// draws the two cards again.
fn jar(owner: PlayerId, by_name: bool, returned: bool) -> (FastActorSessionV1, ObjectId) {
    let mut state = cube_ready_v1(owner);
    if by_name {
        state.enable_hand_knowledge_by_name_v2();
    }
    let elves = put(&mut state, owner, ELVES, Zone::Battlefield);
    let jar = put(&mut state, owner, "Memory Jar", Zone::Battlefield);
    let islands = [(); 2].map(|()| put(&mut state, owner, "Island", Zone::Hand));
    let snap = put(&mut state, owner, "Snap", Zone::Hand);
    let brainstorm = put(&mut state, owner, "Brainstorm", Zone::Hand);
    add_mana_v1(&mut state, owner, &[(ManaColor::U, 3)]);
    let mut game = cube_session_v1(state);

    take(&mut game, cast_v1(snap));
    take(&mut game, object_target_v1(elves));
    settle(&mut game, &[]);
    assert_opponent_knows(&game, owner, elves);

    take(&mut game, cast_v1(brainstorm));
    let back = [if returned { elves } else { islands[1] }, islands[0]];
    settle(&mut game, &back);
    for card in back {
        assert_eq!(game.game_state().objects.get(card).zone, Zone::Library);
    }

    take(&mut game, activate_v1(jar, None));
    settle(&mut game, &[]);
    let zone = if returned { Zone::Hand } else { Zone::Exile };
    assert_eq!(game.game_state().objects.get(elves).zone, zone);
    (game, elves)
}

#[test]
fn issue1745_memory_jar_hides_which_known_card_was_exiled() {
    for owner in SEATS {
        for by_name in [false, true] {
            let [(kept, elves), (returned, _)] =
                [false, true].map(|returned| jar(owner, by_name, returned));
            assert_twins([kept, returned], owner.opponent(), [Some(elves), None]);
        }
    }
}

#[test]
fn issue1745_the_owner_still_sees_their_own_exiled_cards() {
    for owner in SEATS {
        for (returned, expected) in [(false, 1), (true, 0)] {
            let (game, _) = jar(owner, true, returned);
            let seat = decision_v1(&game).acting_player;
            assert_eq!(player_of_v1(seat), owner);
            for game in [&game, &reloaded(&game)] {
                let known = seen(game).prompt.state.known_face_down_cards;
                assert!(known.iter().all(|card| card.object.owner == seat));
                let elves = known.iter().filter(|card| card.name == ELVES).count();
                assert_eq!(elves, expected, "returned: {returned}");
            }
        }
    }
}

/// Everyone sees Remand return the first of `owner`'s two copies of Behold
/// the Multiverse to their hand. Then `owner` foretells one of the two.
///
/// Only the by-name hand rule ends the opponent's knowledge of the cards that
/// stay in that hand. The older rule keeps it, which
/// `foretelling_ends_every_known_hand_row_only_by_name` tests.
fn foretold(owner: PlayerId, second: bool) -> (FastActorSessionV1, ObjectId) {
    let opponent = owner.opponent();
    let mut state = cube_ready_v1(owner);
    state.enable_hand_knowledge_by_name_v2();
    let copies = [(); 2].map(|()| put(&mut state, owner, BEHOLD, Zone::Hand));
    let remand = put(&mut state, opponent, "Remand", Zone::Hand);
    // Four for the spell and two to foretell.
    add_mana_v1(&mut state, owner, &[(ManaColor::U, 6)]);
    add_mana_v1(&mut state, opponent, &[(ManaColor::U, 2)]);
    let mut game = cube_session_v1(state);

    take(&mut game, cast_v1(copies[0]));
    pass_until(&mut game, |_, menu| menu.iter().any(cast_v1(remand)));
    take(&mut game, cast_v1(remand));
    take(&mut game, object_target_v1(copies[0]));
    settle(&mut game, &[]);
    assert_opponent_knows(&game, owner, copies[0]);

    let card = copies[usize::from(second)];
    take(&mut game, activate_v1(card, Some(0)));
    assert_eq!(game.game_state().exile, [card]);
    (game, card)
}

#[test]
fn issue1745_foretell_hides_which_copy_was_exiled() {
    for owner in SEATS {
        let [(first, a), (second, b)] = [false, true].map(|second| foretold(owner, second));
        assert_twins([first, second], owner.opponent(), [Some(a), Some(b)]);
    }
}
