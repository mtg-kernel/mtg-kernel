//! Effect timestamps in exports (#1711). An export replaces each timestamp by
//! its rank and sets the next one above them all. A saved timestamp that the
//! export doesn't recognize keeps its old number, and its effect then looks
//! newer than it is.
use super::*;
use crate::card_def::{card_id_by_name, CardType, Keywords, CARD_DEFS};
use crate::engine::{self, advance_until_decision, issue_and_step_for_test as act, Action};
use crate::eternal_cards_v1::EternalStateV1;
use crate::eternal_legacy_e9a_v1::TurnV1;
use crate::event::{propose_and_commit, ProposedEvent};
use crate::ids::ObjectId;
use crate::mana::ManaColor;
use crate::state::{GameState, ObjectLinkV4, Target, Zone};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
/// The first timestamp of every game here. No other number in a saved game
/// comes near it, so one that was not replaced can be found by its value.
pub(super) const FIRST: u64 = 1 << 40;

const G: (ManaColor, u8) = (ManaColor::G, 1);
const U: (ManaColor, u8) = (ManaColor::U, 1);
const C: (ManaColor, u8) = (ManaColor::C, 1);

/// What a row of a list holds between its permanent and its timestamp.
#[derive(Clone, Copy)]
enum Between {
    Nothing,
    Turn,
    Player,
    #[cfg(feature = "popular-202612-fixtures")]
    Number,
}

/// The module and the field of every list whose rows end in a timestamp.
const LISTS: &[(&str, &str, Between)] = &[
    ("e7a", "dress_downs", Between::Nothing),
    ("e5a", "elks", Between::Nothing),
    ("e9a", "moons", Between::Nothing),
    ("e8a", "harbingers", Between::Nothing),
    ("p1b", "opalescences", Between::Nothing),
    ("p3f", "skirges", Between::Nothing),
    ("s1g", "spirits", Between::Nothing),
    ("c9b", "crewed_after_reconfig", Between::Nothing),
    ("c9b", "karn_after_reconfig", Between::Player),
    ("c9b", "robots_after_reconfig", Between::Nothing),
    ("c9c", "breach_haste", Between::Nothing),
    ("p2c", "life_lands", Between::Turn),
    ("s1e", "hasty_spells", Between::Player),
    ("s1e", "hasty_permanents", Between::Player),
    #[cfg(feature = "popular-202612-fixtures")]
    ("popular_w07", "suppressed", Between::Number),
];

/// `me` starts with `hand`, and their library holds `library`. The other
/// player has three Islands in hand.
fn game(me: PlayerId, hand: &[&str], library: &[&str]) -> (GameState, [Vec<u16>; 2]) {
    let ids = |names: &[&str]| -> Vec<u16> {
        let id = |name: &&str| card_id_by_name(name).unwrap();
        names.iter().map(id).collect()
    };
    let mut lists = [ids(&["Island"; 3]), ids(&["Island"; 3])];
    lists[me.index()] = ids(&[hand, library].concat());
    let mut draws = vec![me; hand.len()];
    draws.extend([me.opponent(); 3]);
    let mut state = copy_game_starting(&lists, &draws, me);
    state.engine.next_effect_timestamp = FIRST;
    (state, lists)
}

/// Puts the card `name` from `me`'s hand onto the battlefield.
fn put(state: &mut GameState, me: PlayerId, name: &str) -> ObjectId {
    let object = hand_card(state, me, card_id_by_name(name).unwrap());
    propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Battlefield));
    object
}

/// `me` casts `name` from their hand for exactly `mana`, and it resolves.
fn cast(
    state: &mut GameState,
    me: PlayerId,
    name: &str,
    mana: &[(ManaColor, u8)],
    target: Option<ObjectId>,
) -> ObjectId {
    for (color, amount) in mana {
        state.players[me.index()].mana_pool[color.pool_index()] = *amount;
    }
    let spell = hand_card(state, me, card_id_by_name(name).unwrap());
    act(state, Action::CastSpell(spell)).unwrap();
    if let Some(target) = target {
        act(state, Action::ChooseTarget(Target::Object(target))).unwrap();
    }
    pass_until_stack_empty(state);
    spell
}

