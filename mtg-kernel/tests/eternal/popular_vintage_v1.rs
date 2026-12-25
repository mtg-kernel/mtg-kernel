//! Native rules tests for the Vintage cards of the December 2026 extension
//! (lane 10).
#![cfg(feature = "popular-202612-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::event::{self, ProposedEvent};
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

/// Ashiok enters by the engine's own zone change, so she has her loyalty.
fn put_ashiok(state: &mut GameState, player: PlayerId) {
    let ashiok = put(state, player, "Ashiok, Dream Render", Zone::Hand);
    event::propose_and_commit(state, ProposedEvent::zone_change(ashiok, Zone::Battlefield));
    assert_eq!(mtg_kernel::planeswalker_v1::loyalty(state, ashiok), Some(5));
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
            .find(|&&card| state.objects.get(card).name == "Island")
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
        assert!(
            !text.contains(&format!("\"arena_id\":{}", cards[4].0)),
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

/// Blightsteel Colossus is shuffled into the library instead of going to the
/// graveyard. The opponent still knows the two cards in the hand, and nobody
/// knows a place in the library.
#[test]
fn popular_gifts_ungiven_shuffles_a_chosen_blightsteel_colossus_back() {
    let mut state = game(P0);
    let library = set_library(
        &mut state,
        P0,
        &["Blightsteel Colossus", "Brainstorm", "Sol Ring", "Swamp"],
    );
    let [colossus, brainstorm, ring, swamp] = library[..] else {
        panic!("four cards")
    };
    let gifts = cast_gifts(&mut state, P0);
    offer(&mut state);
    choose(&mut state, &library);
    choose(&mut state, &[colossus, ring]);
    settled(&mut state);
    let seat = &state.players[0];
    assert_eq!(seat.library, vec![colossus]);
    assert_eq!(sorted(seat.graveyard.clone()), sorted(vec![gifts, ring]));
    let known = state
        .known_hand_cards(P1, P0)
        .iter()
        .map(|entry| entry.object)
        .collect();
    assert_eq!(sorted(known), sorted(vec![brainstorm, swamp]));
    for viewer in SEATS {
        assert!(state.known_library_cards(viewer, P0).is_empty());
    }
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
    // The cast is complete once its player has priority again.
    next(&mut state);
    assert_eq!(state.stack.len(), 1);
    put(&mut state, P1, "Leyline of Sanctity", Zone::Battlefield);
    let library = state.players[0].library.clone();
    settled(&mut state);
    assert_eq!(state.players[0].library, library);
    assert_eq!(state.players[0].graveyard, vec![gifts]);
}

#[test]
fn popular_gifts_ungiven_ashiok_stops_the_search() {
    let mut state = game(P0);
    put_ashiok(&mut state, P1);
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

// ---- Necropotence -------------------------------------------------------------------

/// Plays on until `stop` holds. Nobody casts, attacks or blocks, triggers
/// are ordered as they stand, and a discard takes the last cards of the hand.
fn run_until(state: &mut GameState, stop: impl Fn(&GameState) -> bool) {
    for _ in 0..2000 {
        let decision = next(state);
        if stop(state) {
            return;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            Decision::Discard { count, choices, .. } => {
                Action::Discard(choices.into_iter().rev().take(count as usize).collect())
            }
            Decision::ChooseMadnessCast { .. } => Action::ChooseMadnessCast(false),
            other => panic!("unexpected choice: {other:?}"),
        };
        act(state, action);
    }
    panic!("did not reach the wanted state");
}

/// The turn in progress. Both players' turns of a round have one number.
fn turn(state: &GameState) -> (u32, PlayerId) {
    (state.turn, state.active_player)
}

/// The main phase of `player`'s next turn.
fn to_main_phase(state: &mut GameState, player: PlayerId) {
    let start = turn(state);
    run_until(state, |state| {
        turn(state) != start && state.active_player == player && state.step == Step::Main1
    });
}

fn to_step(state: &mut GameState, step: Step) {
    run_until(state, |state| state.step == step);
}

/// Pays `times` life one by one and lets each ability resolve.
fn pay_life(state: &mut GameState, necropotence: ObjectId, times: usize) -> Vec<ObjectId> {
    let mut exiled = Vec::new();
    for _ in 0..times {
        let player = state.objects.get(necropotence).controller;
        let top = state.players[player.index()].library[0];
        let life = state.players[player.index()].life;
        activate(state, necropotence);
        assert_eq!(state.players[player.index()].life, life - 1);
        settled(state);
        assert_eq!(zone(state, top), Zone::Exile);
        exiled.push(top);
    }
    exiled
}

/// Activates the ability. Its cost is paid when the player has priority again.
fn activate(state: &mut GameState, source: ObjectId) {
    match next(state) {
        Decision::CastSpellOrPass {
            activatable_abilities,
            ..
        } => assert!(activatable_abilities.contains(&(source, 0))),
        other => panic!("expected priority, got {other:?}"),
    }
    act(state, Action::ActivateAbility(source, 0));
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
}

fn all_in(state: &GameState, cards: &[ObjectId], wanted: Zone) -> bool {
    cards.iter().all(|&card| zone(state, card) == wanted)
}

/// Necropotence's trigger on top of the stack.
fn top_trigger(state: &GameState) -> Target {
    let item = state.stack.last().expect("a trigger on the stack");
    assert_eq!(
        item.kind,
        mtg_kernel::state::StackItemKind::TriggeredAbility
    );
    Target::StackItem(item.v4.stack_item_id)
}

/// A complete ordinary use: Dark Ritual, Necropotence, ten life, ten cards
/// at the end step, three of them discarded into exile, no draw step.
#[test]
fn popular_necropotence_pays_ten_life_for_ten_cards_at_the_end_step() {
    for player in SEATS {
        let mut state = game(player);
        let ritual = put(&mut state, player, "Dark Ritual", Zone::Hand);
        let necropotence = put(&mut state, player, "Necropotence", Zone::Hand);
        pool(&mut state, player, &[ManaColor::B], 0);
        cast(&mut state, ritual, &[]);
        settled(&mut state);
        cast(&mut state, necropotence, &[]);
        settled(&mut state);
        assert_eq!(zone(&state, necropotence), Zone::Battlefield);

        let exiled = pay_life(&mut state, necropotence, 10);
        assert_eq!(state.players[player.index()].life, 10);
        assert!(state.players[player.index()].hand.is_empty());

        // One trigger for all ten cards.
        to_step(&mut state, Step::End);
        assert_eq!(state.stack.len(), 1);
        let mut state = restored(&state);
        settled(&mut state);
        assert_eq!(
            sorted(state.players[player.index()].hand.clone()),
            sorted(exiled.clone())
        );

        // Discarding to seven exiles the three cards, and the game goes on.
        to_main_phase(&mut state, player.opponent());
        let seat = &state.players[player.index()];
        assert_eq!((seat.hand.len(), seat.graveyard.clone()), (7, vec![ritual]));
        let gone = exiled
            .iter()
            .filter(|&&card| zone(&state, card) == Zone::Exile)
            .collect::<Vec<_>>();
        assert_eq!(gone.len(), 3);
        // What was discarded was seen by everyone, so it is face up.
        for &&card in &gone {
            assert!(state.objects.get(card).v4.face_down_v1.is_none());
        }

        // The next own turn has no draw step; the opponent drew as usual.
        assert_eq!(state.players[player.opponent().index()].hand.len(), 1);
        to_main_phase(&mut state, player);
        assert_eq!(state.players[player.index()].hand.len(), 7);
        assert_eq!(state.players[player.index()].library.len(), 10);
    }
}

#[test]
fn popular_necropotence_without_it_the_draw_step_is_back() {
    let mut state = game(P0);
    let necropotence = put(&mut state, P0, "Necropotence", Zone::Battlefield);
    to_main_phase(&mut state, P1);
    to_main_phase(&mut state, P0);
    assert_eq!(state.players[0].hand.len(), 0);
    assert_eq!(state.players[1].hand.len(), 1);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(necropotence, Zone::Graveyard),
    );
    to_main_phase(&mut state, P1);
    to_main_phase(&mut state, P0);
    assert_eq!(state.players[0].hand.len(), 1);
}

/// Nineteen life in a row, nineteen cards at once, twelve discarded at once:
/// never more than one trigger, so nothing has to be ordered.
#[test]
fn popular_necropotence_nineteen_life_in_a_row_never_needs_an_order() {
    let mut state = game(P0);
    let necropotence = put(&mut state, P0, "Necropotence", Zone::Battlefield);
    let exiled = pay_life(&mut state, necropotence, 19);
    assert_eq!(state.players[0].life, 1);
    let mut most = 0;
    let mut cleanup_priority = false;
    let start = turn(&state);
    loop {
        let decision = next(&mut state);
        if turn(&state) != start {
            break;
        }
        most = most.max(state.stack.len());
        let action = match decision {
            Decision::CastSpellOrPass { .. } => {
                cleanup_priority |= state.step == Step::Cleanup;
                Action::Pass
            }
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::Discard { count, choices, .. } => {
                assert_eq!((count, choices.len()), (12, 19));
                Action::Discard(choices[..12].to_vec())
            }
            other => panic!("unexpected choice: {other:?}"),
        };
        act(&mut state, action);
    }
    assert_eq!(most, 1);
    // The discard trigger gives both players priority in the cleanup step.
    assert!(cleanup_priority);
    assert!(all_in(&state, &exiled[..12], Zone::Exile));
    assert!(all_in(&state, &exiled[12..], Zone::Hand));
    assert!(state.players[0].graveyard.is_empty());
}

#[test]
fn popular_necropotence_waits_for_its_players_own_next_end_step() {
    let mut state = game(P0);
    let necropotence = put(&mut state, P0, "Necropotence", Zone::Battlefield);
    // Paid during the own end step: the step has begun, so the card waits
    // through the opponent's turn for the next own one.
    to_step(&mut state, Step::End);
    let late = pay_life(&mut state, necropotence, 1);
    to_main_phase(&mut state, P1);
    assert!(all_in(&state, &late, Zone::Exile));
    // Paid during the opponent's turn: the opponent's end step returns nothing.
    act(&mut state, Action::Pass);
    let during = pay_life(&mut state, necropotence, 1);
    to_main_phase(&mut state, P0);
    assert!(all_in(&state, &late, Zone::Exile));
    assert!(all_in(&state, &during, Zone::Exile));
    let early = pay_life(&mut state, necropotence, 1);
    to_main_phase(&mut state, P1);
    for cards in [&late, &during, &early] {
        assert!(all_in(&state, cards, Zone::Hand));
    }
}

#[test]
fn popular_necropotence_returns_the_cards_after_it_left() {
    let mut state = game(P0);
    let necropotence = put(&mut state, P0, "Necropotence", Zone::Battlefield);
    let exiled = pay_life(&mut state, necropotence, 3);
    // The ability on the stack also works without its source.
    let top = state.players[0].library[0];
    activate(&mut state, necropotence);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(necropotence, Zone::Graveyard),
    );
    settled(&mut state);
    assert_eq!(zone(&state, top), Zone::Exile);
    // A card that left exile in the meantime doesn't return.
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(exiled[2], Zone::Graveyard),
    );
    to_main_phase(&mut state, P1);
    assert!(all_in(&state, &[exiled[0], exiled[1], top], Zone::Hand));
    assert_eq!(zone(&state, exiled[2]), Zone::Graveyard);
}

