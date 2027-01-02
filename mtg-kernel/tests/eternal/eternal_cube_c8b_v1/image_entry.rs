//! Which creatures Phantasmal Image may copy if other cards enter with it
//! (#1675). The choice is made before Image enters (614.12a), so only a
//! creature that was on the battlefield before all of them is on the list.

use super::*;

const IMAGE: &str = "Phantasmal Image";
const DEMON: &str = "Griselbrand";
const ELVES: &str = "Llanowar Elves";
const STRIX: &str = "Baleful Strix";
const DRESS_DOWN: &str = "Dress Down";
const SEAL: &str = "Seal of Cleansing";
const SERVO: &str = "Servo Token";

fn in_play(state: &GameState, object: ObjectId) -> bool {
    zone(state, object) == Zone::Battlefield
}

/// Elves for the first seat and Strix for the second.
fn both_have_a_creature(state: &mut GameState) {
    put(state, P0, ELVES, Zone::Battlefield);
    put(state, P1, STRIX, Zone::Battlefield);
}

/// `caster` casts Show and Tell. Each player puts in the only card in their
/// hand, `cards[seat]`.
fn show_and_tell(state: &mut GameState, caster: PlayerId, cards: [ObjectId; 2]) {
    let show = put(state, caster, "Show and Tell", Zone::Hand);
    pool(state, caster, &[ManaColor::U], 2);
    cast(state, show, &[]);
    for seat in [caster, caster.opponent()] {
        let card = Target::Object(cards[seat.index()]);
        match settle(state) {
            Some(Decision::ChooseEffectTargets {
                player,
                legal_targets,
                ..
            }) => {
                assert_eq!(player, seat);
                assert_eq!(legal_targets, vec![card]);
            }
            other => panic!("expected the card from hand, got {other:?}"),
        }
        act(state, Action::ChooseEffectTarget(card));
    }
}

/// `caster`'s Show and Tell puts in `image_owner`'s Image and the other
/// player's `other` card. Returns both.
fn image_with(
    state: &mut GameState,
    caster: PlayerId,
    image_owner: PlayerId,
    other: &str,
) -> (ObjectId, ObjectId) {
    let image = put(state, image_owner, IMAGE, Zone::Hand);
    let other = put(state, image_owner.opponent(), other, Zone::Hand);
    let mut cards = [other; 2];
    cards[image_owner.index()] = image;
    show_and_tell(state, caster, cards);
    (image, other)
}

/// Casts Image from hand and stops as it enters.
fn cast_image(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let image = put(state, actor, IMAGE, Zone::Hand);
    pool(state, actor, &[ManaColor::U], 1);
    cast(state, image, &[]);
    run_until(state, |state| in_play(state, image), |_, _| None);
    image
}

/// What `image` may copy now, in the order of the options. Each option is
/// taken in its own copy of the game. The first one always copies nothing.
fn offered(state: &mut GameState, image: ObjectId) -> Vec<&'static str> {
    let count = match next(state) {
        Decision::ChooseEffectOption {
            player,
            source,
            option_count,
        } => {
            assert_eq!(source, image);
            assert_eq!(player, state.objects.get(image).controller);
            option_count
        }
        other => panic!("expected what Image copies, got {other:?}"),
    };
    let mut names = (0..count).map(|option| {
        let mut taken = state.clone();
        act(&mut taken, Action::ChooseEffectOption(option));
        CARD_DEFS[taken.objects.get(image).card_def as usize].name
    });
    assert_eq!(names.next(), Some(IMAGE));
    names.collect()
}

fn reloaded(state: &GameState) -> GameState {
    let loaded: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(loaded.state_hash(), state.state_hash());
    loaded
}

/// `list` is what `image` may copy, in this game and in the same game after
/// it was saved and loaded. In both it then copies `answer`.
fn copy_one_of(state: &mut GameState, image: ObjectId, list: &[&str], answer: &str) {
    let mut loaded = reloaded(state);
    let option = list.iter().position(|&name| name == answer).unwrap() + 1;
    for game in [&mut *state, &mut loaded] {
        assert_eq!(offered(game, image), list);
        act(game, Action::ChooseEffectOption(option as u16));
        check_copy(game, image, answer);
    }
    assert_eq!(loaded.state_hash(), state.state_hash());
}

