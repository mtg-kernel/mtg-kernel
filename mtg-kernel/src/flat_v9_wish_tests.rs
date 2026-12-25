//! FlatV9 wish cards (`flat_policy_v6/wish_cards_v1.rs`): an option of an
//! outside-the-game choice shows its chooser the card it takes, and nothing
//! else changes.
//!
//! The starting zones, mana and sideboards are synthetic. Every cast,
//! activation, priority pass and answer goes through the engine.

use super::*;
use crate::eternal_outside_game_v1::{
    decision_options, outside_game_profile, outside_the_game, set_outside_the_game,
    OutsideGameOptionV1,
};
use crate::flat_policy_v2::{FlatObjectGroupV2, FlatZoneV2};
use crate::flat_policy_v6::with_wish_cards_hidden_v1 as hidden_v1;
use crate::native_flat_tensorizer_v2::{
    NATIVE_FLAT_ACTION_EXPLICIT_FEATURE_DIM_V2, NATIVE_FLAT_ACTION_FEATURE_DIM_V2,
    NATIVE_FLAT_ACTION_HASH_FEATURE_DIM_V2, NATIVE_FLAT_ACTION_REF_FEATURE_DIM_V2,
    NATIVE_FLAT_EDGE_FEATURE_DIM_V2, NATIVE_FLAT_STATE_FEATURE_DIM_V2,
};
use crate::native_flat_tensorizer_v9::V9_OBJECT_FEATURE_DIM_V1;
use crate::native_policy_value_net_v1::v8_inclusion_v1::V8_ACTION_FEATURE_DIM_V1;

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

/// The digests of `unchanged_v1` on the commit before wish cards.
const BASE_DIGESTS_V1: &[(&str, &str)] = &[
    (
        "wish-karn-p0",
        "3934e31c2d517f43925f7d0ab703cb47d311dc333746ac8c037ac23e5db36766",
    ),
    (
        "wish-karn-exile-p0",
        "c9f22d86cdbe1bfc177fee3725c8a6b1ca4ee1e329abe0e992fb080855346e5f",
    ),
    (
        "wish-burning-p0",
        "77109a926c71edf417c7ad923d1675c3afc5b5b115f7bf5b816abc45ff7ef1c8",
    ),
    (
        "wish-learn-p0",
        "cc65ec1e96cec5d8f34b78ce1cdfd3f90e03e2134bc0bd70654dcd6d2ed34ec0",
    ),
    (
        "wish-extrapolate-first-p0",
        "8bf1c209210c384134495f2d99df977eef2632f96ac0bbdb3d466a36cd919fb8",
    ),
    (
        "wish-extrapolate-second-p0",
        "abeaefa923ff33883336bffaa0f95eea2f43ed660809b2c231f36ed4aab48c5b",
    ),
    (
        "wish-extrapolate-last-p0",
        "682f6e4f17422b9a82493a3b8d5a57f1518b7dd7bcf07cd1000acaf884582107",
    ),
    (
        "wish-tutor-p0",
        "a12e739e0e55c1b022bc47108c9f9657d8792d5107fae2f21dbee9ea24b35a8e",
    ),
    (
        "doomsday-first-p0",
        "e4f4c2b261ad3f5d000d830e19a82f7c5b89c8ff5fc7496a89c49d8f12ce1caf",
    ),
    (
        "doomsday-third-p0",
        "10c9b0473184b77b195b8455b6cd7ab83028e24e33a1ca782db38035cc478566",
    ),
    (
        "karn-exile-p0",
        "fe1ba4f3335ab47cdc37428ea972b6ada65c05472579d83e1da5ca14e2ca9925",
    ),
    (
        "cr-c-reanimate-painter-s-servant-p0",
        "eb073b89c61b85992baa93d039a8644e968dd41a031db2446b26cd495430b06f",
    ),
    (
        "cr-c-reanimate-mox-diamond-p0",
        "d34b0b1eb3cdc12c0d91e624d270d1e4a28bb51f6439e452e7da92d9c8b4d1d5",
    ),
    (
        "flash-painter-pay-p0",
        "e02036eeb8b01c124f04bae1f2118b3a870f70b7afcdd90fe25b2d5e53351e97",
    ),
    (
        "wish-karn-p1",
        "3934e31c2d517f43925f7d0ab703cb47d311dc333746ac8c037ac23e5db36766",
    ),
    (
        "wish-karn-exile-p1",
        "c9f22d86cdbe1bfc177fee3725c8a6b1ca4ee1e329abe0e992fb080855346e5f",
    ),
    (
        "wish-burning-p1",
        "77109a926c71edf417c7ad923d1675c3afc5b5b115f7bf5b816abc45ff7ef1c8",
    ),
    (
        "wish-learn-p1",
        "cc65ec1e96cec5d8f34b78ce1cdfd3f90e03e2134bc0bd70654dcd6d2ed34ec0",
    ),
    (
        "wish-extrapolate-first-p1",
        "8bf1c209210c384134495f2d99df977eef2632f96ac0bbdb3d466a36cd919fb8",
    ),
    (
        "wish-extrapolate-second-p1",
        "abeaefa923ff33883336bffaa0f95eea2f43ed660809b2c231f36ed4aab48c5b",
    ),
    (
        "wish-extrapolate-last-p1",
        "682f6e4f17422b9a82493a3b8d5a57f1518b7dd7bcf07cd1000acaf884582107",
    ),
    (
        "wish-tutor-p1",
        "a12e739e0e55c1b022bc47108c9f9657d8792d5107fae2f21dbee9ea24b35a8e",
    ),
    (
        "doomsday-first-p1",
        "e4f4c2b261ad3f5d000d830e19a82f7c5b89c8ff5fc7496a89c49d8f12ce1caf",
    ),
    (
        "doomsday-third-p1",
        "10c9b0473184b77b195b8455b6cd7ab83028e24e33a1ca782db38035cc478566",
    ),
    (
        "karn-exile-p1",
        "fe1ba4f3335ab47cdc37428ea972b6ada65c05472579d83e1da5ca14e2ca9925",
    ),
    (
        "cr-c-reanimate-painter-s-servant-p1",
        "eb073b89c61b85992baa93d039a8644e968dd41a031db2446b26cd495430b06f",
    ),
    (
        "cr-c-reanimate-mox-diamond-p1",
        "d34b0b1eb3cdc12c0d91e624d270d1e4a28bb51f6439e452e7da92d9c8b4d1d5",
    ),
    (
        "flash-painter-pay-p1",
        "e02036eeb8b01c124f04bae1f2118b3a870f70b7afcdd90fe25b2d5e53351e97",
    ),
];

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

