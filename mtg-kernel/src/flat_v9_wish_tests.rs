//! FlatV9 wish cards (`flat_policy_v6/wish_cards_v1.rs`): an option of an
//! outside-the-game choice shows its chooser the card it takes, and nothing
//! else changes.
//!
//! The starting zones, mana and sideboards are synthetic. Every cast,
//! activation, priority pass and answer goes through the engine.

use super::*;
use crate::eternal_outside_game_v1::set_outside_the_game;

const KARN: &str = "Karn, the Great Creator";

fn card_v1(name: &str) -> u16 {
    crate::card_def::card_id_by_name(name).unwrap_or_else(|| panic!("no card {name}"))
}

/// Gives `actor` the cards `mine` outside the game and the opponent
/// `theirs`.
fn outside_v1(state: &mut GameState, actor: PlayerId, mine: &[&str], theirs: &[&str]) {
    let mut lists = [Vec::new(), Vec::new()];
    for (seat, names) in [(actor, mine), (actor.opponent(), theirs)] {
        lists[seat.index()] = names.iter().map(|name| card_v1(name)).collect();
    }
    set_outside_the_game(state, lists);
}

/// Karn enters, and its minus two resolves to its first choice. `outside` is
/// each player's list, the actor's first, or None for a game without cards
/// outside the game.
fn karn_v1(
    actor: PlayerId,
    name: &str,
    outside: Option<[&[&str]; 2]>,
    exiled: &[&str],
) -> (RunV1, ObjectId) {
    let mut state = cube_ready_v1(actor);
    if let Some([mine, theirs]) = outside {
        outside_v1(&mut state, actor, mine, theirs);
    }
    let karn = put(&mut state, actor, KARN, Zone::Hand);
    for card in exiled {
        put(&mut state, actor, card, Zone::Exile);
    }
    add_mana_v1(&mut state, actor, &[(ManaColor::C, 4)]);
    let mut run = RunV1::cube(label_v1(name, actor), actor, state);
    run.take("cast Karn", cast_v1(karn));
    run.pass_until("Karn's abilities", |menu| {
        menu.iter().any(activate_v1(karn, Some(1)))
    });
    minus_two_v1(&mut run, karn);
    (run, karn)
}

/// Karn's minus two resolves to its first choice.
fn minus_two_v1(run: &mut RunV1, karn: ObjectId) {
    run.take("Karn's minus two", activate_v1(karn, Some(1)));
    run.pass_until("the wish", |menu| effect_source_v1(menu) == Some(karn));
}

/// `actor` casts `spell`, which resolves to its first choice.
fn spell_v1(
    actor: PlayerId,
    name: &str,
    spell: &str,
    color: ManaColor,
    mine: &[&str],
) -> (RunV1, ObjectId) {
    let mut state = cube_ready_v1(actor);
    outside_v1(&mut state, actor, mine, &[]);
    let card = put(&mut state, actor, spell, Zone::Hand);
    add_mana_v1(&mut state, actor, &[(color, 1), (ManaColor::C, 1)]);
    let mut run = RunV1::cube(label_v1(name, actor), actor, state);
    run.take("cast the spell", cast_v1(card));
    run.pass_until("the spell's choice", |menu| {
        effect_source_v1(menu) == Some(card)
    });
    (run, card)
}

/// A choice of cards outside the game, and the card that each option takes,
/// in menu order.
struct WishV1 {
    label: String,
    session: FastActorSessionV1,
    cards: Vec<Option<u16>>,
}

/// `leading` options without a card, then `names` in card id order.
fn options_v1(leading: usize, names: &[&str]) -> Vec<Option<u16>> {
    let mut cards: Vec<u16> = names.iter().map(|name| card_v1(name)).collect();
    cards.sort_unstable();
    std::iter::repeat_n(None, leading)
        .chain(cards.into_iter().map(Some))
        .collect()
}

fn position_v1(cards: &[Option<u16>], name: &str) -> usize {
    cards
        .iter()
        .position(|card| *card == Some(card_v1(name)))
        .unwrap_or_else(|| panic!("{name} is not offered"))
}

const ARTIFACTS: [&str; 3] = ["Sol Ring", "Mana Vault", "Manifold Key"];

