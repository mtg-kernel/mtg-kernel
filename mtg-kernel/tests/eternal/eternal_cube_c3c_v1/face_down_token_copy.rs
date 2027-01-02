//! Reflection of Kiki-Jiki and Blue Sun's Twilight copy a face-down creature (#1672, #1676).
//! The token is a 2/2 without a name, never the hidden card (CR 707.2, 708.2a).

use super::{
    act, activate, cast, first_answer, id, next, pool, power_toughness, put, run_until,
    settle_first, settle_with, settled, zone, P0, P1,
};
use mtg_kernel::card_def::CARD_DEFS;
use mtg_kernel::engine::{self, Action, CastMode, Decision, UnsupportedMechanic};
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameState, Step, Target, Zone};
use serde_json::Value;

const REFLECTION: &str = "Fable of the Mirror-Breaker";
const TWILIGHT: &str = "Blue Sun's Twilight";
/// The public form of a face-down creature. The token is a face-up one.
const FORM: &str = "Face-down creature";

/// How the creature gets face down, and the cards that change places between two games.
const GAMES: [(Build, [&str; 2]); 3] = [
    (manifested, ["Ragavan, Nimble Pilferer", "Island"]),
    (manifested, ["Baleful Strix", "Suplex"]),
    (morphed, ["Exalted Angel", "Bane of the Living"]),
];

/// Who copies, and who controls the face-down creature.
const OWN: [(PlayerId, PlayerId); 2] = [(P0, P0), (P1, P1)];
const ANY: [(PlayerId, PlayerId); 4] = [(P0, P0), (P0, P1), (P1, P0), (P1, P1)];

/// Plays to a main phase of the first player, with a card of the second one face down.
type Build = fn(PlayerId, PlayerId, [&str; 2]) -> Game;

struct Game {
    state: GameState,
    /// The face-down card.
    original: ObjectId,
    /// The card at the bottom of the library.
    other: ObjectId,
}

// ---- The game before the copy ------------------------------------------------------

/// `holder` starts. The first card is on top of their library and the second one at the bottom,
/// so the two cards the other way round make a game that differs only in the hidden card.
fn new_game(holder: PlayerId, [hidden, other]: [&str; 2]) -> Game {
    let plains = [id("Plains"); 20];
    let mut own = plains;
    own[0] = id(hidden);
    own[19] = id(other);
    let [first, second] = if holder == P0 {
        [own, plains]
    } else {
        [plains, own]
    };
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &first,
        &second,
        |card| CARD_DEFS[usize::from(card)].object_name.into(),
        0x1672,
        holder,
    );
    state.step = Step::Main1;
    let library = &state.players[holder.index()].library;
    let (original, other) = (library[0], library[19]);
    Game {
        state,
        original,
        other,
    }
}

/// Abhorrent Oculus manifests the first card in the upkeep of its controller's opponent.
fn manifested(actor: PlayerId, holder: PlayerId, cards: [&str; 2]) -> Game {
    let mut game = new_game(holder, cards);
    let state = &mut game.state;
    for _ in 0..6 {
        put(state, holder, "Plains", Zone::Graveyard);
    }
    let oculus = put(state, holder, "Abhorrent Oculus", Zone::Hand);
    pool(state, holder, &[ManaColor::U], 2);
    cast(state, oculus, &[]);
    settle_first(state);
    reach_main(state, actor, game.original);
    game
}

/// The first card is drawn and cast face down for its morph.
fn morphed(actor: PlayerId, holder: PlayerId, cards: [&str; 2]) -> Game {
    let mut game = new_game(holder, cards);
    let state = &mut game.state;
    event::propose_and_commit(state, ProposedEvent::draw(holder));
    pool(state, holder, &[], 3);
    cast(state, game.original, &[]);
    settle_with(state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        other => first_answer(other),
    });
    reach_main(state, actor, game.original);
    game
}

fn reach_main(state: &mut GameState, actor: PlayerId, original: ObjectId) {
    run_until(
        state,
        |game| {
            game.active_player == actor
                && game.step == Step::Main1
                && zone(game, original) == Zone::Battlefield
        },
        |_, decision| match decision {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(original)) =>
            {
                Some(Action::ChooseEffectTarget(Target::Object(original)))
            }
            _ => None,
        },
    );
    assert!(state.objects.get(original).v4.face_down_v1.is_some());
}

// ---- The copy ----------------------------------------------------------------------

fn reflection(state: &mut GameState, actor: PlayerId, original: ObjectId) {
    let fable = put(state, actor, REFLECTION, Zone::Battlefield);
    event::propose_and_commit(state, ProposedEvent::transform_in_place(fable, 1));
    settled(state);
    pool(state, actor, &[], 1);
    activate(state, fable, 0, &[Target::Object(original)]);
}

fn twilight(state: &mut GameState, actor: PlayerId, original: ObjectId, x: u8) {
    let spell = put(state, actor, TWILIGHT, Zone::Hand);
    pool(state, actor, &[ManaColor::U; 2], x);
    cast(state, spell, &[Target::Object(original)]);
    let choice = next(state);
    // The face-down creature has mana value 0, so the smallest X is 0.
    assert!(
        matches!(choice, Decision::ChooseEffectOption { option_count, .. }
            if option_count == u16::from(x) + 1),
        "{choice:?}"
    );
    act(state, Action::ChooseEffectOption(u16::from(x)));
    next(state);
}

fn twilight_for_five(state: &mut GameState, actor: PlayerId, original: ObjectId) {
    twilight(state, actor, original, 5);
}

/// Casts a planeswalker that doubles the tokens.
fn elspeth(state: &mut GameState, actor: PlayerId) {
    let elspeth = put(state, actor, "Elspeth, Storm Slayer", Zone::Hand);
    pool(state, actor, &[ManaColor::W; 2], 3);
    cast(state, elspeth, &[]);
    settled(state);
}

