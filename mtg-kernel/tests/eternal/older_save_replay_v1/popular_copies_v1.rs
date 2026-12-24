//! Older saves after an Ultima in whose cleanup a copy ended on a creature with
//! ward (#1537). December cards only.
//!
//! The play: Phyrexian Metamorph enters as a copy of the opponent's creature.
//! Saheeli makes it a copy of Razortide Bridge until end of turn, so it is
//! indestructible. The same player casts Ultima. In its cleanup Saheeli's copy
//! ends, and the Metamorph shows the creature again. The save is the opponent's
//! first menu after that.
//!
//! An Ultima that ended a turn stays in the history in three steps, each with
//! the whole game before and after it: `Dispose`, `BeforeCleanup` and `Expire`.
//! When a loaded game is asked for a decision, it plays these steps again and
//! compares. After `Expire` rules 96 showed ward 0 on a copied Tolarian Terror,
//! which has ward 2. So an older save of that game stops now. Its neighbor has
//! Gurmag Angler instead, which has no ward, and goes on.
//!
//! Engine rules 96 (commit `9d51fe0cfa697736d3f131b96f1a2e48e23c9af2`), built
//! with the December cards, wrote the four `copies-ultima-*` saves in
//! `fixtures/older_saves_v1`, one for each creature and caster. It loaded them
//! again and went on with each, asked first and answered directly, and it
//! accepted each direct answer. A hash below may only come from a file which that
//! version wrote, never from a save that one of these tests makes.
//!
//! The files aren't an export of a registered match. A program built the raw
//! game, put the Bridge and the creature into place and played the rest. It put
//! the mana for the payments in by hand. No save was edited.
//!
//! Two tests compare the older saves place by place with those that this version
//! makes. An intended change to card numbers, events, object numbers, saved
//! fields or the order of decisions can break that, although an old save still
//! plays on. Then look for the cause and keep the files and their hashes.
#![cfg(feature = "popular-202612-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, UnsupportedMechanic};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

// ---- The older saves ----------------------------------------------------------------

struct OlderSave {
    /// The opponent's creature that the Metamorph copies.
    creature: &'static str,
    /// Has the first turn and casts every spell.
    caster: PlayerId,
    sha256: &'static str,
    bytes: &'static [u8],
}

const WARDED: &str = "Tolarian Terror";
const PLAIN: &str = "Gurmag Angler";
/// The ward of the Terror, and what rules 96 showed on a copy of it.
const WARD: u16 = 2;
const OLDER_WARD: u16 = 0;

static OLDER_SAVES: [OlderSave; 4] = [
    OlderSave {
        creature: WARDED,
        caster: PlayerId::P0,
        sha256: "ba3f596ebcd4c01e75d1b69265538f3f63e2ca8fb17d52846cd276a5df6bdbd8",
        bytes: include_bytes!("../../fixtures/older_saves_v1/copies-ultima-ward-p0.json"),
    },
    OlderSave {
        creature: WARDED,
        caster: PlayerId::P1,
        sha256: "1b09facddfaec528ff870369b3d9d9b8dd6f7009ba99187bead36d31b407bc11",
        bytes: include_bytes!("../../fixtures/older_saves_v1/copies-ultima-ward-p1.json"),
    },
    OlderSave {
        creature: PLAIN,
        caster: PlayerId::P0,
        sha256: "609ce4723aef422a6e5a36c672f82a245dc86ab1224294966c73edf47be9ede8",
        bytes: include_bytes!("../../fixtures/older_saves_v1/copies-ultima-ward-goes-on-p0.json"),
    },
    OlderSave {
        creature: PLAIN,
        caster: PlayerId::P1,
        sha256: "945b558a8d00ae30fe7ed5df4105ac916189ff95264728e331fa4274fc163672",
        bytes: include_bytes!("../../fixtures/older_saves_v1/copies-ultima-ward-goes-on-p1.json"),
    },
];

impl OlderSave {
    fn label(&self) -> String {
        format!("{}, {:?}", self.creature, self.caster)
    }
}

