//! Phyrexian Metamorph copies a permanent once, as it enters (707.2). What
//! happens to that permanent later never changes the copy. So the game must
//! play on when a Metamorph entered without being cast (Reanimate and Shallow
//! Grave here) and the card it copied is then cast again, drawn, phased out,
//! stops being a copy itself or changes in another legal way.
//!
//! Most games are played twice: with a Metamorph that was cast, then with one
//! that Reanimate returned. Each saves the game after the moment in question,
//! loads it and plays on.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CardType, Keywords, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::event::CommittedEvent;
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{
    object_is_phased_out, GameObject, GameState, ObjectStateV4, Step, Target, Zone,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

/// How the Metamorph gets onto the battlefield.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Cast,
    Returned,
}

/// Plays `game` with a Metamorph that is cast, then with one that Reanimate
/// returns.
fn each_entry(game: impl Fn(Entry)) {
    for entry in [Entry::Cast, Entry::Returned] {
        println!("{entry:?}: start");
        game(entry);
        println!("{entry:?}: played to the end");
    }
}

// ---- Setting up ----------------------------------------------------------------------

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

/// P0's first main phase. Each library is `islands` Islands.
fn game(islands: usize) -> GameState {
    let library = vec![id("Island"); islands];
    let mut state = GameState::new_from_libraries(
        &library,
        &library,
        |id| CARD_DEFS[usize::from(id)].object_name.into(),
        0x4539_4221_0001,
    );
    state.active_player = P0;
    state.priority_player = P0;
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

/// Adds mana to P0's pool.
fn pool(state: &mut GameState, colored: &[ManaColor], colorless: u8) {
    let pool = &mut state.players[P0.index()].mana_pool;
    for color in colored {
        pool[color.pool_index()] += 1;
    }
    pool[ManaColor::C.pool_index()] += colorless;
}

// ---- Reading the game ----------------------------------------------------------------

fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
}

/// The name of the card `object` is now, as a copy or by itself.
fn card(state: &GameState, object: ObjectId) -> &'static str {
    CARD_DEFS[usize::from(state.objects.get(object).card_def)].name
}

fn has_type(state: &GameState, object: ObjectId, card_type: CardType) -> bool {
    engine::object_has_type(state, object, card_type)
}

fn power_toughness(state: &GameState, object: ObjectId) -> (i32, i32) {
    (
        engine::effective_power(state, object),
        engine::effective_toughness(state, object),
    )
}

fn attached_to(state: &GameState, object: ObjectId) -> Option<ObjectId> {
    state
        .objects
        .get(object)
        .v4
        .attached_to
        .map(|link| link.object)
}

/// P0's tokens on the battlefield.
fn tokens(state: &GameState) -> Vec<ObjectId> {
    state.players[P0.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&object| state.objects.get(object).v4.is_token)
        .collect()
}

/// The Metamorph is on the battlefield as an artifact copy of `name`.
fn assert_copy(state: &GameState, metamorph: ObjectId, name: &str) {
    assert_eq!(zone(state, metamorph), Zone::Battlefield);
    assert_eq!(card(state, metamorph), name);
    assert!(has_type(state, metamorph, CardType::Artifact));
}

// ---- Playing -------------------------------------------------------------------------

/// The next decision, which must not be a halt.
fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    if matches!(decision, Decision::Halted { .. }) {
        let stack: Vec<_> = state
            .stack
            .iter()
            .map(|item| card(state, item.source))
            .collect();
        panic!(
            "the game stopped: {decision:?}\nin {:?}'s {:?}, on the stack: {stack:?}\nlast event: {:?}\nreason: {}",
            state.active_player,
            state.step,
            state.engine.event_history.last(),
            reason(state),
        );
    }
    decision
}

