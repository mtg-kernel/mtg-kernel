//! An older save that a corrected rule stops, and what the stop does (#1492,
//! #1519).
//!
//! While Meddling Mage's question is open, a save holds the game twice: at the
//! question, and as it was when the step that led there began. The engine
//! plays that step again and compares the whole game. If a corrected rule
//! changed something earlier in the step, an older save at the question stops,
//! even though the question is the same.
//!
//! The `1492-*` saves in `fixtures/older_saves_v1` were written by
//! `c75c24545e7c47217518d4f9b283d2005f4f50a8`. That version still recorded a
//! tap when Dispatch resolved for a creature that was already tapped. The
//! scene is Dispatch with metalcraft on a creature that wears Sheltered by
//! Ghosts, which had exiled the caster's Meddling Mage. That version loaded
//! all four saves again and went on with every letter.

#[path = "older_save_replay_v1/popular_copies_v1.rs"]
mod popular_copies_v1;

use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, UnsupportedMechanic};
use mtg_kernel::eternal_sideboard_s1b_v1::MeddlingMageNameV1;
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

struct OlderSave {
    /// Who casts Dispatch, controls Meddling Mage and answers.
    caster: PlayerId,
    /// Whether the creature was already tapped when Dispatch resolved.
    tapped: bool,
    sha256: &'static str,
    bytes: &'static [u8],
}

const OLDER_SAVES: [OlderSave; 4] = [
    OlderSave {
        caster: PlayerId::P0,
        tapped: true,
        sha256: "e0f08fb1fa8f05fb6b3248dd82cde9c3c5f4f01001070d367e411a3bbc5cc365",
        bytes: include_bytes!("../fixtures/older_saves_v1/1492-tapped-p0.json"),
    },
    OlderSave {
        caster: PlayerId::P1,
        tapped: true,
        sha256: "9a2e9a2a9d60a4efa1d41a3d146d89ac1ea37fdcf849203a9e5c13f756c47d6c",
        bytes: include_bytes!("../fixtures/older_saves_v1/1492-tapped-p1.json"),
    },
    OlderSave {
        caster: PlayerId::P0,
        tapped: false,
        sha256: "1b003974cd1544106eac52a2147cd4a6c1dbd3bcaae14ffaf639c15516e8b8ea",
        bytes: include_bytes!("../fixtures/older_saves_v1/1492-untapped-p0.json"),
    },
    OlderSave {
        caster: PlayerId::P1,
        tapped: false,
        sha256: "56ad85bae79126f5ee5526e331bfa4a6dd71cf678e4de01f386a763f41109054",
        bytes: include_bytes!("../fixtures/older_saves_v1/1492-untapped-p1.json"),
    },
];

const CREATURE: &str = "Gurmag Angler";
const MAGE: &str = "Meddling Mage";
const ARTIFACT: &str = "Basilisk Collar";
const AURA: &str = "Sheltered by Ghosts";
const SPELL: &str = "Dispatch";
const LETTER: &str = "L";
const NAME: &str = "Lightning Bolt";
/// How many letters the older version offered, in each save.
const LETTERS: usize = 26;

/// Where things are in the older saves, counted from zero. The step that ends
/// at the question began with `BEFORE` rows in the history, so its first row
/// is the tap. The row that opens the question is the last one.
const BEFORE: usize = 11;
const TAP: usize = BEFORE;
const QUESTION: usize = 15;
/// The creature is the fifth object.
const CREATURE_AT: usize = 4;
/// The place that says which row opened the question. In the present version's
/// save of the tapped creature that is one row earlier.
const QUESTION_PATH: &str =
    "/engine/linked_aura_operation_v1/pending_meddling_mage_v1/operation_history_index";

/// The refusals that a player's program gets to see.
const NOT_AT_ITS_DECISION: &str =
    "the world is not at the decision its driver issues: advance the driver first";
const NOTHING_ISSUED: &str = "no decision was issued for this answer: advance the driver first";
const NOT_OFFERED: &str = "answer is outside the decision the driver issued";

fn older_saves(tapped: bool) -> impl Iterator<Item = &'static OlderSave> {
    OLDER_SAVES
        .iter()
        .filter(move |older| older.tapped == tapped)
}

// ---- The present version plays the scene ------------------------------------------

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("no card {name}"))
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
        other => panic!("not a zone for the setup: {other:?}"),
    }
    object
}

fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(!matches!(decision, Decision::Halted { .. }), "{decision:?}");
    decision
}

fn act(state: &mut GameState, action: Action) {
    next(state);
    engine::step(state, action.clone()).unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

/// Passes until the stack is empty, or returns the first other choice.
fn settle(state: &mut GameState) -> Option<Decision> {
    for _ in 0..50 {
        match next(state) {
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                return None;
            }
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            other => return Some(other),
        }
    }
    panic!("the stack did not empty");
}