fn check_copy(state: &GameState, image: ObjectId, model: &str) {
    assert!(in_play(state, image));
    assert_eq!(state.objects.get(image).card_def, id(model));
}

/// Nothing asks what `image` copies. It is a 0/0 and dies.
fn check_dies_without_a_choice(state: &mut GameState, image: ObjectId) {
    let mut loaded = reloaded(state);
    for game in [&mut *state, &mut loaded] {
        settled(game);
        assert_eq!(zone(game, image), Zone::Graveyard);
        assert_eq!(game.objects.get(image).card_def, id(IMAGE));
    }
    assert_eq!(loaded.state_hash(), state.state_hash());
}

/// Each player as the caster, with each player's Image.
const SEATS: [(PlayerId, PlayerId); 4] = [(P0, P0), (P0, P1), (P1, P0), (P1, P1)];

#[test]
fn issue1675_show_and_tell_image_copies_only_a_creature_that_was_there() {
    for (caster, image_owner) in SEATS {
        let mut state = main_phase_of(caster);
        both_have_a_creature(&mut state);
        let (image, demon) = image_with(&mut state, caster, image_owner, DEMON);
        copy_one_of(&mut state, image, &[ELVES, STRIX], ELVES);
        settled(&mut state);
        check_copy(&state, image, ELVES);
        assert!(has_subtype(&state, image, Subtype::Illusion));
        assert!(in_play(&state, demon));
    }
}

#[test]
fn issue1675_show_and_tell_image_with_only_the_other_new_creature_dies() {
    for (caster, image_owner) in SEATS {
        let mut state = main_phase_of(caster);
        let (image, demon) = image_with(&mut state, caster, image_owner, DEMON);
        check_dies_without_a_choice(&mut state, image);
        assert!(in_play(&state, demon));
    }
}

/// Each graveyard has one creature card, so Exhume doesn't ask which.
fn exhume_image_and_demon(state: &mut GameState, caster: PlayerId, image_owner: PlayerId) {
    let exhume = put(state, caster, "Exhume", Zone::Hand);
    let image = put(state, image_owner, IMAGE, Zone::Graveyard);
    let demon = put(state, image_owner.opponent(), DEMON, Zone::Graveyard);
    pool(state, caster, &[ManaColor::B], 1);
    let creature_was_there = !state.players[0].battlefield.is_empty();
    cast(state, exhume, &[]);
    if creature_was_there {
        run_until(state, |state| in_play(state, image), |_, _| None);
        copy_one_of(state, image, &[ELVES, STRIX], STRIX);
        settled(state);
        check_copy(state, image, STRIX);
    } else {
        check_dies_without_a_choice(state, image);
    }
    assert!(in_play(state, demon));
}

#[test]
fn issue1675_exhume_image_copies_only_a_creature_that_was_there() {
    for (caster, image_owner) in SEATS {
        let mut state = main_phase_of(caster);
        exhume_image_and_demon(&mut state, caster, image_owner);
        let mut state = main_phase_of(caster);
        both_have_a_creature(&mut state);
        exhume_image_and_demon(&mut state, caster, image_owner);
    }
}

/// Neither Image is on the other's list, also after the first one has become
/// a copy.
#[test]
fn issue1675_two_images_that_enter_together_do_not_copy_each_other() {
    for caster in [P0, P1] {
        let mut state = main_phase_of(caster);
        both_have_a_creature(&mut state);
        let images = [P0, P1].map(|seat| put(&mut state, seat, IMAGE, Zone::Hand));
        show_and_tell(&mut state, caster, images);
        let models = [STRIX, ELVES];
        for seat in [caster, caster.opponent()].map(|seat| seat.index()) {
            copy_one_of(&mut state, images[seat], &[ELVES, STRIX], models[seat]);
        }
        settled(&mut state);
        check_copy(&state, images[0], STRIX);
        check_copy(&state, images[1], ELVES);
    }
}

/// Opalescence makes the Seal a creature. If it enters with Image, the Seal
/// wasn't a creature yet when the choice was made.
#[test]
fn issue1675_image_does_not_copy_what_becomes_a_creature_as_it_enters() {
    for (caster, image_owner) in SEATS {
        let mut state = main_phase_of(caster);
        both_have_a_creature(&mut state);
        let seal = put(&mut state, caster, SEAL, Zone::Battlefield);
        let (image, _) = image_with(&mut state, caster, image_owner, "Opalescence");
        next(&mut state);
        assert!(has_type(&state, seal, CardType::Creature));
        copy_one_of(&mut state, image, &[ELVES, STRIX], ELVES);
    }
}

