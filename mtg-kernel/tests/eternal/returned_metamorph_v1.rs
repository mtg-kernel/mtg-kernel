//! Phyrexian Metamorph copies a permanent once, as it enters (CR 707.2). What
//! happens to that permanent later never changes the copy.
//!
//! The engine checks the record of a Metamorph that entered without being
//! cast before every answer, for the rest of the game. That check follows
//! the copied card's later moves. A draw and a cast are logged without a
//! zone change, and phasing is no move at all. So the game has to play on
//! after each of them, and a record that is off by one move has to be
//! refused.
//!
//! Every game is played for both players. Each saves the game after the
//! moment in question, loads it and plays on.

use mtg_kernel::card_def::{card_id_by_name, CardType, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{
    object_is_phased_out, GameObject, GameState, ObjectStateV4, Step, Target, Zone,
};

const STRIX: &str = "Baleful Strix";

/// How the Metamorph gets onto the battlefield.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    /// It is cast. The engine keeps no such record then.
    Cast,
    /// Reanimate returns it.
    Returned,
    /// Goblin Welder trades another artifact for it.
    Welded,
    /// Goblin Welder trades the copied artifact itself for it.
    Traded,
}

/// Entries that leave the copied card on the battlefield.
const BESIDE: [Entry; 3] = [Entry::Cast, Entry::Returned, Entry::Welded];

/// Plays `game` for both players and each of `entries`.
fn each_game(entries: &[Entry], game: impl Fn(PlayerId, Entry)) {
    for player in [PlayerId::P0, PlayerId::P1] {
        for &entry in entries {
            println!("{player:?}, {entry:?}: start");
            game(player, entry);
            println!("{player:?}, {entry:?}: played to the end");
        }
    }
}

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

/// `player`'s first main phase. Each library is `islands` Islands.
fn game(player: PlayerId, islands: usize) -> GameState {
    let library = vec![id("Island"); islands];
    let mut state = GameState::new_from_libraries(
        &library,
        &library,
        |id| CARD_DEFS[usize::from(id)].object_name.into(),
        0x4539_4221_0001,
    );
    state.active_player = player;
    state.priority_player = player;
    state.step = Step::Main1;
    state
}

