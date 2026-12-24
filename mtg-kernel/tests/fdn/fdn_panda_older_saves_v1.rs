//! Older saves with a finished return of Fiendish Panda, once of an Angel
//! while Giada counted one Angel too few (#1442). Limited cards only.
//!
//! In this build a game keeps a record of each trigger of Fiendish Panda, with
//! the game from right before it resolved. When a loaded game is asked for a
//! decision, it plays that return again and compares: first the card that came
//! back, then the events.
//!
//! The scene: Soulstone Sanctuary is activated twice. In response to the second
//! activation Witness Protection is cast on it, so the Aura attaches first and
//! the activation resolves last. By the rules the Sanctuary has every creature
//! type then (613.7), so it is an Angel. Hero's Downfall destroys the player's
//! own Fiendish Panda, which returns Youthful Valkyrie. Giada, Font of Hope
//! gives it a +1/+1 counter for each Angel that the player already controls.
//! In the neighbor the Panda returns Aegis Turtle, which is no Angel.
//!
//! Engine rules 95 (commit `d60c9f82efddb884874f3f783e16a9d801055885`) wrote
//! the four saves in `fixtures/older_saves_v1`, loaded them again and went on
//! with each, asked first and answered directly. There the Sanctuary was no
//! Angel, so Giada counted only herself. A hash below may only come from a file
//! which that version wrote, never from a save that one of these tests makes.
//!
//! Some tests compare a save byte for byte or place by place with one that this
//! version makes. An intended change to the order of JSON fields, to fields
//! left out at their default, to card numbers, events, object numbers or the
//! order of decisions can break that, although the old save still plays on.
//! Then look for the cause and keep the files and their hashes.
#![cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]

use mtg_kernel::card_def::{card_id_by_name, CardType, Keywords, Subtype, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, UnsupportedMechanic};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::panda_public_v47::{capture, IncarnationV47, PhaseV47};
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use mtg_kernel::step_bound_v1::steps_since_decision_v1;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;

struct OlderSave {
    /// The player who makes the play and has the first turn.
    player: PlayerId,
    /// The card that the Panda returned: `VALKYRIE` or `TURTLE`.
    returned: ObjectId,
    /// Of the unpacked bytes.
    sha256: &'static str,
    packed: &'static [u8],
}

static OLDER_SAVES: [OlderSave; 4] = [
    OlderSave {
        player: PlayerId::P0,
        returned: VALKYRIE,
        sha256: "9036cee534755a8642d32d2478a0aba6b9ca973310ed69497192094ab0414d4b",
        packed: include_bytes!("../fixtures/older_saves_v1/panda-angel-p0.json.gz"),
    },
    OlderSave {
        player: PlayerId::P1,
        returned: VALKYRIE,
        sha256: "2740a59934b937347a02645056d6ec12b8f88a2eaeedbdf47fd6b7344047ac81",
        packed: include_bytes!("../fixtures/older_saves_v1/panda-angel-p1.json.gz"),
    },
    OlderSave {
        player: PlayerId::P0,
        returned: TURTLE,
        sha256: "1895951be36ad377cf00e0b459085a2a462dbf7ee0d95284a158585f5c922531",
        packed: include_bytes!("../fixtures/older_saves_v1/panda-other-p0.json.gz"),
    },
    OlderSave {
        player: PlayerId::P1,
        returned: TURTLE,
        sha256: "42361af020714c5692ba256ffd3ba9effb2234fbc4766fd232d4b7a5fbb4e06c",
        packed: include_bytes!("../fixtures/older_saves_v1/panda-other-p1.json.gz"),
    },
];

impl OlderSave {
    fn bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        flate2::read::GzDecoder::new(self.packed)
            .read_to_end(&mut bytes)
            .expect("the save unpacks");
        bytes
    }

    fn label(&self) -> String {
        format!("{:?}, returned {}", self.player, self.returned)
    }
}

fn older_saves(returned: ObjectId) -> impl Iterator<Item = &'static OlderSave> {
    OLDER_SAVES
        .iter()
        .filter(move |older| older.returned == returned)
}

