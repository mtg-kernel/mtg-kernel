//! Older saves of a game with Drake Hatcher in which Snap untapped lands, and
//! what the present list of lands does to them (#1827). Limited cards, Snap
//! and Llanowar Elves only.
//!
//! In this build the game records every whole step from the moment a face-up
//! Drake Hatcher is on the stack or the battlefield, with the game before and
//! after the step. A loaded game plays all of them again and compares. If a
//! corrected rule changed the result of one, the older game stops the next
//! time it is asked for a decision, even at an ordinary menu.
//!
//! The scene: Imprisoned in the Moon makes Llanowar Elves a land, and Drake
//! Hatcher is cast. The Elves and an Island pay for Snap, which returns
//! Savannah Lions and then untaps up to two lands. The older version offered
//! only printed lands, so it left the Elves out (205.1a, 608.2d).
//!
//! - `untap-stops`: the older version offered the Island alone.
//! - `untap-asks`: Paradise Druid makes the blue mana, not an Island. The Elves
//!   are the only tapped land, and the older version asked nothing.
//! - `untap-goes-on`: the Aura is on Aegis Turtle, so the Elves are no land.
//!   Both versions offer the Island alone.
//!
//! The older version is `b67a05067e53f1751c5b440573c51186e0006d23`. The program
//! `older_saves_untap_2.rs`, SHA-256
//! `5301febe8d893845b54557c240350e4638e62ad9084ba32c5b4ab827a2008381`, was run
//! there once. It wrote the six saves, and all six played on. The rules number
//! doesn't tell the versions apart: it is 95 there, and also at
//! `2bd669f737e701cbb85c390ba3845803a8f4158c`, where the list is corrected.
#![cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]

use mtg_kernel::card_def::{card_id_by_name, CardType, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, UnsupportedMechanic};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use mtg_kernel::step_bound_v1::{steps_since_decision_v1, STEP_BOUND_V1};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

struct Scene {
    /// Imprisoned in the Moon is on the Elves, so they are a land. Otherwise it
    /// is on the Turtle.
    on_the_elves: bool,
    /// The permanent that makes the blue mana for Snap.
    blue: &'static str,
}

const STOPS: Scene = Scene {
    on_the_elves: true,
    blue: ISLAND,
};
const ASKS: Scene = Scene {
    on_the_elves: true,
    blue: DRUID,
};
const GOES_ON: Scene = Scene {
    on_the_elves: false,
    blue: ISLAND,
};

struct OlderSave {
    file: &'static str,
    scene: Scene,
    /// Who casts Snap.
    caster: PlayerId,
    sha256: &'static str,
    bytes: &'static [u8],
}

const OLDER_SAVES: [OlderSave; 6] = [
    OlderSave {
        file: "untap-stops-p0.json",
        scene: STOPS,
        caster: PlayerId::P0,
        sha256: "a5fe8bd51028891337eda45655a0c117d9ee96e9af15d7e2d2a358db483e4663",
        bytes: include_bytes!("../fixtures/older_saves_v1/untap-stops-p0.json"),
    },
    OlderSave {
        file: "untap-stops-p1.json",
        scene: STOPS,
        caster: PlayerId::P1,
        sha256: "f8267d8400800847de3db611bea632925ae9472928c5c22fb790fb3593c6feab",
        bytes: include_bytes!("../fixtures/older_saves_v1/untap-stops-p1.json"),
    },
    OlderSave {
        file: "untap-asks-p0.json",
        scene: ASKS,
        caster: PlayerId::P0,
        sha256: "824a5653256480013e243b711a8d9bbdd9a5d6ca3c4a738f8a9dded5e464af7f",
        bytes: include_bytes!("../fixtures/older_saves_v1/untap-asks-p0.json"),
    },
    OlderSave {
        file: "untap-asks-p1.json",
        scene: ASKS,
        caster: PlayerId::P1,
        sha256: "517e8529eb95beac87545477a49ae1c581d602b38329d35bc9c456271edb6863",
        bytes: include_bytes!("../fixtures/older_saves_v1/untap-asks-p1.json"),
    },
    OlderSave {
        file: "untap-goes-on-p0.json",
        scene: GOES_ON,
        caster: PlayerId::P0,
        sha256: "3269f87d4b0f058205e25999d273a1a12201a17567e6f97a8a4deca9001e2b96",
        bytes: include_bytes!("../fixtures/older_saves_v1/untap-goes-on-p0.json"),
    },
    OlderSave {
        file: "untap-goes-on-p1.json",
        scene: GOES_ON,
        caster: PlayerId::P1,
        sha256: "1aae9b55d7f6455f761239f49710240878b1baed3c8817318fd2e02450c301ad",
        bytes: include_bytes!("../fixtures/older_saves_v1/untap-goes-on-p1.json"),
    },
];

