//! Native rules tests for the Vintage cards of the December 2026 extension
//! (lane 10).
#![cfg(feature = "popular-202612-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use serde_json::Value;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
const SEATS: [PlayerId; 2] = [P0, P1];

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

/// `active`'s first main phase. Each library holds twenty Plains.
fn game(active: PlayerId) -> GameState {
    let library = vec![id("Plains"); 20];
    let mut state = GameState::new_from_libraries(
        &library,
        &library,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x5046_0000_3310,
    );
    state.active_player = active;
    state.priority_player = active;
    state.step = Step::Main1;
    state
}

fn put(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = id(name);
    let object = state.objects.push(GameObject {
        card_def,
        name: CARD_DEFS[card_def as usize].object_name.into(),
        owner: player,
        controller: player,
        zone,
        tapped: false,
        summoning_sick: false,
        damage: 0,
        counters: Default::default(),
        attachments: Vec::new(),
        v4: ObjectStateV4::from_card_def(card_def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 0,
    });
    let seat = &mut state.players[player.index()];
    match zone {
        Zone::Hand => seat.hand.push(object),
        Zone::Battlefield => seat.battlefield.push(object),
        Zone::Graveyard => seat.graveyard.push(object),
        Zone::Library => seat.library.insert(0, object),
        _ => panic!("helper zone"),
    }
    object
}

/// Replaces `player`'s library with `names`, the first on top.
fn set_library(state: &mut GameState, player: PlayerId, names: &[&str]) -> Vec<ObjectId> {
    state.players[player.index()].library.clear();
    let mut cards = names
        .iter()
        .rev()
        .map(|name| put(state, player, name, Zone::Library))
        .collect::<Vec<_>>();
    cards.reverse();
    cards
}

fn pool(state: &mut GameState, player: PlayerId, colored: &[ManaColor], colorless: u8) {
    let pool = &mut state.players[player.index()].mana_pool;
    for color in colored {
        pool[color.pool_index()] += 1;
    }
    pool[ManaColor::C.pool_index()] += colorless;
}

fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
}

fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(
        !matches!(decision, Decision::Halted { .. }),
        "{decision:?}\nstack: {:#?}\npending triggers: {:#?}",
        state.stack,
        state.engine.pending_triggers
    );
    decision
}

fn act(state: &mut GameState, action: Action) {
    let _ = engine::advance_until_decision(state);
    engine::step(state, action.clone()).unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

/// Plays on until a player must choose something (`Some`) or the stack is
/// empty and nothing waits (`None`).
fn settle(state: &mut GameState) -> Option<Decision> {
    for _ in 0..200 {
        match next(state) {
            Decision::OrderTriggers { pending, .. } => {
                act(state, Action::OrderTriggers((0..pending.len()).collect()))
            }
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                return None
            }
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            other => return Some(other),
        }
    }
    panic!("did not settle");
}

fn settled(state: &mut GameState) {
    if let Some(other) = settle(state) {
        panic!("unexpected choice: {other:?}");
    }
}

fn castable(state: &mut GameState, spell: ObjectId) -> bool {
    match next(state) {
        Decision::CastSpellOrPass {
            castable_spells, ..
        } => castable_spells.contains(&spell),
        other => panic!("expected priority, got {other:?}"),
    }
}

fn cast(state: &mut GameState, spell: ObjectId, targets: &[Target]) {
    assert!(
        castable(state, spell),
        "{} not castable",
        state.objects.get(spell).name
    );
    act(state, Action::CastSpell(spell));
    for &target in targets {
        match next(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(
                    legal_targets.contains(&target),
                    "{target:?}: {legal_targets:?}"
                );
                act(state, Action::ChooseTarget(target));
            }
            other => panic!("expected targets, got {other:?}"),
        }
    }
}

/// The game as saved and loaded again, which must be the same game.
fn restored(state: &GameState) -> GameState {
    let restored: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(state.state_hash(), restored.state_hash());
    mtg_kernel::effect::validate_pending_effect_choice(&restored).unwrap();
    restored
}

/// What `viewer` sees, as the policy observation states it.
fn view(state: &GameState, viewer: PlayerId) -> Value {
    let observation =
        mtg_kernel::rl::observe_policy_v5(state, &PolicySurfaceV5::new(), viewer, 0, 0, 0, 1)
            .unwrap_or_else(|error| panic!("{viewer:?}: {error:?}"));
    serde_json::to_value(observation).unwrap()
}

/// An open resolution choice: who chooses, among which cards, and how many.
#[derive(Debug, PartialEq, Eq)]
struct Offer {
    player: PlayerId,
    cards: Vec<ObjectId>,
    min: u16,
    max: u16,
}