// ---- The rows with their cards ------------------------------------------------

/// The reference roles of an action row.
const SOURCE_V1: usize = 0;
const CARD_V1: usize = 2;
const TARGET_V1: usize = 5;

/// The state columns that hash the observation, and the columns of an action
/// row that hash the row.
const STATE_DIGEST_V1: std::ops::Range<usize> = NATIVE_FLAT_STATE_FEATURE_DIM_V2
    - NATIVE_FLAT_ACTION_HASH_FEATURE_DIM_V2
    ..NATIVE_FLAT_STATE_FEATURE_DIM_V2;
const ROW_DIGEST_V1: std::ops::Range<usize> =
    NATIVE_FLAT_ACTION_EXPLICIT_FEATURE_DIM_V2..NATIVE_FLAT_ACTION_FEATURE_DIM_V2;

/// Each action row's references: role, card token and node.
fn refs_v1(tensor: &NativeFlatDecisionTensorV2) -> Vec<Vec<(usize, i64, usize)>> {
    let mut rows = vec![Vec::new(); tensor.action_features.len() / V8_ACTION_FEATURE_DIM_V1];
    for (index, features) in tensor
        .action_ref_features
        .chunks_exact(NATIVE_FLAT_ACTION_REF_FEATURE_DIM_V2)
        .enumerate()
    {
        let role = features[..10].iter().position(|&bit| bit == 1.0).unwrap();
        let row = usize::try_from(tensor.action_ref_action_indices[index]).unwrap();
        let node = usize::try_from(tensor.action_ref_node_indices[index]).unwrap();
        rows[row].push((role, tensor.action_ref_card_ids[index], node));
    }
    rows
}

/// The card that each row of a choice shows, in menu order. The card's node
/// must hold the same card.
fn shown_v1(tensor: &NativeFlatDecisionTensorV2) -> Vec<Option<u16>> {
    refs_v1(tensor)
        .into_iter()
        .map(|refs| match refs.as_slice() {
            [(SOURCE_V1, ..)] => None,
            [(SOURCE_V1, ..), (CARD_V1, token, node)] => {
                assert_eq!(tensor.object_card_ids[*node], *token);
                Some(u16::try_from(*token - 1).unwrap())
            }
            other => panic!("unexpected references {other:?}"),
        })
        .collect()
}