/// An empty library exiles nothing. The life is paid nevertheless.
#[test]
fn popular_necropotence_with_an_empty_library() {
    let mut state = game(P0);
    set_library(&mut state, P0, &[]);
    let necropotence = put(&mut state, P0, "Necropotence", Zone::Battlefield);
    activate(&mut state, necropotence);
    settled(&mut state);
    assert_eq!(state.players[0].life, 19);
    assert!(state.exile.is_empty());
    to_step(&mut state, Step::End);
    assert!(state.stack.is_empty());
}

/// Several abilities on the stack at once: each takes the card that is on top
/// when it resolves, and all three cards return with one trigger.
#[test]
fn popular_necropotence_three_abilities_on_the_stack_at_once() {
    let mut state = game(P0);
    let necropotence = put(&mut state, P0, "Necropotence", Zone::Battlefield);
    let top = state.players[0].library[..3].to_vec();
    for paid in 1..=3 {
        activate(&mut state, necropotence);
        assert_eq!(state.stack.len(), paid);
    }
    assert_eq!(state.players[0].life, 17);
    assert!(state.exile.is_empty());
    let mut state = restored(&state);
    settled(&mut state);
    assert!(all_in(&state, &top, Zone::Exile));
    to_step(&mut state, Step::End);
    assert_eq!(state.stack.len(), 1);
    settled(&mut state);
    assert_eq!(sorted(state.players[0].hand.clone()), sorted(top));
}