/// Why the game stopped. The driver doesn't say, but the refusal of an answer
/// does. To get a decision to answer, this hides the two records of a returned
/// Metamorph's copy while the driver runs, and then puts them back.
fn reason(stopped: &GameState) -> String {
    if stopped.engine.halted.is_some() {
        return "the last event was refused as it happened".into();
    }
    let mut state = stopped.clone();
    let mut hidden = Vec::new();
    for (at, event) in state.engine.event_history.iter_mut().enumerate() {
        if matches!(event, CommittedEvent::MeddlingMageEntryV1 { .. }) {
            let nothing = CommittedEvent::LifeGain {
                player: P0,
                amount: 0,
            };
            hidden.push((at, std::mem::replace(event, nothing)));
        }
    }
    let decision = engine::advance_until_decision(&mut state);
    if matches!(decision, Decision::Halted { .. }) {
        return "not the records of a returned Metamorph's copy".into();
    }
    for (at, record) in hidden {
        state.engine.event_history[at] = record;
    }
    match engine::step(&mut state, default_answer(&decision)) {
        Ok(()) => "none, the answer was taken".into(),
        Err(refusal) => refusal,
    }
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

/// Plays on until `stop` holds at a decision, answering with `answer`, else
/// with the default answer.
fn play_until(
    state: &mut GameState,
    stop: impl Fn(&GameState, &Decision) -> bool,
    mut answer: impl FnMut(&GameState, &Decision) -> Option<Action>,
) {
    for _ in 0..400 {
        let decision = next(state);
        if stop(state, &decision) {
            return;
        }
        let action = answer(state, &decision).unwrap_or_else(|| default_answer(&decision));
        act(state, action);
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

fn settle(state: &mut GameState) {
    play_until(state, idle, |_, _| None);
}

/// Plays on to `player`'s next first main phase.
fn to_next_main(state: &mut GameState, player: PlayerId) {
    play_until(state, |state, _| state.active_player != player, |_, _| None);
    play_until(
        state,
        |state, decision| {
            state.active_player == player && state.step == Step::Main1 && idle(state, decision)
        },
        |_, _| None,
    );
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
        other => panic!("{} is not castable: {other:?}", card(state, spell)),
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
        other => panic!("{} has no ability to use: {other:?}", card(state, source)),
    }
    act(state, Action::ActivateAbility(source, 0));
    choose(state, targets);
}

/// P0 attacks with `attacker` and plays on to the second main phase.
fn attack(
    state: &mut GameState,
    attacker: ObjectId,
    answer: impl FnMut(&GameState, &Decision) -> Option<Action>,
) {
    play_until(
        state,
        |_, decision| matches!(decision, Decision::DeclareAttackers { .. }),
        |_, _| None,
    );
    act(state, Action::DeclareAttackers(vec![attacker]));
    play_until(
        state,
        |state, decision| state.step == Step::Main2 && idle(state, decision),
        answer,
    );
}

// ---- The Metamorph -------------------------------------------------------------------

/// P0 casts Phyrexian Metamorph, or Reanimate at the one in their graveyard,
/// and keeps priority.
fn announce(state: &mut GameState, entry: Entry) -> ObjectId {
    match entry {
        Entry::Cast => {
            let metamorph = put(state, P0, "Phyrexian Metamorph", Zone::Hand);
            pool(state, &[ManaColor::U], 3);
            cast(state, metamorph, &[]);
            metamorph
        }
        Entry::Returned => {
            let metamorph = put(state, P0, "Phyrexian Metamorph", Zone::Graveyard);
            let reanimate = put(state, P0, "Reanimate", Zone::Hand);
            pool(state, &[ManaColor::B], 0);
            cast(state, reanimate, &[Target::Object(metamorph)]);
            metamorph
        }
    }
}

/// The announced Metamorph enters as a copy of `copied`, and the stack
/// empties. The legend rule keeps the Metamorph.
fn enter_as(state: &mut GameState, metamorph: ObjectId, copied: ObjectId) {
    play_until(
        state,
        |_, decision| matches!(decision, Decision::ChooseEffectTargets { source, .. } if *source == metamorph),
        |_, _| None,
    );
    let name = card(state, copied);
    act(state, Action::ChooseEffectTarget(Target::Object(copied)));
    play_until(state, idle, |_, decision| match decision {
        Decision::ChooseLegendPermanent { .. } => Some(Action::ChooseLegendPermanent(metamorph)),
        _ => None,
    });
    assert_copy(state, metamorph, name);
    println!("the Metamorph entered as {name}");
}

fn enter_copying(state: &mut GameState, entry: Entry, copied: ObjectId) -> ObjectId {
    let metamorph = announce(state, entry);
    enter_as(state, metamorph, copied);
    metamorph
}

// ---- Other cards ---------------------------------------------------------------------

/// Aether Spellbomb returns `creature` to its owner's hand.
fn bounce(state: &mut GameState, creature: ObjectId) {
    let bomb = put(state, P0, "Aether Spellbomb", Zone::Battlefield);
    pool(state, &[ManaColor::U], 0);
    activate(state, bomb, &[Target::Object(creature)]);
    settle(state);
    assert_eq!(zone(state, creature), Zone::Hand);
}

/// Lightning Bolt kills `creature`.
fn bolt(state: &mut GameState, creature: ObjectId) {
    let bolt = put(state, P0, "Lightning Bolt", Zone::Hand);
    pool(state, &[ManaColor::R], 0);
    cast(state, bolt, &[Target::Object(creature)]);
    settle(state);
    assert_eq!(zone(state, creature), Zone::Graveyard);
}

/// Shallow Grave is cast, to return the top creature card of P0's graveyard
/// until the next end step.
fn cast_shallow_grave(state: &mut GameState) {
    let grave = put(state, P0, "Shallow Grave", Zone::Hand);
    pool(state, &[ManaColor::B], 1);
    cast(state, grave, &[]);
}

/// P0 pays for Creeping Tar Pit's ability and keeps priority.
fn animate(state: &mut GameState, tar_pit: ObjectId) {
    pool(state, &[ManaColor::U, ManaColor::B], 1);
    activate(state, tar_pit, &[]);
}

/// Saheeli, Sublime Artificer is cast, and her -2 makes the artifact `host`
/// a copy of `model` until end of turn.
fn saheeli_copies(state: &mut GameState, host: ObjectId, model: ObjectId) {
    let saheeli = put(state, P0, "Saheeli, Sublime Artificer", Zone::Hand);
    pool(state, &[ManaColor::U, ManaColor::R], 1);
    cast(state, saheeli, &[]);
    settle(state);
    activate(
        state,
        saheeli,
        &[Target::Object(host), Target::Object(model)],
    );
    settle(state);
    assert_eq!(card(state, host), card(state, model));
}

/// Emeritus of Ideation enters prepared, and P0 casts its Ancestral Recall
/// copy from exile. That copy ceases to exist as it resolves.
fn cast_a_prepare_spell(state: &mut GameState) {
    let emeritus = put(state, P0, "Emeritus of Ideation", Zone::Hand);
    pool(state, &[ManaColor::U, ManaColor::U], 3);
    cast(state, emeritus, &[]);
    settle(state);
    let recall = state.exile[0];
    assert_eq!(card(state, recall), "Ancestral Recall");
    pool(state, &[ManaColor::U], 0);
    cast(state, recall, &[Target::Player(P0)]);
    settle(state);
    assert!(state.exile.is_empty());
}

/// With four card types in P0's graveyard, Shifting Woodland becomes a copy
/// of the Myr Enforcer there until end of turn.
fn woodland_copies_enforcer(state: &mut GameState, woodland: ObjectId) {
    let enforcer = put(state, P0, "Myr Enforcer", Zone::Graveyard);
    put(state, P0, "Island", Zone::Graveyard);
    put(state, P0, "Lightning Bolt", Zone::Graveyard);
    pool(state, &[ManaColor::G, ManaColor::G], 2);
    activate(state, woodland, &[Target::Object(enforcer)]);
    settle(state);
    assert_eq!(card(state, woodland), "Myr Enforcer");
}

/// Plays on to the next first main phase of `man`'s controller, where the
/// trigger of the Absorbing Man `man` targets `target`.
fn absorb(state: &mut GameState, man: ObjectId, target: ObjectId) {
    let player = state.objects.get(man).controller;
    let mut chosen = false;
    play_until(state, |state, _| state.active_player != player, |_, _| None);
    play_until(
        state,
        |state, decision| {
            state.active_player == player && state.step == Step::Main1 && idle(state, decision)
        },
        |_, decision| match decision {
            Decision::ChooseTargets {
                spell,
                legal_targets,
                ..
            } if *spell == man && legal_targets.contains(&Target::Object(target)) => {
                chosen = true;
                Some(Action::ChooseTarget(Target::Object(target)))
            }
            _ => None,
        },
    );
    assert!(chosen, "the trigger targeted {target:?}");
}

/// P0 casts Springheart Nantuko bestowed on `creature`.
fn bestow(state: &mut GameState, nantuko: ObjectId, creature: ObjectId) {
    pool(state, &[ManaColor::G], 1);
    cast(state, nantuko, &[]);
    match next(state) {
        Decision::ChooseSpellMode { legal_modes, .. } if legal_modes.contains(&1) => {
            act(state, Action::ChooseSpellMode(1));
        }
        other => panic!("expected the Bestow choice, got {other:?}"),
    }
    choose(state, &[Target::Object(creature)]);
    settle(state);
    assert_eq!(attached_to(state, nantuko), Some(creature));
}

/// P0 plays `land` and, if `pay`, pays {1}{G} for Springheart Nantuko's
/// landfall. A token that enters with a copy choice of its own copies the
/// first card offered. Returns the land and the one token this made.
fn landfall(state: &mut GameState, land: &str, pay: bool) -> [ObjectId; 2] {
    let land = put(state, P0, land, Zone::Hand);
    let before = tokens(state);
    if pay {
        pool(state, &[ManaColor::G], 1);
    }
    act(state, Action::PlayLand(land));
    play_until(state, idle, |state, decision| match decision {
        Decision::ChooseEffectOption { source, .. } => {
            let entering_token = state.objects.get(*source).v4.is_token;
            Some(Action::ChooseEffectOption(u16::from(
                entering_token || !pay,
            )))
        }
        _ => None,
    });
    let made: Vec<ObjectId> = tokens(state)
        .into_iter()
        .filter(|token| !before.contains(token))
        .collect();
    let [token] = made[..] else {
        panic!("expected one new token, got {made:?}");
    };
    [land, token]
}

/// P0 bestows Springheart Nantuko on Llanowar Elves, plays a Forest and pays
/// for a token copy of the Elves. Returns the Elves, Nantuko and the token.
fn nantuko_copies_elves(state: &mut GameState) -> [ObjectId; 3] {
    let elves = put(state, P0, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(state, P0, "Springheart Nantuko", Zone::Hand);
    bestow(state, nantuko, elves);
    let [_, token] = landfall(state, "Forest", true);
    assert_eq!(card(state, token), "Llanowar Elves");
    [elves, nantuko, token]
}

/// In P0's end step, Necromancy is cast and returns Gurmag Angler. As it was
/// cast at instant speed, it is sacrificed in the cleanup step.
fn necromancy_in_the_end_step(state: &mut GameState) {
    play_until(
        state,
        |state, decision| state.step == Step::End && idle(state, decision),
        |_, _| None,
    );
    let angler = put(state, P0, "Gurmag Angler", Zone::Graveyard);
    let necromancy = put(state, P0, "Necromancy", Zone::Hand);
    pool(state, &[ManaColor::B], 2);
    cast(state, necromancy, &[]);
    settle(state);
    assert_eq!(zone(state, angler), Zone::Battlefield);
    assert_eq!((state.active_player, state.step), (P0, Step::End));
}

/// Plays on to the priority that Necromancy's sacrifice gives in P0's cleanup
/// step, after the effects that last until end of turn have ended.
fn to_cleanup_priority(state: &mut GameState) {
    play_until(
        state,
        |state, decision| {
            state.step == Step::Cleanup && matches!(decision, Decision::CastSpellOrPass { .. })
        },
        |_, _| None,
    );
    assert_eq!(state.active_player, P0);
    assert_eq!(state.stack.len(), 1, "Necromancy's sacrifice");
}

// ---- The copied card stays -----------------------------------------------------------

#[test]
fn returned_metamorph_plays_on_beside_the_copied_card() {
    each_entry(|entry| {
        let mut state = game(20);
        let strix = put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
        let metamorph = enter_copying(&mut state, entry, strix);
        save_load_and_play_on(&mut state, P0);
        assert_eq!(zone(&state, strix), Zone::Battlefield);
        assert_copy(&state, metamorph, "Baleful Strix");
    });
}

// ---- The copied card moves without a recorded zone change ----------------------------

#[test]
fn returned_metamorph_outlasts_the_copied_card_being_cast_again() {
    each_entry(|entry| {
        let mut state = game(20);
        let strix = put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
        let metamorph = enter_copying(&mut state, entry, strix);
        bounce(&mut state, strix);
        pool(&mut state, &[ManaColor::U, ManaColor::B], 0);
        cast(&mut state, strix, &[]);
        settle(&mut state);
        assert_eq!(zone(&state, strix), Zone::Battlefield);
        assert_copy(&state, metamorph, "Baleful Strix");
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Baleful Strix");
    });
}

/// Timetwister shuffles the Strix away, and P0 draws it again: hand,
/// graveyard and library hold exactly seven cards.
#[test]
fn returned_metamorph_outlasts_the_copied_card_being_drawn_again() {
    each_entry(|entry| {
        // Reanimate is one more card in the graveyard.
        let mut state = game(match entry {
            Entry::Cast => 5,
            Entry::Returned => 4,
        });
        for _ in 0..10 {
            put(&mut state, P1, "Island", Zone::Library);
        }
        let strix = put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
        let metamorph = enter_copying(&mut state, entry, strix);
        bounce(&mut state, strix);
        let twister = put(&mut state, P0, "Timetwister", Zone::Hand);
        pool(&mut state, &[ManaColor::U], 2);
        cast(&mut state, twister, &[]);
        settle(&mut state);
        assert_eq!(state.players[P0.index()].hand.len(), 7);
        assert_eq!(zone(&state, strix), Zone::Hand);
        assert_copy(&state, metamorph, "Baleful Strix");
        save_load_and_play_on(&mut state, P1);
        assert_copy(&state, metamorph, "Baleful Strix");
    });
}

#[test]
fn returned_metamorph_outlasts_the_copied_card_being_cast_from_the_graveyard() {
    each_entry(|entry| {
        let mut state = game(20);
        put(&mut state, P0, "Lurrus of the Dream-Den", Zone::Battlefield);
        let strix = put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
        let metamorph = enter_copying(&mut state, entry, strix);
        bolt(&mut state, strix);
        pool(&mut state, &[ManaColor::U, ManaColor::B], 0);
        cast(&mut state, strix, &[]);
        settle(&mut state);
        assert_eq!(zone(&state, strix), Zone::Battlefield);
        assert_copy(&state, metamorph, "Baleful Strix");
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Baleful Strix");
    });
}

#[test]
fn returned_metamorph_outlasts_the_copied_card_phasing_out() {
    each_entry(|entry| {
        let mut state = game(20);
        let strix = put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
        let metamorph = enter_copying(&mut state, entry, strix);
        let gates = put(&mut state, P0, "Talon Gates of Madara", Zone::Hand);
        act(&mut state, Action::PlayLand(gates));
        choose(&mut state, &[Target::Object(strix)]);
        settle(&mut state);
        assert!(object_is_phased_out(&state, strix));
        assert_copy(&state, metamorph, "Baleful Strix");
        save_load_and_play_on(&mut state, P0);
        assert_eq!(zone(&state, strix), Zone::Battlefield, "phased in");
        assert_copy(&state, metamorph, "Baleful Strix");
    });
}

// ---- The copied land was animated ----------------------------------------------------

/// The Metamorph is a Creeping Tar Pit that is no creature. On P0's next turn
/// its own ability makes it one.
fn play_on_as_a_tar_pit(state: &mut GameState, metamorph: ObjectId) {
    assert!(has_type(state, metamorph, CardType::Land));
    assert!(!has_type(state, metamorph, CardType::Creature));
    save_load_and_play_on(state, P0);
    animate(state, metamorph);
    settle(state);
    assert_copy(state, metamorph, "Creeping Tar Pit");
    assert_eq!(power_toughness(state, metamorph), (3, 2));
}

#[test]
fn returned_metamorph_copies_a_land_animated_in_response() {
    each_entry(|entry| {
        let mut state = game(20);
        let tar_pit = put(&mut state, P0, "Creeping Tar Pit", Zone::Battlefield);
        let metamorph = announce(&mut state, entry);
        animate(&mut state, tar_pit);
        enter_as(&mut state, metamorph, tar_pit);
        play_on_as_a_tar_pit(&mut state, metamorph);
    });
}

#[test]
fn returned_metamorph_copies_an_animated_land_after_a_prepare_spell() {
    each_entry(|entry| {
        let mut state = game(20);
        let tar_pit = put(&mut state, P0, "Creeping Tar Pit", Zone::Battlefield);
        cast_a_prepare_spell(&mut state);
        animate(&mut state, tar_pit);
        settle(&mut state);
        let metamorph = enter_copying(&mut state, entry, tar_pit);
        play_on_as_a_tar_pit(&mut state, metamorph);
    });
}

// ---- The copied card was a copy only for a while -------------------------------------

#[test]
fn returned_metamorph_copies_saheelis_copy_after_a_prepare_spell() {
    each_entry(|entry| {
        let mut state = game(20);
        let stone = put(&mut state, P0, "Mind Stone", Zone::Battlefield);
        let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        cast_a_prepare_spell(&mut state);
        saheeli_copies(&mut state, stone, elves);
        let metamorph = enter_copying(&mut state, entry, stone);
        save_load_and_play_on(&mut state, P0);
        assert_eq!(card(&state, stone), "Mind Stone");
        assert_copy(&state, metamorph, "Llanowar Elves");
        assert_eq!(power_toughness(&state, metamorph), (1, 1));
    });
}

#[test]
fn returned_metamorph_outlasts_a_copied_woodland_becoming_a_land_again() {
    each_entry(|entry| {
        let mut state = game(20);
        let woodland = put(&mut state, P0, "Shifting Woodland", Zone::Battlefield);
        woodland_copies_enforcer(&mut state, woodland);
        let metamorph = enter_copying(&mut state, entry, woodland);
        to_next_main(&mut state, P1);
        assert_eq!(card(&state, woodland), "Shifting Woodland");
        assert_copy(&state, metamorph, "Myr Enforcer");
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Myr Enforcer");
        assert_eq!(power_toughness(&state, metamorph), (4, 4));
    });
}

// ---- The copied Absorbing Man changes form -------------------------------------------

/// The Metamorph is an artifact, so the Absorbing Man it copied can copy it.
#[test]
fn returned_metamorph_is_copied_by_the_absorbing_man_it_copied() {
    each_entry(|entry| {
        let mut state = game(20);
        let man = put(&mut state, P1, "Absorbing Man", Zone::Battlefield);
        let metamorph = enter_copying(&mut state, entry, man);
        absorb(&mut state, man, metamorph);
        assert!(has_type(&state, man, CardType::Artifact));
        assert_copy(&state, metamorph, "Absorbing Man");
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Absorbing Man");
        assert_eq!(power_toughness(&state, metamorph), (4, 4));
    });
}

/// P1's Absorbing Man copies one Metamorph until P1's next turn, and a second
/// Metamorph copies him before that.
#[test]
fn returned_metamorph_outlasts_the_copied_absorbing_mans_form() {
    each_entry(|entry| {
        let mut state = game(20);
        let man = put(&mut state, P1, "Absorbing Man", Zone::Battlefield);
        let first = enter_copying(&mut state, Entry::Cast, man);
        absorb(&mut state, man, first);
        to_next_main(&mut state, P0);
        let metamorph = enter_copying(&mut state, entry, man);
        assert_eq!(zone(&state, first), Zone::Graveyard, "the legend rule");
        assert!(has_type(&state, man, CardType::Artifact));
        to_next_main(&mut state, P1);
        assert!(
            !has_type(&state, man, CardType::Artifact),
            "his copy has ended"
        );
        assert_copy(&state, metamorph, "Absorbing Man");
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Absorbing Man");
        assert_eq!(power_toughness(&state, metamorph), (4, 4));
    });
}

/// A Metamorph that is an Absorbing Man targets itself, and a second
/// Metamorph copies it.
#[test]
fn returned_metamorph_copies_an_absorbing_man_that_copied_itself() {
    each_entry(|entry| {
        let mut state = game(20);
        let man = put(&mut state, P1, "Absorbing Man", Zone::Battlefield);
        let first = enter_copying(&mut state, Entry::Cast, man);
        absorb(&mut state, first, first);
        let metamorph = enter_copying(&mut state, entry, first);
        assert_eq!(zone(&state, first), Zone::Graveyard, "the legend rule");
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Absorbing Man");
        assert_eq!(power_toughness(&state, metamorph), (4, 4));
    });
}

// ---- The copied token was made by Springheart Nantuko --------------------------------

#[test]
fn returned_metamorph_outlasts_the_creature_nantuko_enchanted() {
    each_entry(|entry| {
        let mut state = game(20);
        let [elves, nantuko, token] = nantuko_copies_elves(&mut state);
        let metamorph = enter_copying(&mut state, entry, token);
        bolt(&mut state, elves);
        assert_eq!(attached_to(&state, nantuko), None);
        assert_copy(&state, metamorph, "Llanowar Elves");
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Llanowar Elves");
    });
}

#[test]
fn returned_metamorph_outlasts_nantuko_falling_off() {
    each_entry(|entry| {
        let mut state = game(20);
        let giver = put(&mut state, P0, "Giver of Runes", Zone::Battlefield);
        let [elves, nantuko, token] = nantuko_copies_elves(&mut state);
        let metamorph = enter_copying(&mut state, entry, token);
        activate(&mut state, giver, &[Target::Object(elves)]);
        play_until(&mut state, idle, |_, decision| match decision {
            // White, blue, black, red, green, colorless.
            Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(4)),
            _ => None,
        });
        assert_eq!(attached_to(&state, nantuko), None);
        assert_eq!(zone(&state, nantuko), Zone::Battlefield);
        assert_copy(&state, metamorph, "Llanowar Elves");
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Llanowar Elves");
    });
}

/// Nantuko makes a Green Insect, is bestowed on it and copies it.
#[test]
fn returned_metamorph_copies_nantukos_copy_of_its_own_insect() {
    each_entry(|entry| {
        let mut state = game(20);
        let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Hand);
        pool(&mut state, &[ManaColor::G], 1);
        // With no creature to enchant there is no Bestow choice.
        cast(&mut state, nantuko, &[]);
        settle(&mut state);
        let [_, insect] = landfall(&mut state, "Forest", false);
        bounce(&mut state, nantuko);
        bestow(&mut state, nantuko, insect);
        to_next_main(&mut state, P0);
        let [_, token] = landfall(&mut state, "Forest", true);
        let metamorph = enter_copying(&mut state, entry, token);
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Green Insect Token");
        assert!(!state.objects.get(metamorph).v4.is_token);
    });
}

/// The land that triggered Nantuko becomes a creature that is no land.
#[test]
fn returned_metamorph_outlasts_the_land_that_triggered_nantuko() {
    each_entry(|entry| {
        let mut state = game(20);
        let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Hand);
        bestow(&mut state, nantuko, elves);
        let [woodland, token] = landfall(&mut state, "Shifting Woodland", true);
        let metamorph = enter_copying(&mut state, entry, token);
        woodland_copies_enforcer(&mut state, woodland);
        assert!(!has_type(&state, woodland, CardType::Land));
        assert_copy(&state, metamorph, "Llanowar Elves");
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Llanowar Elves");
    });
}