/// Resolves the stack, unless the game stops. A saved and loaded copy of the game plays along.
fn resolve(state: &mut GameState) -> Decision {
    for _ in 0..50 {
        let decision = engine::advance_until_decision(state);
        let action = match decision {
            Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => Action::Pass,
            Decision::CastSpellOrPass { .. } | Decision::Halted { .. } => return decision,
            choice => first_answer(choice),
        };
        let mut loaded: GameState =
            serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
        act(&mut loaded, action.clone());
        act(state, action);
        assert_eq!(
            engine::advance_until_decision(&mut loaded),
            engine::advance_until_decision(state)
        );
        assert_eq!(loaded.state_hash(), state.state_hash());
    }
    panic!("the stack never emptied");
}

/// The names of all tokens, and the card that stopped the game.
fn outcome(state: &mut GameState) -> (Vec<&'static str>, Option<&'static str>) {
    let decision = resolve(state);
    let name = |object: ObjectId| CARD_DEFS[usize::from(state.objects.get(object).card_def)].name;
    let stopped_by = match decision {
        Decision::Halted {
            mechanic: UnsupportedMechanic::InvalidEffectContinuation,
            source,
        } => Some(name(source)),
        _ => None,
    };
    let tokens = state.objects.iter().filter(|(_, live)| live.v4.is_token);
    (tokens.map(|(token, _)| name(token)).collect(), stopped_by)
}

// ---- Two games that differ only in the hidden card ---------------------------------

impl Game {
    /// The save without the two cards that change places.
    fn save(&self) -> Value {
        let mut save = serde_json::to_value(&self.state).unwrap();
        for card in [self.original, self.other] {
            save["objects"]["items"][card.0 as usize] = Value::Null;
        }
        save
    }
}

/// The places where the two saves differ.
fn differences([left, right]: &[Game; 2]) -> Vec<String> {
    let mut places = Vec::new();
    compare(String::new(), &left.save(), &right.save(), &mut places);
    places
}

fn compare(place: String, left: &Value, right: &Value, places: &mut Vec<String>) {
    match (left, right) {
        _ if left == right => {}
        (Value::Object(left), Value::Object(right)) if left.keys().eq(right.keys()) => {
            for (key, value) in left {
                compare(format!("{place}/{key}"), value, &right[key], places);
            }
        }
        (Value::Array(left), Value::Array(right)) if left.len() == right.len() => {
            for (index, (left, right)) in left.iter().zip(right).enumerate() {
                compare(format!("{place}/{index}"), left, right, places);
            }
        }
        _ => places.push(place),
    }
}

fn assert_nameless(state: &GameState, token: ObjectId) {
    assert!(state.objects.get(token).v4.face_down_v1.is_none());
    assert!(engine::effective_name(state, token).is_empty());
    assert_eq!(engine::object_mana_value(state, token), 0);
    assert_eq!(engine::object_color_mask(state, token), 0);
    assert_eq!(power_toughness(state, token), (2, 2));
}

/// The copy makes `count` nameless tokens in every game, and the save tells no more about the
/// hidden card than before. All games are played first, so a failure shows every seat.
fn makes_nameless_tokens(
    count: usize,
    seats: &[(PlayerId, PlayerId)],
    copy: impl Fn(&mut GameState, PlayerId, ObjectId),
) {
    let mut wrong = Vec::new();
    let mut told = Vec::new();
    for (build, [first, second]) in GAMES {
        for &(actor, holder) in seats {
            let orders = [[first, second], [second, first]];
            let mut games = orders.map(|cards| build(actor, holder, cards));
            let known = differences(&games);
            for (game, [hidden, _]) in games.iter_mut().zip(orders) {
                copy(&mut game.state, actor, game.original);
                let (tokens, stopped_by) = outcome(&mut game.state);
                if tokens != vec![FORM; count] || stopped_by.is_some() {
                    wrong.push(format!(
                        "{actor:?} copies {hidden} of {holder:?}: {tokens:?}, {stopped_by:?}"
                    ));
                }
                for (token, live) in game.state.objects.iter() {
                    if live.v4.is_token {
                        assert_eq!(live.controller, actor);
                        assert_nameless(&game.state, token);
                    }
                }
            }
            let mut places = differences(&games);
            places.retain(|place| !known.contains(place));
            told.extend(places);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(told.is_empty(), "{told:#?}");
}

#[test]
fn reflection_of_kiki_jiki_never_makes_the_hidden_card() {
    makes_nameless_tokens(1, &OWN, reflection);
}

#[test]
fn reflection_of_kiki_jiki_with_a_token_doubler_never_makes_the_hidden_card() {
    makes_nameless_tokens(2, &OWN, |state, actor, original| {
        elspeth(state, actor);
        reflection(state, actor, original);
    });
}

#[test]
fn blue_suns_twilight_never_makes_the_hidden_card() {
    makes_nameless_tokens(1, &ANY, twilight_for_five);

    // With a smaller X there is no token, and the game goes on.
    for (build, cards) in GAMES {
        for (actor, holder) in ANY {
            let mut game = build(actor, holder, cards);
            twilight(&mut game.state, actor, game.original, 4);
            assert_eq!(outcome(&mut game.state), (vec![], None));
            let live = game.state.objects.get(game.original);
            assert_eq!(live.controller, actor);
            assert!(live.v4.face_down_v1.is_some());
        }
    }
}

#[test]
fn blue_suns_twilight_with_a_token_doubler_never_makes_the_hidden_card() {
    makes_nameless_tokens(2, &ANY, |state, actor, original| {
        elspeth(state, actor);
        twilight_for_five(state, actor, original);
    });
}