/// "At the beginning of your draw step": a skipped step never begins, so a
/// tapped Mana Vault deals no damage.
#[test]
fn popular_necropotence_spares_its_player_mana_vaults_damage() {
    for (skips, life) in [(true, 20), (false, 19)] {
        let mut state = game(P0);
        if skips {
            put(&mut state, P0, "Necropotence", Zone::Battlefield);
        }
        let vault = put(&mut state, P0, "Mana Vault", Zone::Battlefield);
        state.objects.get_mut(vault).tapped = true;
        to_main_phase(&mut state, P1);
        to_main_phase(&mut state, P0);
        assert!(state.objects.get(vault).tapped);
        assert_eq!(state.players[0].life, life, "skips: {skips}");
    }
}

/// A discard that the opponent forces is exiled as well, both cards of a Hymn
/// to Tourach with one trigger.
#[test]
fn popular_necropotence_exiles_what_the_opponent_makes_its_player_discard() {
    let mut state = game(P1);
    put(&mut state, P0, "Necropotence", Zone::Battlefield);
    let hand = ["Island", "Sol Ring"].map(|name| put(&mut state, P0, name, Zone::Hand));
    let hymn = put(&mut state, P1, "Hymn to Tourach", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::B; 2], 0);
    cast(&mut state, hymn, &[Target::Player(P0)]);
    settled(&mut state);
    assert!(all_in(&state, &hand, Zone::Exile));
    assert!(state.players[0].graveyard.is_empty());
    assert_eq!(state.players[1].graveyard, vec![hymn]);
}

/// Two games that differ only in the card on top look the same to both
/// players while it lies face down, and to the opponent for good. The cards
/// differ in color, mana value and type.
#[test]
fn popular_necropotence_nobody_sees_the_face_down_card() {
    let build = |top: &str| {
        let mut state = game(P0);
        let necropotence = put(&mut state, P0, "Necropotence", Zone::Battlefield);
        put(&mut state, P0, top, Zone::Library);
        let card = pay_life(&mut state, necropotence, 1)[0];
        (state, card)
    };
    let (mut lotus, card) = build("Black Lotus");
    let (mut ritual, _) = build("Dark Ritual");
    let face = lotus.objects.get(card).v4.face_down_v1.unwrap();
    assert_eq!(face.lookers, 0);
    for viewer in SEATS {
        assert_eq!(view(&lotus, viewer), view(&ritual, viewer), "{viewer:?}");
        let harness = |state: &GameState| {
            let surface = mtg_kernel::surface_v2::HarnessSurfaceV2::new();
            let seen = mtg_kernel::rl::observe_v2(state, &surface, viewer, 0).unwrap();
            assert!(seen.known_face_down_cards.is_empty());
            serde_json::to_value(seen).unwrap()
        };
        assert_eq!(harness(&lotus), harness(&ritual), "{viewer:?}");
    }

    for state in [&mut lotus, &mut ritual] {
        to_step(state, Step::End);
        settled(state);
        assert_eq!(zone(state, card), Zone::Hand);
    }
    assert_eq!(view(&lotus, P1), view(&ritual, P1));
    assert_ne!(view(&lotus, P0), view(&ritual, P0));
}

#[test]
fn popular_necropotence_exiles_cycled_and_discarded_cards() {
    let mut state = game(P0);
    let necropotence = put(&mut state, P0, "Necropotence", Zone::Battlefield);
    // Cycling is a discard. Only the controller's own discards count.
    let wraith = put(&mut state, P0, "Street Wraith", Zone::Hand);
    act(&mut state, Action::ActivateAbility(wraith, 0));
    settled(&mut state);
    assert_eq!(zone(&state, wraith), Zone::Exile);
    assert_eq!(state.players[0].hand.len(), 1);

    let mut other = game(P1);
    put(&mut other, P0, "Necropotence", Zone::Battlefield);
    let theirs = put(&mut other, P1, "Street Wraith", Zone::Hand);
    act(&mut other, Action::ActivateAbility(theirs, 0));
    settled(&mut other);
    assert_eq!(zone(&other, theirs), Zone::Graveyard);

    // A discarded card that left the graveyard before the trigger resolves
    // stays where it is.
    let second = put(&mut state, P0, "Street Wraith", Zone::Hand);
    act(&mut state, Action::ActivateAbility(second, 0));
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    top_trigger(&state);
    event::propose_and_commit(&mut state, ProposedEvent::zone_change(second, Zone::Hand));
    settled(&mut state);
    assert_eq!(zone(&state, second), Zone::Hand);
    assert_eq!(zone(&state, necropotence), Zone::Battlefield);
}