/// Nantuko makes one Green Insect and one copy of Llanowar Elves. Then Esika's
/// Chariot attacks and copies the Insect.
#[test]
fn returned_metamorph_outlasts_another_copy_of_nantukos_insect() {
    each_entry(|entry| {
        let mut state = game(20);
        let chariot = put(&mut state, P0, "Esika's Chariot", Zone::Hand);
        pool(&mut state, &[ManaColor::G], 3);
        cast(&mut state, chariot, &[]);
        settle(&mut state);
        let cats = tokens(&state);
        let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Hand);
        bestow(&mut state, nantuko, elves);
        let [_, insect] = landfall(&mut state, "Forest", false);
        assert_eq!(card(&state, insect), "Green Insect Token");
        to_next_main(&mut state, P0);
        let [_, token] = landfall(&mut state, "Forest", true);
        let metamorph = enter_copying(&mut state, entry, token);

        activate(&mut state, chariot, &[]);
        for cat in cats {
            act(&mut state, Action::ChooseEffectTarget(Target::Object(cat)));
        }
        act(&mut state, Action::FinishEffectSelection);
        settle(&mut state);
        let before = tokens(&state).len();
        attack(&mut state, chariot, |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(insect)) =>
            {
                Some(Action::ChooseTarget(Target::Object(insect)))
            }
            _ => None,
        });
        assert_eq!(tokens(&state).len(), before + 1, "a second Insect");
        assert_copy(&state, metamorph, "Llanowar Elves");
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Llanowar Elves");
    });
}