pub(super) fn link(state: &GameState, object: ObjectId) -> ObjectLinkV4 {
    ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

fn largest_number(value: &Value, below: u64) -> u64 {
    match value {
        Value::Number(n) => n.as_u64().filter(|n| *n < below).unwrap_or(0),
        Value::Array(items) => {
            let numbers = items.iter().map(|item| largest_number(item, below));
            numbers.max().unwrap_or(0)
        }
        Value::Object(map) => {
            let numbers = map.values().map(|item| largest_number(item, below));
            numbers.max().unwrap_or(0)
        }
        _ => 0,
    }
}

/// Exports the game for both players in every mode, and hands over each
/// exported game. None may hold a number that was a timestamp before.
pub(super) fn each_export(
    state: &GameState,
    lists: &[Vec<u16>; 2],
    mut check: impl FnMut(&InfosetV1, PlayerId, &str),
) {
    let end = state.engine.next_effect_timestamp;
    for (mode, export) in EXPORT_MODES {
        for viewer in SEATS {
            let at = format!("{mode}, {viewer:?}");
            let out = export(&token_input(state, viewer, lists));
            let out = out.unwrap_or_else(|e| panic!("{at}: {e:?}"));
            check(&out, viewer, &at);
            let kept = largest_number(&serde_json::to_value(&out.state).unwrap(), end);
            assert!(kept < FIRST, "{at}: the export kept timestamp {kept}");
        }
    }
}

/// The exported game after a payload round trip. The payload has to import. The
/// game is read from its bytes, because a session passes by itself wherever a
/// player can do nothing else.
pub(super) fn imported(out: &InfosetV1, viewer: PlayerId, at: &str) -> GameState {
    let payload = PayloadV1::new(out, &import_template(), viewer, 0).expect("fresh surface");
    let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
    if let Err(e) = payload.import() {
        panic!("{at}: {e}");
    }
    serde_json::from_value(payload.state).unwrap()
}

/// Every creature: its name, power, toughness and whether it has trample.
fn creatures(state: &GameState) -> Vec<(&'static str, i32, i32, bool)> {
    let battlefields = state.players.iter().flat_map(|p| &p.battlefield);
    let mut all: Vec<_> = battlefields
        .copied()
        .filter(|&id| engine::object_has_type(state, id, CardType::Creature))
        .map(|id| {
            (
                CARD_DEFS[usize::from(state.objects.get(id).card_def)].name,
                engine::effective_power(state, id),
                engine::effective_toughness(state, id),
                engine::has_effective_keyword(state, id, Keywords::TRAMPLE),
            )
        })
        .collect();
    all.sort_unstable();
    all
}

// ---- Every field ------------------------------------------------------------------

/// Writes an effect into each field of #1711. The lists get one row for each
/// of `hosts`, and `host` gets the values that belong to one creature.
/// `stamp` gives the timestamps.
fn write_every_field(
    state: &mut GameState,
    host: ObjectId,
    hosts: &[ObjectId],
    mut stamp: impl FnMut() -> u64,
) {
    let turn = json!(TurnV1::now(state));
    let owner = json!(state.objects.get(host).controller);
    let mut eternal = json!(state.eternal_v1.clone().unwrap_or_default());
    for (module, field, between) in LISTS {
        let rows: Vec<Value> = hosts
            .iter()
            .map(|&host| {
                let host = json!(link(state, host));
                match between {
                    Between::Nothing => json!([host, stamp()]),
                    Between::Turn => json!([host, turn, stamp()]),
                    Between::Player => json!([host, owner, stamp()]),
                    #[cfg(feature = "popular-202612-fixtures")]
                    Between::Number => json!([host, 3, stamp()]),
                }
            })
            .collect();
        eternal[*module][*field] = Value::from(rows);
    }
    let mut eternal: EternalStateV1 = serde_json::from_value(eternal).unwrap();
    // One emblem of the first player, one of the second, or both.
    eternal.c9c.nissa_emblems = match hosts.len() {
        1 => [Some(stamp()), None],
        2 => [None, Some(stamp())],
        _ => [Some(stamp()), Some(stamp())],
    };
    state.eternal_v1 = Some(eternal);
    let v4 = &mut state.objects.get_mut(host).v4;
    v4.temporary_base_pt_v1 = Some((7, 8, stamp()));
    let upgrade = v4.creature_upgrade.get_or_insert_with(Default::default);
    upgrade.temporary_creature = Some((1, 2, stamp()));
    upgrade.base_stats = Some((3, 4, stamp()));
    // Two types and color 2: a pair must not be taken for (value, timestamp).
    upgrade.creature_types = Some((vec![5, 6], stamp()));
    upgrade.color = Some((2, stamp()));
    let keywords = hosts.iter().map(|_| (Keywords::TRAMPLE, stamp()));
    upgrade.keyword_grants = keywords.collect();
    let keywords = hosts.iter().map(|_| (Keywords::HASTE, stamp()));
    upgrade.keyword_losses = keywords.collect();
    upgrade.combat_impulse = Some(stamp());
}

/// Every timestamp of those fields, and what stands beside it. A permanent is
/// given by its name, because an export numbers the objects anew.
fn read_every_field(state: &GameState) -> Vec<(String, u64)> {
    let mut all = Vec::new();
    let eternal = state.eternal_v1.as_ref().unwrap();
    let value = json!(eternal);
    for (module, field, _) in LISTS {
        for row in value[*module][*field].as_array().unwrap() {
            let row = row.as_array().unwrap();
            let (stamp, rest) = row.split_last().unwrap();
            let host: ObjectLinkV4 = serde_json::from_value(rest[0].clone()).unwrap();
            assert_eq!(link(state, host.object), host, "{field}");
            let name = &state.objects.get(host.object).name;
            let beside = format!("{field}: {name} {:?}", &rest[1..]);
            all.push((beside, stamp.as_u64().unwrap()));
        }
    }
    for (seat, emblem) in eternal.c9c.nissa_emblems.iter().enumerate() {
        all.extend(emblem.map(|stamp| (format!("nissa_emblems: {seat}"), stamp)));
    }
    for (_, object) in state.objects.iter() {
        let Some((power, toughness, stamp)) = object.v4.temporary_base_pt_v1 else {
            continue;
        };
        let mut add =
            |beside: String, stamp| all.push((format!("{}: {beside}", object.name), stamp));
        add(format!("temporary_base_pt_v1 {power}/{toughness}"), stamp);
        let upgrade = object.v4.creature_upgrade.as_ref().unwrap();
        let (power, toughness, stamp) = upgrade.temporary_creature.unwrap();
        add(format!("temporary_creature {power}/{toughness}"), stamp);
        let (power, toughness, stamp) = upgrade.base_stats.unwrap();
        add(format!("base_stats {power}/{toughness}"), stamp);
        let (types, stamp) = upgrade.creature_types.clone().unwrap();
        add(format!("creature_types {types:?}"), stamp);
        let (color, stamp) = upgrade.color.unwrap();
        add(format!("color {color}"), stamp);
        for (keywords, stamp) in &upgrade.keyword_grants {
            add(format!("keyword_grants {keywords:?}"), *stamp);
        }
        for (keywords, stamp) in &upgrade.keyword_losses {
            add(format!("keyword_losses {keywords:?}"), *stamp);
        }
        add("combat_impulse".into(), upgrade.combat_impulse.unwrap());
    }
    all
}

/// The timestamp of the one Rancor in play, which exports have always replaced.
fn rancor_stamp(state: &GameState) -> u64 {
    let rancor = card_id_by_name("Rancor").unwrap();
    let mut battlefields = state.players.iter().flat_map(|p| &p.battlefield);
    let rancor = battlefields.find(|&&id| state.objects.get(id).card_def == rancor);
    let rancor = state.objects.get(*rancor.unwrap());
    rancor.v4.layer_timestamp.unwrap()
}

/// The place of each number among them. Equal numbers share one.
fn places(numbers: &[u64]) -> Vec<usize> {
    let sorted: BTreeSet<u64> = numbers.iter().copied().collect();
    let place: BTreeMap<u64, usize> = sorted.into_iter().zip(0..).collect();
    numbers.iter().map(|number| place[number]).collect()
}

/// Each field keeps its order against Rancor's timestamp and against the other
/// fields: older, just as old, newer, and all different. The effects are
/// written into the game, because no short game has them all. One, two or three
/// rows, because a list of two rows is no (value, timestamp) pair.
fn every_field_keeps_its_order() {
    for me in SEATS {
        let (mut played, lists) = game(me, &["Llanowar Elves", "Rancor", "Forest"], &[]);
        let elves = put(&mut played, me, "Llanowar Elves");
        let forest = put(&mut played, me, "Forest");
        // Room for older timestamps.
        played.engine.next_effect_timestamp = FIRST + 1_000;
        let rancor = cast(&mut played, me, "Rancor", &[G], Some(elves));
        advance_until_decision(&mut played);
        let known = rancor_stamp(&played);
        for rows in 1..=3 {
            let hosts = &[elves, forest, rancor][..rows];
            for (order, first, step) in [
                ("older", known - 1, 0),
                ("just as old", known, 0),
                ("newer", known + 1, 0),
                ("all different", known - 10, 1),
            ] {
                let mut state = played.clone();
                let mut next = first;
                write_every_field(&mut state, elves, hosts, || {
                    // Never Rancor's own, unless all have it.
                    next += u64::from(step == 1 && next == known);
                    let stamp = next;
                    next += step;
                    stamp
                });
                state.engine.next_effect_timestamp = known + 1_000;
                let before = read_every_field(&state);
                let numbers = |fields: &[(String, u64)], rancor| -> Vec<u64> {
                    let stamps = fields.iter().map(|(_, stamp)| *stamp);
                    stamps.chain([rancor]).collect()
                };
                each_export(&state, &lists, |out, _, at| {
                    let at = format!("{me:?}, {rows} rows, {order}, {at}");
                    let out = &out.state;
                    let after = read_every_field(out);
                    let beside = |fields: &[(String, u64)]| -> Vec<String> {
                        fields.iter().map(|(beside, _)| beside.clone()).collect()
                    };
                    assert_eq!(beside(&after), beside(&before), "{at}");
                    let old = numbers(&before, known);
                    let new = numbers(&after, rancor_stamp(out));
                    for (index, (old, new)) in places(&old).iter().zip(places(&new)).enumerate() {
                        let field = after
                            .get(index)
                            .map_or("Rancor", |(field, _)| field.as_str());
                        assert_eq!(new, *old, "{at}: {field}");
                    }
                    // An effect that starts later is newer than all of them.
                    let next = out.engine.next_effect_timestamp;
                    assert!(new.iter().all(|stamp| *stamp < next), "{at}");
                });
            }
        }
    }
}

#[test]
fn issue1711_every_field_keeps_its_order_in_exports() {
    every_field_keeps_its_order();
}

/// The same in the build with the December cards, where CI selects library
/// tests by this part of the name. Only that build has Day of Black Sun.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1711_popular_every_field_keeps_its_order_in_exports() {
    every_field_keeps_its_order();
}