fn older_saves(creature: &'static str) -> impl Iterator<Item = &'static OlderSave> {
    OLDER_SAVES
        .iter()
        .filter(move |older| older.creature == creature)
}

const SEED: u64 = 0x1212;
/// One card in each library, so object 0 is a hidden card, as in a real game.
const LIBRARY: &str = "Island";
/// Set up directly, like the creature.
const BRIDGE: &str = "Razortide Bridge";

/// Cast from the hand, each with exactly this mana added to the pool.
struct Spell {
    name: &'static str,
    colored: &'static [ManaColor],
    colorless: u8,
}

const SAHEELI: Spell = Spell {
    name: "Saheeli, Sublime Artificer",
    colored: &[ManaColor::U, ManaColor::R],
    colorless: 1,
};
const METAMORPH: Spell = Spell {
    name: "Phyrexian Metamorph",
    colored: &[ManaColor::U],
    colorless: 3,
};
const ULTIMA: Spell = Spell {
    name: "Ultima",
    colored: &[ManaColor::W, ManaColor::W],
    colorless: 3,
};

/// The refusals that a player's program gets to see.
const NOT_AT_ITS_DECISION: &str =
    "the world is not at the decision its driver issues: advance the driver first";
const NOTHING_ISSUED: &str = "no decision was issued for this answer: advance the driver first";
const NOT_OFFERED: &str = "answer is outside the decision the driver issued";

// ---- The present version plays the scene --------------------------------------------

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

/// The stack empties, and nothing is asked.
fn settled(state: &mut GameState) {
    let asked = settle(state);
    assert!(asked.is_none(), "unexpected choice: {asked:?}");
}

/// `caster` puts `spell` on the stack.
fn cast(state: &mut GameState, caster: PlayerId, spell: &Spell) -> ObjectId {
    let card = put(state, caster, spell.name, Zone::Hand);
    let pool = &mut state.players[caster.index()].mana_pool;
    for color in spell.colored {
        pool[color.pool_index()] += 1;
    }
    pool[ManaColor::C.pool_index()] += spell.colorless;
    act(state, Action::CastSpell(card));
    next(state);
    assert_eq!(zone(state, card), Zone::Stack, "{}", spell.name);
    card
}

fn choose_target(state: &mut GameState, target: ObjectId) {
    let target = Target::Object(target);
    match next(state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&target), "{target:?} is legal");
        }
        other => panic!("expected {target:?} as a target, got {other:?}"),
    }
    act(state, Action::ChooseTarget(target));
}

fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
}

/// The permanent shows the card `name` and this ward.
fn shows(state: &GameState, object: ObjectId, name: &str, ward: u16) {
    let live = state.objects.get(object);
    assert_eq!(live.zone, Zone::Battlefield, "{name}");
    assert_eq!(live.card_def, id(name), "{name}");
    assert_eq!(live.v4.ward_generic, ward, "the ward of {name}");
}

/// The ward that this version shows on a copy of `creature`.
fn ward_of(creature: &str) -> u16 {
    if creature == WARDED {
        WARD
    } else {
        0
    }
}

/// The same play that made the older saves, up to the first menu after the turn
/// of the Ultima. Also returns the Metamorph.
fn play(creature: &str, caster: PlayerId) -> (GameState, ObjectId) {
    let name = |id: u16| CARD_DEFS[id as usize].object_name.into();
    let library = [id(LIBRARY)];
    let mut game = GameState::new_from_libraries_with_starting_player_v1(
        &library, &library, name, SEED, caster,
    );
    game.step = Step::Main1;
    let state = &mut game;
    let bridge = put(state, caster, BRIDGE, Zone::Battlefield);
    let copied = put(state, caster.opponent(), creature, Zone::Battlefield);

    let saheeli = cast(state, caster, &SAHEELI);
    settled(state);

    let metamorph = cast(state, caster, &METAMORPH);
    match settle(state) {
        Some(Decision::ChooseEffectTargets {
            player,
            source,
            legal_targets,
            ..
        }) => {
            assert_eq!((player, source), (caster, metamorph));
            let copied = Target::Object(copied);
            assert!(legal_targets.contains(&copied), "{legal_targets:?}");
        }
        other => panic!("expected what the Metamorph copies, got {other:?}"),
    }
    act(state, Action::ChooseEffectTarget(Target::Object(copied)));
    settled(state);
    shows(state, metamorph, creature, ward_of(creature));

    act(state, Action::ActivateAbility(saheeli, 0));
    choose_target(state, metamorph);
    choose_target(state, bridge);
    settled(state);
    shows(state, metamorph, BRIDGE, 0);
    assert_eq!((state.active_player, state.step), (caster, Step::Main1));

    // Saheeli makes a Servo first, and it is destroyed with the creature.
    let ultima = cast(state, caster, &ULTIMA);
    settled(state);
    asks_for_the_menu(state, caster);
    assert_eq!(zone(state, ultima), Zone::Exile, "{}", ULTIMA.name);
    assert_eq!(zone(state, copied), Zone::Graveyard, "{creature}");
    shows(state, metamorph, creature, ward_of(creature));
    (game, metamorph)
}