fn offer(state: &mut GameState) -> Offer {
    match settle(state) {
        Some(Decision::ChooseEffectTargets {
            player,
            min_targets,
            max_targets,
            legal_targets,
            ..
        }) => Offer {
            player,
            cards: legal_targets
                .into_iter()
                .map(|target| match target {
                    Target::Object(card) => card,
                    other => panic!("not a card: {other:?}"),
                })
                .collect(),
            min: min_targets,
            max: max_targets,
        },
        other => panic!("expected a choice among cards, got {other:?}"),
    }
}

fn names(state: &GameState, cards: &[ObjectId]) -> Vec<String> {
    let mut names = cards
        .iter()
        .map(|&card| state.objects.get(card).name.to_string())
        .collect::<Vec<_>>();
    names.sort();
    names
}

/// Chooses `cards` one by one, each checked against a saved and loaded game,
/// and finishes if the choice stays open.
fn choose(state: &mut GameState, cards: &[ObjectId]) {
    let max = offer(state).max;
    for &card in cards {
        let mut copy = restored(state);
        act(&mut copy, Action::ChooseEffectTarget(Target::Object(card)));
        act(state, Action::ChooseEffectTarget(Target::Object(card)));
        assert_eq!(copy.state_hash(), state.state_hash());
    }
    if cards.len() < usize::from(max) {
        act(state, Action::FinishEffectSelection);
    }
}

// ---- Gifts Ungiven ------------------------------------------------------------------

/// `player` casts Gifts Ungiven at the other player.
fn cast_gifts(state: &mut GameState, player: PlayerId) -> ObjectId {
    let gifts = put(state, player, "Gifts Ungiven", Zone::Hand);
    pool(state, player, &[ManaColor::U], 3);
    cast(state, gifts, &[Target::Player(player.opponent())]);
    gifts
}

fn sorted(mut cards: Vec<ObjectId>) -> Vec<ObjectId> {
    cards.sort();
    cards
}

#[test]
fn popular_gifts_ungiven_the_opponent_puts_two_of_four_into_the_graveyard() {
    for player in SEATS {
        let other = player.opponent();
        let mut state = game(player);
        let library = set_library(
            &mut state,
            player,
            &[
                "Island",
                "Brainstorm",
                "Dark Ritual",
                "Island",
                "Lightning Bolt",
                "Swamp",
                "Sol Ring",
            ],
        );
        let [_, brainstorm, ritual, _, bolt, _, ring] = library[..] else {
            panic!("seven cards")
        };
        let gifts = cast_gifts(&mut state, player);

        let search = offer(&mut state);
        assert_eq!((search.player, search.min, search.max), (player, 0, 4));
        // Six names in seven cards: the second Island is not offered.
        assert_eq!(
            names(&state, &search.cards),
            [
                "Brainstorm",
                "Dark Ritual",
                "Island",
                "Lightning Bolt",
                "Sol Ring",
                "Swamp"
            ]
        );
        choose(&mut state, &[brainstorm, ritual, bolt, ring]);

        let pick = offer(&mut state);
        assert_eq!((pick.player, pick.min, pick.max), (other, 2, 2));
        assert_eq!(
            sorted(pick.cards),
            sorted(vec![brainstorm, ritual, bolt, ring])
        );
        // The cards wait in the library until both are chosen.
        assert_eq!(state.players[player.index()].library.len(), 7);
        choose(&mut state, &[ritual, ring]);
        settled(&mut state);

        let seat = &state.players[player.index()];
        assert_eq!(
            sorted(seat.graveyard.clone()),
            sorted(vec![gifts, ritual, ring])
        );
        assert_eq!(sorted(seat.hand.clone()), sorted(vec![brainstorm, bolt]));
        assert_eq!(names(&state, &seat.library), ["Island", "Island", "Swamp"]);
        assert!(state.players[other.index()].graveyard.is_empty());
        // The library was shuffled, so nobody knows a place in it.
        for viewer in SEATS {
            assert!(state.known_library_cards(viewer, player).is_empty());
        }
        // Everyone saw which cards went to the hand.
        let shown = view(&state, other).to_string();
        assert!(shown.contains(&format!("\"arena_id\":{}", bolt.0)));
        assert!(shown.contains(&format!("\"arena_id\":{}", brainstorm.0)));
    }
}