fn answer_v1(session: &mut FastActorSessionV1, index: usize) {
    let d = decision_v1(session);
    session
        .step(d.episode_id, d.step, u32::try_from(index).unwrap())
        .unwrap();
}

/// How often `card` is in `owner`'s hand and outside the game.
fn counts_v1(state: &GameState, owner: PlayerId, card: u16) -> [usize; 2] {
    let hand = state.players[owner.index()]
        .hand
        .iter()
        .filter(|&&object| state.objects.get(object).card_def == card)
        .count();
    let outside = outside_the_game(state, owner)
        .iter()
        .filter(|&&other| other == card)
        .count();
    [hand, outside]
}

/// Whether the engine now treats `card` as the answer just given: it moved
/// to its owner's hand, or Extrapolate holds on to it.
fn took_v1(before: &GameState, session: &FastActorSessionV1, owner: PlayerId, card: u16) -> bool {
    let state = session.game_state();
    let next = SEATS
        .into_iter()
        .find_map(|seat| decision_options(state, seat.into()));
    match next.as_deref() {
        Some(options @ [OutsideGameOptionV1::RevealPair { .. }, ..]) => options.iter().all(
            |option| matches!(option, OutsideGameOptionV1::RevealPair { card_defs } if card_defs.contains(&card)),
        ),
        Some(options) => options.contains(&OutsideGameOptionV1::Card { card_def: card }),
        None => {
            let [hand, outside] = counts_v1(before, owner, card);
            counts_v1(state, owner, card) == [hand + 1, outside - 1]
        }
    }
}

/// Every option of `actor`'s `wish` shows the card it takes, and an option
/// without a card shows none and takes none.
fn assert_options_take_what_they_show_v1(wish: &WishV1, actor: PlayerId) {
    let label = &wish.label;
    let (tensor, _) = encode_v1(&wish.session).unwrap();
    assert_eq!(shown_v1(&tensor), wish.cards, "{label}");
    let before = wish.session.game_state();
    for (index, card) in wish.cards.iter().enumerate() {
        let mut session = wish.session.clone();
        answer_v1(&mut session, index);
        match card {
            Some(card) => assert!(
                took_v1(before, &session, actor, *card),
                "{label}: option {index} does not take the card it shows"
            ),
            None => assert_eq!(
                outside_the_game(session.game_state(), actor),
                outside_the_game(before, actor),
                "{label}: option {index} takes a card it does not show"
            ),
        }
    }
}

#[test]
fn vintage_wish_options_show_the_cards_they_take() {
    for actor in SEATS {
        for wish in wishes_v1(actor) {
            assert_options_take_what_they_show_v1(&wish, actor);
        }
    }
}

/// Karn's next minus two shows the list as it is by then: a card that was
/// taken is gone, unless its owner has another copy.
#[test]
fn vintage_wish_next_wish_shows_the_shorter_list() {
    let mine = ["Sol Ring", "Mana Vault", "Manifold Key", "Sol Ring"];
    for actor in SEATS {
        for (taken, left) in [
            ("Mana Vault", &["Sol Ring", "Manifold Key"][..]),
            ("Sol Ring", &ARTIFACTS[..]),
        ] {
            let (mut run, karn) = karn_v1(actor, "wish-twice", Some([&mine, &[]]), &[]);
            run.answer(position_v1(&options_v1(1, &ARTIFACTS), taken));
            for _ in 0..200 {
                let menu = run.menu();
                if menu.iter().any(activate_v1(karn, Some(1))) {
                    break;
                }
                run.answer(menu.iter().position(is_pass_v1).unwrap_or(0));
            }
            minus_two_v1(&mut run, karn);
            let (tensor, _) = encode_v1(&run.session).unwrap();
            assert_eq!(shown_v1(&tensor), options_v1(1, left), "{}", run.text());
            assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
        }
    }
}

// ---- What the cards change ----------------------------------------------------