/// The saved menu: the opponent's upkeep, right after the turn of the Ultima.
fn asks_for_the_menu(game: &mut GameState, caster: PlayerId) {
    match next(game) {
        Decision::CastSpellOrPass { player, .. } => assert_eq!(player, caster.opponent()),
        other => panic!("expected the menu after the Ultima, got {other:?}"),
    }
    assert_eq!(game.active_player, caster.opponent(), "the next turn");
    assert_eq!(game.step, Step::Upkeep);
    assert!(game.stack.is_empty() && game.engine.pending_triggers.is_empty());
}

/// The saved menu was answered with a pass. The opponent draws, and the game
/// plays on to their first main phase.
fn plays_on(game: &mut GameState, caster: PlayerId) {
    let opponent = caster.opponent();
    for _ in 0..20 {
        match next(game) {
            Decision::CastSpellOrPass { player, .. } if game.step == Step::Main1 => {
                assert_eq!((player, game.active_player), (opponent, opponent));
                assert!(game.stack.is_empty());
                assert_eq!(game.players[opponent.index()].hand.len(), 1, "one draw");
                return;
            }
            Decision::CastSpellOrPass { .. } => act(game, Action::Pass),
            other => panic!("unexpected choice: {other:?}"),
        }
    }
    panic!("no main phase");
}

/// Two fresh loads of `saved` go on like the running game, one asked first and
/// the other answered directly. All three end in the first main phase that the
/// older version reached too, and the Metamorph still shows the creature.
fn goes_on(saved: &[u8], creature: &str, caster: PlayerId, label: &str) {
    assert!(save(&load(saved)) == saved, "{label}: loading changes it");
    let (mut running, metamorph) = play(creature, caster);
    act(&mut running, Action::Pass);
    let mut asked = load(saved);
    asks_for_the_menu(&mut asked, caster);
    act(&mut asked, Action::Pass);
    let mut direct = load(saved);
    assert_eq!(engine::step(&mut direct, Action::Pass), Ok(()), "{label}");
    for game in [&mut running, &mut asked, &mut direct] {
        plays_on(game, caster);
        shows(game, metamorph, creature, ward_of(creature));
    }
    let end = save(&running);
    assert!(save(&asked) == end, "{label}: asked first, another game");
    assert!(
        save(&direct) == end,
        "{label}: answered directly, another game"
    );
}

// ---- Reading a save -------------------------------------------------------------------

fn load(bytes: &[u8]) -> GameState {
    serde_json::from_slice(bytes).expect("the save loads")
}

fn save(state: &GameState) -> Vec<u8> {
    serde_json::to_vec(state).unwrap()
}