/// P0 casts P1's Nantuko, which Ragavan exiled. Destroyed, it is P1's again.
#[test]
fn returned_metamorph_outlasts_an_opponents_nantuko() {
    each_entry(|entry| {
        let mut state = game(20);
        let ragavan = put(
            &mut state,
            P0,
            "Ragavan, Nimble Pilferer",
            Zone::Battlefield,
        );
        let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let nantuko = put(&mut state, P1, "Springheart Nantuko", Zone::Library);
        attack(&mut state, ragavan, |_, _| None);
        assert_eq!(zone(&state, nantuko), Zone::Exile);
        bestow(&mut state, nantuko, elves);
        let [_, token] = landfall(&mut state, "Forest", true);
        let metamorph = enter_copying(&mut state, entry, token);
        let disenchant = put(&mut state, P0, "Disenchant", Zone::Hand);
        pool(&mut state, &[ManaColor::W], 1);
        cast(&mut state, disenchant, &[Target::Object(nantuko)]);
        settle(&mut state);
        assert_eq!(zone(&state, nantuko), Zone::Graveyard);
        assert_copy(&state, metamorph, "Llanowar Elves");
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Llanowar Elves");
    });
}

/// Nantuko copies Superior Spider-Man. The token enters as a copy of Llanowar
/// Elves in a graveyard, by Spider-Man's own choice.
#[test]
fn returned_metamorph_copies_nantukos_token_that_entered_as_another_copy() {
    each_entry(|entry| {
        let mut state = game(20);
        let spider_man = put(&mut state, P0, "Superior Spider-Man", Zone::Battlefield);
        put(&mut state, P1, "Llanowar Elves", Zone::Graveyard);
        let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Hand);
        bestow(&mut state, nantuko, spider_man);
        let [_, token] = landfall(&mut state, "Forest", true);
        assert_eq!(card(&state, token), "Llanowar Elves");
        assert_eq!(engine::effective_name(&state, token), "Superior Spider-Man");
        let metamorph = enter_copying(&mut state, entry, token);
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Llanowar Elves");
        // A cast Metamorph doesn't take the exceptions of a copy yet.
        if entry == Entry::Returned {
            assert_eq!(
                engine::effective_name(&state, metamorph),
                "Superior Spider-Man"
            );
            assert_eq!(power_toughness(&state, metamorph), (4, 4));
        }
    });
}