#[test]
fn popular_gifts_ungiven_finds_fewer_cards_and_leaves_no_choice_with_two() {
    // (cards found, cards in hand afterwards)
    for (found, kept) in [(0_usize, 0_usize), (1, 0), (2, 0), (3, 1), (4, 2)] {
        let mut state = game(P0);
        let library = set_library(
            &mut state,
            P0,
            &["Island", "Swamp", "Forest", "Mountain", "Plains"],
        );
        let gifts = cast_gifts(&mut state, P0);
        assert_eq!(offer(&mut state).cards.len(), 5);
        choose(&mut state, &library[..found]);
        let picked = if found > 2 {
            let pick = offer(&mut state);
            assert_eq!((pick.player, pick.cards.len()), (P1, found));
            choose(&mut state, &library[..2]);
            2
        } else {
            found
        };
        settled(&mut state);
        let mut graveyard = library[..picked].to_vec();
        graveyard.push(gifts);
        assert_eq!(
            sorted(state.players[0].graveyard.clone()),
            sorted(graveyard),
            "{found} found"
        );
        assert_eq!(
            state.players[0].hand,
            library[picked..found].to_vec(),
            "{found} found"
        );
        assert_eq!(state.players[0].hand.len(), kept);
        assert_eq!(state.players[0].library.len(), 5 - found);
    }
}

#[test]
fn popular_gifts_ungiven_a_library_with_few_names_offers_each_once() {
    // Three copies of one card: one can be found, and it goes to the graveyard.
    let mut state = game(P0);
    set_library(&mut state, P0, &["Island"; 3]);
    let gifts = cast_gifts(&mut state, P0);
    let search = offer(&mut state);
    assert_eq!((search.cards.len(), search.min, search.max), (1, 0, 1));
    let island = search.cards[0];
    choose(&mut state, &[island]);
    settled(&mut state);
    assert_eq!(
        sorted(state.players[0].graveyard.clone()),
        sorted(vec![gifts, island])
    );
    assert_eq!(state.players[0].library.len(), 2);

    // "Island" and "Snow-Covered Island" are different names.
    let mut state = game(P0);
    let library = set_library(&mut state, P0, &["Snow-Covered Island", "Island", "Island"]);
    cast_gifts(&mut state, P0);
    let search = offer(&mut state);
    assert_eq!((search.cards.len(), search.max), (2, 2));
    assert!(search.cards.contains(&library[0]));

    // An empty library offers nothing and nobody loses by it.
    let mut state = game(P0);
    set_library(&mut state, P0, &[]);
    let gifts = cast_gifts(&mut state, P0);
    settled(&mut state);
    assert_eq!(state.players[0].graveyard, vec![gifts]);
}

/// The copy that stands for a name doesn't tell the caster anything about
/// the library's order: only a copy whose place they already know is
/// preferred.
#[test]
fn popular_gifts_ungiven_the_offered_copy_does_not_depend_on_the_hidden_order() {
    let build = |swap: bool, known: bool| {
        let mut state = game(P0);
        let library = set_library(&mut state, P0, &["Swamp", "Island", "Forest", "Island"]);
        if swap {
            state.players[0].library.swap(1, 3);
        }
        if known {
            state.reveal_library_top(P0, P0, 2);
        }
        cast_gifts(&mut state, P0);
        let cards = offer(&mut state).cards;
        assert_eq!(cards.len(), 3);
        let island = *cards
            .iter()
            .find(|&&card| state.objects.get(card).name.as_ref() == "Island")
            .unwrap();
        (island, library)
    };
    let (plain, library) = build(false, false);
    assert_eq!(build(true, false).0, plain);
    assert_eq!(build(false, true).0, library[1]);
    assert_eq!(build(true, true).0, library[3]);
}

#[test]
fn popular_gifts_ungiven_the_opponent_learns_nothing_before_the_reveal() {
    let at_search = |names: &[&str], picks: usize| {
        let mut state = game(P0);
        set_library(&mut state, P0, names);
        cast_gifts(&mut state, P0);
        let cards = offer(&mut state).cards;
        for &card in &cards[..picks] {
            act(&mut state, Action::ChooseEffectTarget(Target::Object(card)));
        }
        state
    };
    let many = at_search(
        &[
            "Island", "Swamp", "Forest", "Mountain", "Plains", "Sol Ring",
        ],
        0,
    );
    let few = at_search(
        &["Island", "Island", "Island", "Swamp", "Swamp", "Swamp"],
        0,
    );
    // The number of names, and with it the largest number of cards that can
    // be found, stays with the searcher.
    assert_eq!(view(&many, P1), view(&few, P1));
    assert_ne!(view(&many, P0), view(&few, P0));
    let choice = &view(&many, P1)["projection"]["engine_context"]["pending_effect"]["choice"];
    let choice = if choice.is_null() {
        view(&many, P1)
    } else {
        choice.clone()
    };
    let text = choice.to_string();
    assert!(text.contains("\"legal_targets\":[]"), "{text}");
    assert!(text.contains("\"max_targets\":0"), "{text}");
    // Nor does a card already chosen show.
    let chosen = at_search(
        &[
            "Island", "Swamp", "Forest", "Mountain", "Plains", "Sol Ring",
        ],
        1,
    );
    assert_eq!(view(&many, P1), view(&chosen, P1));

    // After the search both players see the same four cards.
    let mut state = many;
    let cards = offer(&mut state).cards;
    choose(&mut state, &cards[..4]);
    let pick = offer(&mut state);
    assert_eq!(pick.player, P1);
    for viewer in SEATS {
        let text = view(&state, viewer).to_string();
        for card in &pick.cards {
            assert!(
                text.contains(&format!("\"arena_id\":{}", card.0)),
                "{viewer:?} does not see {card:?}"
            );
        }
        // The cards that were not found stay hidden from the opponent.
        assert_eq!(
            text.contains(&format!("\"arena_id\":{}", cards[4].0)),
            false,
            "{viewer:?} sees a card that was not found"
        );
    }
}