/// Leyline of the Void exiles the card on its way, and a card with madness
/// goes to exile first. Neither was put into the graveyard by the discard.
#[test]
fn popular_necropotence_leyline_and_madness_leave_nothing_to_exile() {
    let mut state = game(P0);
    put(&mut state, P0, "Necropotence", Zone::Battlefield);
    put(&mut state, P1, "Leyline of the Void", Zone::Battlefield);
    let wraith = put(&mut state, P0, "Street Wraith", Zone::Hand);
    act(&mut state, Action::ActivateAbility(wraith, 0));
    settled(&mut state);
    assert_eq!(zone(&state, wraith), Zone::Exile);

    let mut state = game(P0);
    put(&mut state, P0, "Necropotence", Zone::Battlefield);
    for _ in 0..7 {
        put(&mut state, P0, "Plains", Zone::Hand);
    }
    let temper = put(&mut state, P0, "Fiery Temper", Zone::Hand);
    to_main_phase(&mut state, P1);
    assert_eq!(state.players[0].hand.len(), 7);
    assert_eq!(zone(&state, temper), Zone::Graveyard, "madness declined");
}

/// In the rules every card has a trigger of its own, so countering one
/// strands one card. A replicated Consign to Memory strands one for each
/// copy.
#[test]
fn popular_necropotence_a_countered_trigger_strands_one_card() {
    // (cards exiled, times replicated, cards that return)
    for (paid, replicated, returned) in [(5_usize, 0_u16, 4_usize), (5, 1, 3), (1, 0, 0), (1, 1, 0)]
    {
        let mut state = game(P0);
        let necropotence = put(&mut state, P0, "Necropotence", Zone::Battlefield);
        let consign = put(&mut state, P1, "Consign to Memory", Zone::Hand);
        let exiled = pay_life(&mut state, necropotence, paid);
        to_step(&mut state, Step::End);
        let trigger = top_trigger(&state);
        act(&mut state, Action::Pass);
        pool(&mut state, P1, &[ManaColor::U], replicated as u8);
        cast(&mut state, consign, &[trigger]);
        while let Some(decision) = settle(&mut state) {
            let action = match decision {
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(replicated),
                Decision::ChooseEffectBoolean { .. } => Action::ChooseEffectBoolean(false),
                Decision::ChooseEffectTargets {
                    can_finish: true, ..
                }
                | Decision::ChooseTargets {
                    can_finish: true, ..
                } => Action::FinishEffectSelection,
                Decision::ChooseEffectTargets { legal_targets, .. } => {
                    Action::ChooseEffectTarget(legal_targets[0])
                }
                Decision::ChooseTargets { legal_targets, .. } => {
                    Action::ChooseTarget(legal_targets[0])
                }
                other => panic!("{other:?}"),
            };
            act(&mut state, action);
        }
        let label = format!("{paid} cards, replicated {replicated} times");
        assert_eq!(state.players[0].hand.len(), returned, "{label}");
        let stranded = exiled
            .iter()
            .filter(|&&card| zone(&state, card) == Zone::Exile)
            .count();
        assert_eq!(stranded, paid - returned, "{label}");
        // A stranded card stays there: its trigger is gone.
        to_main_phase(&mut state, P0);
        to_step(&mut state, Step::End);
        assert!(state.stack.is_empty(), "{label}");
    }
}

// ---- Transmute Artifact -------------------------------------------------------------

/// `player` casts Transmute Artifact with `floating` mana left over, gives up
/// `sacrificed` and finds `wanted`. Returns the spell.
fn transmute(
    state: &mut GameState,
    player: PlayerId,
    floating: u8,
    sacrificed: ObjectId,
    wanted: Option<ObjectId>,
) -> ObjectId {
    let spell = put(state, player, "Transmute Artifact", Zone::Hand);
    pool(state, player, &[ManaColor::U; 2], floating);
    cast(state, spell, &[]);
    let sacrifice = offer(state);
    assert_eq!(
        (sacrifice.player, sacrifice.min, sacrifice.max),
        (player, 1, 1)
    );
    choose(state, &[sacrificed]);
    let search = offer(state);
    assert_eq!((search.player, search.min, search.max), (player, 0, 1));
    assert_ne!(zone(state, sacrificed), Zone::Battlefield);
    choose(state, wanted.as_slice());
    spell
}

/// The question whether to pay for `found`.
fn asks_to_pay(state: &mut GameState, found: ObjectId) {
    let pay = offer(state);
    assert_eq!((pay.cards, pay.min, pay.max), (vec![found], 0, 1));
    assert_eq!(zone(state, found), Zone::Library);
}

fn untapped_lands(state: &mut GameState, player: PlayerId, count: usize) -> Vec<ObjectId> {
    (0..count)
        .map(|_| put(state, player, "Island", Zone::Battlefield))
        .collect()
}

fn tapped(state: &GameState, cards: &[ObjectId]) -> usize {
    cards
        .iter()
        .filter(|&&card| state.objects.get(card).tapped)
        .count()
}