// ---- The copied card changed in the cleanup step -------------------------------------

/// Saheeli's copy ends in the cleanup step. Shallow Grave then returns the
/// Metamorph in the same step, first as a copy of Llanowar Elves, then as a
/// copy of the Mind Stone that has just stopped being one.
#[test]
fn returned_metamorph_copies_an_artifact_in_the_cleanup_step() {
    for name in ["Llanowar Elves", "Mind Stone"] {
        println!("copying {name}: start");
        let mut state = game(20);
        let stone = put(&mut state, P0, "Mind Stone", Zone::Battlefield);
        let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        saheeli_copies(&mut state, stone, elves);
        necromancy_in_the_end_step(&mut state);
        to_cleanup_priority(&mut state);
        assert_eq!(card(&state, stone), "Mind Stone");
        let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Graveyard);
        cast_shallow_grave(&mut state);
        let copied = if name == "Mind Stone" { stone } else { elves };
        enter_as(&mut state, metamorph, copied);
        save_load_and_play_on(&mut state, P1);
        assert_copy(&state, metamorph, name);
        // Shallow Grave exiles it in P1's end step.
        to_next_main(&mut state, P0);
        assert_eq!(zone(&state, metamorph), Zone::Exile);
        assert_eq!(card(&state, metamorph), "Phyrexian Metamorph");
        println!("copying {name}: played to the end");
    }
}