/// A row that holds something else in the place of its timestamp refuses the
/// export. Nothing may be skipped or guessed.
#[test]
fn issue1711_a_timestamp_list_of_another_shape_is_refused() {
    use crate::infoset_v1::rewrite::{ClassV1, RefV1, ResolvedV1, WalkerV1};
    let walk = |mut value: Value, parent: &str| {
        let mut seen = Vec::new();
        let mut resolve = |_: RefV1| -> Result<ResolvedV1, ExportErrorV1> { Ok(None) };
        let mut timestamp = |stamp: u64| -> Option<u64> {
            seen.push(stamp);
            None
        };
        let mut walker = WalkerV1 {
            resolve: &mut resolve,
            timestamp: &mut timestamp,
            slot: 0,
            check_pairs: true,
            self_object: None,
            item_self_paid: None,
            container: None,
            container_seq: None,
            seq_next: 0,
            membership: false,
            turn_scoped: false,
            announcing: false,
            in_cast_origin_route: false,
        };
        let walked = walker.walk(&mut value, ClassV1::Live, parent);
        walked.map(|()| seen)
    };
    let host = json!({});
    let elks = |rows: Value| walk(json!({ "elks": rows }), "e5a");
    assert_eq!(elks(json!([[host, 9]])).unwrap(), [9]);
    assert_eq!(elks(json!([[host, 9], [host, 7]])).unwrap(), [9, 7]);
    let short = json!([[host]]);
    let long = json!([[host, 9, 7]]);
    let text = json!([[host, "9"]]);
    let flat = json!([host, 9]);
    for wrong in [short, long, text, flat] {
        assert!(
            matches!(
                elks(wrong.clone()),
                Err(ExportErrorV1::Refused {
                    code: RefusalCodeV1::R2,
                    ..
                })
            ),
            "{wrong}"
        );
    }
    // The same name elsewhere is no timestamp list.
    let other = walk(json!({ "color": [2, 9] }), "e5a").unwrap();
    assert!(other.is_empty());
    assert_eq!(
        walk(json!({ "color": [2, 9] }), "creature_upgrade").unwrap(),
        [9]
    );
}