const CASTERS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];

/// One card in each library, so the first object is a hidden card.
const LIBRARY: &str = "Forest";
const ELVES: &str = "Llanowar Elves";
const TURTLE: &str = "Aegis Turtle";
const ISLAND: &str = "Island";
const DRUID: &str = "Paradise Druid";
/// The opponent's creature, which Snap returns.
const LIONS: &str = "Savannah Lions";
const MOON: &str = "Imprisoned in the Moon";
const DRAKE: &str = "Drake Hatcher";
const SNAP: &str = "Snap";

/// The recorded step in which Snap returns the Lions, counted from zero. It is
/// step 21. The 20 before it are the same in both versions.
const RESOLVING: usize = 20;
/// Where the events of that step begin in the history. The three about the
/// Lions come first: their color, their move and the record of a source that
/// left, which is kept for Niv-Mizzet, Visionary.
const START: usize = 44;
const AFTER_THE_LIONS: usize = START + 3;

/// The refusals that a player's program gets to see.
const NOT_AT_ITS_DECISION: &str =
    "the world is not at the decision its driver issues: advance the driver first";
const NOTHING_ISSUED: &str = "no decision was issued for this answer: advance the driver first";
const NOT_OFFERED: &str = "answer is outside the decision the driver issued";

/// The cards that the recorded part names.
struct Cards {
    elves: ObjectId,
    /// The Island or Paradise Druid.
    blue: ObjectId,
    lions: ObjectId,
    drake: ObjectId,
    snap: ObjectId,
}

impl Scene {
    fn cards(&self, state: &GameState) -> Cards {
        let find = |name: &str| {
            let wanted = id(name);
            let mut cards = state.objects.iter();
            let found = cards.find(|(_, card)| card.card_def == wanted);
            found.unwrap_or_else(|| panic!("no {name}")).0
        };
        Cards {
            elves: find(ELVES),
            blue: find(self.blue),
            lions: find(LIONS),
            drake: find(DRAKE),
            snap: find(SNAP),
        }
    }

    /// The tapped lands when Snap asks, in the order of the objects. The older
    /// version saw only the Island among them.
    fn lands(&self, cards: &Cards) -> Vec<ObjectId> {
        let mut lands = Vec::new();
        if self.on_the_elves {
            lands.push(cards.elves);
        }
        if self.blue == ISLAND {
            lands.push(cards.blue);
        }
        lands
    }