/// The live decision's tensors with both kinds of digest columns zero.
fn bare_v1(session: &FastActorSessionV1) -> (NativeFlatDecisionTensorV2, Vec<i64>) {
    let mut owned = OwnedV1::default();
    let decision = session
        .encode_current_flat_scoring_decision_owned_v9(
            decision_v1(session),
            &mut FlatDecisionEncoderV4::default(),
            &mut owned.buffers(),
        )
        .unwrap();
    let mut tensorizer = NativeFlatTensorizerV9::default();
    tensorizer.set_state_digest_v1(false);
    tensorizer.set_action_digest_v1(false);
    let (mut tensor, mut pairs) = (NativeFlatDecisionTensorV2::default(), Vec::new());
    let view = FlatScoringDecisionViewV9 {
        v4: owned.view(&decision.v4),
        columns: &decision.columns,
    };
    tensorizer.fill(view, &mut tensor, &mut pairs).unwrap();
    (tensor, pairs)
}

/// `tensor` without the nodes that Card references name, the edges at those
/// nodes and the Card references themselves; and how many of each it had.
fn without_cards_v1(
    tensor: &NativeFlatDecisionTensorV2,
) -> (NativeFlatDecisionTensorV2, [usize; 3]) {
    let cards: std::collections::BTreeSet<usize> = refs_v1(tensor)
        .into_iter()
        .flatten()
        .filter(|(role, ..)| *role == CARD_V1)
        .map(|(_, _, node)| node)
        .collect();
    let mut rest = NativeFlatDecisionTensorV2 {
        state: tensor.state.clone(),
        action_features: tensor.action_features.clone(),
        ..Default::default()
    };
    let mut places = Vec::new();
    for (node, features) in tensor
        .object_features
        .chunks_exact(V9_OBJECT_FEATURE_DIM_V1)
        .enumerate()
    {
        if cards.contains(&node) {
            places.push(None);
            continue;
        }
        let place = i64::try_from(rest.object_node_ids.len()).unwrap();
        places.push(Some(place));
        rest.object_features.extend_from_slice(features);
        rest.object_card_ids.push(tensor.object_card_ids[node]);
        rest.object_groups.push(tensor.object_groups[node]);
        rest.object_node_ids.push(place);
    }
    let place = |node: i64| places[usize::try_from(node).unwrap()];
    let (mut edges, mut references) = (0, 0);
    for (index, features) in tensor
        .edge_features
        .chunks_exact(NATIVE_FLAT_EDGE_FEATURE_DIM_V2)
        .enumerate()
    {
        let source = place(tensor.edge_source_indices[index]);
        let target = place(tensor.edge_target_indices[index]);
        let (Some(source), Some(target)) = (source, target) else {
            edges += 1;
            continue;
        };
        rest.edge_features.extend_from_slice(features);
        rest.edge_source_indices.push(source);
        rest.edge_target_indices.push(target);
    }
    for (index, features) in tensor
        .action_ref_features
        .chunks_exact(NATIVE_FLAT_ACTION_REF_FEATURE_DIM_V2)
        .enumerate()
    {
        let Some(node) = place(tensor.action_ref_node_indices[index]) else {
            references += 1;
            continue;
        };
        rest.action_ref_features.extend_from_slice(features);
        let (card, row) = (
            tensor.action_ref_card_ids[index],
            tensor.action_ref_action_indices[index],
        );
        rest.action_ref_card_ids.push(card);
        rest.action_ref_action_indices.push(row);
        rest.action_ref_node_indices.push(node);
    }
    (rest, [cards.len(), edges, references])
}

/// The names of the tensors that differ.
fn differences_v1(
    left: &NativeFlatDecisionTensorV2,
    right: &NativeFlatDecisionTensorV2,
) -> Vec<&'static str> {
    [
        ("state", left.state == right.state),
        (
            "object_features",
            left.object_features == right.object_features,
        ),
        (
            "object_card_ids",
            left.object_card_ids == right.object_card_ids,
        ),
        ("object_groups", left.object_groups == right.object_groups),
        (
            "object_node_ids",
            left.object_node_ids == right.object_node_ids,
        ),
        ("edge_features", left.edge_features == right.edge_features),
        (
            "edge_source_indices",
            left.edge_source_indices == right.edge_source_indices,
        ),
        (
            "edge_target_indices",
            left.edge_target_indices == right.edge_target_indices,
        ),
        (
            "action_features",
            left.action_features == right.action_features,
        ),
        (
            "action_ref_features",
            left.action_ref_features == right.action_ref_features,
        ),
        (
            "action_ref_card_ids",
            left.action_ref_card_ids == right.action_ref_card_ids,
        ),
        (
            "action_ref_action_indices",
            left.action_ref_action_indices == right.action_ref_action_indices,
        ),
        (
            "action_ref_node_indices",
            left.action_ref_node_indices == right.action_ref_node_indices,
        ),
    ]
    .into_iter()
    .filter(|(_, same)| !same)
    .map(|(name, _)| name)
    .collect()
}