fn choose_target(state: &mut GameState, target: ObjectId) {
    let target = Target::Object(target);
    let answer = match next(state) {
        Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&target) => {
            Action::ChooseTarget(target)
        }
        Decision::ChooseEffectTargets { legal_targets, .. } if legal_targets.contains(&target) => {
            Action::ChooseEffectTarget(target)
        }
        other => panic!("expected {target:?} as a target, got {other:?}"),
    };
    act(state, answer);
}

/// `player` puts `name` on the stack with `target`. The mana pool gets {W} and
/// `colorless` first.
fn cast(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    colorless: u8,
    target: ObjectId,
) -> ObjectId {
    let spell = put(state, player, name, Zone::Hand);
    let pool = &mut state.players[player.index()].mana_pool;
    pool[ManaColor::W.pool_index()] += 1;
    pool[ManaColor::C.pool_index()] += colorless;
    act(state, Action::CastSpell(spell));
    choose_target(state, target);
    next(state);
    assert_eq!(state.objects.get(spell).zone, Zone::Stack, "{name}");
    spell
}

/// The same play that made the older saves, up to the question.
fn play(tapped: bool, caster: PlayerId) -> GameState {
    let opponent = caster.opponent();
    let name = |id: u16| CARD_DEFS[id as usize].object_name.into();
    let mut state =
        GameState::new_from_libraries_with_starting_player_v1(&[], &[], name, 0x1492, opponent);
    state.step = Step::Main1;
    for _ in 0..3 {
        put(&mut state, caster, ARTIFACT, Zone::Battlefield);
    }
    let mage = put(&mut state, caster, MAGE, Zone::Battlefield);
    let creature = put(&mut state, opponent, CREATURE, Zone::Battlefield);
    state.objects.get_mut(creature).tapped = tapped;

    let aura = cast(&mut state, opponent, AURA, 1, creature);
    assert!(settle(&mut state).is_some(), "{AURA} asks for its target");
    choose_target(&mut state, mage);
    let left = settle(&mut state);
    assert!(left.is_none(), "unexpected choice: {left:?}");
    assert_eq!(state.objects.get(mage).zone, Zone::Exile);

    // The opponent keeps the turn and passes once. Then {2} for ward.
    act(&mut state, Action::Pass);
    let spell = cast(&mut state, caster, SPELL, 2, creature);
    match settle(&mut state) {
        Some(Decision::ChooseEffectBoolean { player, source, .. }) => {
            assert_eq!((player, source), (caster, creature), "who pays for ward");
        }
        other => panic!("expected the ward payment, got {other:?}"),
    }
    act(&mut state, Action::ChooseEffectBoolean(true));
    letters(settle(&mut state), caster);
    for (object, zone) in [
        (creature, Zone::Exile),
        (aura, Zone::Graveyard),
        (mage, Zone::Exile),
        (spell, Zone::Graveyard),
    ] {
        assert_eq!(state.objects.get(object).zone, zone, "{object:?}");
    }
    state
}

// ---- The question -----------------------------------------------------------------

fn load(bytes: &[u8]) -> GameState {
    serde_json::from_slice(bytes).expect("the save loads")
}

fn save(state: &GameState) -> Vec<u8> {
    serde_json::to_vec(state).unwrap()
}

/// `caster` is asked for the first letter. Returns the offered letters.
fn letters(decision: Option<Decision>, caster: PlayerId) -> Vec<String> {
    match decision {
        Some(Decision::ChooseMeddlingMageNameV1 {
            player,
            group: None,
            options,
            ..
        }) => {
            assert_eq!(player, caster, "who names a card");
            assert_eq!(options.len(), LETTERS, "{options:?}");
            assert!(options.iter().any(|option| option == LETTER), "{options:?}");
            options
        }
        other => panic!("expected the letters, got {other:?}"),
    }
}

/// Every letter leads to its names, directly and after the game has asked
/// again. With one letter it goes on to a name and to the next menu.
fn goes_on(fresh: impl Fn() -> GameState, caster: PlayerId) {
    let offered = letters(Some(next(&mut fresh())), caster);
    for (at, letter) in offered.iter().enumerate() {
        let at = u16::try_from(at).unwrap();
        for asked in [false, true] {
            let mut game = fresh();
            if asked {
                assert_eq!(letters(Some(next(&mut game)), caster), offered);
            }
            engine::step(&mut game, Action::ChooseEffectOption(at))
                .unwrap_or_else(|error| panic!("{letter}, asked {asked}: {error}"));
            let names = match next(&mut game) {
                Decision::ChooseMeddlingMageNameV1 {
                    player,
                    group: Some(group),
                    options,
                    ..
                } => {
                    assert_eq!((player, group), (caster, at), "{letter}");
                    options
                }
                other => panic!("expected the names of {letter}, got {other:?}"),
            };
            assert!(!names.is_empty(), "no names for {letter}");
            if letter == LETTER {
                let name = names.iter().position(|name| name == NAME).expect(NAME);
                let name = u16::try_from(name).unwrap();
                act(&mut game, Action::ChooseEffectOption(name));
                named(&mut game, caster);
            }
        }
    }
}