// ---- Played games -----------------------------------------------------------------

/// Rancor gives trample only if it is newer than Dress Down's effect. A second
/// Rancor, cast in the exported game, is newer than both.
#[test]
fn issue1711_dress_down_and_rancor_keep_their_order_in_exports() {
    for me in SEATS {
        for dress_first in [true, false] {
            let hand = ["Llanowar Elves", "Rancor", "Rancor", "Dress Down"];
            let (mut state, lists) = game(me, &hand, &["Island"]);
            let elves = put(&mut state, me, "Llanowar Elves");
            for dress in [dress_first, !dress_first] {
                if dress {
                    cast(&mut state, me, "Dress Down", &[U, C], None);
                } else {
                    cast(&mut state, me, "Rancor", &[G], Some(elves));
                }
            }
            let expected = [("Llanowar Elves", 3, 1, dress_first)];
            assert_eq!(creatures(&state), expected);
            each_export(&state, &lists, |out, viewer, at| {
                let at = format!("{me:?}, Dress Down first {dress_first}, {at}");
                let mut game = imported(out, viewer, &at);
                assert_eq!(creatures(&game), expected, "{at}");
                if viewer != me {
                    // The second Rancor is hidden from them.
                    return;
                }
                let elves = card_id_by_name("Llanowar Elves").unwrap();
                let mut hosts = game.players[me.index()].battlefield.iter().copied();
                let host = hosts.find(|&id| game.objects.get(id).card_def == elves);
                cast(&mut game, me, "Rancor", &[G], host);
                let expected = [("Llanowar Elves", 5, 1, true)];
                assert_eq!(creatures(&game), expected, "{at}");
            });
        }
    }
}