    /// Every answer from Drake Hatcher on the stack to Snap's resolution.
    fn plan(&self, cards: &Cards) -> Vec<Action> {
        let blue = if self.blue == DRUID {
            // Any color. The choice is part of the action.
            Action::ActivateManaAbilityChoice(cards.blue, ManaColor::U)
        } else {
            Action::ActivateManaAbility(cards.blue)
        };
        vec![
            // Drake Hatcher resolves.
            Action::Pass,
            Action::Pass,
            Action::ActivateManaAbility(cards.elves),
            blue,
            Action::CastSpell(cards.snap),
            Action::ChooseTarget(Target::Object(cards.lions)),
            // The prowess of Drake Hatcher resolves, then Snap.
            Action::Pass,
            Action::Pass,
            Action::Pass,
            Action::Pass,
        ]
    }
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

/// Answers the decision that the game gave last.
fn answer(state: &mut GameState, action: Action) {
    engine::step(state, action.clone()).unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

/// Passes until the stack is empty.
fn settle(state: &mut GameState) {
    for _ in 0..50 {
        match next(state) {
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                return;
            }
            Decision::CastSpellOrPass { .. } => answer(state, Action::Pass),
            other => panic!("unexpected choice: {other:?}"),
        }
    }
    panic!("the stack did not empty");
}

/// Puts this mana into the pool by hand, then casts `spell`.
fn cast(state: &mut GameState, player: PlayerId, (blue, colorless): (u8, u8), spell: ObjectId) {
    let pool = &mut state.players[player.index()].mana_pool;
    *pool = [0; 6];
    pool[ManaColor::U.pool_index()] = blue;
    pool[ManaColor::C.pool_index()] = colorless;
    next(state);
    answer(state, Action::CastSpell(spell));
}

/// The same play that made the older saves, up to Snap's question for the
/// lands. While the game records its steps, it is asked once per decision.
fn to_the_question(scene: &Scene, caster: PlayerId) -> GameState {
    let name = |id: u16| CARD_DEFS[id as usize].object_name.into();
    let library = [id(LIBRARY)];
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &library, &library, name, 0x1827, caster,
    );
    state.step = Step::Main1;
    let elves = put(&mut state, caster, ELVES, Zone::Battlefield);
    let turtle = put(&mut state, caster, TURTLE, Zone::Battlefield);
    put(&mut state, caster, scene.blue, Zone::Battlefield);
    put(&mut state, caster.opponent(), LIONS, Zone::Battlefield);
    let moon = put(&mut state, caster, MOON, Zone::Hand);
    let drake = put(&mut state, caster, DRAKE, Zone::Hand);
    put(&mut state, caster, SNAP, Zone::Hand);

    cast(&mut state, caster, (1, 2), moon);
    let choice = next(&mut state);
    assert!(
        matches!(choice, Decision::ChooseTargets { .. }),
        "{choice:?}"
    );
    let host = if scene.on_the_elves { elves } else { turtle };
    answer(&mut state, Action::ChooseTarget(Target::Object(host)));
    settle(&mut state);
    let is_a_land = |object: ObjectId| engine::object_has_type(&state, object, CardType::Land);
    assert!(is_a_land(host), "{MOON} makes a land");
    assert_eq!(is_a_land(elves), scene.on_the_elves, "{ELVES}");
    cast(&mut state, caster, (1, 1), drake);

    // From here on the game records its steps.
    let cards = scene.cards(&state);
    for action in scene.plan(&cards) {
        let decision = next(&mut state);
        let expected = match action {
            Action::ChooseTarget(_) => matches!(decision, Decision::ChooseTargets { .. }),
            _ => matches!(decision, Decision::CastSpellOrPass { .. }),
        };
        assert!(expected, "{action:?} for {decision:?}");
        answer(&mut state, action);
    }
    let decision = next(&mut state);
    check_question(decision, &state, scene, caster, &[]);
    state
}

/// Snap asks for the lands, after these were picked. It offers every tapped
/// land that is left, and nothing else. Paradise Druid is no land. Nothing has
/// untapped yet, and Snap is still on the stack.
fn check_question(
    decision: Decision,
    state: &GameState,
    scene: &Scene,
    caster: PlayerId,
    picked: &[ObjectId],
) {
    let cards = scene.cards(state);
    let lands = scene.lands(&cards);
    let left = lands.iter().filter(|land| !picked.contains(land));
    assert_eq!(
        decision,
        Decision::ChooseEffectTargets {
            player: caster,
            source: cards.snap,
            selected_count: u16::try_from(picked.len()).unwrap(),
            min_targets: 0,
            max_targets: u16::try_from(lands.len()).unwrap(),
            legal_targets: left.map(|&land| Target::Object(land)).collect(),
            can_finish: true,
        }
    );
    assert_eq!(state.objects.get(cards.lions).zone, Zone::Hand);
    assert_eq!(state.objects.get(cards.snap).zone, Zone::Stack);
    assert!(state.objects.get(cards.elves).tapped);
    assert!(state.objects.get(cards.blue).tapped);
}