/// If Opalescence was there first, the Seal was a creature and can be copied.
#[test]
fn issue1675_image_still_copies_what_was_a_creature_before() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        put(&mut state, actor, SEAL, Zone::Battlefield);
        let opalescence = put(&mut state, actor, "Opalescence", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::W; 2], 2);
        cast(&mut state, opalescence, &[]);
        settled(&mut state);
        let image = cast_image(&mut state, actor);
        copy_one_of(&mut state, image, &[SEAL], SEAL);
    }
}

/// Nothing changes with a land as the other card, or for a creature that
/// came in earlier in the same turn.
#[test]
fn issue1675_image_still_copies_a_creature_that_came_first() {
    for (caster, image_owner) in SEATS {
        let mut state = main_phase_of(caster);
        both_have_a_creature(&mut state);
        let (image, _) = image_with(&mut state, caster, image_owner, "Island");
        copy_one_of(&mut state, image, &[ELVES, STRIX], STRIX);
    }
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let elves = put(&mut state, actor, ELVES, Zone::Hand);
        pool(&mut state, actor, &[ManaColor::G], 0);
        cast(&mut state, elves, &[]);
        settled(&mut state);
        let image = cast_image(&mut state, actor);
        copy_one_of(&mut state, image, &[ELVES], ELVES);
    }
}

/// A token and then Image, each in its own event, with nothing asked in
/// between. They don't enter together, so Image may copy the token.
#[test]
fn issue1675_image_still_copies_a_token_from_the_event_before() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let image = put(&mut state, actor, IMAGE, Zone::Hand);
        event::propose_and_commit(&mut state, ProposedEvent::create_token(id(SERVO), actor));
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(image, Zone::Battlefield),
        );
        copy_one_of(&mut state, image, &[SERVO], SERVO);
    }
}

/// A Dress Down that enters with Image isn't there yet when the choice is
/// made, so Image still copies.
#[test]
fn issue1675_image_still_copies_as_dress_down_enters_with_it() {
    for (caster, image_owner) in SEATS {
        let mut state = main_phase_of(caster);
        both_have_a_creature(&mut state);
        let (image, dress_down) = image_with(&mut state, caster, image_owner, DRESS_DOWN);
        copy_one_of(&mut state, image, &[ELVES, STRIX], ELVES);
        settled(&mut state);
        check_copy(&state, image, ELVES);
        assert!(in_play(&state, dress_down));
    }
}

/// Under a Dress Down that was there first, Image has no ability to copy
/// with, whatever enters with it.
#[test]
fn issue1675_image_copies_nothing_under_an_earlier_dress_down() {
    for (caster, image_owner) in SEATS {
        let mut state = main_phase_of(caster);
        both_have_a_creature(&mut state);
        let dress_down = put(&mut state, caster, DRESS_DOWN, Zone::Hand);
        pool(&mut state, caster, &[ManaColor::U], 1);
        cast(&mut state, dress_down, &[]);
        settled(&mut state);
        // Dress Down drew a card, which Show and Tell would offer too.
        let drawn = state.players[caster.index()].hand[0];
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(drawn, Zone::Graveyard),
        );
        let (image, demon) = image_with(&mut state, caster, image_owner, DEMON);
        check_dies_without_a_choice(&mut state, image);
        assert!(in_play(&state, demon));
    }
}

/// Only a game with that question open and a shorter list saves the list.
#[test]
fn issue1675_only_an_open_question_with_a_shorter_list_is_saved() {
    let saves_a_list = |state: &GameState| {
        serde_json::to_string(state)
            .unwrap()
            .contains("image_offers_v1")
    };
    for (caster, image_owner) in SEATS {
        for (other, saved) in [(DEMON, true), ("Island", false)] {
            let mut state = main_phase_of(caster);
            both_have_a_creature(&mut state);
            let (image, _) = image_with(&mut state, caster, image_owner, other);
            next(&mut state);
            assert_eq!(saves_a_list(&state), saved, "{other}");
            act(&mut state, Action::ChooseEffectOption(1));
            check_copy(&state, image, ELVES);
            assert!(!saves_a_list(&state), "{other}");
        }
    }
}