/// One, two or three Elks from Oko, and Rancor on the last one, cast before or
/// after it became an Elk.
#[test]
fn issue1711_elks_and_rancor_keep_their_order_in_exports() {
    const OKO: &str = "Oko, Thief of Crowns";
    for me in SEATS {
        for elks in 1..=3 {
            for rancor_first in [true, false] {
                let mut hand = vec!["Rancor"];
                hand.extend(["Llanowar Elves", OKO].repeat(elks));
                let (mut state, lists) = game(me, &hand, &[]);
                let hosts: Vec<ObjectId> = (0..elks)
                    .map(|_| put(&mut state, me, "Llanowar Elves"))
                    .collect();
                let last = hosts[elks - 1];
                if rancor_first {
                    cast(&mut state, me, "Rancor", &[G], Some(last));
                }
                for host in hosts {
                    // Not cast. Eternal builds keep the mana spent on the last spell
                    // until the next cast. If that spell was one of several Okos,
                    // an export can't tell which one is meant, and refuses.
                    let oko = put(&mut state, me, OKO);
                    act(&mut state, Action::ActivateAbility(oko, 1)).unwrap();
                    act(&mut state, Action::ChooseTarget(Target::Object(host))).unwrap();
                    pass_until_stack_empty(&mut state);
                    let gone = ProposedEvent::zone_change(oko, Zone::Graveyard);
                    propose_and_commit(&mut state, gone);
                }
                if !rancor_first {
                    cast(&mut state, me, "Rancor", &[G], Some(last));
                }
                let mut expected = vec![("Llanowar Elves", 3, 3, false); elks - 1];
                expected.push(("Llanowar Elves", 5, 3, !rancor_first));
                assert_eq!(creatures(&state), expected);
                each_export(&state, &lists, |out, viewer, at| {
                    let at = format!("{me:?}, {elks} Elks, Rancor first {rancor_first}, {at}");
                    let game = imported(out, viewer, &at);
                    assert_eq!(creatures(&game), expected, "{at}");
                });
            }
        }
    }
}

// ---- New fields -------------------------------------------------------------------

/// Fields that hold a timestamp under a name that doesn't say so. The table of
/// the export has to name each of them, and no other. It has its own rule for
/// `added_subtype_v1`.
const TIMESTAMPS: &[&str] = &[
    "C9bStateV1.crewed_after_reconfig",
    "C9bStateV1.karn_after_reconfig",
    "C9bStateV1.robots_after_reconfig",
    "C9cStateV1.breach_haste",
    "C9cStateV1.nissa_emblems",
    "CreatureUpgradeV1.base_stats",
    "CreatureUpgradeV1.color",
    "CreatureUpgradeV1.combat_impulse",
    "CreatureUpgradeV1.creature_types",
    "CreatureUpgradeV1.keyword_grants",
    "CreatureUpgradeV1.keyword_losses",
    "CreatureUpgradeV1.temporary_creature",
    "E5aStateV1.elks",
    "E7aStateV1.dress_downs",
    "E8aStateV1.harbingers",
    "E9aStateV1.moons",
    "ObjectStateV4.added_subtype_v1",
    "ObjectStateV4.temporary_base_pt_v1",
    "P1bStateV1.opalescences",
    "P2cStateV1.life_lands",
    "P3fStateV1.skirges",
    "S1eStateV1.hasty_permanents",
    "S1eStateV1.hasty_spells",
    "S1gStateV1.spirits",
    "StateV1.suppressed",
];