#[test]
fn popular_gifts_ungiven_replacements_send_the_chosen_cards_into_exile() {
    // Leyline of the Void replaces each card's way into the graveyard.
    let mut state = game(P0);
    put(&mut state, P1, "Leyline of the Void", Zone::Battlefield);
    let library = set_library(&mut state, P0, &["Island", "Swamp", "Forest", "Mountain"]);
    let gifts = cast_gifts(&mut state, P0);
    offer(&mut state);
    choose(&mut state, &library);
    choose(&mut state, &library[..2]);
    settled(&mut state);
    for card in [library[0], library[1], gifts] {
        assert_eq!(zone(&state, card), Zone::Exile);
    }
    assert_eq!(
        sorted(state.players[0].hand.clone()),
        sorted(library[2..].to_vec())
    );

    // So does Yawgmoth's Will, also for one card alone.
    let mut state = game(P0);
    let will = put(&mut state, P0, "Yawgmoth's Will", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, will, &[]);
    settled(&mut state);
    let library = set_library(&mut state, P0, &["Island", "Swamp"]);
    cast_gifts(&mut state, P0);
    offer(&mut state);
    choose(&mut state, &library[..1]);
    settled(&mut state);
    assert_eq!(zone(&state, library[0]), Zone::Exile);
    assert_eq!(zone(&state, library[1]), Zone::Library);
}

#[test]
fn popular_gifts_ungiven_does_nothing_without_a_legal_opponent() {
    let mut state = game(P0);
    let gifts = put(&mut state, P0, "Gifts Ungiven", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    let mut protected = state.clone();
    put(&mut protected, P1, "Leyline of Sanctity", Zone::Battlefield);
    assert!(castable(&mut state, gifts));
    assert!(!castable(&mut protected, gifts));

    // Hexproof that comes after the cast: the spell has no legal target left,
    // so the library is neither searched nor shuffled.
    cast(&mut state, gifts, &[Target::Player(P1)]);
    put(&mut state, P1, "Leyline of Sanctity", Zone::Battlefield);
    let library = state.players[0].library.clone();
    settled(&mut state);
    assert_eq!(state.players[0].library, library);
    assert_eq!(state.players[0].graveyard, vec![gifts]);
}

#[test]
fn popular_gifts_ungiven_ashiok_stops_the_search() {
    let mut state = game(P0);
    put(&mut state, P1, "Ashiok, Dream Render", Zone::Battlefield);
    let gifts = cast_gifts(&mut state, P0);
    settled(&mut state);
    assert_eq!(state.players[0].graveyard, vec![gifts]);
    assert!(state.players[0].hand.is_empty());
    assert_eq!(state.players[0].library.len(), 20);
}

/// A complete ordinary use: four cards for Yawgmoth's Will. Whatever the
/// opponent buries, Yawgmoth's Will plays it again.
#[test]
fn popular_gifts_ungiven_feeds_yawgmoths_will() {
    let mut state = game(P0);
    let library = set_library(
        &mut state,
        P0,
        &[
            "Yawgmoth's Will",
            "Black Lotus",
            "Lotus Petal",
            "Dark Ritual",
            "Island",
        ],
    );
    let [will, lotus, petal, ritual, island] = library[..] else {
        panic!("five cards")
    };
    cast_gifts(&mut state, P0);
    offer(&mut state);
    choose(&mut state, &[will, lotus, petal, ritual]);
    choose(&mut state, &[petal, ritual]);
    settled(&mut state);
    assert_eq!(
        sorted(state.players[0].hand.clone()),
        sorted(vec![will, lotus])
    );
    assert_eq!(state.players[0].library, vec![island]);
    assert!(!castable(&mut state, ritual));

    pool(&mut state, P0, &[ManaColor::B; 3], 0);
    cast(&mut state, will, &[]);
    settled(&mut state);
    cast(&mut state, petal, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, petal), Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::B], 0);
    cast(&mut state, ritual, &[]);
    settled(&mut state);
    assert_eq!(
        state.players[0].mana_pool[ManaColor::B.pool_index()],
        3,
        "Dark Ritual from the graveyard"
    );
    // Yawgmoth's Will exiles what would go back to the graveyard.
    assert_eq!(zone(&state, ritual), Zone::Exile);
}