/// The same decision with its cards shown and hidden differs by one node and
/// one edge per card, one Card reference per option that takes one, and the
/// digest columns that hash them. An option without a card keeps its row.
fn assert_only_cards_are_added_v1(wish: &WishV1) {
    let label = &wish.label;
    let (shown, pairs) = bare_v1(&wish.session);
    let (hidden, hidden_pairs) = hidden_v1(|| bare_v1(&wish.session));
    let (rest, added) = without_cards_v1(&shown);
    assert_eq!(
        differences_v1(&rest, &hidden),
        Vec::<&str>::new(),
        "{label}: more than the cards changed"
    );
    assert_eq!(pairs, hidden_pairs, "{label}");
    // The options of one choice take different cards.
    let count = wish.cards.iter().flatten().count();
    assert_eq!(added, [count; 3], "{label}: nodes, edges, references");

    let (mut full, _) = encode_v1(&wish.session).unwrap();
    let (before, _) = hidden_v1(|| encode_v1(&wish.session)).unwrap();
    assert_ne!(
        full.state[STATE_DIGEST_V1], before.state[STATE_DIGEST_V1],
        "{label}"
    );
    for (index, card) in wish.cards.iter().enumerate() {
        let start = index * V8_ACTION_FEATURE_DIM_V1;
        let digest = start + ROW_DIGEST_V1.start..start + ROW_DIGEST_V1.end;
        assert_eq!(
            full.action_features[digest.clone()] == before.action_features[digest.clone()],
            card.is_none(),
            "{label}: the digest of option {index}"
        );
        full.action_features[digest].fill(0.0);
    }
    full.state[STATE_DIGEST_V1].fill(0.0);
    assert_eq!(
        differences_v1(&full, &shown),
        Vec::<&str>::new(),
        "{label}: the digests are the only other change"
    );
}

#[test]
fn vintage_wish_adds_only_cards_and_their_references() {
    for actor in SEATS {
        for wish in wishes_v1(actor) {
            assert_only_cards_are_added_v1(&wish);
        }
    }
}

/// Karn uses his minus two with two loyalty, so he is in the graveyard when
/// the wish offers its cards. Every row's Source is still Karn as he left
/// the battlefield, not the card in the graveyard, and the cards are shown
/// as ever.
#[test]
fn vintage_wish_shows_its_cards_after_karn_has_left() {
    const BATTLEFIELD_V1: usize = 6 + FlatZoneV2::Battlefield as usize;
    for actor in SEATS {
        let mut state = cube_ready_v1(actor);
        outside_v1(&mut state, actor, &ARTIFACTS, &[]);
        let karn = put(&mut state, actor, KARN, Zone::Hand);
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::R, 5)]);
        let mut run = RunV1::cube(label_v1("wish-karn-left", actor), actor, state);
        let ready = |menu: &[ActionSemanticV1]| menu.iter().any(activate_v1(karn, Some(1)));
        run.take("cast Karn", cast_v1(karn));
        run.pass_until("Karn's abilities", ready);
        run.take("cast Lightning Bolt", cast_v1(bolt));
        run.take("Karn as its target", object_target_v1(karn));
        run.pass_until("Karn's abilities after the damage", ready);
        let loyalty = crate::planeswalker_v1::loyalty(run.state(), karn);
        assert_eq!(loyalty, Some(2), "{}", run.text());
        minus_two_v1(&mut run, karn);
        assert_eq!(run.state().objects.get(karn).zone, Zone::Graveyard);
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());

        let wish = WishV1 {
            label: run.label.clone(),
            session: run.session.clone(),
            cards: options_v1(1, &ARTIFACTS),
        };
        assert_options_take_what_they_show_v1(&wish, actor);
        assert_only_cards_are_added_v1(&wish);

        let (tensor, _) = encode_v1(&wish.session).unwrap();
        let token = i64::from(card_v1(KARN)) + 1;
        let buried = tensor
            .object_card_ids
            .iter()
            .zip(&tensor.object_groups)
            .position(|(&card, &group)| {
                card == token && group == FlatObjectGroupV2::SelfGraveyard as i64
            })
            .expect("Karn's card in the graveyard has its own node");
        for (row, refs) in refs_v1(&tensor).into_iter().enumerate() {
            let (role, card, node) = refs[0];
            assert_eq!((role, card), (SOURCE_V1, token), "{}: {row}", wish.label);
            assert_ne!(node, buried, "{}: {row}", wish.label);
            let features = &tensor.object_features[node * V9_OBJECT_FEATURE_DIM_V1..];
            assert_eq!(features[BATTLEFIELD_V1], 1.0, "{}: {row}", wish.label);
        }
    }
}