fn json_of(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

fn number(value: &Value) -> usize {
    usize::try_from(value.as_u64().expect("a number")).unwrap()
}

/// The save with each game inside the record of an Ultima as JSON too, instead
/// of its bytes. Also returns the row of `Expire`, the last of the three steps.
fn opened(bytes: &[u8]) -> (Value, usize) {
    let mut saved = json_of(bytes);
    let history = saved["engine"]["event_history"].as_array_mut();
    let mut steps = Vec::new();
    for (row, event) in history.expect("the history").iter_mut().enumerate() {
        let Some(event) = event.get_mut("TimeStopJournalV1") else {
            continue;
        };
        let record = &mut event["journal"];
        assert_eq!(number(&record["output"]["history_count"]), row);
        steps.push((row, record["operation"].clone()));
        for world in ["original", "output"] {
            let bytes = record[world]["bytes"].take();
            let bytes: Vec<u8> = serde_json::from_value(bytes).expect("the bytes of a game");
            record[world]["bytes"] = json_of(&bytes);
        }
    }
    let [(_, dispose), (_, before_cleanup), (row, expire)] = steps.as_slice() else {
        panic!("expected three steps, got {}", steps.len());
    };
    assert!(dispose.get("Dispose").is_some(), "the first step");
    assert_eq!(*before_cleanup, json!("BeforeCleanup"));
    assert_eq!(*expire, json!("Expire"));
    (saved, *row)
}

/// The only object of `owner` that shows the card `name`.
fn object(game: &Value, owner: PlayerId, name: &str) -> usize {
    let objects = game["objects"]["items"].as_array().expect("the objects");
    let found: Vec<usize> = (0..objects.len())
        .filter(|&at| objects[at]["card_def"] == json!(id(name)))
        .filter(|&at| objects[at]["owner"] == json!(owner))
        .collect();
    assert_eq!(found.len(), 1, "how many {name}");
    found[0]
}

/// A place in two saves, with the value of each. `None` means that a save
/// doesn't have the place at all, which isn't the same as `null`.
type Difference = (String, Option<Value>, Option<Value>);

/// Every place where the two saves differ. A list of another length is one.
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
                let path = format!("{path}/{key}");
                compare(&path, one.get(key), other.get(key), found);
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

// ---- Tests -----------------------------------------------------------------------------

/// Runs `work` on a thread with a large stack, as the engine's binaries do. A
/// loaded game plays the Ultima again from the games inside the save.
fn on_big_stack(work: fn()) {
    std::thread::Builder::new()
        .name("older-save-replay-popular-copies-v1".to_owned())
        .stack_size(64 << 20)
        .spawn(work)
        .expect("the thread starts")
        .join()
        .expect("the test on the large stack");
}

/// In each save Saheeli's copy of the Metamorph ended in the last step of the
/// Ultima. There and in the saved game it shows the creature with ward 0.
/// Object 0 is a hidden card.
#[test]
fn issue1537_the_older_ultima_saves_are_the_recorded_files() {
    for older in &OLDER_SAVES {
        let label = older.label();
        let bytes = older.bytes;
        let digest = format!("{:x}", Sha256::digest(bytes));
        assert_eq!(digest, older.sha256, "{label}");
        let (saved, row) = opened(bytes);
        assert_eq!(saved["engine"].get("halted"), Some(&Value::Null), "{label}");
        let hidden = &saved["objects"]["items"][0];
        assert_eq!(hidden["card_def"], json!(id(LIBRARY)), "{label}");
        assert_eq!(hidden["zone"], json!(Zone::Library), "{label}");

        let metamorph = object(&saved, older.caster, older.creature);
        let expire = &saved["engine"]["event_history"][row]["TimeStopJournalV1"]["journal"];
        let [before, after] = ["original", "output"].map(|world| &expire[world]["bytes"]);
        let copies = |game: &Value| game["eternal_v1"]["c8b"]["saheeli_copies"].clone();
        let copies_before = copies(before);
        let copies_before = copies_before.as_array().expect("Saheeli's copy");
        assert_eq!(copies_before.len(), 1, "{label}");
        assert_eq!(copies_before[0]["host"]["object"], json!(metamorph));
        assert_eq!(copies(after), Value::Null, "{label}: it ended");
        for (game, card, ward) in [
            (before, BRIDGE, 0),
            (after, older.creature, OLDER_WARD),
            (&saved, older.creature, OLDER_WARD),
        ] {
            let shown = &game["objects"]["items"][metamorph];
            assert_eq!(shown["zone"], json!(Zone::Battlefield), "{label}");
            assert_eq!(shown["card_def"], json!(id(card)), "{label}");
            assert_eq!(shown["v4"]["ward_generic"], json!(ward), "{label}");
        }
    }
}

/// The present version plays the same scene. What `Expire` starts from is equal
/// in both saves, so its record in the new one is what this version makes of the
/// older one. In the whole record exactly one value differs: the ward of the
/// Metamorph after the step, 0 in the older save and 2 now. The saved game has
/// the same value a second time, and there is no other difference.
#[test]
fn issue1537_an_older_ultima_save_differs_only_by_the_ward_after_the_copy() {
    on_big_stack(|| {
        for older in older_saves(WARDED) {
            let label = older.label();
            let (new, metamorph) = play(WARDED, older.caster);
            let (new, row) = opened(&save(&new));
            let (old, older_row) = opened(older.bytes);
            assert_eq!(older_row, row, "{label}: the row of the step");
            let place = format!("/objects/items/{}/v4/ward_generic", metamorph.0);
            let [old_step, new_step] = [&old, &new]
                .map(|game| &game["engine"]["event_history"][row]["TimeStopJournalV1"]["journal"]);
            let ward = |place: String| (place, Some(json!(OLDER_WARD)), Some(json!(WARD)));
            assert_eq!(
                differences(old_step, new_step),
                [ward(format!("/output/bytes{place}"))],
                "{label}: the recorded step"
            );
            let step = format!("/engine/event_history/{row}/TimeStopJournalV1/journal");
            assert_eq!(
                differences(&old, &new),
                [
                    ward(format!("{step}/output/bytes{place}")),
                    ward(place.clone())
                ],
                "{label}: the whole save"
            );
        }
    });
}

/// An answer right after loading is refused, and the save stays the same byte
/// for byte. Rules 96 accepted it. The only mark is outside the save: the loaded
/// game no longer asks its driver by itself, so a second answer gets the other
/// error.
#[test]
fn issue1537_a_direct_answer_to_an_older_ultima_save_changes_nothing() {
    on_big_stack(|| {
        for older in older_saves(WARDED) {
            let label = older.label();
            let bytes = older.bytes;
            let mut game = load(bytes);
            assert!(save(&game) == bytes, "{label}: loading changes it");
            for refusal in [NOT_AT_ITS_DECISION, NOTHING_ISSUED, NOTHING_ISSUED] {
                let refused = engine::step(&mut game, Action::Pass);
                assert_eq!(refused, Err(refusal.to_string()), "{label}");
                assert_eq!(game.engine.halted, None, "{label}");
                assert!(save(&game) == bytes, "{label}: {refusal}");
                assert!(game.observation_journal.notes().is_empty(), "{label}");
            }
        }
    });
}

/// Asked for its decision, such a game stops, and no answer is taken any more.
/// The error always names object 0. Here that is a card in a library, and
/// nothing about it is shown. The only mark is `engine.halted`. Without it the
/// save is the same byte for byte.
#[test]
fn issue1537_asking_stops_an_older_ultima_save_and_changes_nothing_else() {
    on_big_stack(|| {
        let mechanic = UnsupportedMechanic::InvalidEffectContinuation;
        let source = ObjectId(0);
        for older in older_saves(WARDED) {
            let label = older.label();
            let bytes = older.bytes;
            let mut game = load(bytes);
            assert_eq!(zone(&game, source), Zone::Library, "{label}");
            for _ in 0..2 {
                assert_eq!(
                    engine::advance_until_decision(&mut game),
                    Decision::Halted { mechanic, source },
                    "{label}"
                );
                let refused = engine::step(&mut game, Action::Pass);
                assert_eq!(refused, Err(NOT_OFFERED.to_string()), "{label}");
                assert_eq!(game.engine.halted, Some((mechanic, source)), "{label}");
                assert!(game.observation_journal.notes().is_empty(), "{label}");

                let mut unmarked = game.clone();
                unmarked.engine.halted = None;
                assert!(save(&unmarked) == bytes, "{label}: more than the mark");
            }
        }
    });
}

/// The two tests above compare the whole errors with these texts.
#[test]
fn issue1537_the_refusals_name_no_card() {
    for refusal in [NOT_AT_ITS_DECISION, NOTHING_ISSUED, NOT_OFFERED] {
        for card in [
            WARDED,
            PLAIN,
            LIBRARY,
            BRIDGE,
            SAHEELI.name,
            METAMORPH.name,
            ULTIMA.name,
        ] {
            assert!(!refusal.contains(card), "{refusal:?} names {card}");
        }
    }
}

/// Without ward the older save is the present version's own save, and it goes on.
#[test]
fn issue1537_an_older_ultima_save_without_ward_goes_on() {
    on_big_stack(|| {
        for older in older_saves(PLAIN) {
            let label = older.label();
            let bytes = older.bytes;
            let own = save(&play(PLAIN, older.caster).0);
            let found = differences(&opened(bytes).0, &opened(&own).0);
            assert!(found.is_empty(), "{label}: {found:?}");
            goes_on(bytes, PLAIN, older.caster, &label);
        }
    });
}

/// The present version's own save of the game with ward isn't affected.
#[test]
fn issue1537_a_new_ultima_save_with_ward_goes_on() {
    on_big_stack(|| {
        for caster in [PlayerId::P0, PlayerId::P1] {
            let saved = save(&play(WARDED, caster).0);
            goes_on(&saved, WARDED, caster, &format!("{WARDED}, {caster:?}"));
        }
    });
}