/// Lists under a "timestamp" name. Exports refuse a game with one (#1732).
const REFUSED: &[&str] = &["RainGrantTimestampsV1"];

/// Such a list whose rows get names for the export. Only version 1 refuses it.
const NAMED: &[&str] = &["SagaGrantTimestampsV1"];

/// Numbers that are no timestamps: identifiers, history positions and random
/// seeds.
const OTHER: &[&str] = &[
    "AuroraShieldV1.id",
    "CopSpellV1.cast_history_index",
    "CopSpellV1.entry_history_index",
    "EndedSuppressionV1.history_len",
    "FinalizedCastBindingV1.greatwurm_payment_v1",
    "FinalizedCastBindingV1.omniscience_cast_v1",
    "FinalizedCastBindingV1.sphinx_lore_cast_v1",
    "Fnv1a64.state",
    "HighSocietyHunterStartedV45",
    "JodahCastV1.cast_event_index",
    "NineLivesDelayedReturnV1.created_after_history_len",
    "Pf2bStateV1.next_shield_id",
    "RandomSideboardPolicyV1.seed",
    "ShuffleCommitV1.ordinal_after",
    "SplitMix64.state",
];

/// Reads the source of the card programs and of the game state for struct
/// fields with a `u64`. One whose name says "timestamp" and that holds nothing
/// else is recognized by every export. Any other has to be in a list above.
#[test]
fn issue1711_a_new_saved_number_is_sorted_into_a_list() {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = BTreeSet::new();
    let mut open = vec![source.clone()];
    while let Some(path) = open.pop() {
        let at = path.strip_prefix(&source).unwrap().to_str().unwrap();
        let wanted = ["state", "standard_", "eternal_", "popular_"];
        let wanted = wanted.iter().any(|start| at.starts_with(start));
        if path.is_dir() {
            if wanted || at.is_empty() {
                let entries = std::fs::read_dir(&path).unwrap();
                open.extend(entries.map(|entry| entry.unwrap().path()));
            }
            continue;
        }
        if !wanted || at.contains("test") || !at.ends_with(".rs") {
            continue;
        }
        let mut inside = None;
        for line in std::fs::read_to_string(&path).unwrap().lines() {
            let line = line.trim();
            if line.starts_with("//") || line.starts_with('#') {
                continue;
            }
            let bare = ["pub ", "pub(crate) ", "pub(super) "]
                .iter()
                .find_map(|word| line.strip_prefix(word))
                .unwrap_or(line);
            if let Some(rest) = bare.strip_prefix("struct ") {
                let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_');
                let name = &rest[..end.unwrap_or(rest.len())];
                if rest.contains("u64") {
                    found.insert(name.to_string());
                }
                inside = rest.ends_with('{').then(|| name.to_string());
            } else if bare == "}" {
                inside = None;
            } else if let (Some(name), Some((field, kind))) = (&inside, bare.split_once(": ")) {
                let named = field.contains("timestamp") && ["u64,", "Option<u64>,"].contains(&kind);
                if kind.contains("u64") && !kind.starts_with('&') && !named {
                    found.insert(format!("{name}.{field}"));
                }
            }
        }
    }
    let known: BTreeSet<String> = [TIMESTAMPS, REFUSED, NAMED, OTHER]
        .concat()
        .into_iter()
        .map(String::from)
        .collect();
    let new: Vec<_> = found.difference(&known).collect();
    let gone: Vec<_> = known.difference(&found).collect();
    assert!(
        new.is_empty() && gone.is_empty(),
        "new: {new:?}, gone: {gone:?}. A timestamp belongs into TIMESTAMPS and into the \
         table of the export, any other number into OTHER"
    );
    let names = TIMESTAMPS
        .iter()
        .map(|name| name.split_once('.').unwrap().1);
    let mut names: Vec<&str> = names.filter(|name| *name != "added_subtype_v1").collect();
    let table = crate::infoset_v1::rewrite::TIMESTAMP_FIELDS_V1.iter();
    let mut table: Vec<&str> = table.map(|(_, name, _)| *name).collect();
    names.sort_unstable();
    table.sort_unstable();
    assert_eq!(names, table);
}