/// A Cube game without cards outside the game keeps every row, also where
/// an effect offers options.
#[test]
fn vintage_wish_changes_no_game_without_outside_cards() {
    for actor in SEATS {
        let runs = || {
            [
                karn_v1(actor, "karn-exile", None, &["Sol Ring", "Mana Vault"]).0,
                cr::reanimate_option_v1(actor, "Painter's Servant"),
                flash_painter_v1(actor, true),
            ]
        };
        for (shown, hidden) in runs().into_iter().zip(hidden_v1(runs)) {
            assert_eq!(outside_game_profile(shown.state()), None);
            assert_eq!(shown.refusals(), Vec::new(), "{}", shown.text());
            assert_eq!(shown.digest(), hidden.digest(), "{}", shown.text());
        }
    }
}

/// The edge roles of a decision-local library card and of a pending choice's
/// legal target, and the subrole of the second.
const PRIVATE_CONTEXT_V1: usize = 8;
const PENDING_CONTEXT_V1: usize = 7;
const LEGAL_TARGET_V1: f32 = 18.0 / 64.0;

/// A wish shows a card with the input that the same card has in a library
/// search: the same card number, node columns, group and library edge. What
/// tells the two decisions apart is that a search also marks the card as a
/// legal target, by one more edge, and the action rows, by their kind and by
/// the role of the card's reference.
#[test]
fn vintage_wish_card_input_equals_a_search_card() {
    for actor in SEATS {
        let (tutor, _) = tutor_v1(actor, &["Manifold Key", "Sol Ring", "Mana Vault"]);
        let (search, _) = encode_v1(&tutor.session).unwrap();
        let wish = wishes_v1(actor).remove(0);
        let (shown, _) = encode_v1(&wish.session).unwrap();
        // The card's node, and all that the input holds about it.
        let input = |tensor: &NativeFlatDecisionTensorV2, role: usize, name: &str| {
            let token = i64::from(card_v1(name)) + 1;
            let rows = refs_v1(tensor);
            let (row, node) = rows
                .iter()
                .enumerate()
                .find_map(|(row, refs)| {
                    refs.iter()
                        .find(|(own, card, _)| *own == role && *card == token)
                        .map(|(_, _, node)| (row, *node))
                })
                .unwrap_or_else(|| panic!("no row names {name}: {rows:?}"));
            let at = i64::try_from(node).unwrap();
            let (library, other): (Vec<_>, Vec<_>) = tensor
                .edge_features
                .chunks_exact(NATIVE_FLAT_EDGE_FEATURE_DIM_V2)
                .enumerate()
                .filter(|(edge, _)| {
                    tensor.edge_source_indices[*edge] == at
                        || tensor.edge_target_indices[*edge] == at
                })
                .map(|(_, features)| features.to_vec())
                .partition(|features| features[PRIVATE_CONTEXT_V1] == 1.0);
            assert_eq!(library.len(), 1, "{name}");
            let width = V9_OBJECT_FEATURE_DIM_V1;
            let kind = tensor.action_features[row * V8_ACTION_FEATURE_DIM_V1..][..27].to_vec();
            (
                (
                    tensor.object_card_ids[node],
                    tensor.object_groups[node],
                    tensor.object_features[node * width..][..width].to_vec(),
                    library,
                ),
                other,
                kind,
            )
        };
        for name in ARTIFACTS {
            let (card, other, kind) = input(&shown, CARD_V1, name);
            let (search_card, search_other, search_kind) = input(&search, TARGET_V1, name);
            assert_eq!(card, search_card, "{name}");
            assert_eq!(other, Vec::<Vec<f32>>::new(), "{name}");
            assert_eq!(search_other.len(), 1, "{name}");
            assert_eq!(search_other[0][PENDING_CONTEXT_V1], 1.0, "{name}");
            assert_eq!(search_other[0][15], LEGAL_TARGET_V1, "{name}");
            assert_ne!(kind, search_kind, "{name}");
        }
    }
}