/// Picks these lands, ends the choice if more could be picked, and lets Snap
/// finish. With `reloading` the game is saved and loaded at each question.
///
/// A loaded game has to be asked before it takes an answer, and asking records
/// a step. So the running game is asked once more too, and both end the same.
fn untap(
    question: &GameState,
    scene: &Scene,
    caster: PlayerId,
    picks: &[ObjectId],
    reloading: bool,
) -> GameState {
    let lands = scene.lands(&scene.cards(question));
    let mut game = question.clone();
    for picked in 0..lands.len() {
        if reloading {
            game = load(&save(&game));
        }
        let decision = next(&mut game);
        check_question(decision, &game, scene, caster, &picks[..picked]);
        let Some(&land) = picks.get(picked) else {
            answer(&mut game, Action::FinishEffectSelection);
            break;
        };
        // The last land that can be picked ends the choice.
        answer(&mut game, Action::ChooseEffectTarget(Target::Object(land)));
    }
    check_menu(next(&mut game), &game, caster, Step::Main1);
    check_after_snap(&game, scene, picks);
    game
}

fn check_menu(decision: Decision, state: &GameState, caster: PlayerId, step: Step) {
    assert!(
        matches!(decision, Decision::CastSpellOrPass { player, .. } if player == caster),
        "{decision:?}"
    );
    assert_eq!(state.step, step);
    assert!(state.stack.is_empty());
}

/// Snap has resolved, and of the two permanents that paid for it just these
/// are untapped. By the whole history Snap left the stack once, for the
/// graveyard.
fn check_after_snap(state: &GameState, scene: &Scene, untapped: &[ObjectId]) {
    let cards = scene.cards(state);
    assert_eq!(state.objects.get(cards.drake).zone, Zone::Battlefield);
    assert_eq!(state.objects.get(cards.lions).zone, Zone::Hand);
    assert_eq!(state.objects.get(cards.snap).zone, Zone::Graveyard);
    for source in [cards.elves, cards.blue] {
        let tapped = state.objects.get(source).tapped;
        assert_eq!(tapped, !untapped.contains(&source), "{source:?}");
    }
    let game = json_of(&save(state));
    let mut departures = Vec::new();
    for (at, row) in history(&game).iter().enumerate() {
        let left = &row["ZoneChange"];
        if left["object"] == json!(cards.snap) && left["from"] == json!(Zone::Stack) {
            assert_eq!(left["to"], json!(Zone::Graveyard));
            departures.push(at);
        }
    }
    assert_eq!(departures.len(), 1, "{SNAP} left in rows {departures:?}");
}

/// Plays on from the menu after Snap to the menu of the second main phase.
/// Nobody attacks.
fn goes_on(game: &mut GameState, scene: &Scene, caster: PlayerId, untapped: &[ObjectId]) {
    check_menu(next(game), game, caster, Step::Main1);
    answer(game, Action::Pass);
    for _ in 0..50 {
        let decision = next(game);
        if game.step == Step::Main2 {
            check_menu(decision, game, caster, Step::Main2);
            assert_eq!(game.players.each_ref().map(|player| player.life), [20; 2]);
            check_after_snap(game, scene, untapped);
            return;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            other => panic!("unexpected choice: {other:?}"),
        };
        answer(game, action);
    }
    panic!("no second main phase");
}

/// Plays Snap to its end with these picks, in the running game and with a
/// reload at each question. Then saves each and plays the save and the game on.
fn plays_on_after(question: &GameState, scene: &Scene, caster: PlayerId, picks: &[ObjectId]) {
    let mut ends = Vec::new();
    for reloading in [false, true] {
        let mut game = untap(question, scene, caster, picks, reloading);
        let saved = save(&game);
        let mut reloaded = load(&saved);
        assert!(save(&reloaded) == saved, "one round trip changes nothing");
        goes_on(&mut game, scene, caster, picks);
        goes_on(&mut reloaded, scene, caster, picks);
        assert!(save(&reloaded) == save(&game), "the save plays on the same");
        ends.push(saved);
    }
    assert!(
        ends[0] == ends[1],
        "a reload at the question changes nothing"
    );
}

// ---- Comparing two saves ----------------------------------------------------------

fn load(bytes: &[u8]) -> GameState {
    serde_json::from_slice(bytes).expect("the save loads")
}

fn save(state: &GameState) -> Vec<u8> {
    serde_json::to_vec(state).unwrap()
}