/// A complete ordinary use: a Mox becomes Time Vault for two more mana.
#[test]
fn popular_transmute_artifact_turns_a_mox_into_time_vault_for_two_mana() {
    for player in SEATS {
        let mut state = game(player);
        let mox = put(&mut state, player, "Mox Sapphire", Zone::Battlefield);
        let ring = put(&mut state, player, "Sol Ring", Zone::Battlefield);
        put(
            &mut state,
            player.opponent(),
            "Mox Sapphire",
            Zone::Battlefield,
        );
        let lands = untapped_lands(&mut state, player, 3);
        state.objects.get_mut(ring).tapped = true;
        let vault = put(&mut state, player, "Time Vault", Zone::Library);
        put(&mut state, player, "Time Vault", Zone::Library);
        let needle = put(&mut state, player, "Pithing Needle", Zone::Library);
        let mut start = state.clone();
        let spell = put(&mut start, player, "Transmute Artifact", Zone::Hand);
        pool(&mut start, player, &[ManaColor::U; 2], 0);
        cast(&mut start, spell, &[]);
        // Own artifacts only, then one row for each artifact card's name.
        assert_eq!(sorted(offer(&mut start).cards), sorted(vec![mox, ring]));
        choose(&mut start, &[mox]);
        assert_eq!(sorted(offer(&mut start).cards), sorted(vec![vault, needle]));

        let spell = transmute(&mut state, player, 0, mox, Some(vault));
        asks_to_pay(&mut state, vault);
        assert_eq!(tapped(&state, &lands), 0);
        choose(&mut state, &[vault]);
        settled(&mut state);
        assert_eq!(zone(&state, vault), Zone::Battlefield);
        assert!(state.objects.get(vault).tapped, "Time Vault enters tapped");
        assert_eq!(tapped(&state, &lands), 2);
        let seat = &state.players[player.index()];
        assert_eq!(sorted(seat.graveyard.clone()), sorted(vec![mox, spell]));
        assert_eq!(seat.library.len(), 22);
        for viewer in SEATS {
            assert!(state.known_library_cards(viewer, player).is_empty());
        }
    }
}

#[test]
fn popular_transmute_artifact_asks_for_nothing_up_to_the_same_mana_value() {
    for (given, found) in [("Sol Ring", "Pithing Needle"), ("Time Vault", "Sol Ring")] {
        let mut state = game(P0);
        let given = put(&mut state, P0, given, Zone::Battlefield);
        let lands = untapped_lands(&mut state, P0, 3);
        let found = put(&mut state, P0, found, Zone::Library);
        transmute(&mut state, P0, 0, given, Some(found));
        while let Some(Decision::ChooseEffectOption { source, .. }) = settle(&mut state) {
            assert_eq!(source, found, "only the Needle's own question");
            act(&mut state, Action::ChooseEffectOption(0));
        }
        assert_eq!(zone(&state, found), Zone::Battlefield);
        assert_eq!(zone(&state, given), Zone::Graveyard);
        assert_eq!(tapped(&state, &lands), 0);
    }
}

#[test]
fn popular_transmute_artifact_unpaid_puts_the_card_into_the_graveyard() {
    // Declined.
    let mut state = game(P0);
    let mox = put(&mut state, P0, "Mox Sapphire", Zone::Battlefield);
    let lands = untapped_lands(&mut state, P0, 3);
    let vault = put(&mut state, P0, "Time Vault", Zone::Library);
    transmute(&mut state, P0, 0, mox, Some(vault));
    asks_to_pay(&mut state, vault);
    choose(&mut state, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, vault), Zone::Graveyard);
    assert_eq!(tapped(&state, &lands), 0);

    // Not enough mana: there is nothing to ask.
    let mut state = game(P0);
    let mox = put(&mut state, P0, "Mox Sapphire", Zone::Battlefield);
    let vault = put(&mut state, P0, "Time Vault", Zone::Library);
    transmute(&mut state, P0, 1, mox, Some(vault));
    settled(&mut state);
    assert_eq!(zone(&state, vault), Zone::Graveyard);
    assert_eq!(state.players[0].mana_pool[ManaColor::C.pool_index()], 1);

    // Blightsteel Colossus is shuffled into the library instead.
    let mut state = game(P0);
    let mox = put(&mut state, P0, "Mox Sapphire", Zone::Battlefield);
    let colossus = put(&mut state, P0, "Blightsteel Colossus", Zone::Library);
    transmute(&mut state, P0, 0, mox, Some(colossus));
    settled(&mut state);
    assert_eq!(zone(&state, colossus), Zone::Library);
    assert_eq!(state.players[0].library.len(), 21);
    assert!(state.known_library_cards(P1, P0).is_empty());
}

#[test]
fn popular_transmute_artifact_without_an_artifact_or_without_a_find() {
    // No artifact: nothing is sacrificed, so there is no search.
    let mut state = game(P0);
    put(&mut state, P1, "Mox Sapphire", Zone::Battlefield);
    put(&mut state, P0, "Sol Ring", Zone::Library);
    let library = state.players[0].library.clone();
    let spell = put(&mut state, P0, "Transmute Artifact", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U; 2], 0);
    cast(&mut state, spell, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, spell), Zone::Graveyard);
    assert_eq!(state.players[0].library, library);

    // The searcher may find nothing. The sacrifice stands.
    let mut state = game(P0);
    let mox = put(&mut state, P0, "Mox Sapphire", Zone::Battlefield);
    let ring = put(&mut state, P0, "Sol Ring", Zone::Library);
    transmute(&mut state, P0, 3, mox, None);
    settled(&mut state);
    assert_eq!(zone(&state, mox), Zone::Graveyard);
    assert_eq!(zone(&state, ring), Zone::Library);

    // No artifact card in the library, or Ashiok: the sacrifice is all.
    for ashiok in [false, true] {
        let mut state = game(P0);
        let mox = put(&mut state, P0, "Mox Sapphire", Zone::Battlefield);
        if ashiok {
            put(&mut state, P0, "Sol Ring", Zone::Library);
            put_ashiok(&mut state, P1);
        }
        let library = state.players[0].library.len();
        let spell = put(&mut state, P0, "Transmute Artifact", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::U; 2], 3);
        cast(&mut state, spell, &[]);
        offer(&mut state);
        choose(&mut state, &[mox]);
        settled(&mut state);
        assert_eq!(zone(&state, mox), Zone::Graveyard);
        assert_eq!(state.players[0].library.len(), library);
    }
}