/// Shallow Grave returns the Metamorph in the end step, first as a copy of
/// Llanowar Elves, then as a copy of an animated land. The animation ends in
/// the cleanup step.
#[test]
fn returned_metamorph_outlasts_an_animated_land_in_the_cleanup_step() {
    for name in ["Llanowar Elves", "Creeping Tar Pit"] {
        println!("copying {name}: start");
        let mut state = game(20);
        let tar_pit = put(&mut state, P0, "Creeping Tar Pit", Zone::Battlefield);
        let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        necromancy_in_the_end_step(&mut state);
        animate(&mut state, tar_pit);
        settle(&mut state);
        let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Graveyard);
        cast_shallow_grave(&mut state);
        let copied = if name == "Creeping Tar Pit" {
            tar_pit
        } else {
            elves
        };
        enter_as(&mut state, metamorph, copied);
        to_cleanup_priority(&mut state);
        assert!(!has_type(&state, tar_pit, CardType::Creature));
        assert_copy(&state, metamorph, name);
        save_load_and_play_on(&mut state, P1);
        assert_copy(&state, metamorph, name);
        // Shallow Grave exiles it in P1's end step.
        to_next_main(&mut state, P0);
        assert_eq!(zone(&state, metamorph), Zone::Exile);
        assert_eq!(card(&state, metamorph), "Phyrexian Metamorph");
        println!("copying {name}: played to the end");
    }
}