// ---- Who sees the cards -------------------------------------------------------

/// What a FlatV9 encode reads of the live state for `viewer`.
fn view_v1(session: &FastActorSessionV1, viewer: PlayerId) -> Vec<u8> {
    let _scope = crate::flat_policy_v6::v9_scope_v1();
    let state = session.game_state();
    let surface = crate::policy_surface_v5::PolicySurfaceV5::new_for_session();
    let observation = crate::rl::observe_policy_v6_unhashed_for_cube_flat_policy(
        state, &surface, viewer, 0, 0, 0, 1,
    )
    .unwrap();
    let extensions = crate::rl::policy_observation_extensions_cube_v1(state, viewer).unwrap();
    assert_eq!(observation.extensions, extensions);
    serde_json::to_vec(&observation).unwrap()
}

/// The player who does not choose has the view that it has while the cards
/// are hidden, whatever the chooser's list holds, and the encodings before
/// FlatV9 never show the cards.
#[test]
fn vintage_wish_only_the_chooser_sees_the_cards() {
    for actor in SEATS {
        for wish in wishes_v1(actor) {
            let label = &wish.label;
            let chooser = player_of_v1(decision_v1(&wish.session).acting_player);
            let other = chooser.opponent();
            let hidden = |viewer| hidden_v1(|| view_v1(&wish.session, viewer));
            assert_eq!(view_v1(&wish.session, other), hidden(other), "{label}");
            assert_ne!(view_v1(&wish.session, chooser), hidden(chooser), "{label}");
            let (older, _) = super::super::v8_tensors_v1(&wish.session).unwrap();
            assert_eq!(shown_v1(&older), vec![None; wish.cards.len()], "{label}");
        }
        // Two games that differ only in the chooser's cards outside the game.
        let views = [&ARTIFACTS[..], &["Mox Diamond", "Gamble"][..]].map(|mine| {
            let (run, _) = karn_v1(actor, "wish-view", Some([mine, &["Sol Ring"]]), &[]);
            view_v1(&run.session, actor.opponent())
        });
        assert_eq!(views[0], views[1]);
    }
}

// ---- Saving -------------------------------------------------------------------

/// Plays until the choice's effect has ended.
fn finish_v1(session: &mut FastActorSessionV1) {
    for _ in 0..64 {
        let state = session.game_state();
        let idle = state.stack.is_empty() && state.engine.pending_effect.is_none();
        let menu = session.diagnostic_current_action_semantics().unwrap();
        let pass = menu.iter().position(is_pass_v1);
        if idle && pass.is_some() {
            return;
        }
        answer_v1(session, pass.unwrap_or(0));
    }
    panic!("the effect never ended");
}

/// A game that is restored from a snapshot, or loaded from its saved state,
/// in the middle of the choice shows the same rows, and every answer leads
/// to the same end. Renumbered objects and other hidden cards change nothing.
#[test]
fn vintage_wish_survives_saving_and_replaying() {
    for actor in SEATS {
        for wish in wishes_v1(actor) {
            let label = &wish.label;
            let live = outcome_v1(&wish.session);
            let snapshot = wish.session.snapshot_v1();
            let saved = serde_json::to_string(wish.session.game_state()).unwrap();
            for index in 0..wish.cards.len() {
                let mut played = wish.session.clone();
                answer_v1(&mut played, index);
                let mut restored = played.clone();
                restored.restore_v1(&snapshot);
                let mut loaded = wish.session.rebuilt_with_state_v1(
                    serde_json::from_str(&saved).unwrap(),
                    &std::collections::BTreeMap::new(),
                );
                finish_v1(&mut played);
                for (what, session) in [("restored", &mut restored), ("loaded", &mut loaded)] {
                    assert_eq!(outcome_v1(session), live, "{label}: {what}");
                    answer_v1(session, index);
                    finish_v1(session);
                    assert_eq!(
                        (session.diagnostic_state_hash(), outcome_v1(session)),
                        (played.diagnostic_state_hash(), outcome_v1(&played)),
                        "{label}: {what}, option {index}"
                    );
                }
            }
            if ["wish-karn", "wish-extrapolate-last"]
                .map(|name| label_v1(name, actor))
                .contains(label)
            {
                if let Err(error) = check_b21_v1(&wish.session, Some(&live), false, &[], None) {
                    panic!("{label}: {error}");
                }
            }
        }
    }
}