/// A token that copies nothing has mana value 0, and so has a land that is
/// an artifact for the moment.
#[test]
fn popular_transmute_artifact_tokens_and_animated_lands_have_mana_value_zero() {
    let mut state = game(P0);
    let token = put(&mut state, P0, "Construct Token", Zone::Battlefield);
    state.objects.get_mut(token).v4.is_token = true;
    let ring = put(&mut state, P0, "Sol Ring", Zone::Library);
    transmute(&mut state, P0, 1, token, Some(ring));
    asks_to_pay(&mut state, ring);
    choose(&mut state, &[ring]);
    settled(&mut state);
    assert_eq!(zone(&state, ring), Zone::Battlefield);
    assert_eq!(state.players[0].mana_pool, [0; 6]);

    let mut state = game(P0);
    let coating = put(&mut state, P0, "Liquimetal Coating", Zone::Battlefield);
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    next(&mut state);
    act(&mut state, Action::ActivateAbility(coating, 0));
    match next(&mut state) {
        Decision::ChooseTargets { .. } => {
            act(&mut state, Action::ChooseTarget(Target::Object(forest)))
        }
        other => panic!("{other:?}"),
    }
    settled(&mut state);
    let ring = put(&mut state, P0, "Sol Ring", Zone::Library);
    transmute(&mut state, P0, 1, forest, Some(ring));
    asks_to_pay(&mut state, ring);
    assert_eq!(zone(&state, forest), Zone::Graveyard);
}

/// Phyrexian Metamorph asks what it copies before it enters, and the engine
/// runs the paying step again with the answer. The four mana are paid once.
#[test]
fn popular_transmute_artifact_metamorph_copies_after_one_payment() {
    for player in SEATS {
        for copies in [true, false] {
            let mut state = game(player);
            let mox = put(&mut state, player, "Mox Sapphire", Zone::Battlefield);
            let ring = put(&mut state, player.opponent(), "Sol Ring", Zone::Battlefield);
            let lands = untapped_lands(&mut state, player, 6);
            let metamorph = put(&mut state, player, "Phyrexian Metamorph", Zone::Library);
            transmute(&mut state, player, 0, mox, Some(metamorph));
            asks_to_pay(&mut state, metamorph);
            choose(&mut state, &[metamorph]);

            let copy = offer(&mut state);
            assert_eq!(copy.player, player);
            assert!(copy.cards.contains(&ring), "{copy:?}");
            assert_eq!(zone(&state, metamorph), Zone::Library);
            let mut state = restored(&state);
            if copies {
                act(&mut state, Action::ChooseEffectTarget(Target::Object(ring)));
            } else {
                act(&mut state, Action::FinishEffectSelection);
            }
            settled(&mut state);
            assert_eq!(tapped(&state, &lands), 4, "copies: {copies}");
            let library = state.players[player.index()].library.len();
            assert_eq!(library, 20, "copies: {copies}");
            if copies {
                assert_eq!(zone(&state, metamorph), Zone::Battlefield);
                assert_eq!(state.objects.get(metamorph).card_def, id("Sol Ring"));
            } else {
                assert_eq!(zone(&state, metamorph), Zone::Graveyard, "a 0/0");
            }
            assert!(state.known_library_cards(P0, player).is_empty());
        }
    }
}

/// Without a difference to pay, Phyrexian Metamorph asks the same question
/// and enters once. A sacrificed Blightsteel Colossus is shuffled into the
/// library, where the search can find it.
#[test]
fn popular_transmute_artifact_metamorph_copies_without_a_payment() {
    for (given, returns) in [("The One Ring", false), ("Blightsteel Colossus", true)] {
        let mut state = game(P0);
        let given = put(&mut state, P0, given, Zone::Battlefield);
        let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
        let lands = untapped_lands(&mut state, P0, 6);
        let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Library);
        transmute(&mut state, P0, 0, given, Some(metamorph));
        let copy = offer(&mut state);
        assert_eq!(copy.player, P0);
        assert!(copy.cards.contains(&ring), "{copy:?}");
        assert_eq!(zone(&state, metamorph), Zone::Library);
        let mut state = restored(&state);
        act(&mut state, Action::ChooseEffectTarget(Target::Object(ring)));
        settled(&mut state);
        assert_eq!(zone(&state, metamorph), Zone::Battlefield);
        assert_eq!(state.objects.get(metamorph).card_def, id("Sol Ring"));
        assert_eq!(tapped(&state, &lands), 0);
        assert_eq!(state.players[0].library.contains(&given), returns);
        let library = state.players[0].library.len();
        assert_eq!(library, 20 + usize::from(returns));
        assert!(state.known_library_cards(P0, P0).is_empty());
    }
}

/// One way to pay for Time Vault with a sacrificed Mox: the sources, which of
/// them are used, the life after it and the mana left over.
type Payment = (&'static [&'static str], &'static [usize], i32, u8);