/// One card in each library, so object 0 is a hidden card, as in a real game.
const LIBRARY: &str = "Island";
const LAND: ObjectId = ObjectId(2);
const FLASH: ObjectId = ObjectId(3);
const GIADA: ObjectId = ObjectId(4);
const PANDA: ObjectId = ObjectId(5);
const VALKYRIE: ObjectId = ObjectId(6);
const TURTLE: ObjectId = ObjectId(7);
const AURA: ObjectId = ObjectId(8);
const DOWNFALL: ObjectId = ObjectId(9);
/// The player's cards in the order of their numbers, and where they start.
const CARDS: [(ObjectId, &str, Zone); 8] = [
    (LAND, "Soulstone Sanctuary", Zone::Battlefield),
    (FLASH, "High Fae Trickster", Zone::Battlefield),
    (GIADA, "Giada, Font of Hope", Zone::Battlefield),
    (PANDA, "Fiendish Panda", Zone::Battlefield),
    (VALKYRIE, "Youthful Valkyrie", Zone::Graveyard),
    (TURTLE, "Aegis Turtle", Zone::Graveyard),
    (AURA, "Witness Protection", Zone::Hand),
    (DOWNFALL, "Hero's Downfall", Zone::Hand),
];

/// The refusals that a player's program gets to see.
const NOT_AT_ITS_DECISION: &str =
    "the world is not at the decision its driver issues: advance the driver first";
const NOTHING_ISSUED: &str = "no decision was issued for this answer: advance the driver first";
const NOT_OFFERED: &str = "answer is outside the decision the driver issued";
const OTHER_RETURN: &str =
    "Panda complete operation output differs from its genuine original-input replay";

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
        Zone::Graveyard => seat.graveyard.push(object),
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

/// Asks first, then answers.
fn act(state: &mut GameState, action: Action) {
    next(state);
    answer(state, action);
}

/// Puts exactly this mana into the pool: each color and how much of it.
fn add_mana(state: &mut GameState, player: PlayerId, mana: &[(ManaColor, u8)]) {
    let pool = &mut state.players[player.index()].mana_pool;
    *pool = [0; 6];
    for (color, amount) in mana {
        pool[color.pool_index()] = *amount;
    }
}

/// `player` has the ordinary menu, and all the mana was spent.
fn paid(state: &mut GameState, player: PlayerId) {
    match next(state) {
        Decision::CastSpellOrPass { player: menu, .. } => assert_eq!(menu, player),
        other => panic!("expected the menu after paying, got {other:?}"),
    }
    assert_eq!(state.players[player.index()].mana_pool, [0; 6], "paid");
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

/// Pays {4} for the Sanctuary's ability and leaves it on the stack.
fn activate(state: &mut GameState, player: PlayerId) {
    add_mana(state, player, &[(ManaColor::C, 4)]);
    act(state, Action::ActivateAbility(LAND, 0));
    paid(state, player);
    assert_eq!(state.stack.len(), 1, "the Sanctuary's ability");
}

/// Casts `spell` on `host`. It is then on top of the stack, and paid.
fn cast_on(
    state: &mut GameState,
    player: PlayerId,
    spell: ObjectId,
    host: ObjectId,
    cost: &[(ManaColor, u8)],
) {
    add_mana(state, player, cost);
    act(state, Action::CastSpell(spell));
    let target = Target::Object(host);
    match next(state) {
        Decision::ChooseTargets { legal_targets, .. } => assert!(legal_targets.contains(&target)),
        other => panic!("expected the target of the spell, got {other:?}"),
    }
    answer(state, Action::ChooseTarget(target));
    paid(state, player);
    let top = state.stack.last().expect("the spell on the stack");
    assert_eq!(top.source, spell, "the spell resolves first");
}

/// Passes until the Panda's trigger asks for its target, and returns the legal
/// ones.
fn pass_to_the_target(state: &mut GameState, player: PlayerId) -> Vec<Target> {
    for _ in 0..10 {
        match next(state) {
            Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => {
                answer(state, Action::Pass);
            }
            Decision::ChooseTargets {
                player: asked,
                spell,
                legal_targets,
                ..
            } => {
                assert_eq!((asked, spell), (player, PANDA), "whose trigger");
                return legal_targets;
            }
            other => panic!("expected the target of the trigger, got {other:?}"),
        }
    }
    panic!("the Panda did not ask for a target");
}

/// The same play that made the older saves, up to the first ordinary menu after
/// the return. Only the mana is put in by hand.
fn play(returned: ObjectId, player: PlayerId) -> GameState {
    let name = |id: u16| CARD_DEFS[id as usize].object_name.into();
    let library = [id(LIBRARY)];
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &library, &library, name, 0x1442, player,
    );
    state.step = Step::Main1;
    for (object, name, zone) in CARDS {
        assert_eq!(put(&mut state, player, name, zone), object, "{name}");
    }

    activate(&mut state, player);
    settle(&mut state);
    activate(&mut state, player);
    cast_on(&mut state, player, AURA, LAND, &[(ManaColor::U, 1)]);
    settle(&mut state);
    check_the_land(&state);

    // Its power is still 3 when it dies, so both cards are legal targets.
    assert_eq!(engine::effective_power(&state, PANDA), 3);
    let downfall = [(ManaColor::B, 2), (ManaColor::C, 1)];
    cast_on(&mut state, player, DOWNFALL, PANDA, &downfall);
    let mut legal = pass_to_the_target(&mut state, player);
    legal.sort_unstable_by_key(|target| match target {
        Target::Object(object) => object.0,
        other => panic!("not a card: {other:?}"),
    });
    assert_eq!(legal, [VALKYRIE, TURTLE].map(Target::Object));
    answer(&mut state, Action::ChooseTarget(Target::Object(returned)));
    settle(&mut state);
    after_the_return(&state, returned);
    state
}