// ---- The copied Superior Spider-Man copied a card that came back ---------------------

/// Superior Spider-Man enters as a copy of Baleful Strix in the graveyard. In
/// the first game his trigger exiles the Strix. In the second, Shallow Grave
/// returns it before that, and Saheeli makes it a copy of Llanowar Elves.
#[test]
fn returned_metamorph_copies_a_spider_man_whose_model_came_back_changed() {
    for came_back in [false, true] {
        println!("the Strix came back, {came_back}: start");
        let mut state = game(20);
        let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let strix = put(&mut state, P0, "Baleful Strix", Zone::Graveyard);
        let spider_man = put(&mut state, P0, "Superior Spider-Man", Zone::Hand);
        pool(&mut state, &[ManaColor::U, ManaColor::B], 2);
        cast(&mut state, spider_man, &[]);
        play_until(
            &mut state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { .. })
                    && zone(state, spider_man) == Zone::Battlefield
            },
            |_, decision| match decision {
                // Option 0 copies nothing, option 1 the Strix.
                Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(1)),
                _ => None,
            },
        );
        assert_eq!(card(&state, spider_man), "Baleful Strix");
        assert_eq!(zone(&state, strix), Zone::Graveyard);
        if came_back {
            cast_shallow_grave(&mut state);
            settle(&mut state);
            assert_eq!(zone(&state, strix), Zone::Battlefield);
            saheeli_copies(&mut state, strix, elves);
        } else {
            settle(&mut state);
            assert_eq!(zone(&state, strix), Zone::Exile);
        }
        let metamorph = enter_copying(&mut state, Entry::Returned, spider_man);
        save_load_and_play_on(&mut state, P0);
        assert_copy(&state, metamorph, "Baleful Strix");
        assert_eq!(
            engine::effective_name(&state, metamorph),
            "Superior Spider-Man"
        );
        assert_eq!(power_toughness(&state, metamorph), (4, 4));
        assert!(engine::has_effective_keyword(
            &state,
            metamorph,
            Keywords::FLYING
        ));
        println!("the Strix came back, {came_back}: played to the end");
    }
}