/// Meddling Mage is back with its name, and the opponent, whose turn it is,
/// has the next ordinary menu.
fn named(game: &mut GameState, caster: PlayerId) {
    match next(game) {
        Decision::CastSpellOrPass { player, .. } => assert_eq!(player, caster.opponent()),
        other => panic!("expected the next ordinary menu, got {other:?}"),
    }
    assert!(game.stack.is_empty(), "the stack is empty");
    let names = &game.eternal_v1.as_ref().expect("the names").s1b.mage_names;
    let [(mage, name)] = names.as_slice() else {
        panic!("expected one name, got {names:?}");
    };
    assert_eq!(*name, MeddlingMageNameV1::Front(id(NAME)));
    let mage = game.objects.get(mage.object);
    assert_eq!(mage.card_def, id(MAGE));
    assert_eq!(mage.zone, Zone::Battlefield);
    assert_eq!(mage.controller, caster);
}

// ---- Comparing two saves ----------------------------------------------------------

fn json_of(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

fn history(game: &Value) -> &Vec<Value> {
    let history = &game["engine"]["event_history"];
    history.as_array().expect("the history is a list")
}

/// The open question with the game as it was when its step began.
fn pending(game: &Value) -> &Value {
    &game["engine"]["linked_aura_operation_v1"]["pending_meddling_mage_v1"]
}

/// A place in two saves, with the value of each. `None` means that a save
/// doesn't have the place at all, which isn't the same as `null`.
type Difference = (String, Option<Value>, Option<Value>);

/// Every place where the two saves differ.
fn differences(one: &Value, other: &Value) -> Vec<Difference> {
    let mut found = Vec::new();
    compare("", Some(one), Some(other), &mut found);
    found
}

fn compare(path: &str, one: Option<&Value>, other: Option<&Value>, found: &mut Vec<Difference>) {
    match (one, other) {
        (Some(Value::Object(one)), Some(Value::Object(other))) => {
            let keys: BTreeSet<&String> = one.keys().chain(other.keys()).collect();
            for key in keys {
                compare(
                    &format!("{path}/{key}"),
                    one.get(key),
                    other.get(key),
                    found,
                );
            }
        }
        (Some(Value::Array(one)), Some(Value::Array(other))) if one.len() == other.len() => {
            for (at, (one, other)) in one.iter().zip(other).enumerate() {
                compare(&format!("{path}/{at}"), Some(one), Some(other), found);
            }
        }
        _ if one != other => found.push((path.to_string(), one.cloned(), other.cloned())),
        _ => {}
    }
}

// ---- Tests ------------------------------------------------------------------------

#[test]
fn issue1492_the_older_saves_are_the_recorded_files() {
    for older in &OLDER_SAVES {
        let digest = format!("{:x}", Sha256::digest(older.bytes));
        assert_eq!(digest, older.sha256, "tapped {}", older.tapped);
        let saved = json_of(older.bytes);
        let engine = &saved["engine"];
        assert_eq!(engine.get("halted"), Some(&Value::Null));
        let question = pending(&saved);
        assert_eq!(question["operation"], json!("Advance"));
        assert_eq!(question["answers"], json!([]), "nothing answered yet");
        assert_eq!(question["operation_history_index"], json!(QUESTION));

        // The step began with this creature and these rows. Then all four
        // saves record one tap of it, and the question is the last row.
        let start = &question["original"];
        let creature = &start["objects"]["items"][CREATURE_AT];
        assert_eq!(creature["card_def"], json!(id(CREATURE)));
        assert_eq!(creature["tapped"], json!(older.tapped));
        let rows = history(&saved);
        assert_eq!(*history(start), rows[..BEFORE]);
        assert_eq!(rows[TAP], json!({ "Tap": { "object": CREATURE_AT } }));
        assert_eq!(rows.len(), QUESTION + 1);
        assert!(rows[QUESTION].get("MeddlingMageEntryV1").is_some());
    }
}

/// The rule that changed is all that separates the versions here. Without the
/// older version's second tap the saves are the same, except that the question
/// is one row earlier in the history.
#[test]
fn issue1492_an_older_save_differs_by_the_tap_of_a_tapped_creature() {
    for older in older_saves(true) {
        let old = json_of(older.bytes);
        let new = json_of(&save(&play(true, older.caster)));
        assert_eq!(history(&old)[..TAP], history(&new)[..TAP]);
        assert_eq!(
            history(&old)[TAP],
            json!({ "Tap": { "object": CREATURE_AT } }),
            "the first difference"
        );

        let mut without = old.clone();
        without["engine"]["event_history"]
            .as_array_mut()
            .unwrap()
            .remove(TAP);
        assert_eq!(
            differences(&without, &new),
            [(
                QUESTION_PATH.to_string(),
                Some(json!(QUESTION)),
                Some(json!(QUESTION - 1)),
            )]
        );
    }
}

/// An answer right after loading is refused with the errors that were there
/// before, and the save stays the same byte for byte. The only mark is
/// outside the save: the loaded game no longer asks its driver by itself, so
/// a second answer gets the other error.
#[test]
fn issue1492_a_direct_answer_to_a_stopped_older_save_changes_nothing() {
    for older in older_saves(true) {
        let loaded = save(&load(older.bytes));
        assert!(loaded == older.bytes, "loading changes nothing");
        let offered = letters(Some(next(&mut play(true, older.caster))), older.caster);
        for (at, letter) in offered.iter().enumerate() {
            let answer = Action::ChooseEffectOption(u16::try_from(at).unwrap());
            let mut game = load(older.bytes);
            for refusal in [NOT_AT_ITS_DECISION, NOTHING_ISSUED, NOTHING_ISSUED] {
                let error = engine::step(&mut game, answer.clone())
                    .expect_err("the older save takes no answer");
                assert_eq!(error, refusal, "{letter}");
                assert_eq!(game.engine.halted, None, "{letter}");
                assert!(save(&game) == loaded, "{letter} changed the game");
                assert!(game.observation_journal.notes().is_empty(), "{letter}");
            }
        }
    }
}

/// If the game asks again first, it stops, and no answer is taken any more.
/// The only mark is `engine.halted`. Without it the save is the same byte for
/// byte. It is the ordinary stop for a save that can't be continued, not the
/// one for too much work.
#[test]
fn issue1492_asking_again_stops_an_older_save_and_changes_nothing_else() {
    let mechanic = UnsupportedMechanic::InvalidEffectContinuation;
    let source = ObjectId(0);
    for older in older_saves(true) {
        let offered = letters(Some(next(&mut play(true, older.caster))), older.caster);
        for (at, letter) in offered.iter().enumerate() {
            let answer = Action::ChooseEffectOption(u16::try_from(at).unwrap());
            let mut game = load(older.bytes);
            for _ in 0..2 {
                assert_eq!(
                    engine::advance_until_decision(&mut game),
                    Decision::Halted { mechanic, source },
                    "{letter}"
                );
                let error = engine::step(&mut game, answer.clone())
                    .expect_err("a stopped game takes no answer");
                assert_eq!(error, NOT_OFFERED, "{letter}");
                assert_eq!(game.engine.halted, Some((mechanic, source)), "{letter}");
                assert!(game.observation_journal.notes().is_empty(), "{letter}");

                let mut unmarked = game.clone();
                unmarked.engine.halted = None;
                assert!(save(&unmarked) == older.bytes, "{letter} changed the game");
            }
        }
    }
}

/// The two tests above compare the whole errors with these texts.
#[test]
fn issue1492_the_refusals_name_no_card() {
    for refusal in [NOT_AT_ITS_DECISION, NOTHING_ISSUED, NOT_OFFERED] {
        for card in [CREATURE, MAGE, ARTIFACT, AURA, SPELL, NAME] {
            assert!(!refusal.contains(card), "{refusal:?} names {card}");
        }
    }
}

/// An untapped creature is tapped once in both versions, so its older save is
/// the present version's own save, and it goes on.
#[test]
fn issue1492_an_older_save_of_an_untapped_creature_goes_on() {
    for older in older_saves(false) {
        let old = json_of(older.bytes);
        let own = json_of(&save(&play(false, older.caster)));
        assert!(old == own, "{:?}", differences(&old, &own));
        goes_on(|| load(older.bytes), older.caster);
    }
}

/// The present version's own save of the tapped creature isn't affected.
#[test]
fn issue1492_a_new_save_of_a_tapped_creature_goes_on() {
    for caster in [PlayerId::P0, PlayerId::P1] {
        let game = play(true, caster);
        goes_on(|| game.clone(), caster);
        let saved = save(&game);
        let reloaded = load(&saved);
        assert!(save(&reloaded) == saved, "one round trip changes nothing");
        goes_on(|| reloaded.clone(), caster);
    }
}