/// The second activation resolved after the Aura attached. So the Sanctuary is
/// a 3/3 creature with vigilance, and an Angel.
fn check_the_land(game: &GameState) {
    let animated = game.objects.get(LAND).v4.animation_timestamp;
    let attached = game.objects.get(AURA).v4.layer_timestamp;
    assert!(animated.is_some() && attached.is_some());
    assert!(animated > attached, "the activation resolved last");
    let host = game.objects.get(AURA).v4.attached_to;
    assert_eq!(host.map(|link| link.object), Some(LAND));
    assert_eq!(game.objects.get(LAND).zone, Zone::Battlefield);
    assert!(engine::object_has_type(game, LAND, CardType::Creature));
    let power = engine::effective_power(game, LAND);
    let toughness = engine::effective_toughness(game, LAND);
    assert_eq!((power, toughness), (3, 3));
    assert!(engine::has_effective_subtype(game, LAND, Subtype::Angel));
    let vigilant = engine::has_effective_keyword(game, LAND, Keywords::VIGILANCE);
    assert!(vigilant, "the Sanctuary has vigilance");
}

/// What both players see after the return. Giada and the Sanctuary are two
/// Angels, so the Valkyrie has two counters.
fn after_the_return(game: &GameState, returned: ObjectId) {
    check_the_land(game);
    for (card, counters) in [(VALKYRIE, 2), (TURTLE, 0)] {
        let (zone, counters) = if card == returned {
            (Zone::Battlefield, counters)
        } else {
            (Zone::Graveyard, 0)
        };
        let object = game.objects.get(card);
        assert_eq!(object.zone, zone, "{card}");
        assert_eq!(object.counters.plus1_plus1, counters, "{card}");
    }
    for card in [GIADA, FLASH] {
        assert_eq!(game.objects.get(card).zone, Zone::Battlefield, "{card}");
    }
    for card in [PANDA, DOWNFALL] {
        assert_eq!(game.objects.get(card).zone, Zone::Graveyard, "{card}");
    }
}

/// The saved menu: the player's first main phase, with an empty stack.
fn asks_for_the_menu(game: &mut GameState, player: PlayerId) {
    match next(game) {
        Decision::CastSpellOrPass { player: menu, .. } => assert_eq!(menu, player),
        other => panic!("expected the menu, got {other:?}"),
    }
    assert_eq!(game.step, Step::Main1);
    assert!(game.stack.is_empty());
}

