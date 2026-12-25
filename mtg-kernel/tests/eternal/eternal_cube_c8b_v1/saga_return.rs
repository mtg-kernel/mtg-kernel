//! What the last chapter of Fable of the Mirror-Breaker, The Modern Age and The
//! Legend of Roku returns if the Saga is a copy or a token (#1652): "Exile this Saga, then
//! return it to the battlefield transformed under your control."

use super::*;

const FABLE: &str = "Fable of the Mirror-Breaker";
const AGE: &str = "The Modern Age";

fn main_phase(actor: PlayerId) -> GameState {
    let mut state = plains();
    state.active_player = actor;
    state.priority_player = actor;
    state
}

fn in_play(state: &GameState, object: ObjectId) -> bool {
    let mut seats = state.players.iter();
    seats.any(|seat| seat.battlefield.contains(&object))
}

/// Every permanent is an artifact, and any mana pays for any color.
fn lattice(state: &mut GameState, player: PlayerId) {
    put(state, player, "Mycosynth Lattice", Zone::Battlefield);
}

/// Dack Fayden's -2 gives `actor` control of the opponent's `artifact`.
fn steal_with_dack(state: &mut GameState, actor: PlayerId, artifact: ObjectId) {
    let dack = put(state, actor, "Dack Fayden", Zone::Hand);
    pool(state, actor, &[ManaColor::U, ManaColor::R], 1);
    cast(state, dack, &[]);
    settled(state);
    activate(state, dack, 1, &[Target::Object(artifact)]);
    settled(state);
    let live = state.objects.get(artifact);
    assert_eq!((live.owner, live.controller), (actor.opponent(), actor));
}

/// Plays on from here twice: as it is, and saved and loaded first.
fn replay(mut live: GameState, play: impl Fn(&mut GameState)) {
    let saved = serde_json::to_vec(&live).unwrap();
    let mut loaded: GameState = serde_json::from_slice(&saved).unwrap();
    assert_eq!(live, loaded);
    for state in [&mut live, &mut loaded] {
        play(state);
    }
    assert_eq!(live, loaded);
}

fn check_stays_exiled(state: &GameState, card: ObjectId, name: &str) {
    let live = state.objects.get(card);
    assert_eq!(live.card_def, id(name));
    assert_eq!((live.zone, live.v4.face_index), (Zone::Exile, 0));
    assert!(state.exile.contains(&card));
    assert!(!in_play(state, card));
}

/// Karn's +1 makes a noncreature `artifact` a creature until his controller's
/// next turn, whatever it becomes a copy of.
fn animate_with_karn(state: &mut GameState, actor: PlayerId, artifact: ObjectId) {
    let karn = put(state, actor, "Karn, the Great Creator", Zone::Hand);
    pool(state, actor, &[], 4);
    cast(state, karn, &[]);
    settled(state);
    activate(state, karn, 0, &[Target::Object(artifact)]);
    settled(state);
    assert!(engine::object_has_type(state, artifact, CardType::Creature));
}

/// Plays on until only the last chapter of `saga` is on the stack.
fn until_last_chapter(state: &mut GameState, actor: PlayerId, saga: ObjectId) {
    pass_until(state, |state| {
        state.active_player == actor
            && state.step == Step::Main1
            && state.objects.get(saga).counters.lore == 3
            && state.stack.len() == 1
            && state.stack[0].source == saga
    });
    assert!(in_play(state, saga));
}

/// Phyrexian Metamorph enters as a copy of the opponent's `saga`, which
/// Mycosynth Lattice makes an artifact. Resolves the copy's first chapter.
fn metamorph_as_saga(state: &mut GameState, actor: PlayerId, saga: &str) -> ObjectId {
    lattice(state, actor.opponent());
    let model = put(state, actor.opponent(), saga, Zone::Battlefield);
    let metamorph = put(state, actor, "Phyrexian Metamorph", Zone::Hand);
    pool(state, actor, &[ManaColor::U], 3);
    cast(state, metamorph, &[]);
    settle_choosing(state, model);
    let live = state.objects.get(metamorph);
    assert_eq!(live.zone, Zone::Battlefield);
    assert_eq!((live.card_def, live.counters.lore), (id(saga), 1));
    metamorph
}