fn json_of(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

fn history(game: &Value) -> &Vec<Value> {
    let history = &game["engine"]["event_history"];
    history.as_array().expect("the history is a list")
}

/// The recorded steps: the row of each and what it holds.
fn steps(game: &Value) -> Vec<(usize, &Value)> {
    let rows = history(game).iter().enumerate();
    rows.map(|(at, row)| (at, &row["DrakeJournalV1"]["record"]["value"]["Enclosing"]))
        .filter(|(_, step)| step.is_object())
        .collect()
}

/// The open question of a resolving effect in a recorded game, or null.
fn open_question(game: &Value) -> &Value {
    &game["engine"]["pending_effect"]["choice"]
}

/// These lands as the saved question keeps them for its own check.
fn candidates(lands: &[ObjectId]) -> Value {
    let candidate = |land: &ObjectId| {
        json!({
            "object": land,
            "expected_zone": Zone::Battlefield,
            "expected_zone_change_count": 0
        })
    };
    Value::Array(lands.iter().map(candidate).collect())
}

/// These lands as the saved question offers them.
fn legal(lands: &[ObjectId]) -> Value {
    let offer = |land: &ObjectId| {
        json!({
            "target": Target::Object(*land),
            "expected_object": candidates(&[*land])[0]
        })
    };
    Value::Array(lands.iter().map(offer).collect())
}

/// The saved question offers exactly these lands, and none has to be picked.
fn check_saved_question(question: &Value, caster: PlayerId, lands: &[ObjectId]) {
    let select = &question["SelectTargets"];
    assert_eq!(select["player"], json!(caster));
    assert_eq!(select["selected"], json!([]));
    assert_eq!(select["legal"], legal(lands));
    assert_eq!(select["min_targets"], json!(0));
    assert_eq!(select["max_targets"], json!(lands.len()));
    let purpose = &select["purpose"]["UntapLands"];
    assert_eq!(purpose["original_candidates"], candidates(lands));
    assert_eq!(purpose["max_targets"], json!(lands.len()));
}

/// The rows `at` and `at + 1`: the color of this card as it leaves, and its
/// move. Returns the card as the color row names it.
fn check_departure(
    rows: &[Value],
    at: usize,
    card: ObjectId,
    controller: PlayerId,
    (from, to): (Zone, Zone),
    color: ManaColor,
) -> Value {
    let left = &rows[at]["ProtectionSourceColorDepartureV1"]["snapshot"];
    assert_eq!(left["source"]["source"], json!(card));
    assert_eq!(left["source"]["zone"], json!(from));
    assert_eq!(left["color_mask"], json!(1 << color.pool_index()));
    assert_eq!(
        rows[at + 1],
        json!({ "ZoneChange": {
            "object": card,
            "from": from,
            "to": to,
            "controller_before": controller
        } })
    );
    left["source"].clone()
}

/// The first three events of the step that resolves Snap: the Lions leave.
fn check_the_lions(rows: &[Value], cards: &Cards, opponent: PlayerId) {
    let way = (Zone::Battlefield, Zone::Hand);
    let lions = check_departure(rows, START, cards.lions, opponent, way, ManaColor::W);
    assert_eq!(
        rows[START + 2],
        json!({ "NivMizzetVisionaryDamageSourceDepartureV1": {
            "source": lions,
            "departure_history_index": START + 1
        } })
    );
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

/// Steps 1 to 20 are the same in both games, and so are the first three events
/// of step 21. The rows hold every event and every recorded step, each with
/// the game before and after it.
fn check_the_same_until_the_lions_left(old: &Value, new: &Value) {
    for at in 0..AFTER_THE_LIONS {
        let (old, new) = (&history(old)[at], &history(new)[at]);
        assert!(old == new, "row {at}: {:?}", differences(old, new));
    }
    for game in [old, new] {
        let steps = steps(game);
        assert_eq!(steps[RESOLVING - 1].0, START - 1, "the row of step 20");
        assert_eq!(steps[RESOLVING].1["start"], json!(START));
        assert_eq!(steps[RESOLVING].1["operation"], json!("Advance"));
    }
}

// ---- Tests ------------------------------------------------------------------------

/// Runs `work` on a thread with a large stack, as the engine's binaries do. A
/// loaded game plays its recorded steps again inside the question for its
/// decision, which can be too deep for a test thread. The program that wrote
/// the saves used the same size.
fn on_big_stack(work: fn()) {
    std::thread::Builder::new()
        .name("fdn-older-untap-saves-v1".to_owned())
        .stack_size(256 << 20)
        .spawn(work)
        .expect("the thread starts")
        .join()
        .expect("the test on the large stack");
}

fn older_saves(scene: &Scene) -> impl Iterator<Item = &'static OlderSave> + '_ {
    OLDER_SAVES.iter().filter(move |older| {
        older.scene.on_the_elves == scene.on_the_elves && older.scene.blue == scene.blue
    })
}

/// Asked for its decision, the older game stops, and again if it is asked
/// again. It takes no answer. The only mark is `engine.halted`: without it the
/// game and its save are the loaded ones. A failed comparison names no card, it
/// always says object 0. Here that is a card in a library.
fn stops(game: &mut GameState, older: &OlderSave) {
    let mechanic = UnsupportedMechanic::InvalidEffectContinuation;
    let source = ObjectId(0);
    assert_eq!(game.objects.get(source).zone, Zone::Library);
    for _ in 0..2 {
        assert_eq!(
            engine::advance_until_decision(game),
            Decision::Halted { mechanic, source },
            "{}",
            older.file
        );
        assert_eq!(steps_since_decision_v1(game), 0, "the stop ends the count");
        let error = engine::step(game, Action::Pass).expect_err("a stopped game takes no answer");
        assert_eq!(error, NOT_OFFERED);
        assert_eq!(game.engine.halted, Some((mechanic, source)));
        assert!(game.observation_journal.notes().is_empty());

        let mut unmarked = game.clone();
        unmarked.engine.halted = None;
        assert!(unmarked == load(older.bytes), "{} changed", older.file);
        assert!(save(&unmarked) == older.bytes, "{} changed", older.file);
    }
}

/// The files are the ones that the older version wrote. `untap-stops` and
/// `untap-goes-on` hold 23 steps: step 21 offers the Island alone, and step 22
/// picks it. `untap-asks` holds 21, and none ends with an open question: Snap
/// goes to the graveyard in step 21.
#[test]
fn issue1827_the_older_untap_saves_are_the_recorded_files() {
    on_big_stack(|| {
        for older in &OLDER_SAVES {
            let file = older.file;
            let digest = format!("{:x}", Sha256::digest(older.bytes));
            assert_eq!(digest, older.sha256, "{file}");
            let loaded = load(older.bytes);
            assert!(save(&loaded) == older.bytes, "{file}: loading changes it");
            assert_eq!(loaded.engine.halted, None, "{file}");
            assert_eq!(loaded.objects.get(ObjectId(0)).zone, Zone::Library);

            let saved = json_of(older.bytes);
            let (rows, steps) = (history(&saved), steps(&saved));
            let cards = older.scene.cards(&loaded);
            let mut plan = older.scene.plan(&cards);
            let asked = older.scene.blue == ISLAND;
            if asked {
                plan.push(Action::ChooseEffectTarget(Target::Object(cards.blue)));
            }
            // The game was asked before each answer, and once more for the menu.
            let mut operations = Vec::new();
            for action in plan {
                operations.push(json!("Advance"));
                operations.push(json!({ "Step": action }));
            }
            operations.push(json!("Advance"));
            let recorded: Vec<Value> = steps
                .iter()
                .map(|(_, step)| step["operation"].clone())
                .collect();
            assert_eq!(recorded, operations, "{file}");
            assert_eq!(steps.len(), if asked { 23 } else { 21 }, "{file}");
            assert_eq!(steps.last().unwrap().0 + 1, rows.len(), "{file}");

            check_the_lions(rows, &cards, older.caster.opponent());
            let (row, resolving) = steps[RESOLVING];
            assert_eq!(resolving["start"], json!(START), "{file}");
            let questions: Vec<usize> = (0..steps.len())
                .filter(|&step| !open_question(&steps[step].1["output"]).is_null())
                .collect();
            if asked {
                let island = [cards.blue];
                assert_eq!(row, AFTER_THE_LIONS, "{file}");
                assert_eq!(questions, [RESOLVING], "{file}");
                let question = open_question(&resolving["output"]);
                check_saved_question(question, older.caster, &island);
                check_after_snap(&loaded, &older.scene, &island);
            } else {
                assert_eq!(row, AFTER_THE_LIONS + 2, "{file}");
                assert!(questions.is_empty(), "{file}: {questions:?}");
                check_after_snap(&loaded, &older.scene, &[]);
            }
        }
    });
}

/// `untap-stops`: the first difference is the list in the recorded question of
/// step 21, and the largest number of picks follows from it. All events of the
/// step are the same.
#[test]
fn issue1827_an_older_untap_save_differs_first_in_the_list_of_lands() {
    on_big_stack(|| {
        for older in older_saves(&STOPS) {
            let game = to_the_question(&STOPS, older.caster);
            let cards = STOPS.cards(&game);
            let (old, new) = (json_of(older.bytes), json_of(&save(&game)));
            check_the_same_until_the_lions_left(&old, &new);
            check_the_lions(history(&new), &cards, older.caster.opponent());
            assert_eq!(history(&new).len(), AFTER_THE_LIONS + 1, "step 21 is last");

            let (before, now) = ([cards.blue], [cards.elves, cards.blue]);
            let choice = "/DrakeJournalV1/record/value/Enclosing/output\
                          /engine/pending_effect/choice/SelectTargets";
            let list = |path: &str, one: Value, other: Value| {
                (format!("{choice}/{path}"), Some(one), Some(other))
            };
            let (old, new) = (
                &history(&old)[AFTER_THE_LIONS],
                &history(&new)[AFTER_THE_LIONS],
            );
            assert_eq!(
                differences(old, new),
                [
                    list("legal", legal(&before), legal(&now)),
                    list("max_targets", json!(1), json!(2)),
                    list("purpose/UntapLands/max_targets", json!(1), json!(2)),
                    list(
                        "purpose/UntapLands/original_candidates",
                        candidates(&before),
                        candidates(&now)
                    ),
                ]
            );
        }
    });
}

/// `untap-asks`: the older version asked nothing there. Its step 21 went on
/// with two more events, the color of Snap and its move to the graveyard. Now
/// the step ends before them, with a question that offers the Elves alone.
#[test]
fn issue1827_an_older_save_without_a_question_differs_first_by_snaps_departure() {
    on_big_stack(|| {
        for older in older_saves(&ASKS) {
            let game = to_the_question(&ASKS, older.caster);
            let cards = ASKS.cards(&game);
            let (old, new) = (json_of(older.bytes), json_of(&save(&game)));
            check_the_same_until_the_lions_left(&old, &new);
            check_the_lions(history(&new), &cards, older.caster.opponent());

            let (caster, snap) = (older.caster, cards.snap);
            let way = (Zone::Stack, Zone::Graveyard);
            check_departure(
                history(&old),
                AFTER_THE_LIONS,
                snap,
                caster,
                way,
                ManaColor::U,
            );
            assert_eq!(history(&new).len(), AFTER_THE_LIONS + 1, "step 21 is last");
            let (old_row, old_step) = steps(&old)[RESOLVING];
            let (new_row, new_step) = steps(&new)[RESOLVING];
            assert_eq!((old_row, new_row), (AFTER_THE_LIONS + 2, AFTER_THE_LIONS));
            assert!(old_step["original"] == new_step["original"], "before it");

            let (before, now) = (&old_step["output"], &new_step["output"]);
            let zone = |game: &Value| game["objects"]["items"][snap.0 as usize]["zone"].clone();
            assert_eq!(before["engine"]["pending_effect"], Value::Null);
            assert_eq!(zone(before), json!(Zone::Graveyard));
            check_saved_question(open_question(now), caster, &[cards.elves]);
            assert_eq!(zone(now), json!(Zone::Stack));
        }
    });
}

/// `untap-goes-on`: the Elves are a creature, so the list is the same. The older
/// save is the present version's own save in every step, and it plays on.
#[test]
fn issue1827_an_older_untap_save_with_the_same_list_goes_on() {
    on_big_stack(|| {
        for older in older_saves(&GOES_ON) {
            let mut game = to_the_question(&GOES_ON, older.caster);
            let island = GOES_ON.cards(&game).blue;
            let pick = Action::ChooseEffectTarget(Target::Object(island));
            answer(&mut game, pick);
            check_menu(next(&mut game), &game, older.caster, Step::Main1);
            let (old, own) = (json_of(older.bytes), json_of(&save(&game)));
            assert!(old == own, "{:?}", differences(&old, &own));
            goes_on(&mut load(older.bytes), &GOES_ON, older.caster, &[island]);
        }
    });
}

/// Asked for its decision, a save whose step 21 has another result now stops at
/// an ordinary menu: `untap-stops`, where the list is longer, and `untap-asks`,
/// where there is a question now.
#[test]
fn issue1827_asking_an_older_untap_save_stops_it_and_changes_nothing_else() {
    on_big_stack(|| {
        for scene in [STOPS, ASKS] {
            for older in older_saves(&scene) {
                stops(&mut load(older.bytes), older);
            }
        }
    });
}

/// An answer right after loading is refused for all six, and nothing changes.
/// That alone proves nothing about the list, because the older version refused
/// it with the same words: asking records a step, so a loaded game has to be
/// asked first. What tells the saves apart is what the same game does when it
/// is asked after the refusal.
///
/// To refuse the answer, the game first looks for its decision on a copy. That
/// work is counted once, as always. The count is the same for another answer,
/// and a second refusal adds nothing, so no answer was counted. Neither the
/// save nor the comparison shows the count.
#[test]
fn issue1827_a_direct_answer_to_an_older_untap_save_changes_nothing() {
    on_big_stack(|| {
        for older in &OLDER_SAVES {
            let file = older.file;
            let loaded = load(older.bytes);
            let mut counts = Vec::new();
            for action in [Action::FinishEffectSelection, Action::Pass] {
                let mut game = load(older.bytes);
                assert_eq!(steps_since_decision_v1(&game), 0, "{file}");
                for refusal in [NOT_AT_ITS_DECISION, NOTHING_ISSUED, NOTHING_ISSUED] {
                    let error = engine::step(&mut game, action.clone())
                        .expect_err("the loaded game was not asked yet");
                    assert_eq!(error, refusal, "{file}: {action:?}");
                    assert_eq!(game.engine.halted, None, "{file}: {action:?}");
                    assert!(game == loaded, "{file}: {action:?} changed the game");
                    assert!(save(&game) == older.bytes, "{file}: {action:?}");
                    assert!(game.observation_journal.notes().is_empty(), "{file}");
                    counts.push(steps_since_decision_v1(&game));
                }
                if older.scene.on_the_elves {
                    stops(&mut game, older);
                } else {
                    let island = older.scene.cards(&game).blue;
                    goes_on(&mut game, &older.scene, older.caster, &[island]);
                }
            }
            let first = counts[0];
            assert!((1..STEP_BOUND_V1).contains(&first), "{file}: {counts:?}");
            assert_eq!(counts, [first; 6], "{file}");
        }
    });
}

/// A new game of `untap-stops`: the Island can be picked as before, and now the
/// Elves too, or both. After one pick Snap asks again, because the maximum is
/// two. Each save of the present version plays on.
#[test]
fn issue1827_snap_untaps_the_island_or_the_elves_that_are_a_land() {
    on_big_stack(|| {
        for caster in CASTERS {
            let question = to_the_question(&STOPS, caster);
            let cards = STOPS.cards(&question);
            let (elves, island) = (cards.elves, cards.blue);
            plays_on_after(&question, &STOPS, caster, &[island]);
            plays_on_after(&question, &STOPS, caster, &[elves]);
            plays_on_after(&question, &STOPS, caster, &[island, elves]);
        }
    });
}

/// A new game of `untap-asks`: Snap offers the Elves and never the Druid. The
/// player may pick them or not, and Snap leaves the stack once either way.
#[test]
fn issue1827_snap_offers_the_elves_that_are_a_land_but_not_paradise_druid() {
    on_big_stack(|| {
        for caster in CASTERS {
            let question = to_the_question(&ASKS, caster);
            let cards = ASKS.cards(&question);
            let mut refused = question.clone();
            let druid = Action::ChooseEffectTarget(Target::Object(cards.blue));
            let error = engine::step(&mut refused, druid).expect_err("the Druid is no land");
            assert_eq!(error, NOT_OFFERED);
            assert!(refused == question, "the refused answer changed the game");

            plays_on_after(&question, &ASKS, caster, &[]);
            plays_on_after(&question, &ASKS, caster, &[cards.elves]);
        }
    });
}