/// Every kind of choice of cards outside the game for `actor`.
fn wishes_v1(actor: PlayerId) -> Vec<WishV1> {
    let wish = |run: &RunV1, name: &str, cards: Vec<Option<u16>>| {
        assert_eq!(run.menu().len(), cards.len(), "{name}: {}", run.text());
        WishV1 {
            label: label_v1(name, actor),
            session: run.session.clone(),
            cards,
        }
    };
    let mut all = Vec::new();

    // Nothing to exile: option 0 only declines. The instant, the second Sol
    // Ring and the opponent's artifact add no option.
    let mine = [
        "Sol Ring",
        "Mana Vault",
        "Manifold Key",
        "Sol Ring",
        "Lightning Bolt",
    ];
    let lists: [&[&str]; 2] = [&mine, &["Mox Diamond"]];
    let (run, _) = karn_v1(actor, "wish-karn", Some(lists), &[]);
    all.push(wish(&run, "wish-karn", options_v1(1, &ARTIFACTS)));

    // With an artifact in exile, option 0 leads to the exile choice. That
    // Sol Ring is a real object with the number of an offered card.
    let lists: [&[&str]; 2] = [&ARTIFACTS, &[]];
    let (run, _) = karn_v1(actor, "wish-karn-exile", Some(lists), &["Sol Ring"]);
    all.push(wish(&run, "wish-karn-exile", options_v1(1, &ARTIFACTS)));

    let mine = ["Gamble", "Echo of Eons", "Lightning Bolt"];
    let (run, _) = spell_v1(actor, "wish-burning", "Burning Wish", ManaColor::R, &mine);
    let sorceries = options_v1(1, &["Gamble", "Echo of Eons"]);
    all.push(wish(&run, "wish-burning", sorceries));

    // Learn declines, discards a card to draw one, or takes the Lesson.
    let mine = ["Boomerang Basics", "Lightning Bolt"];
    let class = "First Day of Class";
    let (run, _) = spell_v1(actor, "wish-learn", class, ManaColor::R, &mine);
    let lessons = options_v1(2, &["Boomerang Basics"]);
    all.push(wish(&run, "wish-learn", lessons));

    // Extrapolate's first card, its second, and the opponent's choice.
    let mine = ["Lightning Bolt", "Counterspell", "Gamble", "Gamble"];
    let spell = "Extrapolate the Impossible";
    let (mut run, extrapolate) = spell_v1(actor, "wish-extrapolate", spell, ManaColor::B, &mine);
    let first = options_v1(1, &["Lightning Bolt", "Counterspell", "Gamble"]);
    all.push(wish(&run, "wish-extrapolate-first", first.clone()));
    run.answer(position_v1(&first, "Gamble"));
    assert_eq!(effect_source_v1(&run.menu()), Some(extrapolate));
    let second = options_v1(0, &["Lightning Bolt", "Counterspell"]);
    all.push(wish(&run, "wish-extrapolate-second", second.clone()));
    run.answer(position_v1(&second, "Counterspell"));
    assert_eq!(effect_source_v1(&run.menu()), Some(extrapolate));
    let chooser = player_of_v1(decision_v1(&run.session).acting_player);
    assert_eq!(chooser, actor.opponent());
    let last = options_v1(0, &["Counterspell", "Gamble"]);
    all.push(wish(&run, "wish-extrapolate-last", last));
    all
}

/// The digest of the live decision, or its refusal.
fn outcome_v1(session: &FastActorSessionV1) -> String {
    match encode_v1(session) {
        Ok((tensor, pairs)) => tensor_digest_v1(&tensor, &pairs),
        Err(refusal) => format!("{refusal:?}"),
    }
}

/// `actor`'s Vampiric Tutor searches the library `library`, in a game with
/// cards outside the game.
fn tutor_v1(actor: PlayerId, library: &[&str]) -> (RunV1, ObjectId) {
    let mut state = ready_state_for(actor);
    outside_v1(&mut state, actor, &["Sol Ring", "Gamble"], &["Mana Vault"]);
    for name in library {
        put(&mut state, actor, name, Zone::Library);
    }
    let tutor = put(&mut state, actor, "Vampiric Tutor", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::B, 1)]);
    crate::flat_v9_history_v1::enable_v1(&mut state);
    let mut run = RunV1::new(label_v1("wish-tutor", actor), actor, state);
    run.take("cast Vampiric Tutor", cast_v1(tutor));
    run.pass_until("the search", |menu| effect_source_v1(menu) == Some(tutor));
    (run, tutor)
}

/// Decisions that wish cards leave alone, each with its digest: the choices
/// of cards outside the game as they are while their cards are hidden, a
/// library search, Doomsday, a copy entry's options, a color menu, and
/// Karn's exile choice in a game without cards outside the game.
fn unchanged_v1(actor: PlayerId) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = wishes_v1(actor)
        .into_iter()
        .map(|wish| (wish.label, hidden_v1(|| outcome_v1(&wish.session))))
        .collect();
    let (tutor, _) = tutor_v1(actor, &["Manifold Key", "Sol Ring", "Mana Vault"]);
    all.push((tutor.label.clone(), outcome_v1(&tutor.session)));
    let [first, third] = doomsday_v1(actor);
    all.push((label_v1("doomsday-first", actor), outcome_v1(&first)));
    all.push((label_v1("doomsday-third", actor), outcome_v1(&third)));
    let (exile, _) = karn_v1(actor, "karn-exile", None, &["Sol Ring", "Mana Vault"]);
    all.push((exile.label.clone(), outcome_v1(&exile.session)));
    for run in [
        cr::reanimate_option_v1(actor, "Painter's Servant"),
        cr::reanimate_option_v1(actor, "Mox Diamond"),
        flash_painter_v1(actor, true),
    ] {
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
        all.push((run.label.clone(), run.digest()));
    }
    all
}

/// Runs `run` with the cards hidden, which gives the rows of the commit
/// before wish cards.
fn hidden_v1<T>(run: impl FnOnce() -> T) -> T {
    run()
}

/// The digests of `unchanged_v1` on the commit before wish cards.
const BASE_DIGESTS_V1: &[(&str, &str)] = &[];

#[test]
fn vintage_wish_other_decisions_keep_their_base_tensors() {
    let digests: Vec<_> = SEATS.into_iter().flat_map(unchanged_v1).collect();
    let table: String = digests
        .iter()
        .map(|(label, digest)| format!("    (\"{label}\", \"{digest}\"),\n"))
        .collect();
    let base: Vec<_> = BASE_DIGESTS_V1
        .iter()
        .map(|(label, digest)| ((*label).to_owned(), (*digest).to_owned()))
        .collect();
    assert!(digests == base, "the digests are now\n{table}");
}