fn put(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = id(name);
    let object = state.objects.push(GameObject {
        card_def,
        name: CARD_DEFS[usize::from(card_def)].object_name.into(),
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

/// The Metamorph is on the battlefield as an artifact copy of the Strix.
fn assert_copy(state: &GameState, metamorph: ObjectId) {
    assert_eq!(zone(state, metamorph), Zone::Battlefield);
    assert_eq!(state.objects.get(metamorph).card_def, id(STRIX));
    assert!(engine::object_has_type(
        state,
        metamorph,
        CardType::Artifact
    ));
}

/// The next decision, which must not be a halt.
fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(
        !matches!(decision, Decision::Halted { .. }),
        "the game stopped: {decision:?}\nin {:?}'s {:?}, last event: {:?}",
        state.active_player,
        state.step,
        state.engine.event_history.last(),
    );
    decision
}

/// Answers the next decision with `action`.
fn act(state: &mut GameState, action: Action) {
    next(state);
    engine::step(state, action.clone()).unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

/// Passes, doesn't attack or block, takes no optional target and otherwise
/// gives the first legal answer.
fn default_answer(decision: &Decision) -> Action {
    match decision {
        Decision::CastSpellOrPass { .. } => Action::Pass,
        Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
        Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
        Decision::OrderTriggers { pending, .. } => {
            Action::OrderTriggers((0..pending.len()).collect())
        }
        Decision::ChooseTargets {
            can_finish: true, ..
        }
        | Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        Decision::ChooseTargets { legal_targets, .. } => Action::ChooseTarget(legal_targets[0]),
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            Action::ChooseEffectTarget(legal_targets[0])
        }
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
        Decision::Discard { count, choices, .. } => {
            Action::Discard(choices.iter().copied().take(*count as usize).collect())
        }
        other => panic!("unexpected choice: {other:?}"),
    }
}

/// Plays on with the default answers until `stop` holds at a decision.
fn play_until(state: &mut GameState, stop: impl Fn(&GameState, &Decision) -> bool) {
    for _ in 0..400 {
        let decision = next(state);
        if stop(state, &decision) {
            return;
        }
        act(state, default_answer(&decision));
    }
    panic!("the game never got there");
}

/// Priority with nothing on the stack or waiting to go there.
fn idle(state: &GameState, decision: &Decision) -> bool {
    matches!(decision, Decision::CastSpellOrPass { .. })
        && state.stack.is_empty()
        && state.engine.pending_triggers.is_empty()
        && state.engine.pending_effect.is_none()
}

/// Plays on to `player`'s next first main phase.
fn to_next_main(state: &mut GameState, player: PlayerId) {
    play_until(state, |state, _| state.active_player != player);
    play_until(state, |state, decision| {
        state.active_player == player && state.step == Step::Main1 && idle(state, decision)
    });
}

/// Saves the game and loads it. The game and the loaded one then play on
/// alike to `player`'s next first main phase.
fn save_load_and_play_on(state: &mut GameState, player: PlayerId) {
    let save = serde_json::to_vec(state).unwrap();
    let mut loaded: GameState = serde_json::from_slice(&save).unwrap();
    assert_eq!(loaded.state_hash(), state.state_hash());
    to_next_main(state, player);
    to_next_main(&mut loaded, player);
    assert_eq!(loaded.state_hash(), state.state_hash());
}

fn choose(state: &mut GameState, targets: &[Target]) {
    for &target in targets {
        match next(state) {
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&target) => {
                act(state, Action::ChooseTarget(target));
            }
            other => panic!("expected the target {target:?}, got {other:?}"),
        }
    }
}

fn cast(state: &mut GameState, spell: ObjectId, targets: &[Target]) {
    match next(state) {
        Decision::CastSpellOrPass {
            castable_spells, ..
        } if castable_spells.contains(&spell) => {}
        other => panic!("{spell:?} is not castable: {other:?}"),
    }
    act(state, Action::CastSpell(spell));
    choose(state, targets);
}

fn activate(state: &mut GameState, source: ObjectId, targets: &[Target]) {
    match next(state) {
        Decision::CastSpellOrPass {
            activatable_abilities,
            ..
        } if activatable_abilities.contains(&(source, 0)) => {}
        other => panic!("{source:?} has no ability to use: {other:?}"),
    }
    act(state, Action::ActivateAbility(source, 0));
    choose(state, targets);
}

/// `player` casts a Baleful Strix, and Phyrexian Metamorph enters as a copy of
/// it. The Strix first, then the Metamorph.
fn enter_copying_strix(state: &mut GameState, player: PlayerId, entry: Entry) -> [ObjectId; 2] {
    let strix = put(state, player, STRIX, Zone::Hand);
    cast_strix(state, player, strix);
    let from = match entry {
        Entry::Cast => Zone::Hand,
        _ => Zone::Graveyard,
    };
    let metamorph = put(state, player, "Phyrexian Metamorph", from);
    match entry {
        Entry::Cast => {
            pool(state, player, &[ManaColor::U], 3);
            cast(state, metamorph, &[]);
        }
        Entry::Returned => {
            let reanimate = put(state, player, "Reanimate", Zone::Hand);
            pool(state, player, &[ManaColor::B], 0);
            cast(state, reanimate, &[Target::Object(metamorph)]);
        }
        Entry::Welded | Entry::Traded => {
            let welder = put(state, player, "Goblin Welder", Zone::Battlefield);
            let traded = match entry {
                Entry::Traded => strix,
                _ => put(state, player, "Mind Stone", Zone::Battlefield),
            };
            activate(state, welder, &[traded, metamorph].map(Target::Object));
        }
    }
    play_until(
        state,
        |_, decision| matches!(decision, Decision::ChooseEffectTargets { source, .. } if *source == metamorph),
    );
    act(state, Action::ChooseEffectTarget(Target::Object(strix)));
    play_until(state, idle);
    assert_copy(state, metamorph);
    let left = match entry {
        Entry::Traded => Zone::Graveyard,
        _ => Zone::Battlefield,
    };
    assert_eq!(zone(state, strix), left);
    [strix, metamorph]
}

/// Aether Spellbomb returns the Strix to its owner's hand.
fn bounce(state: &mut GameState, player: PlayerId, strix: ObjectId) {
    let bomb = put(state, player, "Aether Spellbomb", Zone::Battlefield);
    pool(state, player, &[ManaColor::U], 0);
    activate(state, bomb, &[Target::Object(strix)]);
    play_until(state, idle);
    assert_eq!(zone(state, strix), Zone::Hand);
}

/// The Strix is cast from the zone it is in, and enters.
fn cast_strix(state: &mut GameState, player: PlayerId, strix: ObjectId) {
    pool(state, player, &[ManaColor::U, ManaColor::B], 0);
    cast(state, strix, &[]);
    play_until(state, idle);
    assert_eq!(zone(state, strix), Zone::Battlefield);
}

/// Timetwister shuffles the Strix away, and `player` draws it, because the
/// hand, graveyard and library hold exactly seven cards.
fn draw_strix(state: &mut GameState, player: PlayerId, strix: ObjectId) {
    let twister = put(state, player, "Timetwister", Zone::Hand);
    pool(state, player, &[ManaColor::U], 2);
    cast(state, twister, &[]);
    play_until(state, idle);
    assert_eq!(state.players[player.index()].hand.len(), 7);
    assert_eq!(zone(state, strix), Zone::Hand);
}

/// A game in which `draw_strix` finds exactly seven cards of `player`.
/// The other player has enough to draw.
fn seven_cards(player: PlayerId, entry: Entry) -> GameState {
    // Beside the Islands: the Strix, and in the graveyard Aether Spellbomb and
    // Reanimate or Mind Stone. A traded Strix needs no Spellbomb.
    let mut state = game(
        player,
        match entry {
            Entry::Cast => 5,
            Entry::Returned | Entry::Welded => 4,
            Entry::Traded => 6,
        },
    );
    for _ in 0..10 {
        put(&mut state, player.opponent(), "Island", Zone::Library);
    }
    state
}

#[test]
fn returned_metamorph_plays_on_beside_the_copied_card() {
    each_game(&BESIDE, |player, entry| {
        let mut state = game(player, 20);
        let [strix, metamorph] = enter_copying_strix(&mut state, player, entry);
        save_load_and_play_on(&mut state, player);
        assert_eq!(zone(&state, strix), Zone::Battlefield);
        assert_copy(&state, metamorph);
    });
}

#[test]
fn returned_metamorph_outlasts_the_copied_card_being_cast_again() {
    each_game(&BESIDE, |player, entry| {
        let mut state = game(player, 20);
        let [strix, metamorph] = enter_copying_strix(&mut state, player, entry);
        bounce(&mut state, player, strix);
        cast_strix(&mut state, player, strix);
        assert_copy(&state, metamorph);
        save_load_and_play_on(&mut state, player);
        assert_copy(&state, metamorph);
    });
}

#[test]
fn returned_metamorph_outlasts_the_copied_card_being_drawn_again() {
    each_game(&BESIDE, |player, entry| {
        let mut state = seven_cards(player, entry);
        let [strix, metamorph] = enter_copying_strix(&mut state, player, entry);
        bounce(&mut state, player, strix);
        draw_strix(&mut state, player, strix);
        assert_copy(&state, metamorph);
        save_load_and_play_on(&mut state, player.opponent());
        assert_copy(&state, metamorph);
    });
}

#[test]
fn returned_metamorph_outlasts_the_copied_card_being_cast_from_the_graveyard() {
    each_game(&BESIDE, |player, entry| {
        let mut state = game(player, 20);
        put(
            &mut state,
            player,
            "Lurrus of the Dream-Den",
            Zone::Battlefield,
        );
        let [strix, metamorph] = enter_copying_strix(&mut state, player, entry);
        let bolt = put(&mut state, player, "Lightning Bolt", Zone::Hand);
        pool(&mut state, player, &[ManaColor::R], 0);
        cast(&mut state, bolt, &[Target::Object(strix)]);
        play_until(&mut state, idle);
        assert_eq!(zone(&state, strix), Zone::Graveyard);
        cast_strix(&mut state, player, strix);
        assert_copy(&state, metamorph);
        save_load_and_play_on(&mut state, player);
        assert_copy(&state, metamorph);
    });
}

#[test]
fn returned_metamorph_outlasts_the_copied_card_phasing_out() {
    each_game(&BESIDE, |player, entry| {
        let mut state = game(player, 20);
        let [strix, metamorph] = enter_copying_strix(&mut state, player, entry);
        let gates = put(&mut state, player, "Talon Gates of Madara", Zone::Hand);
        act(&mut state, Action::PlayLand(gates));
        choose(&mut state, &[Target::Object(strix)]);
        play_until(&mut state, idle);
        assert!(object_is_phased_out(&state, strix));
        assert_copy(&state, metamorph);
        save_load_and_play_on(&mut state, player);
        assert_eq!(zone(&state, strix), Zone::Battlefield, "phased in");
        assert_copy(&state, metamorph);
    });
}

/// Goblin Welder sacrifices the Strix in the same exchange that returns the
/// Metamorph as its copy, so the Strix's first later move comes before the
/// Metamorph's entry.
#[test]
fn returned_metamorph_outlasts_the_artifact_that_goblin_welder_traded_for_it() {
    each_game(&[Entry::Traded], |player, entry| {
        let mut state = game(player, 20);
        put(
            &mut state,
            player,
            "Lurrus of the Dream-Den",
            Zone::Battlefield,
        );
        let [strix, metamorph] = enter_copying_strix(&mut state, player, entry);
        cast_strix(&mut state, player, strix);
        assert_copy(&state, metamorph);
        save_load_and_play_on(&mut state, player);
        assert_copy(&state, metamorph);

        let mut state = seven_cards(player, entry);
        let [strix, metamorph] = enter_copying_strix(&mut state, player, entry);
        draw_strix(&mut state, player, strix);
        assert_copy(&state, metamorph);
        save_load_and_play_on(&mut state, player.opponent());
        assert_copy(&state, metamorph);
    });
}

/// A record whose count of the Strix's moves is off by one is refused, also
/// after a cast and a draw that the count has to include.
#[test]
fn returned_metamorphs_record_has_to_match_every_later_move() {
    each_game(&[Entry::Returned, Entry::Welded], |player, entry| {
        let mut games = [
            (game(player, 20), false),
            (game(player, 20), true),
            (seven_cards(player, entry), true),
        ];
        for (at, (state, moved)) in games.iter_mut().enumerate() {
            let [strix, metamorph] = enter_copying_strix(state, player, entry);
            if *moved {
                bounce(state, player, strix);
            }
            match at {
                1 => cast_strix(state, player, strix),
                2 => draw_strix(state, player, strix),
                _ => {}
            }
            assert_copy(state, metamorph);
            // Both counts of the pair move together, so only the comparison
            // with the Strix's real moves can tell.
            for (by, plays) in [(0i64, true), (1, false), (-1, false)] {
                let mut save = serde_json::to_value(&*state).unwrap();
                let mut changed = 0;
                for event in save["engine"]["event_history"].as_array_mut().unwrap() {
                    let Some(journal) = event.pointer_mut("/MeddlingMageEntryV1/journal") else {
                        continue;
                    };
                    for record in ["NoncastCopyPrepared", "MetamorphCopied"] {
                        let Some(count) = journal
                            .pointer_mut(&format!("/{record}/copy/copied/zone_change_count"))
                        else {
                            continue;
                        };
                        *count = (count.as_i64().unwrap() + by).into();
                        changed += 1;
                    }
                }
                assert_eq!(changed, 2, "the two records of the copy");
                let accepted = serde_json::from_value::<GameState>(save).is_ok_and(|mut loaded| {
                    !matches!(
                        engine::advance_until_decision(&mut loaded),
                        Decision::Halted { .. }
                    ) && engine::step(&mut loaded, Action::Pass).is_ok()
                });
                assert_eq!(accepted, plays, "game {at}, count changed by {by}");
            }
        }
    });
}