/// Mana whose price is more than a tap pays the difference too, but only as
/// much of it as is needed and only where the tapped lands are too few.
#[test]
fn popular_transmute_artifact_pays_with_ancient_tomb_city_and_the_lotuses() {
    let cases: [Payment; 8] = [
        (&["Ancient Tomb"], &[0], 18, 0),
        (&["City of Traitors"], &[0], 20, 0),
        (&["Black Lotus"], &[0], 20, 1),
        (&["Lotus Petal", "Black Lotus"], &[1], 20, 1),
        (&["Lotus Petal", "Island"], &[0, 1], 20, 0),
        (&["Lotus Petal", "Lotus Petal"], &[0, 1], 20, 0),
        (&["Ancient Tomb", "City of Traitors"], &[1], 20, 0),
        (
            &["Ancient Tomb", "Black Lotus", "Island", "Island"],
            &[2, 3],
            20,
            0,
        ),
    ];
    for (names, used, life, left) in cases {
        let mut state = game(P0);
        let mox = put(&mut state, P0, "Mox Sapphire", Zone::Battlefield);
        state.objects.get_mut(mox).tapped = true;
        let sources = names
            .iter()
            .map(|name| put(&mut state, P0, name, Zone::Battlefield))
            .collect::<Vec<_>>();
        let vault = put(&mut state, P0, "Time Vault", Zone::Library);
        transmute(&mut state, P0, 0, mox, Some(vault));
        // Nothing is used before the answer.
        asks_to_pay(&mut state, vault);
        assert_eq!(state.players[0].life, 20, "{names:?}");
        assert!(all_in(&state, &sources, Zone::Battlefield), "{names:?}");
        assert_eq!(tapped(&state, &sources), 0, "{names:?}");
        choose(&mut state, &[vault]);
        settled(&mut state);
        assert_eq!(zone(&state, vault), Zone::Battlefield, "{names:?}");
        for (index, &source) in sources.iter().enumerate() {
            let gone = zone(&state, source) == Zone::Graveyard;
            let is_used = gone || state.objects.get(source).tapped;
            assert_eq!(is_used, used.contains(&index), "{names:?}: {index}");
            assert_eq!(gone, is_used && names[index].contains("Lotus"));
        }
        assert_eq!(state.players[0].life, life, "{names:?}");
        let floating = state.players[0].mana_pool.iter().sum::<u8>();
        assert_eq!(floating, left, "{names:?}");
    }

    // A tapped Ancient Tomb doesn't count against the life budget for an
    // untapped one.
    let mut state = game(P0);
    state.players[0].life = 4;
    let mox = put(&mut state, P0, "Mox Sapphire", Zone::Battlefield);
    let spent_tomb = put(&mut state, P0, "Ancient Tomb", Zone::Battlefield);
    state.objects.get_mut(spent_tomb).tapped = true;
    let ready_tomb = put(&mut state, P0, "Ancient Tomb", Zone::Battlefield);
    let vault = put(&mut state, P0, "Time Vault", Zone::Library);
    transmute(&mut state, P0, 0, mox, Some(vault));
    asks_to_pay(&mut state, vault);
    choose(&mut state, &[vault]);
    settled(&mut state);
    assert_eq!(zone(&state, vault), Zone::Battlefield);
    assert!(state.objects.get(ready_tomb).tapped);
    assert_eq!(state.players[0].life, 2);

    // Too little mana, or Ancient Tomb's damage would end the game: there is
    // no question, and nothing is used.
    for (source, life) in [("Lotus Petal", 20), ("Ancient Tomb", 2)] {
        let mut state = game(P0);
        state.players[0].life = life;
        let mox = put(&mut state, P0, "Mox Sapphire", Zone::Battlefield);
        let source = put(&mut state, P0, source, Zone::Battlefield);
        let vault = put(&mut state, P0, "Time Vault", Zone::Library);
        transmute(&mut state, P0, 0, mox, Some(vault));
        settled(&mut state);
        assert_eq!(zone(&state, vault), Zone::Graveyard);
        assert_eq!(zone(&state, source), Zone::Battlefield);
        assert_eq!(tapped(&state, &[source]), 0);
        assert_eq!(state.players[0].life, life);
    }
}

/// The engine runs the paying step again with Phyrexian Metamorph's answer.
/// Ancient Tomb's damage and Black Lotus's mana still come once.
#[test]
fn popular_transmute_artifact_metamorph_uses_ancient_tomb_and_black_lotus_once() {
    let mut state = game(P0);
    let mox = put(&mut state, P0, "Mox Sapphire", Zone::Battlefield);
    let tomb = put(&mut state, P0, "Ancient Tomb", Zone::Battlefield);
    let lotus = put(&mut state, P0, "Black Lotus", Zone::Battlefield);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Library);
    let spell = transmute(&mut state, P0, 0, mox, Some(metamorph));
    asks_to_pay(&mut state, metamorph);
    choose(&mut state, &[metamorph]);
    // The Lotus is gone by then, so it can't be copied.
    assert_eq!(offer(&mut state).cards, vec![ring]);
    let mut state = restored(&state);
    act(&mut state, Action::ChooseEffectTarget(Target::Object(ring)));
    settled(&mut state);
    assert_eq!(state.objects.get(metamorph).card_def, id("Sol Ring"));
    assert!(state.objects.get(tomb).tapped);
    let seat = &state.players[0];
    assert_eq!(seat.life, 18);
    assert_eq!(
        sorted(seat.graveyard.clone()),
        sorted(vec![mox, lotus, spell])
    );
    assert_eq!(seat.mana_pool.iter().sum::<u8>(), 1);
}