/// The copy's last chapter exiles Metamorph, which has one face. The game
/// goes on without it.
fn check_metamorph_stays_exiled(actor: PlayerId, saga: &str) {
    let mut state = main_phase(actor);
    let metamorph = metamorph_as_saga(&mut state, actor, saga);
    until_last_chapter(&mut state, actor, metamorph);
    replay(state, |state| {
        settle_first(state);
        check_stays_exiled(state, metamorph, "Phyrexian Metamorph");
        let entries = state.exile.iter().filter(|&&card| card == metamorph);
        assert_eq!(entries.count(), 1);
        to_next_main(state, actor.opponent());
        check_stays_exiled(state, metamorph, "Phyrexian Metamorph");
    });
}

#[test]
fn issue1652_metamorph_as_a_copy_of_a_saga_stays_in_exile() {
    for actor in [P0, P1] {
        for saga in [FABLE, AGE] {
            check_metamorph_stays_exiled(actor, saga);
        }
    }
}

/// The Legend of Roku has the same last chapter.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1652_popular_metamorph_as_a_copy_of_roku_stays_in_exile() {
    for actor in [P0, P1] {
        check_metamorph_stays_exiled(actor, "The Legend of Roku");
    }
}

/// Karn makes the Saga a creature, so Springheart Nantuko can make a token
/// that is a copy of it. The Saga itself then dies. How soon the token reaches
/// its last chapter doesn't matter here.
#[test]
fn issue1652_a_token_copy_of_a_saga_does_not_return() {
    for actor in [P0, P1] {
        for name in [FABLE, AGE] {
            let mut state = main_phase(actor);
            lattice(&mut state, actor.opponent());
            let saga = put(&mut state, actor, name, Zone::Battlefield);
            animate_with_karn(&mut state, actor, saga);
            let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::G], 1);
            cast_mode(&mut state, nantuko, 1, &[Target::Object(saga)]);
            settled(&mut state);

            pool(&mut state, actor, &[ManaColor::G], 1);
            let forest = put(&mut state, actor, "Forest", Zone::Hand);
            next(&mut state);
            act(&mut state, Action::PlayLand(forest));
            settle_option(&mut state, 0);
            let mut copies = named(&state, actor, name);
            copies.retain(|&object| object != saga);
            assert_eq!(copies.len(), 1);
            let token = copies[0];
            assert!(state.objects.get(token).v4.is_token);

            let terminate = put(&mut state, actor, "Terminate", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::B, ManaColor::R], 0);
            cast(&mut state, terminate, &[Target::Object(saga)]);
            settled(&mut state);
            assert_eq!(zone(&state, saga), Zone::Graveyard);

            until_last_chapter(&mut state, actor, token);
            replay(state, |state| {
                settle_first(state);
                assert!(!in_play(state, token));
                assert!(!state.exile.contains(&token));
                to_next_main(state, actor.opponent());
                assert!(!in_play(state, token));
            });
        }
    }
}

/// Unlike a crafted card, a Saga returns under the control of the player
/// whose ability it was, not its owner's.
#[test]
fn issue1652_a_stolen_saga_returns_to_the_player_who_controlled_it() {
    for actor in [P0, P1] {
        for (name, back) in [(FABLE, "Reflection of Kiki-Jiki"), (AGE, "Vector Glider")] {
            let owner = actor.opponent();
            let mut state = main_phase(actor);
            lattice(&mut state, owner);
            let saga = put(&mut state, owner, name, Zone::Battlefield);
            steal_with_dack(&mut state, actor, saga);
            until_last_chapter(&mut state, actor, saga);
            replay(state, |state| {
                settle_first(state);
                let live = state.objects.get(saga);
                assert_eq!((live.zone, live.v4.face_index), (Zone::Battlefield, 1));
                assert_eq!((live.owner, live.controller), (owner, actor));
                assert_eq!(engine::effective_name(state, saga), back);
                assert!(state.players[actor.index()].battlefield.contains(&saga));
                assert!(!state.exile.contains(&saga));
            });
        }
    }
}