/// The saved menu was answered with a pass. The game plays on to the second
/// main phase, and nobody attacks.
fn plays_on(game: &mut GameState, returned: ObjectId, player: PlayerId) {
    for _ in 0..50 {
        let action = match next(game) {
            Decision::CastSpellOrPass { player: menu, .. } if game.step == Step::Main2 => {
                assert_eq!(menu, player);
                assert_eq!(game.players.each_ref().map(|seat| seat.life), [20; 2]);
                after_the_return(game, returned);
                return;
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            other => panic!("unexpected choice: {other:?}"),
        };
        answer(game, action);
    }
    panic!("no second main phase");
}

/// What it costs to ask a loaded game for its menu, in steps of
/// `step_bound_v1`. No save has that count, so it is 0 after loading.
///
/// The menu doesn't offer the end of a selection. Before the game refuses it,
/// it asks for the menu again by itself, and the count keeps that work. The
/// menu stays on record then, so a second refusal adds nothing. A call of
/// `advance_until_decision` clears the count when it ends, so its own work
/// can't be read from here.
fn work_of_asking(saved: &[u8], player: PlayerId) -> u64 {
    let mut game = load(saved);
    assert_eq!(steps_since_decision_v1(&game), 0, "{player:?}: loaded");
    let [asking, again] = [1, 2].map(|time| {
        let refused = engine::step(&mut game, Action::FinishEffectSelection);
        let work = steps_since_decision_v1(&game);
        assert_eq!(refused, Err(NOT_OFFERED.to_string()), "{player:?}: {time}");
        let same = save(&game) == saved;
        assert!(same, "{player:?}: refusal {time} changed the saved game");
        work
    });
    assert!(asking > 0, "{player:?}: asking is counted");
    assert_eq!(again, asking, "{player:?}: the second refusal adds nothing");
    asking
}

/// The running game and fresh loads of its save go on, asked first and answered
/// directly, and end in the same game. A direct answer costs exactly the asking
/// more. The public facts show the finished return.
fn goes_on(running: &GameState, saved: &[u8], returned: ObjectId, player: PlayerId) {
    let same = save(&load(saved)) == saved;
    assert!(same, "{player:?}: loading changes it");
    let facts = capture(&load(saved)).expect("the public facts");
    let [seen] = &facts.occurrences[..] else {
        panic!("not one trigger of the Panda: {:?}", facts.occurrences);
    };
    assert_eq!(seen.phase, PhaseV47::Resolved);
    assert_eq!(seen.captured_power, Some(3));
    let entered = IncarnationV47 {
        object: returned.0,
        generation: 1,
    };
    assert_eq!(seen.returned_incarnation, Some(entered));

    let asking = work_of_asking(saved, player);
    let mut running = running.clone();
    let mut asked = load(saved);
    let [in_play, after_asking] = [&mut running, &mut asked].map(|game| {
        asks_for_the_menu(game, player);
        answer(game, Action::Pass);
        steps_since_decision_v1(game)
    });
    assert_eq!(in_play, after_asking, "{player:?}: the work of the answer");
    let mut direct = load(saved);
    let taken = engine::step(&mut direct, Action::Pass);
    let at_once = steps_since_decision_v1(&direct);
    assert_eq!(taken, Ok(()), "{player:?}");
    assert_eq!(at_once, asking + after_asking, "{player:?}");
    for game in [&mut running, &mut asked, &mut direct] {
        plays_on(game, returned, player);
    }
    assert!(asked == running, "{player:?}: asked first, another game");
    assert!(
        direct == running,
        "{player:?}: answered directly, another game"
    );
}

// ---- Reading a save ---------------------------------------------------------------

fn load(bytes: &[u8]) -> GameState {
    serde_json::from_slice(bytes).expect("the save loads")
}

fn save(state: &GameState) -> Vec<u8> {
    serde_json::to_vec(state).unwrap()
}

fn json_of(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

fn history(game: &Value) -> &[Value] {
    let history = &game["engine"]["event_history"];
    history.as_array().expect("the history is a list")
}

/// The name of an event or a record. It is the only key, or the whole value.
fn kind(event: &Value) -> &str {
    if let Some(name) = event.as_str() {
        return name;
    }
    let keys = event.as_object().and_then(|event| event.keys().next());
    keys.expect("an event with its kind")
}

fn moved(object: ObjectId, from: Zone, to: Zone, controller: PlayerId) -> Value {
    json!({
        "ZoneChange": {
            "object": object,
            "from": from,
            "to": to,
            "controller_before": controller,
        }
    })
}

/// Each place where two saves differ, as a JSON pointer, with this version's
/// value and the older one. A list of another length is one place, and so is an
/// object with other keys.
fn differences(ours: &Value, older: &Value, place: &str, found: &mut Vec<(String, Value, Value)>) {
    match (ours, older) {
        (Value::Object(ours), Value::Object(older)) if ours.keys().eq(older.keys()) => {
            for ((key, ours), older) in ours.iter().zip(older.values()) {
                differences(ours, older, &format!("{place}/{key}"), found);
            }
        }
        (Value::Array(ours), Value::Array(older)) if ours.len() == older.len() => {
            for (at, (ours, older)) in ours.iter().zip(older).enumerate() {
                differences(ours, older, &format!("{place}/{at}"), found);
            }
        }
        _ if ours != older => found.push((place.to_owned(), ours.clone(), older.clone())),
        _ => {}
    }
}

/// The public facts about the Panda's trigger are refused, with the reason why
/// the game stops: the return comes out differently. It names no card.
fn check_no_facts(state: &GameState) {
    let refused = capture(state).map(|_| ()).map_err(|error| error.0);
    assert_eq!(refused, Err(OTHER_RETURN.to_string()));
}

// ---- Tests ------------------------------------------------------------------------

/// Runs `work` on a thread with a large stack, as the engine's binaries do. A
/// loaded game plays the return again from a game inside the save.
fn on_big_stack(work: fn()) {
    std::thread::Builder::new()
        .name("fdn-panda-older-saves-v1".to_owned())
        .stack_size(64 << 20)
        .spawn(work)
        .expect("the thread starts")
        .join()
        .expect("the test on the large stack");
}

/// The row of the first record of the return, `Published`.
const PUBLISHED: usize = 21;
/// The row with the game from right before the return, `OperationInput`. The
/// events of the return follow it, then come `Operation` and `Closed`.
const INPUT: usize = 24;

/// Each save holds one death of the Panda with power 3 and one finished return
/// of the planned card, in exactly eight rows. In rules 95 the Valkyrie came
/// back with one counter.
#[test]
fn issue1442_the_older_panda_saves_are_the_recorded_files() {
    for older in &OLDER_SAVES {
        let label = older.label();
        let bytes = older.bytes();
        let digest = format!("{:x}", Sha256::digest(&bytes));
        assert_eq!(digest, older.sha256, "{label}");
        let saved = json_of(&bytes);
        assert_eq!(saved["engine"].get("halted"), Some(&Value::Null), "{label}");
        let objects = &saved["objects"]["items"];
        assert_eq!(objects[0]["zone"], json!(Zone::Library), "{label}");
        for (object, name, _) in CARDS {
            let card = &objects[object.0 as usize];
            assert_eq!(card["card_def"], json!(id(name)), "{label}: {name}");
        }

        // Every row of the Panda, with the kind of each record of the return.
        let rows = history(&saved);
        let angel = older.returned == VALKYRIE;
        let operation = INPUT + if angel { 5 } else { 4 };
        assert_eq!(rows.len(), operation + 2, "{label}");
        let mut found = Vec::new();
        for (at, row) in rows.iter().enumerate() {
            match kind(row) {
                "FiendishPandaJournalV1" => {
                    found.push((at, kind(&row["FiendishPandaJournalV1"]["journal"])));
                }
                other if other.starts_with("FiendishPanda") => found.push((at, other)),
                _ => {}
            }
        }
        let planned = [
            (16, "FiendishPandaDeathCaptureV1"),
            (20, "FiendishPandaCaptureCollectedV1"),
            (PUBLISHED, "Published"),
            (22, "RemovalInput"),
            (23, "Removed"),
            (INPUT, "OperationInput"),
            (operation, "Operation"),
            (operation + 1, "Closed"),
        ];
        assert_eq!(found, planned, "{label}");
        let record = |at: usize| {
            let journal = &rows[at]["FiendishPandaJournalV1"]["journal"];
            &journal[kind(journal)]
        };

        let player = older.player;
        let death = &rows[16]["FiendishPandaDeathCaptureV1"];
        assert_eq!(death["source"]["source"], json!(PANDA), "{label}");
        assert_eq!(death["power"], json!(3), "{label}");
        assert_eq!(death["departure_history_index"], json!(14), "{label}");
        let died = moved(PANDA, Zone::Battlefield, Zone::Graveyard, player);
        assert_eq!(rows[14], died, "{label}");
        let trigger = &record(PUBLISHED)["item"];
        assert_eq!(trigger["source"], json!(PANDA), "{label}");
        assert_eq!(trigger["controller"], json!(player), "{label}");
        let target = Target::Object(older.returned);
        assert_eq!(trigger["targets"], json!([target]), "{label}");

        // The game right before the return, and the card before and after it.
        let input = record(INPUT);
        let world: Vec<u8> = serde_json::from_value(input["world"]["bytes"].clone()).unwrap();
        let world = json_of(&world);
        let before = |card: ObjectId| &world["objects"]["items"][card.0 as usize];
        let animated = before(LAND)["v4"]["animation_timestamp"].as_u64();
        let attached = before(AURA)["v4"]["layer_timestamp"].as_u64();
        assert_eq!((attached, animated), (Some(2), Some(3)), "{label}");
        let host = &before(AURA)["v4"]["attached_to"]["object"];
        assert_eq!(*host, json!(LAND), "{label}");
        for permanent in [LAND, AURA, GIADA] {
            let zone = &before(permanent)["zone"];
            assert_eq!(*zone, json!(Zone::Battlefield), "{label}: {permanent}");
        }
        assert_eq!(input["before"], *before(older.returned), "{label}");
        assert_eq!(input["before"]["zone"], json!(Zone::Graveyard), "{label}");
        let after = &record(operation)["after"];
        assert_eq!(*after, objects[older.returned.0 as usize], "{label}");
        assert_eq!(after["zone"], json!(Zone::Battlefield), "{label}");
        let counters = &after["counters"]["plus1_plus1"];
        assert_eq!(*counters, json!(i32::from(angel)), "{label}: rules 95");

        let events = &rows[INPUT + 1..operation];
        let kinds: Vec<&str> = events.iter().map(kind).collect();
        let entry = [
            "ZoneChange",
            "GarrukEntryObservationV1",
            "ArahboEntryObservationV1",
            "PlusOneCountersAdded",
        ];
        assert_eq!(kinds, entry[..events.len()], "{label}");
        let returned = moved(older.returned, Zone::Graveyard, Zone::Battlefield, player);
        assert_eq!(events[0], returned, "{label}");
    }
}

/// The present version plays the same scene. The two saves then differ only in
/// how many counters the Valkyrie got: one in rules 95, two now. The check of
/// the return finds that in the returned card, which it compares first. The
/// events of the return hold the same number, and one of them the power that
/// follows from it. The game from right before the return is the same, and so
/// is every row up to it. The older Turtle's save is the present version's own,
/// byte for byte.
#[test]
fn issue1442_an_older_panda_save_differs_only_by_the_angels_counters() {
    on_big_stack(|| {
        for older in older_saves(VALKYRIE) {
            let label = older.label();
            let own = json_of(&save(&play(VALKYRIE, older.player)));
            let mut found = Vec::new();
            differences(&own, &json_of(&older.bytes()), "", &mut found);
            found.sort_unstable_by(|one, other| one.0.cmp(&other.0));

            let rows = "/engine/event_history";
            let counters = "counters/plus1_plus1";
            let journal = "FiendishPandaJournalV1/journal/Operation";
            let expected = [
                ("26/GarrukEntryObservationV1/effective_power", 3, 2),
                (
                    "26/GarrukEntryObservationV1/entry/snapshot/counters/plus1_plus1",
                    2,
                    1,
                ),
                (
                    "27/ArahboEntryObservationV1/entry/snapshot/counters/plus1_plus1",
                    2,
                    1,
                ),
                ("28/PlusOneCountersAdded/count", 2, 1),
            ];
            let mut expected: Vec<(String, Value, Value)> = expected
                .into_iter()
                .map(|(place, ours, older)| (format!("{rows}/{place}"), json!(ours), json!(older)))
                .collect();
            for place in [
                format!("{rows}/29/{journal}/after/{counters}"),
                format!("/objects/items/{}/{counters}", VALKYRIE.0),
            ] {
                expected.push((place, json!(2), json!(1)));
            }
            assert_eq!(found, expected, "{label}");
        }
        for older in older_saves(TURTLE) {
            let same = save(&play(TURTLE, older.player)) == older.bytes();
            assert!(same, "{}: this version saves something else", older.label());
        }
    });
}

/// An answer right after loading is refused if the Valkyrie came back with one
/// counter too few, and the saved game stays the same. Rules 95 accepted it.
/// Before an answer counts, the game asks for its decision again on a copy. The
/// copy stops and is thrown away, so the loaded game itself isn't stopped.
///
/// The first refusal uses up the one time that the game asks again by itself,
/// and it keeps the work of that check, which plays the return again. Neither
/// is in a save. The next refusals add nothing.
#[test]
fn issue1442_a_direct_answer_to_an_older_panda_save_with_an_angel_is_refused() {
    on_big_stack(|| {
        for older in older_saves(VALKYRIE) {
            let label = older.label();
            let bytes = older.bytes();
            let mut game = load(&bytes);
            assert!(save(&game) == bytes, "{label}: loading changes nothing");
            assert_eq!(steps_since_decision_v1(&game), 0, "{label}: loaded");
            check_no_facts(&game);
            let mut work = Vec::new();
            for refusal in [NOT_AT_ITS_DECISION, NOTHING_ISSUED, NOTHING_ISSUED] {
                let refused = engine::step(&mut game, Action::Pass);
                work.push(steps_since_decision_v1(&game));
                assert_eq!(refused, Err(refusal.to_string()), "{label}");
                assert_eq!(game.engine.halted, None, "{label}");
                assert!(save(&game) == bytes, "{label}: {refusal}");
                assert!(game.observation_journal.notes().is_empty(), "{label}");
            }
            check_no_facts(&game);
            assert!(work[0] > 0, "{label}: the check is counted");
            assert_eq!(work, [work[0]; 3], "{label}: a later refusal adds nothing");
        }
    });
}

/// Asked for its decision, such a game stops, and no answer is taken any more.
/// The error always names object 0. Here that is a card in a library, and
/// nothing about it is shown. In the saved game only `engine.halted` changes.
/// Without it the save is the same byte for byte. The question clears the count
/// of the work, and a refusal after it adds none.
#[test]
fn issue1442_asking_stops_an_older_panda_save_with_an_angel() {
    on_big_stack(|| {
        let mechanic = UnsupportedMechanic::InvalidEffectContinuation;
        let source = ObjectId(0);
        for older in older_saves(VALKYRIE) {
            let label = older.label();
            let bytes = older.bytes();
            let mut game = load(&bytes);
            assert_eq!(game.objects.get(source).zone, Zone::Library);
            for _ in 0..2 {
                assert_eq!(
                    engine::advance_until_decision(&mut game),
                    Decision::Halted { mechanic, source },
                    "{label}"
                );
                assert_eq!(steps_since_decision_v1(&game), 0, "{label}: stopped");
                let refused = engine::step(&mut game, Action::Pass);
                assert_eq!(steps_since_decision_v1(&game), 0, "{label}: refused");
                assert_eq!(refused, Err(NOT_OFFERED.to_string()), "{label}");
                assert_eq!(game.engine.halted, Some((mechanic, source)), "{label}");
                assert!(game.observation_journal.notes().is_empty(), "{label}");
                check_no_facts(&game);

                let mut unmarked = game.clone();
                unmarked.engine.halted = None;
                assert!(save(&unmarked) == bytes, "{label}: more than the mark");
            }
        }
    });
}

/// Aegis Turtle is no Angel, so Giada gives it nothing in either version, and
/// the older save goes on.
#[test]
fn issue1442_an_older_panda_save_with_another_card_goes_on() {
    on_big_stack(|| {
        for older in older_saves(TURTLE) {
            let own = play(TURTLE, older.player);
            goes_on(&own, &older.bytes(), TURTLE, older.player);
        }
    });
}

/// New saves aren't affected. The Valkyrie comes back with two counters now,
/// and the save after that goes on.
#[test]
fn issue1442_a_new_panda_save_with_an_angel_goes_on() {
    on_big_stack(|| {
        for player in [PlayerId::P0, PlayerId::P1] {
            let own = play(VALKYRIE, player);
            goes_on(&own, &save(&own), VALKYRIE, player);
        }
    });
}