/// Grafdigger's Cage keeps a creature card in the library, and Containment
/// Priest exiles it. A difference that was paid stays paid, and Metamorph has
/// nothing to ask. Unpaid, the card goes to the graveyard as always.
#[test]
fn popular_transmute_artifact_cage_and_priest_stop_a_creature() {
    for (hate, stopped) in [
        ("Grafdigger's Cage", Zone::Library),
        ("Containment Priest", Zone::Exile),
    ] {
        // (sacrificed, whether the difference is paid, lands tapped, end)
        for (given, pays, spent, end) in [
            ("Mox Sapphire", Some(true), 4, stopped),
            ("Mox Sapphire", Some(false), 0, Zone::Graveyard),
            ("The One Ring", None, 0, stopped),
        ] {
            let label = format!("{hate}, {given}, {pays:?}");
            let mut state = game(P0);
            put(&mut state, P1, hate, Zone::Battlefield);
            let given = put(&mut state, P0, given, Zone::Battlefield);
            let lands = untapped_lands(&mut state, P0, 6);
            let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Library);
            transmute(&mut state, P0, 0, given, Some(metamorph));
            if let Some(pays) = pays {
                asks_to_pay(&mut state, metamorph);
                let picked = [metamorph];
                choose(&mut state, if pays { &picked } else { &[] });
            }
            settled(&mut state);
            assert_eq!(zone(&state, metamorph), end, "{label}");
            assert_eq!(tapped(&state, &lands), spent, "{label}");
            for viewer in SEATS {
                assert!(state.known_library_cards(viewer, P0).is_empty(), "{label}");
            }
        }
    }
}

/// The other artifacts with a question of their own ask it: Pithing Needle
/// after a paid difference, the two Moxen after an equal exchange.
#[test]
fn popular_transmute_artifact_found_cards_ask_their_own_questions() {
    let start = |found: &str| {
        let mut state = game(P0);
        let mox = put(&mut state, P0, "Mox Sapphire", Zone::Battlefield);
        let land = put(&mut state, P0, "Island", Zone::Hand);
        let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
        let found = put(&mut state, P0, found, Zone::Library);
        transmute(&mut state, P0, 3, mox, Some(found));
        (state, found, land, bolt)
    };

    let (mut state, needle, ..) = start("Pithing Needle");
    asks_to_pay(&mut state, needle);
    choose(&mut state, &[needle]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectOption {
            player: P0, source, ..
        }) => assert_eq!(source, needle),
        other => panic!("expected the Needle's name, got {other:?}"),
    }
    let mut state = restored(&state);
    act(&mut state, Action::ChooseEffectOption(0));
    settled(&mut state);
    assert_eq!(zone(&state, needle), Zone::Battlefield);
    assert_eq!(state.players[0].mana_pool[ManaColor::C.pool_index()], 2);

    for discards in [true, false] {
        let (mut state, diamond, land, _) = start("Mox Diamond");
        match settle(&mut state) {
            Some(Decision::ChooseEffectOption {
                player: P0,
                option_count: 2,
                ..
            }) => {}
            other => panic!("expected Mox Diamond's discard, got {other:?}"),
        }
        let mut state = restored(&state);
        act(&mut state, Action::ChooseEffectOption(u16::from(discards)));
        settled(&mut state);
        let (mox_zone, land_zone) = if discards {
            (Zone::Battlefield, Zone::Graveyard)
        } else {
            (Zone::Graveyard, Zone::Hand)
        };
        assert_eq!(zone(&state, diamond), mox_zone);
        assert_eq!(zone(&state, land), land_zone);
    }

    let (mut state, chrome, _, bolt) = start("Chrome Mox");
    let imprint = offer(&mut state);
    assert_eq!((imprint.player, imprint.cards), (P0, vec![bolt]));
    choose(&mut state, &[bolt]);
    settled(&mut state);
    assert_eq!(zone(&state, chrome), Zone::Battlefield);
    assert_eq!(zone(&state, bolt), Zone::Exile);
}

/// The search and the question whether to pay show the opponent nothing. The
/// card is seen where it goes.
#[test]
fn popular_transmute_artifact_the_opponent_sees_only_where_the_card_goes() {
    let at_search = |library: &[&str]| {
        let mut state = game(P0);
        let mox = put(&mut state, P0, "Mox Sapphire", Zone::Battlefield);
        let library = set_library(&mut state, P0, library);
        let spell = put(&mut state, P0, "Transmute Artifact", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::U; 2], 3);
        cast(&mut state, spell, &[]);
        offer(&mut state);
        choose(&mut state, &[mox]);
        offer(&mut state);
        (state, library)
    };
    let (one, _) = at_search(&["Island", "Swamp", "Sol Ring"]);
    let (three, cards) = at_search(&["Time Vault", "Pithing Needle", "Sol Ring"]);
    assert_eq!(view(&one, P1), view(&three, P1));
    assert_ne!(view(&one, P0), view(&three, P0));

    let pay_for = |card: ObjectId| {
        let mut state = three.clone();
        choose(&mut state, &[card]);
        asks_to_pay(&mut state, card);
        state
    };
    let (vault, ring) = (pay_for(cards[0]), pay_for(cards[2]));
    assert_eq!(view(&vault, P1), view(&ring, P1));
    assert_ne!(view(&vault, P0), view(&ring, P0));

    let mut state = ring;
    choose(&mut state, &[]);
    settled(&mut state);
    let seen = view(&state, P1)["projection"]["graveyards"][0].to_string();
    assert!(
        seen.contains(&format!("\"arena_id\":{}", cards[2].0)),
        "{seen}"
    );
}
