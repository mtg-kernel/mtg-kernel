//! Pauper, Legacy and Vintage catalog: the frozen Pauper prefix, the Standard
//! registry unchanged, then `data/eternal_v1/cards_v1.json`. Snapshot decks
//! whose whole mainboard and companion are Full resolve and play to natural
//! terminals, with both a fixed action preference and seeded random actions.
//! Games run on the Limited schema 5 session, whose policy observation
//! reports shroud on permanents and players and every bound Ward payment, so
//! spells and abilities target Ward permanents freely.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::bo3_match::PlayDrawChoiceV1;
use mtg_kernel::card_def::{
    card_id_by_name, preflight_fully_supported_deck, CardCapability, DeckPreflightError, CARD_DEFS,
    KERNEL_CARDDB_HASH,
};
use mtg_kernel::eternal_bo3_v1::{
    EternalBestOfThreeMatchV1, EternalFormatV1, EternalRegisteredDeckV1,
};
use mtg_kernel::ids::PlayerId;
use mtg_kernel::limited_session_v1::{CustomCardCountV1, CustomDeckV1, LimitedJsonlServerV1};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::thread::available_parallelism;

/// Snapshot archetypes the eternal build plays, by format. A wave that
/// completes a deck adds it here; a regression removes one and fails. A
/// deck's companion is part of the deck the session plays.
const PLAYABLE: [(&str, &str); 138] = [
    ("pauper", "pauper-mono-red-madness"),
    (
        "pauper",
        "pauper-blue-terror-2b4f6710-ccb2-4660-b5f9-ea85c8875ec5",
    ),
    ("pauper", "elves-67156d3a-d400-4269-8400-3a0258a274b3"),
    (
        "pauper",
        "pauper-dimir-faeries-625747e4-1ba6-4401-af7b-5c8033a12c6c",
    ),
    ("pauper", "pauper-grixis-affinity"),
    ("pauper", "pauper-spy-combo"),
    ("pauper", "pauper-mono-red-rally"),
    (
        "pauper",
        "pauper-grixis-control-334e14c5-6fe9-46da-9c9b-799ef8bd1f0f",
    ),
    ("pauper", "pauper-jund-wildfire"),
    (
        "pauper",
        "pauper-dimir-control-1e2279c1-d135-4609-8b99-83f2ab98c424",
    ),
    ("pauper", "pauper-dimir-terror"),
    ("pauper", "pauper-grixis-faeries"),
    ("pauper", "tron-c244ab01-c9e3-400d-8db1-6d717616b7e2"),
    ("pauper", "pauper-esper-affinity"),
    ("pauper", "pauper-esper-ephemerate"),
    (
        "pauper",
        "pauper-mono-blue-faeries-f7d232c7-2c3c-4459-b219-f3e8d9abbec6",
    ),
    ("pauper", "pauper-dimir-affinity"),
    ("pauper", "pauper-mardu-synthesizer"),
    ("pauper", "pauper-4c-affinity"),
    ("pauper", "pauper-azorius-gates"),
    ("pauper", "bogles-df219f8f-1b57-437c-b4d8-dd4a5c7bdd7c"),
    ("pauper", "pauper-white-aggro"),
    ("pauper", "pauper-rakdos-madness"),
    ("pauper", "pauper-boros-moxite"),
    (
        "pauper",
        "pauper-mono-white-aggro-6b67ea64-5bde-42ea-8d1a-93578d3e3f3c",
    ),
    ("pauper", "pauper-snacker-gates"),
    ("pauper", "pauper-boros-synthesizer"),
    ("pauper", "pauper-azorius-faeries"),
    ("pauper", "pauper-ruby-storm"),
    ("pauper", "pauper-golgari-gardens"),
    ("pauper", "pauper-familiars"),
    ("pauper", "pauper-jeskai-ephemerate"),
    ("pauper", "pauper-glintblade"),
    ("pauper", "pauper-izzet-terror"),
    ("pauper", "burn-3854fe58-5ff9-4046-bac9-ae9617c3caf5"),
    ("pauper", "pauper-boros-bully"),
    ("pauper", "pauper-izzet-faeries"),
    (
        "pauper",
        "pauper-4c-synthesizer-f5246896-123e-417c-9560-63c3c542a0da",
    ),
    ("legacy", "legacy-dimir-tempo"),
    ("legacy", "legacy-izzet-delver"),
    ("legacy", "legacy-doomsday"),
    ("legacy", "legacy-sneak-and-show"),
    ("legacy", "legacy-aluren"),
    ("legacy", "legacy-omni-tell"),
    ("legacy", "legacy-temur-delver"),
    ("legacy", "legacy-boros-energy"),
    ("legacy", "legacy-beanstalk-control-non-yorion"),
    (
        "legacy",
        "legacy-azorius-tempo-9bd90024-e52f-4284-821d-f037ed910a44",
    ),
    (
        "legacy",
        "legacy-jeskai-tempo-7f301e99-6af3-4ead-a85a-5ebb92d56c0f",
    ),
    ("legacy", "legacy-esper-control"),
    ("legacy", "legacy-azorius-tempo"),
    ("legacy", "legacy-mystic-forge-combo"),
    ("legacy", "legacy-eldrazi"),
    ("legacy", "legacy-tron"),
    ("legacy", "legacy-sewer-cam-combo"),
    ("legacy", "legacy-rakdos-reanimator"),
    ("legacy", "legacy-the-epic-storm"),
    ("legacy", "legacy-stiflenought"),
    ("legacy", "legacy-mardu-energy"),
    ("legacy", "legacy-affinity-stompy"),
    ("legacy", "legacy-lands"),
    (
        "legacy",
        "legacy-death-and-taxes-yorion-black-white-468d6491-e6a9-46c8-b9fb-da35bfca78fa",
    ),
    ("legacy", "legacy-hogaak-moonshadow"),
    ("legacy", "legacy-jeskai-control"),
    ("legacy", "legacy-beseech-storm"),
    (
        "legacy",
        "legacy-saga-storm-8f40fd61-e011-4e94-8cd2-4e63013604ce",
    ),
    (
        "legacy",
        "legacy-death-and-taxes-yorion-mono-white-d867cd0f-702e-45a2-a765-734174ae83d3",
    ),
    ("legacy", "legacy-reanimator"),
    ("legacy", "legacy-dimir-control"),
    ("legacy", "legacy-azorius-control"),
    ("legacy", "legacy-8-cast"),
    ("legacy", "legacy-selesnya-depths"),
    ("legacy", "legacy-red-stompy"),
    ("legacy", "legacy-led-dredge"),
    ("legacy", "legacy-cephalid-breakfast"),
    ("legacy", "legacy-painter"),
    ("vintage", "vintage-jewel-shops"),
    ("vintage", "vintage-mono-white-initiative"),
    ("vintage", "vintage-esper-lurrus-control"),
    ("vintage", "vintage-dimir-lurrus-control"),
    ("vintage", "vintage-lurrus-po"),
    (
        "vintage",
        "vintage-lurrus-breach-9d1cc5d1-52c8-436c-8711-ee292b96e9d4",
    ),
    ("vintage", "vintage-jeskai-lurrus"),
    ("vintage", "vintage-4c-psychic-frog"),
    ("vintage", "vintage-raker-shops"),
    ("vintage", "vintage-oath-of-druids"),
    ("vintage", "vintage-paradoxical-outcome"),
    ("vintage", "vintage-blue-tinker"),
    ("vintage", "vintage-beseech-storm"),
    ("vintage", "vintage-dredge"),
    ("vintage", "vintage-counter-vine"),
    ("vintage", "vintage-blue-tempo"),
    ("vintage", "vintage-lurrus-drs"),
    ("vintage", "vintage-doomsday"),
    ("vintage", "vintage-rug-control"),
    ("vintage", "vintage-stiflenought"),
    ("vintage", "vintage-sphere-shops"),
    ("vintage", "vintage-sultai-psychic-frog"),
    (
        "pauper",
        "pauper-turbo-fog-fe589501-15e6-4511-b259-e066f9f36c51",
    ),
    ("pauper", "pauper-gruul-ponza"),
    ("pauper", "pauper-gruul-ramp"),
    ("pauper", "pauper-food-gardens"),
    ("pauper", "pauper-4c-pestilence"),
    ("pauper", "pauper-esper-faeries"),
    ("vintage", "vintage-scam"),
    ("vintage", "vintage-grixis-lurrus-control"),
    ("vintage", "vintage-underworld-breach"),
    ("vintage", "vintage-eldrazi"),
    ("vintage", "vintage-red-prison"),
    ("pauper", "pauper-4c-ephemerate"),
    ("legacy", "legacy-naya-initiative"),
    ("legacy", "legacy-mono-black-midrange"),
    ("legacy", "legacy-death-and-taxes-60-card"),
    ("legacy", "legacy-bant-control"),
    ("premodern", "premodern-replenish"),
    ("premodern", "premodern-sligh-rdw"),
    ("premodern", "premodern-terrageddon"),
    ("premodern", "premodern-goblins"),
    ("premodern", "premodern-mono-black-aggro"),
    ("premodern", "premodern-rg-aggro"),
    ("premodern", "premodern-elves"),
    ("premodern", "premodern-stiflenought"),
    ("premodern", "premodern-oath-of-druids"),
    ("premodern", "premodern-landstill-uw-control"),
    ("premodern", "premodern-psychatog"),
    ("premodern", "premodern-grow"),
    ("premodern", "premodern-enchantress"),
    ("premodern", "premodern-white-weenie"),
    ("premodern", "premodern-mono-red-control"),
    ("premodern", "premodern-the-rock"),
    ("premodern", "premodern-mono-black-control"),
    ("premodern", "premodern-bw-control"),
    ("premodern", "premodern-stasis"),
    ("premodern", "premodern-other-control"),
    ("premodern", "premodern-survival"),
    ("premodern", "premodern-madness-threshold"),
    ("premodern", "premodern-reanimator"),
    ("premodern", "premodern-full-english-breakfast"),
];

fn read_json(relative: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(relative);
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn registry_names(relative: &str) -> Vec<String> {
    read_json(relative)["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|card| card["name"].as_str().unwrap().to_owned())
        .collect()
}

pub(crate) fn fully_supported(name: &str) -> bool {
    card_id_by_name(name)
        .is_some_and(|id| CARD_DEFS[id as usize].capability == CardCapability::Full)
}

/// Standard definitions precede the eternal registry. A Standard append
/// shifts every eternal id, which is allowed only before an eternal model
/// trains; change this with the eternal catalog version.
const STANDARD_DEFINITIONS: usize = 254;

pub(crate) struct SnapshotDeck {
    pub(crate) format: String,
    pub(crate) archetype: String,
    /// The mainboard and the companion, as the session takes them.
    pub(crate) deck: CustomDeckV1,
    /// The sideboard rows, the companion among them.
    pub(crate) sideboard: Vec<CustomCardCountV1>,
}

/// Metagame snapshots the catalog plays: mtggoldfish for Pauper, Legacy and
/// Vintage, mtgtop8 for Premodern.
const SNAPSHOTS: [&str; 2] = [
    "data/eternal_v1/meta_snapshot_mtggoldfish_20261026.json",
    "data/eternal_v1/meta_snapshot_mtgtop8_premodern_20261101.json",
];

/// Executable S1 implementations with known missing reachable branches: none.
const PARTIAL_S1: [&str; 0] = [];

/// Vintage Cube implementations with known missing reachable branches: none.
/// Bone Shards became Full with the choice between additional costs (#715),
/// The Mightstone and Weakstone with the Powerstone payments (#726), and
/// Headliner Scarlett, Gandalf, Goblins' Bane and Metamorphosis Fanatic in C7a.
const PARTIAL_CUBE: [&str; 0] = [];

/// The S1 and cube cards above (currently none) are the registry's only
/// Partial definitions; Volrath's Shapeshifter became Full in step B2 (#460).
pub(crate) fn expected_capability(name: &str) -> CardCapability {
    if PARTIAL_S1.contains(&name) || PARTIAL_CUBE.contains(&name) {
        CardCapability::Partial
    } else {
        CardCapability::Full
    }
}

/// One zone's decklist rows.
fn snapshot_rows(rows: &Value) -> Vec<CustomCardCountV1> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|row| CustomCardCountV1 {
            name: row[1].as_str().unwrap().to_owned(),
            count: row[0].as_u64().unwrap() as _,
        })
        .collect()
}

/// Every snapshot deck, in snapshot order.
pub(crate) fn snapshot_decks() -> Vec<SnapshotDeck> {
    let mut decks = Vec::new();
    for snapshot in SNAPSHOTS.map(read_json) {
        for (format, archetypes) in snapshot["formats"].as_object().unwrap() {
            for archetype in archetypes.as_array().unwrap() {
                decks.push(SnapshotDeck {
                    format: format.clone(),
                    archetype: archetype["archetype"].as_str().unwrap().to_owned(),
                    deck: CustomDeckV1 {
                        cards: snapshot_rows(&archetype["mainboard"]),
                        companion: archetype["companion"].as_str().map(str::to_owned),
                    },
                    sideboard: snapshot_rows(&archetype["sideboard"]),
                });
            }
        }
    }
    decks
}

#[test]
#[cfg(feature = "eternal-anonymous-copy-fixtures")]
fn anonymous_metamorph_form_is_distinct_and_never_a_deck_card() {
    let form = card_id_by_name("Nameless Metamorph Copy").unwrap();
    assert_eq!(usize::from(form) + 1, CARD_DEFS.len());
    assert_ne!(KERNEL_CARDDB_HASH, 0x3629_1805_5ae2_4c1d);
    assert!(CARD_DEFS[usize::from(form)].object_name.is_empty());
    assert!(matches!(preflight_fully_supported_deck(&[form]),
        Err(DeckPreflightError::TokenInDeck { card_def, .. }) if card_def == form));
    for sentinel in ["Face-down creature", "Face-down card"] {
        assert_ne!(form, card_id_by_name(sentinel).unwrap());
    }
    assert!(card_id_by_name("Nameless Creature Copy Token").is_none());
}

#[test]
fn eternal_registry_follows_the_pauper_and_standard_ids() {
    let pauper = registry_names("data/cards_v1.json");
    let standard = registry_names("data/standard/magezero_v1/cards_v1.json");
    let eternal = registry_names("data/eternal_v1/cards_v1.json");
    assert_eq!(standard.len(), STANDARD_DEFINITIONS);
    #[cfg(feature = "popular-202612-fixtures")]
    let eternal = {
        let mut names = eternal;
        let index = read_json("data/popular_202612_v1/index.json");
        names.extend(
            index["order"]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value.as_str().unwrap().to_owned()),
        );
        names
    };
    #[cfg(feature = "eternal-anonymous-copy-fixtures")]
    let eternal = {
        let mut names = eternal;
        names.extend(registry_names("data/eternal_v1/anonymous_copy_v1.json"));
        names
    };
    let expected: Vec<&String> = pauper.iter().chain(&standard).chain(&eternal).collect();
    assert_eq!(CARD_DEFS.len(), expected.len());
    for (id, name) in expected.into_iter().enumerate() {
        assert_eq!(CARD_DEFS[id].name, name, "id {id}");
        assert_eq!(
            CARD_DEFS[id].capability,
            expected_capability(name),
            "{name}"
        );
    }
    for name in PARTIAL_S1.into_iter().chain(PARTIAL_CUBE) {
        let id = card_id_by_name(name).unwrap();
        assert!(CARD_DEFS[usize::from(id)].is_executable());
        assert!(matches!(
            preflight_fully_supported_deck(&[id]),
            Err(DeckPreflightError::NotFullySupported {
                index: 0,
                card_def,
                name: rejected,
                capability: CardCapability::Partial,
            }) if card_def == id && rejected == name
        ));
    }
    let volrath = card_id_by_name("Volrath's Shapeshifter").unwrap();
    assert_eq!(
        CARD_DEFS[usize::from(volrath)].capability,
        CardCapability::Full
    );
    assert!(matches!(
        preflight_fully_supported_deck(&[volrath]),
        Err(DeckPreflightError::RequiresOrderedGraveyardOwnerV1 {
            index: 0,
            card_def,
            name: "Volrath's Shapeshifter",
        }) if card_def == volrath
    ));
    println!("eternal catalog hash {KERNEL_CARDDB_HASH:#018x}");
}

#[test]
fn playable_snapshot_decks_match_the_tracked_list() {
    let decks = snapshot_decks();
    let playable: BTreeSet<(String, String)> = decks
        .iter()
        .filter(|deck| {
            deck.deck
                .cards
                .iter()
                .map(|card| card.name.as_str())
                .chain(deck.deck.companion.as_deref())
                .all(fully_supported)
        })
        .map(|deck| (deck.format.clone(), deck.archetype.clone()))
        .collect();
    let expected: BTreeSet<(String, String)> = PLAYABLE
        .iter()
        .map(|(format, archetype)| (format.to_string(), archetype.to_string()))
        .collect();
    assert_eq!(playable, expected);
}

fn rank(action: &Value) -> u8 {
    let s = &action["semantic"];
    match s["action_kind"].as_str().unwrap() {
        "play_land" => 0,
        "cast_spell" => 1,
        "choose_attacker_inclusion" | "choose_blocker_inclusion" if s["include"] == true => 2,
        "choose_combat_damage_range" if s["upper_half"] == false => 3,
        "pass" => 10,
        "activate_mana_ability" | "activate_ability" => 11,
        _ => 5,
    }
}

/// Whether `seat` controls a battlefield permanent named `name` in the
/// decision's public projection.
fn controls_named(decision: &Value, seat: &Value, name: &str) -> bool {
    decision["observation"]["projection"]["battlefield"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|cards| cards.as_array().into_iter().flatten())
        .any(|card| {
            &card["stable"]["controller"] == seat
                && card["stable"]["card_db_id"]
                    .as_u64()
                    .is_some_and(|id| CARD_DEFS[id as usize].name == name)
        })
}

/// The number of lands `seat` controls in the decision's public
/// projection.
fn lands_controlled(decision: &Value, seat: &Value) -> usize {
    decision["observation"]["projection"]["battlefield"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|cards| cards.as_array().into_iter().flatten())
        .filter(|card| {
            &card["stable"]["controller"] == seat
                && card["stable"]["card_db_id"].as_u64().is_some_and(|id| {
                    CARD_DEFS[id as usize]
                        .types
                        .contains(&mtg_kernel::card_def::CardType::Land)
                })
        })
        .count()
}

/// Whether `action` casts a noncreature spell whose printed mana value
/// exceeds the lands its caster controls while an opponent controls
/// Lavinia, Azorius Renegade (wave S1l). A printed mana value counts X as 0,
/// so an announced X only raises it. Split, Adventure, Omen and
/// double-faced cards have other spell forms and are left out.
fn lavinia_prohibits(decision: &Value, action: &Value) -> bool {
    let semantic = &action["semantic"];
    if semantic["action_kind"] != "cast_spell" {
        return false;
    }
    let Some(id) = semantic["source"]["card_db_id"].as_u64() else {
        return false;
    };
    let def = &CARD_DEFS[id as usize];
    let single_form = def.name == def.object_name
        && !def.name.contains(" // ")
        && def.adventure.is_none()
        && def.omen.is_none()
        && def.transform_face.is_none();
    if !single_form
        || def
            .types
            .contains(&mtg_kernel::card_def::CardType::Creature)
    {
        return false;
    }
    let actor = &semantic["actor"];
    let opponent = match actor.as_str() {
        Some("p0") => json!("p1"),
        Some("p1") => json!("p0"),
        _ => return false,
    };
    controls_named(decision, &opponent, "Lavinia, Azorius Renegade")
        && usize::from(def.mana_value) > lands_controlled(decision, actor)
}

/// Whether this action puts a companion into its owner's hand.
fn is_companion_action(action: &Value) -> bool {
    let s = &action["semantic"];
    s["action_kind"] == "activate_ability"
        && s["source"]["zone"] == serde_json::to_value(mtg_kernel::state::Zone::Exile).unwrap()
        && s["source"]["card_db_id"].as_u64().is_some_and(|id| {
            matches!(
                CARD_DEFS[id as usize].name,
                "Lurrus of the Dream-Den"
                    | "Yorion, Sky Nomad"
                    | "Lutri, the Spellchaser"
                    | "Zirda, the Dawnwaker"
            )
        })
}

/// Counts the decision's reported Ward payments (pending and queued) by
/// cost kind: generic mana, then life.
fn count_ward_payments(decision: &Value, counts: &mut [usize; 2]) {
    let payments = &decision["observation"]["projection"]["ward_payments"];
    let pending = payments.get("pending").into_iter();
    let queued = payments["queued"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|queued| &queued["payment"]);
    for payment in pending.chain(queued) {
        match payment["cost"]["kind"].as_str() {
            Some("generic") => counts[0] += 1,
            Some("life") => counts[1] += 1,
            other => panic!("unexpected Ward cost {other:?}: {payment}"),
        }
    }
}

/// Whether any public stack item is controlled by `seat`.
fn controls_stack_item(value: &Value, seat: &Value) -> bool {
    match value {
        Value::Object(map) => {
            map.get("stack")
                .and_then(Value::as_array)
                .is_some_and(|items| items.iter().any(|item| &item["controller"] == seat))
                || map.values().any(|child| controls_stack_item(child, seat))
        }
        Value::Array(items) => items.iter().any(|child| controls_stack_item(child, seat)),
        _ => false,
    }
}

/// How many items on the public stack `seat` controls.
fn stack_items_controlled(value: &Value, seat: &Value) -> usize {
    match value {
        Value::Object(map) => match map.get("stack").and_then(Value::as_array) {
            Some(items) => items
                .iter()
                .filter(|item| &item["controller"] == seat)
                .count(),
            None => map
                .values()
                .map(|child| stack_items_controlled(child, seat))
                .max()
                .unwrap_or(0),
        },
        Value::Array(items) => items
            .iter()
            .map(|child| stack_items_controlled(child, seat))
            .max()
            .unwrap_or(0),
        _ => 0,
    }
}

/// Whether `action` answers an attacker scan step with `include`.
fn is_attacker_inclusion(action: &Value, include: bool) -> bool {
    action["semantic"]["action_kind"] == "choose_attacker_inclusion"
        && action["semantic"]["include"] == include
}

/// Whether the player `actor` attacks controls an Archon of Absolution on
/// the public battlefield (wave S1j).
fn archon_taxes(decision: &Value, actor: &Value) -> bool {
    let defender = match actor.as_str() {
        Some("p0") => 1,
        Some("p1") => 0,
        _ => return false,
    };
    decision["observation"]["projection"]["battlefield"][defender]
        .as_array()
        .is_some_and(|cards| {
            cards
                .iter()
                .any(|card| card["card_name"] == "Archon of Absolution")
        })
}

/// Adds each overloaded spell on the decision's public stack, by its
/// source's arena id and zone change count. An overload card's overload form
/// is cast with the Omen method, the paid alternative form of the card.
fn collect_overloaded_spells(decision: &Value, spells: &mut BTreeSet<(u64, u64)>) {
    let stack = decision["observation"]["projection"]["stack"].as_array();
    for item in stack.into_iter().flatten() {
        let source = &item["source"];
        let overload = source["card_db_id"].as_u64().is_some_and(|id| {
            matches!(CARD_DEFS[id as usize].name, "Vandalblast" | "Electrickery")
        });
        if let (true, Some("omen"), Some(arena), Some(changes)) = (
            overload,
            item["cast_method"].as_str(),
            source["arena_id"].as_u64(),
            source["zone_change_count"].as_u64(),
        ) {
            spells.insert((arena, changes));
        }
    }
}

/// The names the decision's schema 5 observation lists for battlefield
/// Meddling Mages (wave S1k).
fn observed_mage_names(decision: &Value) -> BTreeSet<&str> {
    decision["observation"]["projection"]["meddling_mage_names"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| row["name"].as_str().unwrap())
        .collect()
}

/// The card's only spell name: none for split, Adventure, Omen and
/// double-faced cards and cards with an alternative cost (a face-down
/// morph or disguise spell has no name), which have other spell forms.
fn single_spell_name(card_db_id: u64) -> Option<&'static str> {
    let def = &CARD_DEFS[card_db_id as usize];
    (def.name == def.object_name
        && !def.name.contains(" // ")
        && def.adventure.is_none()
        && def.omen.is_none()
        && def.transform_face.is_none()
        && def.alt_cost.is_none())
    .then_some(def.name)
}

/// A ranked seat's Meddling Mage name option (wave S1k): the first nonland
/// card of its opponent's list with a single spell name, its letter and then
/// its name. `None` when the decision isn't a Mage name menu or the menu
/// doesn't offer that option.
fn informed_mage_option<'a>(actions: &[&'a Value], decks: &[CustomDeckV1; 2]) -> Option<&'a Value> {
    let semantic = &actions.first()?["semantic"];
    if semantic["action_kind"] != "choose_meddling_mage_name_v1" {
        return None;
    }
    let opponent = usize::from(semantic["actor"] == "p0");
    let target = decks[opponent].cards.iter().find_map(|row| {
        let id = card_id_by_name(&row.name)?;
        if CARD_DEFS[usize::from(id)]
            .types
            .contains(&mtg_kernel::card_def::CardType::Land)
        {
            return None;
        }
        single_spell_name(u64::from(id))
    })?;
    let text = if semantic["group"].is_null() {
        target.chars().next()?.to_ascii_uppercase().to_string()
    } else {
        target.to_owned()
    };
    actions
        .iter()
        .copied()
        .find(|action| action["semantic"]["option_text"] == text.as_str())
}

/// A ranked seat's answer to a Triumph of Saint Katherine miracle choice
/// (wave S1l): it reveals the drawn Triumph, then casts it as the miracle
/// trigger resolves. Both are two-option choices whose source is the card in
/// its hand, so the first one for a hand incarnation reveals it (option 1)
/// and the next one casts it (option 0). `None` for any other decision, so
/// other miracle cards stay hidden, as `rank` keeps them.
fn informed_miracle_option<'a>(
    actions: &[&'a Value],
    revealed: &mut BTreeSet<(u64, u64)>,
) -> Option<&'a Value> {
    let semantic = &actions.first()?["semantic"];
    let source = &semantic["source"];
    let triumph = source["card_db_id"]
        .as_u64()
        .is_some_and(|id| CARD_DEFS[id as usize].name == "Triumph of Saint Katherine");
    if semantic["action_kind"] != "choose_effect_option"
        || semantic["option_count"] != 2
        || source["zone"] != "Hand"
        || !triumph
    {
        return None;
    }
    let incarnation = (
        source["arena_id"].as_u64()?,
        source["zone_change_count"].as_u64()?,
    );
    let option = u64::from(revealed.insert(incarnation));
    actions
        .iter()
        .copied()
        .find(|action| action["semantic"]["option_index"] == option)
}

/// Fiery Confluence's mode indices with a "Destroy target artifact": the
/// multisets of its three modes that hold the third one.
pub(crate) const FIERY_CONFLUENCE_DESTROY_MODES: [u64; 6] = [2, 4, 5, 7, 8, 9];

/// The charge counters on the battlefield card that `source` names in the
/// decision's public projection.
fn public_charge_counters(decision: &Value, source: &Value) -> i64 {
    decision["observation"]["projection"]["battlefield"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|cards| cards.as_array().into_iter().flatten())
        .find(|card| card["stable"]["arena_id"] == source["arena_id"])
        .and_then(|card| card["counters"]["charge"].as_i64())
        .unwrap_or(0)
}

/// A ranked seat's use of the wave S1m cards, which `rank` never reaches: it
/// stations an Extinguisher Battleship while it has fewer than five charge
/// counters (`rank` never activates an ability), and it chooses Fiery
/// Confluence's first offered mode with a "Destroy target artifact" (`rank`
/// takes the first mode, 1 damage to each creature three times). `None` for
/// any other decision.
fn informed_s1m_option<'a>(actions: &[&'a Value], decision: &Value) -> Option<&'a Value> {
    actions.iter().copied().find(|action| {
        let semantic = &action["semantic"];
        let source = semantic["source"]["card_db_id"]
            .as_u64()
            .map(|id| CARD_DEFS[id as usize].name);
        match semantic["action_kind"].as_str() {
            Some("activate_ability") => {
                source == Some("Extinguisher Battleship")
                    && public_charge_counters(decision, &semantic["source"]) < 5
            }
            Some("choose_spell_mode") => {
                source == Some("Fiery Confluence")
                    && semantic["mode_index"]
                        .as_u64()
                        .is_some_and(|mode| FIERY_CONFLUENCE_DESTROY_MODES.contains(&mode))
            }
            _ => false,
        }
    })
}

/// How a test game picks among legal actions. `Ranked` casts and attacks
/// but activates no ability other than an Extinguisher Battleship's station;
/// `Random` reaches activations, so lands, mana rocks and activated abilities
/// run too.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Policy {
    Ranked,
    Random(u64),
}

pub(crate) fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Games that play at one time through `in_parallel` in this test process,
/// across every test that calls it: `MTG_ETERNAL_TEST_THREADS` when it is
/// set (1 plays every game in order on its test's own thread), otherwise the
/// machine's available parallelism, at most 8. A test that plays one game
/// directly (`play`, `play_observed`, `play_match`) holds no permit and is
/// bounded only by libtest's `--test-threads`, so the games playing at one
/// time are at most this count plus the test threads. Either way the count is
/// no more than the cores a self-hosted CI job was given (a count in
/// `MTG_CI_JOB_CORES`, or the core list of a host_slots claim in
/// `HOST_SLOTS_CORES`) when either is set.
pub(crate) fn game_threads() -> usize {
    let mut threads = match std::env::var("MTG_ETERNAL_TEST_THREADS") {
        Ok(value) => value
            .parse::<usize>()
            .ok()
            .filter(|&threads| threads >= 1)
            .unwrap_or_else(|| panic!("MTG_ETERNAL_TEST_THREADS: {value:?}")),
        Err(_) => available_parallelism().map_or(1, usize::from).min(8),
    };
    if let Ok(value) = std::env::var("MTG_CI_JOB_CORES") {
        if let Ok(cores) = value.trim().parse::<usize>() {
            threads = threads.min(cores.max(1));
        }
    }
    if let Ok(value) = std::env::var("HOST_SLOTS_CORES") {
        if let Some(cores) = listed_cores(&value) {
            threads = threads.min(cores);
        }
    }
    threads
}

/// The number of cores in a list such as `0-3,8`, or `None` if the text is
/// not such a list.
fn listed_cores(list: &str) -> Option<usize> {
    let mut count = 0;
    for part in list.split(',') {
        let part = part.trim();
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        let first: usize = first.parse().ok()?;
        let last: usize = last.parse().ok()?;
        count += first.abs_diff(last) + 1;
    }
    Some(count)
}

#[test]
fn core_lists_count_their_cores() {
    assert_eq!(listed_cores("0-3,8"), Some(5));
    assert_eq!(listed_cores("11-10"), Some(2));
    assert_eq!(listed_cores("5"), Some(1));
    assert_eq!(listed_cores(""), None);
    assert_eq!(listed_cores("0-x"), None);
}

/// `game_threads()`, read once per process.
fn game_capacity() -> usize {
    static CAPACITY: OnceLock<usize> = OnceLock::new();
    *CAPACITY.get_or_init(game_threads)
}

static BUSY_GAMES: Mutex<usize> = Mutex::new(0);
static GAME_FINISHED: Condvar = Condvar::new();

/// One of the process's `game_capacity()` places to play a game, held while
/// the game plays and given back when it ends, by a panic too.
struct GamePermit;

impl GamePermit {
    fn acquire() -> Self {
        let mut busy = BUSY_GAMES.lock().unwrap_or_else(PoisonError::into_inner);
        while *busy >= game_capacity() {
            busy = GAME_FINISHED
                .wait(busy)
                .unwrap_or_else(PoisonError::into_inner);
        }
        *busy += 1;
        GamePermit
    }
}

impl Drop for GamePermit {
    fn drop(&mut self) {
        *BUSY_GAMES.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        GAME_FINISHED.notify_one();
    }
}

/// Runs `run` on every item and returns the results in item order, so a
/// test reads them exactly as its sequential loop produced them. Up to
/// `game_capacity()` scoped worker threads each take the next unstarted
/// item, and every item holds a `GamePermit` while it runs, so at most
/// `game_capacity()` games played through `in_parallel` play at once in the
/// whole process, however many tests libtest runs side by side. A test that
/// plays one game directly holds no permit and is bounded by libtest's
/// `--test-threads`, so the games playing at one time are at most the permit
/// count plus the test threads. A panic is caught per item, and once
/// every item has run the panic of the first failing item is raised again,
/// as the loop would have raised it first. With one thread the items run in
/// order on the calling thread.
///
/// This is safe for the games these tests play: each game owns all of its
/// state (its session, engine and seeded random choices); the library has
/// no `static mut` and no global random source, its `OnceLock` statics
/// cache fixed values, and its thread-locals are call frames restored on
/// exit, memos of values it would compute anyway, or test and profiling
/// counters, so a game's result does not depend on the thread that plays
/// it; no game path sets an environment variable; and libtest already runs
/// this suite's other tests on parallel threads in the same process. To
/// check it, run the best-of-three and catalog modules with
/// `--nocapture` once with `MTG_ETERNAL_TEST_THREADS=1` and once without:
/// their per-game lines, transcript hashes included, are the same.
pub(crate) fn in_parallel<T: Sync, R: Send>(items: &[T], run: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = game_capacity().min(items.len());
    if threads <= 1 {
        return items
            .iter()
            .map(|item| {
                let _permit = GamePermit::acquire();
                run(item)
            })
            .collect();
    }
    let next = AtomicUsize::new(0);
    let finished: Vec<(usize, std::thread::Result<R>)> = std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for _ in 0..threads {
            workers.push(scope.spawn(|| {
                let mut done = Vec::new();
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(index) else {
                        return done;
                    };
                    let _permit = GamePermit::acquire();
                    done.push((index, catch_unwind(AssertUnwindSafe(|| run(item)))));
                }
            }));
        }
        let mut finished = Vec::new();
        for worker in workers {
            finished.extend(worker.join().expect("worker panicked"));
        }
        finished
    });
    let mut results: Vec<Option<std::thread::Result<R>>> = items.iter().map(|_| None).collect();
    for (index, result) in finished {
        results[index] = Some(result);
    }
    results
        .into_iter()
        .map(|result| match result.expect("every item ran") {
            Ok(value) => value,
            Err(panic) => resume_unwind(panic),
        })
        .collect()
}

#[test]
fn in_parallel_keeps_item_order_and_the_process_game_limit() {
    let active = AtomicUsize::new(0);
    let most = AtomicUsize::new(0);
    let play = |item: &usize| {
        let now = active.fetch_add(1, Ordering::SeqCst) + 1;
        most.fetch_max(now, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(20));
        active.fetch_sub(1, Ordering::SeqCst);
        *item * 2
    };
    let items: Vec<usize> = (0..24).collect();
    // Two tests at once share the one limit on the games played through
    // `in_parallel`. A game played directly holds no permit, so this does
    // not bound those.
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| in_parallel(&items, play));
        let second = scope.spawn(|| in_parallel(&items, play));
        (first.join().unwrap(), second.join().unwrap())
    });
    let doubled: Vec<usize> = items.iter().map(|item| item * 2).collect();
    assert_eq!(first, doubled);
    assert_eq!(second, doubled);
    assert!(most.load(Ordering::SeqCst) <= game_capacity());
}

pub(crate) struct Game {
    pub(crate) transcript_sha256: String,
    pub(crate) action_counts: BTreeMap<String, usize>,
    pub(crate) casts_by_seat: [usize; 2],
    pub(crate) companion_actions: usize,
    /// The winning seat, or `None` for a drawn game.
    pub(crate) winner: Option<usize>,
    /// Spells cast per seat, by card definition id.
    pub(crate) cast_cards: [BTreeMap<u16, usize>; 2],
    /// Spell mode choices, by card definition id and chosen mode index.
    pub(crate) spell_modes: BTreeMap<(u16, u64), usize>,
    /// Replies carrying the chooser's Surgical Extraction and Extirpate
    /// search looks.
    pub(crate) search_looks: [usize; 2],
    /// Overloaded spells seen on the public stack, each counted once.
    pub(crate) overloaded_spells: usize,
    /// Attacker scan answers that include a creature while the defending
    /// player controls an Archon of Absolution (wave S1j), each part of a
    /// declaration whose cost is paid.
    pub(crate) taxed_inclusions: usize,
    /// Attacker scan steps that offer only to leave the creature out while
    /// an Archon of Absolution taxes its attack.
    pub(crate) unpaid_exclusions: usize,
    /// Circle of Protection source choices answered from the action list
    /// (waves S1d and P3g).
    pub(crate) circle_choices: usize,
    /// Meddling Mage name options chosen from the action list (wave S1k):
    /// first-letter groups, then names.
    pub(crate) mage_choices: [usize; 2],
    /// Decisions whose observation lists a Meddling Mage name while the
    /// acting player holds a card with that single spell name, which no
    /// action casts.
    pub(crate) mage_held_names: usize,
    /// Decisions taken while an Escape cast is staged, whose observation
    /// carries its `staged_escape` record.
    pub(crate) staged_escape_decisions: usize,
    /// Decisions whose observation reports a Ward payment, by cost kind:
    /// generic mana, then life.
    pub(crate) ward_payments: [usize; 2],
}

/// Plays one game to a natural terminal and returns its transcript hash,
/// chosen action kinds, spells cast per seat and winner.
pub(crate) fn play(decks: [CustomDeckV1; 2], seed: u64, policy: Policy) -> Game {
    play_with_outside(decks, None, seed, policy)
}

/// `play` with each seat's cards outside the game, when given.
pub(crate) fn play_with_outside(
    decks: [CustomDeckV1; 2],
    outside_the_game: Option<[Vec<CustomCardCountV1>; 2]>,
    seed: u64,
    policy: Policy,
) -> Game {
    play_observed(decks, outside_the_game, seed, policy, &mut |_, _| {})
}

/// `play_with_outside` that shows `observe` each decision and the action
/// chosen for it, so a wave's test can count its own events.
pub(crate) fn play_observed(
    decks: [CustomDeckV1; 2],
    outside_the_game: Option<[Vec<CustomCardCountV1>; 2]>,
    seed: u64,
    policy: Policy,
    observe: &mut dyn FnMut(&Value, &Value),
) -> Game {
    const MAX_STEPS: usize = 131_072;
    let mut server = LimitedJsonlServerV1::new_with_public_shroud_v1();
    let mut reset = json!({"schema_version":5,"request_type":"reset","request_id":"reset",
        "decks":decks,"episode_id":seed,"env_seed":seed,
        "max_physical_decisions":65536,"max_policy_steps":MAX_STEPS});
    if let Some(outside) = outside_the_game {
        reset["outside_the_game"] = json!(outside);
    }
    let mut request = reset.to_string();
    let mut transcript = Sha256::new();
    let mut action_counts = BTreeMap::new();
    let mut casts_by_seat = [0; 2];
    let mut cast_cards: [BTreeMap<u16, usize>; 2] = Default::default();
    let mut spell_modes = BTreeMap::new();
    let mut search_looks = [0; 2];
    let mut overloaded_spells = BTreeSet::new();
    let (mut taxed_inclusions, mut unpaid_exclusions) = (0, 0);
    let mut circle_choices = 0;
    let (mut mage_choices, mut mage_held_names) = ([0; 2], 0);
    let mut staged_escape_decisions = 0;
    let mut ward_payments = [0; 2];
    let mut miracle_reveals = BTreeSet::new();
    let mut companion_actions = 0;
    // The last chosen actions, reported if a game fails closed.
    let mut recent: Vec<String> = Vec::new();
    let mut random_state = match policy {
        Policy::Random(state) => state,
        Policy::Ranked => 0,
    };
    // A game that loops without ending fails here with its last actions
    // instead of running until the CI job times out.
    let started = std::time::Instant::now();
    for index in 0..MAX_STEPS {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(600),
            "seed={seed} random={} step={index}: game still running after 600 s\nlast actions:\n{}",
            matches!(policy, Policy::Random(_)),
            recent.join("\n")
        );
        let raw = server.handle_line(&request);
        transcript.update(request.as_bytes());
        transcript.update(b"\n");
        transcript.update(raw.as_bytes());
        transcript.update(b"\n");
        let reply: Value = serde_json::from_str(&raw).unwrap();
        assert_ne!(
            reply["response_type"], "error",
            "seed={seed} step={index}: {reply}"
        );
        for (count, look) in search_looks
            .iter_mut()
            .zip(["surgical_search_look_v1", "extirpate_search_look_v1"])
        {
            *count += usize::from(!reply[look].is_null());
        }
        if reply["response_type"] == "terminal" {
            assert_eq!(
                reply["terminal"]["terminal_code"],
                "natural_game_over",
                "seed={seed}: {reply}
last actions:
{}",
                recent.join(
                    "
"
                )
            );
            let winner = match reply["terminal"]["winner"].as_str() {
                Some("p0") => Some(0),
                Some("p1") => Some(1),
                None => None,
                Some(other) => panic!("seed={seed}: unexpected winner {other:?}"),
            };
            return Game {
                transcript_sha256: format!("{:x}", transcript.finalize()),
                action_counts,
                casts_by_seat,
                companion_actions,
                winner,
                cast_cards,
                spell_modes,
                search_looks,
                overloaded_spells: overloaded_spells.len(),
                taxed_inclusions,
                unpaid_exclusions,
                circle_choices,
                mage_choices,
                mage_held_names,
                staged_escape_decisions,
                ward_payments,
            };
        }
        let decision = &reply["decision"];
        collect_overloaded_spells(decision, &mut overloaded_spells);
        // The schema 5 record is an object while an Escape cast is staged
        // and otherwise absent from the reply bytes, never null.
        let staged = decision["observation"]["projection"]["staged_escape"].is_object();
        assert_eq!(
            raw.contains("\"staged_escape\""),
            staged,
            "seed={seed}: {raw}"
        );
        staged_escape_decisions += usize::from(staged);
        count_ward_payments(decision, &mut ward_payments);
        // No noncreature spell over the caster's lands is offered while an
        // opponent controls Lavinia, Azorius Renegade (wave S1l).
        for action in decision["legal_actions"].as_array().unwrap() {
            assert!(
                !lavinia_prohibits(decision, action),
                "seed={seed} step={index}: Lavinia prohibits the cast {action}"
            );
        }
        // A spell whose only name a Mage chose is never offered (wave S1k).
        let mage_names = observed_mage_names(decision);
        if !mage_names.is_empty() {
            for action in decision["legal_actions"].as_array().unwrap() {
                let named = action["semantic"]["action_kind"] == "cast_spell"
                    && action["semantic"]["source"]["card_db_id"]
                        .as_u64()
                        .and_then(single_spell_name)
                        .is_some_and(|name| mage_names.contains(name));
                assert!(
                    !named,
                    "seed={seed} step={index}: a Mage named the cast {action}"
                );
            }
            mage_held_names += usize::from(
                decision["observation"]["own_hand"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|card| card["stable"]["card_db_id"].as_u64())
                    .filter_map(single_spell_name)
                    .any(|name| mage_names.contains(name)),
            );
        }
        // The public session follows every action: schema 5 reports shroud,
        // the turn schedule once an extra turn is scheduled, Ward payments
        // and a staged Escape cast.
        let actions: Vec<&Value> = decision["legal_actions"]
            .as_array()
            .unwrap()
            .iter()
            .collect();
        if let [only] = actions[..] {
            if is_attacker_inclusion(only, false)
                && archon_taxes(decision, &only["semantic"]["actor"])
            {
                unpaid_exclusions += 1;
            }
        }
        let action = match policy {
            // A ranked seat passes while its own spell or ability is on the
            // stack, so free recasts (Acererak under Aluren) cannot pile up
            // above a trigger forever.
            Policy::Ranked => match actions
                .iter()
                .find(|a| a["semantic"]["action_kind"] == "pass")
            {
                Some(pass) if controls_stack_item(decision, &pass["semantic"]["actor"]) => *pass,
                _ => informed_mage_option(&actions, &decks)
                    .or_else(|| informed_miracle_option(&actions, &mut miracle_reveals))
                    .or_else(|| informed_s1m_option(&actions, decision))
                    .unwrap_or_else(|| *actions.iter().min_by_key(|a| rank(a)).unwrap()),
            },
            // A random seat starts no new spell or ability while it controls
            // two stack items, so a free ability (Nomads en-Kor's) cannot
            // pile up faster than the stack resolves.
            Policy::Random(_) => {
                let open: Vec<&Value> = actions
                    .iter()
                    .copied()
                    .filter(|action| {
                        !matches!(
                            action["semantic"]["action_kind"].as_str(),
                            Some("cast_spell" | "activate_ability")
                        ) || stack_items_controlled(decision, &action["semantic"]["actor"]) < 2
                    })
                    .collect();
                let actions = if open.is_empty() { &actions } else { &open };
                actions[(splitmix64(&mut random_state) % actions.len() as u64) as usize]
            }
        };
        observe(decision, action);
        if is_companion_action(action) {
            companion_actions += 1;
        }
        if is_attacker_inclusion(action, true)
            && archon_taxes(decision, &action["semantic"]["actor"])
        {
            taxed_inclusions += 1;
        }
        recent.push(action["semantic"].to_string());
        if recent.len() > 8 {
            recent.remove(0);
        }
        if action["semantic"]["action_kind"] == "cast_spell" {
            let actor: mtg_kernel::rl::PlayerSeatV1 =
                serde_json::from_value(action["semantic"]["actor"].clone()).unwrap();
            let seat = matches!(actor, mtg_kernel::rl::PlayerSeatV1::P1) as usize;
            casts_by_seat[seat] += 1;
            if let Some(id) = action["semantic"]["source"]["card_db_id"].as_u64() {
                *cast_cards[seat].entry(id as u16).or_default() += 1;
            }
        }
        if action["semantic"]["action_kind"] == "choose_effect_option"
            && action["semantic"]["source"]["card_db_id"]
                .as_u64()
                .is_some_and(|id| {
                    CARD_DEFS[id as usize]
                        .name
                        .starts_with("Circle of Protection")
                })
        {
            circle_choices += 1;
        }
        if action["semantic"]["action_kind"] == "choose_meddling_mage_name_v1" {
            mage_choices[usize::from(!action["semantic"]["group"].is_null())] += 1;
        }
        if action["semantic"]["action_kind"] == "choose_spell_mode" {
            if let (Some(source), Some(mode)) = (
                action["semantic"]["source"]["card_db_id"].as_u64(),
                action["semantic"]["mode_index"].as_u64(),
            ) {
                *spell_modes.entry((source as u16, mode)).or_default() += 1;
            }
        }
        *action_counts
            .entry(
                action["semantic"]["action_kind"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            )
            .or_default() += 1;
        request =
            json!({"schema_version":5,"request_type":"step","request_id":format!("step-{index}"),
            "episode_id":decision["episode_id"],"expected_step":decision["step"],
            "selected_index":action["selected_index"],"selected_action_id":action["stable_id"]})
            .to_string();
    }
    panic!("seed {seed} did not reach a natural terminal");
}

#[test]
fn premodern_elves_snapshot_finishes_and_replays_in_both_seats() {
    let decks = snapshot_decks();
    let lookup = |archetype| {
        decks
            .iter()
            .find(|deck| deck.format == "premodern" && deck.archetype == archetype)
            .unwrap_or_else(|| panic!("missing Premodern snapshot {archetype}"))
            .deck
            .clone()
    };
    let elves = lookup("premodern-elves");
    let goblins = lookup("premodern-goblins");
    let (ids, companion) = elves.resolve_with_companion().unwrap();
    assert_eq!(ids.len(), 60);
    assert!(companion.is_none());
    preflight_fully_supported_deck(&ids).unwrap();
    for printing in ["Birchlore Rangers", "Thornscape Battlemage"] {
        let id = card_id_by_name(printing).unwrap();
        assert_eq!(ids.iter().filter(|&&card| card == id).count(), 1);
    }

    for elves_seat in [0, 1] {
        let decks = if elves_seat == 0 {
            [elves.clone(), goblins.clone()]
        } else {
            [goblins.clone(), elves.clone()]
        };
        let seed = 0x454c_5645_5300 + elves_seat as u64;
        let game = play(decks.clone(), seed, Policy::Ranked);
        let replay = play(decks, seed, Policy::Ranked);
        assert!(
            game.casts_by_seat[elves_seat] > 0,
            "Elves must cast a spell"
        );
        assert_eq!(game.transcript_sha256, replay.transcript_sha256);
    }
}

fn requires_ordered_graveyard(deck: &SnapshotDeck) -> bool {
    let (ids, _) = deck.deck.resolve_with_companion().unwrap();
    matches!(
        preflight_fully_supported_deck(&ids),
        Err(DeckPreflightError::RequiresOrderedGraveyardOwnerV1 { .. })
    )
}

fn expand_rows(rows: &[CustomCardCountV1]) -> Vec<u16> {
    rows.iter()
        .flat_map(|row| {
            let id = card_id_by_name(&row.name)
                .unwrap_or_else(|| panic!("{} is in the eternal registry", row.name));
            std::iter::repeat_n(id, row.count as usize)
        })
        .collect()
}

fn register_for_ordered_game_one(deck: &SnapshotDeck) -> EternalRegisteredDeckV1 {
    let format = EternalFormatV1::from_snapshot_key(&deck.format).unwrap();
    let mainboard = expand_rows(&deck.deck.cards);
    let sideboard = expand_rows(&deck.sideboard);
    let companion = deck
        .deck
        .companion
        .as_deref()
        .map(|name| card_id_by_name(name).unwrap());
    EternalRegisteredDeckV1::new_with_ordered_graveyard_v1(
        format,
        deck.archetype.clone(),
        mainboard,
        sideboard,
        companion,
    )
    .unwrap_or_else(|error| panic!("{}: {error}", deck.archetype))
}

fn play_ordered_game_one(
    first: &SnapshotDeck,
    second: &SnapshotDeck,
    seed: u64,
    policy: Policy,
) -> crate::eternal_bo3_v1::ordered::OrderedGame {
    let pair = [
        register_for_ordered_game_one(first),
        register_for_ordered_game_one(second),
    ];
    let configs = [
        pair[0].registered_configuration().clone(),
        pair[1].registered_configuration().clone(),
    ];
    let mut bo3 = EternalBestOfThreeMatchV1::new_v1(pair, PlayerId::P0).unwrap();
    let (_, owner) = bo3
        .start_game_with_ordered_graveyard_v1(PlayerId::P0, PlayDrawChoiceV1::Play, configs, seed)
        .unwrap();
    crate::eternal_bo3_v1::ordered::play(owner, seed, policy)
}

#[test]
fn playable_snapshot_decks_finish_and_replay_through_public_sessions() {
    let decks: Vec<SnapshotDeck> = snapshot_decks()
        .into_iter()
        .filter(|deck| PLAYABLE.contains(&(deck.format.as_str(), deck.archetype.as_str())))
        .collect();
    assert_eq!(decks.len(), PLAYABLE.len());
    let mut ordered_decks = 0usize;
    for deck in &decks {
        let (ids, companion) = deck
            .deck
            .resolve_with_companion()
            .unwrap_or_else(|error| panic!("{}: {error}", deck.archetype));
        if matches!(
            preflight_fully_supported_deck(&ids),
            Err(DeckPreflightError::RequiresOrderedGraveyardOwnerV1 { .. })
        ) {
            ordered_decks += 1;
        } else {
            preflight_fully_supported_deck(&ids)
                .unwrap_or_else(|error| panic!("{}: {error:?}", deck.archetype));
        }
        assert_eq!(companion.is_some(), deck.deck.companion.is_some());
    }
    assert!(
        ordered_decks > 0,
        "expected at least one PLAYABLE Shapeshifter deck"
    );
    // Each deck plays the next one, so every deck takes both seats, once
    // with ranked actions and once with seeded random actions.
    let mut random_activations = 0;
    let mut companion_actions = 0;
    let mut staged_escape_decisions = 0;
    let mut ward_payments = [0; 2];
    // Every deck casts a spell in its two ranked games (one per seat); a
    // single shuffle can leave one seat without a castable spell.
    let mut ranked_casts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut failures: Vec<String> = Vec::new();
    let mut games = Vec::new();
    for index in 0..decks.len() {
        let (first, second) = (&decks[index], &decks[(index + 1) % decks.len()]);
        let seed = 0x4554_4552_0000 + index as u64;
        for policy in [Policy::Ranked, Policy::Random(seed)] {
            games.push((first, second, seed, policy));
        }
    }
    // Every pairing runs even after one fails, so a single run reports all
    // failing games (each panic message is printed). The games run on worker
    // threads (`in_parallel`); everything below takes their results in this
    // loop's order.
    let outcomes = in_parallel(&games, |&(first, second, seed, policy)| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if requires_ordered_graveyard(first) || requires_ordered_graveyard(second) {
                let game = play_ordered_game_one(first, second, seed, policy);
                let replay = play_ordered_game_one(first, second, seed, policy);
                assert_eq!(
                    game.transcript_sha256, replay.transcript_sha256,
                    "{} / {}",
                    first.archetype, second.archetype
                );
                assert_eq!(
                    game.state_hash, replay.state_hash,
                    "{} / {}",
                    first.archetype, second.archetype
                );
                assert_eq!(
                    game.winner, replay.winner,
                    "{} / {}",
                    first.archetype, second.archetype
                );
                let casts_by_seat = [0, 1].map(|seat| game.cast_cards[seat].values().sum());
                return Game {
                    transcript_sha256: game.transcript_sha256,
                    action_counts: game.action_counts,
                    casts_by_seat,
                    companion_actions: 0,
                    winner: game.winner,
                    cast_cards: game.cast_cards,
                    spell_modes: BTreeMap::new(),
                    search_looks: [0; 2],
                    overloaded_spells: 0,
                    taxed_inclusions: 0,
                    unpaid_exclusions: 0,
                    circle_choices: 0,
                    mage_choices: [0; 2],
                    mage_held_names: 0,
                    // The ordered-graveyard session is not the schema 5
                    // contract and reports no Ward payments or staged
                    // Escape casts.
                    staged_escape_decisions: 0,
                    ward_payments: [0; 2],
                };
            }
            let pair = [first.deck.clone(), second.deck.clone()];
            let game = play(pair.clone(), seed, policy);
            let replay = play(pair.clone(), seed, policy);
            assert_eq!(
                game.transcript_sha256, replay.transcript_sha256,
                "{} / {}",
                first.archetype, second.archetype
            );
            game
        }))
    });
    for (&(first, second, seed, policy), outcome) in games.iter().zip(outcomes) {
        let Ok(game) = outcome else {
            failures.push(format!(
                "{} / {} seed={seed} random={}",
                first.archetype,
                second.archetype,
                matches!(policy, Policy::Random(_))
            ));
            continue;
        };
        companion_actions += game.companion_actions;
        staged_escape_decisions += game.staged_escape_decisions;
        ward_payments[0] += game.ward_payments[0];
        ward_payments[1] += game.ward_payments[1];
        if let Policy::Ranked = policy {
            *ranked_casts.entry(first.archetype.as_str()).or_default() += game.casts_by_seat[0];
            *ranked_casts.entry(second.archetype.as_str()).or_default() += game.casts_by_seat[1];
        } else {
            random_activations += game.action_counts.get("activate_ability").unwrap_or(&0);
        }
        println!(
            "{} / {} seed={seed} random={} transcript_sha256={} actions={:?}",
            first.archetype,
            second.archetype,
            matches!(policy, Policy::Random(_)),
            game.transcript_sha256,
            game.action_counts
        );
    }
    assert!(
        failures.is_empty(),
        "failing games:
{}",
        failures.join(
            "
"
        )
    );
    assert!(
        ranked_casts.values().all(|casts| *casts > 0),
        "{ranked_casts:?}"
    );
    assert!(
        random_activations > 0,
        "random games activated no abilities"
    );
    assert!(
        companion_actions > 0,
        "no game put a companion into its owner's hand"
    );
    // Escape casts are followed (Underworld Breach, Uro, Sleep of the Dead).
    println!("staged Escape decisions: {staged_escape_decisions}");
    assert!(staged_escape_decisions > 0, "no game staged an Escape cast");
    // Spells and abilities target Ward permanents freely, and the session
    // follows each Ward payment (generic, life).
    println!("ward payment decisions (generic, life): {ward_payments:?}");
    assert!(
        ward_payments.iter().all(|count| *count > 0),
        "{ward_payments:?}"
    );
}

/// A deck of `lands` and four copies of each of nine spells.
pub(crate) fn stress_deck(lands: &[(&str, u32)], spells: [&str; 9]) -> CustomDeckV1 {
    let count = |name: &str, count: u32| CustomCardCountV1 {
        name: name.to_owned(),
        count: count as _,
    };
    CustomDeckV1 {
        cards: lands
            .iter()
            .map(|(name, copies)| count(name, *copies))
            .chain(spells.iter().map(|name| count(name, 4)))
            .collect(),
        companion: None,
    }
}

/// Premodern wave P2a's statics (Stasis, Contamination, Root Maze, Forsaken
/// City, Future Sight, Black Vise) are rare in the snapshot decks, so two
/// decks full of them play each other through public sessions, both seats
/// with ranked and with seeded random actions.
#[test]
fn p2a_statics_decks_finish_and_replay_through_public_sessions() {
    let blue_green = stress_deck(
        &[("Island", 10), ("Forest", 10), ("Forsaken City", 4)],
        [
            "Future Sight",
            "Stasis",
            "Root Maze",
            "Upheaval",
            "Mana Short",
            "Genesis",
            "Wall of Blossoms",
            "Gaea's Blessing",
            "Veteran Explorer",
        ],
    );
    let white_black = stress_deck(
        &[("Swamp", 12), ("Plains", 8), ("Tainted Field", 4)],
        [
            "Contamination",
            "Black Vise",
            "Bane of the Living",
            "Nevinyrral's Disk",
            "Vindicate",
            "Gerrard's Verdict",
            "Eternal Dragon",
            "Innocent Blood",
            "Zombie Infestation",
        ],
    );
    for (pair, seed) in [
        ([blue_green.clone(), white_black.clone()], 0x5032_4100_u64),
        ([white_black, blue_green], 0x5032_4101),
    ] {
        for policy in [
            Policy::Ranked,
            Policy::Random(seed),
            Policy::Random(seed + 16),
            Policy::Random(seed + 32),
        ] {
            let game = play(pair.clone(), seed, policy);
            let replay = play(pair.clone(), seed, policy);
            assert_eq!(game.transcript_sha256, replay.transcript_sha256);
        }
    }
}

/// Wave S1h's overload and extraction cards are sideboard cards, which the
/// best-of-three harness draws too rarely to reach each branch, so a red
/// deck with both overload cards and a white-black deck with both
/// extractions play each other through public sessions, both seats with
/// ranked and with seeded random actions. The games choose an overload form
/// from the JSONL action list, show overloaded spells on the public stack
/// and reach both search looks in the replies.
#[test]
fn s1h_overload_and_extraction_decks_finish_and_replay_through_public_sessions() {
    let red = stress_deck(
        &[("Mountain", 24)],
        [
            "Vandalblast",
            "Electrickery",
            "Sol Ring",
            "Skred",
            "Mogg Fanatic",
            "Grim Lavamancer",
            "Galvanic Relay",
            "Chromatic Star",
            "Mishra's Bauble",
        ],
    );
    let white_black = stress_deck(
        &[("Swamp", 12), ("Plains", 12)],
        [
            "Surgical Extraction",
            "Extirpate",
            "Thraben Inspector",
            "Kor Skyfisher",
            "Prophetic Prism",
            "Tithing Blade",
            "Swords to Plowshares",
            "Thoughtseize",
            "Battle Screech",
        ],
    );
    let overload_cards = ["Vandalblast", "Electrickery"].map(|name| card_id_by_name(name).unwrap());
    let (mut chosen, mut overloaded, mut looks) = (0, 0, [0; 2]);
    for (pair, seed) in [
        ([red.clone(), white_black.clone()], 0x5331_4800_u64),
        ([white_black, red], 0x5331_4801),
    ] {
        for policy in [
            Policy::Ranked,
            Policy::Random(seed),
            Policy::Random(seed + 16),
            Policy::Random(seed + 32),
        ] {
            let game = play(pair.clone(), seed, policy);
            let replay = play(pair.clone(), seed, policy);
            assert_eq!(game.transcript_sha256, replay.transcript_sha256);
            // An overload card's second spell mode is its overload form.
            chosen += overload_cards
                .iter()
                .filter_map(|&card| game.spell_modes.get(&(card, 1)))
                .sum::<usize>();
            overloaded += game.overloaded_spells;
            for (total, count) in looks.iter_mut().zip(game.search_looks) {
                *total += count;
            }
        }
    }
    println!(
        "overload forms chosen: {chosen}, overloaded spells: {overloaded}, search looks: {looks:?}"
    );
    assert!(chosen > 0, "no overload form was chosen");
    assert!(
        overloaded > 0,
        "no overloaded spell reached the public stack"
    );
    assert!(
        looks.iter().all(|&count| count > 0),
        "search looks {looks:?}"
    );
}

/// Wave S1j's Archon of Absolution is a sideboard card, which the
/// best-of-three harness draws too rarely to tax many attacks, so a white
/// deck and a green-white deck with mana creatures, each with four Archons
/// in its mainboard, play each other through public sessions, both seats
/// with ranked and with seeded random actions. Either player's attacks are
/// taxed once the other has an Archon. The games include attackers whose
/// cost is paid, and reach attacker scan steps that offer only to leave a
/// creature out because its attack couldn't be paid for.
#[test]
fn s1j_archon_decks_finish_and_replay_through_public_sessions() {
    let white = stress_deck(
        &[("Plains", 24)],
        [
            "Archon of Absolution",
            "Thraben Inspector",
            "Kor Skyfisher",
            "Thalia, Guardian of Thraben",
            "Ocelot Pride",
            "Containment Priest",
            "Swords to Plowshares",
            "Battle Screech",
            "Sol Ring",
        ],
    );
    let green_white = stress_deck(
        &[("Forest", 14), ("Plains", 10)],
        [
            "Archon of Absolution",
            "Llanowar Elves",
            "Elvish Mystic",
            "Quirion Ranger",
            "Basking Rootwalla",
            "Wild Mongrel",
            "Rancor",
            "Sol Ring",
            "Mishra's Bauble",
        ],
    );
    let (mut taxed, mut unpaid) = (0, 0);
    for (pair, seed) in [
        ([white.clone(), green_white.clone()], 0x5331_4a00_u64),
        ([green_white, white], 0x5331_4a01),
    ] {
        for policy in [
            Policy::Ranked,
            Policy::Random(seed),
            Policy::Random(seed + 16),
            Policy::Random(seed + 32),
        ] {
            let game = play(pair.clone(), seed, policy);
            let replay = play(pair.clone(), seed, policy);
            assert_eq!(game.transcript_sha256, replay.transcript_sha256);
            taxed += game.taxed_inclusions;
            unpaid += game.unpaid_exclusions;
        }
    }
    println!("taxed inclusions: {taxed}, unpaid exclusions: {unpaid}");
    assert!(taxed > 0, "no attack was paid for against an Archon");
    assert!(
        unpaid > 0,
        "no attacker scan step left out a creature it couldn't pay for"
    );
}

/// Wave P3g's Circle of Protection: Red is a sideboard card, which the
/// best-of-three harness rarely draws with a red source to choose, so a
/// white-blue deck with four Circles, Arcane Laboratories and Akroma's
/// Vengeances in its mainboard and a black-red deck with Seal of Fire,
/// Infest and other red sources play each other through public sessions,
/// both seats with ranked and with seeded random actions. The games answer
/// a Circle's source choice from the JSONL action list.
#[test]
fn p3g_circle_decks_finish_and_replay_through_public_sessions() {
    let white_blue = stress_deck(
        &[("Plains", 14), ("Island", 10)],
        [
            "Circle of Protection: Red",
            "Arcane Laboratory",
            "Akroma's Vengeance",
            "Thraben Inspector",
            "Kor Skyfisher",
            "Swords to Plowshares",
            "Exalted Angel",
            "Opt",
            "Counterspell",
        ],
    );
    let black_red = stress_deck(
        &[("Mountain", 14), ("Swamp", 10)],
        [
            "Seal of Fire",
            "Infest",
            "Mogg Fanatic",
            "Grim Lavamancer",
            "Jackal Pup",
            "Lightning Bolt",
            "Siege-Gang Commander",
            "Twinshot Sniper",
            "Dark Ritual",
        ],
    );
    let mut choices = 0;
    for (pair, seed) in [
        ([white_blue.clone(), black_red.clone()], 0x5033_4700_u64),
        ([black_red, white_blue], 0x5033_4701),
    ] {
        for policy in [
            Policy::Ranked,
            Policy::Random(seed),
            Policy::Random(seed + 16),
            Policy::Random(seed + 32),
        ] {
            let game = play(pair.clone(), seed, policy);
            let replay = play(pair.clone(), seed, policy);
            assert_eq!(game.transcript_sha256, replay.transcript_sha256);
            choices += game.circle_choices;
        }
    }
    println!("Circle source choices: {choices}");
    assert!(
        choices > 0,
        "no Circle source was chosen from the action list"
    );
}

/// Wave S1k's Meddling Mage is a sideboard card, which the best-of-three
/// harness rarely casts, so a white-blue deck with four Mages in its
/// mainboard and a black-red deck play each other through public sessions,
/// both seats with ranked and with seeded random actions. A ranked seat
/// names its opponent's first single-name spell, Siege-Gang Commander,
/// which a black-red seat holds until its fifth land, and a random seat
/// takes any option. The games choose letters and names from the
/// JSONL action list, and reach a decision whose observation lists a name
/// the acting player holds and is offered no cast of. Every session game
/// checks that no named spell is offered.
#[test]
fn s1k_meddling_mage_decks_finish_and_replay_through_public_sessions() {
    let white_blue = stress_deck(
        &[("Plains", 12), ("Island", 12)],
        [
            "Meddling Mage",
            "Thraben Inspector",
            "Mother of Runes",
            "Kor Skyfisher",
            "Swords to Plowshares",
            "Exalted Angel",
            "Counterspell",
            "Brainstorm",
            "Impulse",
        ],
    );
    let black_red = stress_deck(
        &[("Mountain", 12), ("Swamp", 12)],
        [
            "Siege-Gang Commander",
            "Lightning Bolt",
            "Chain Lightning",
            "Dark Ritual",
            "Jackal Pup",
            "Hypnotic Specter",
            "Duress",
            "Ravenous Rats",
            "Nantuko Shade",
        ],
    );
    let (mut choices, mut held) = ([0; 2], 0);
    for (pair, seed) in [
        ([white_blue.clone(), black_red.clone()], 0x5331_4b00_u64),
        ([black_red, white_blue], 0x5331_4b01),
    ] {
        for (seed, policy) in [
            (seed, Policy::Ranked),
            (seed + 2, Policy::Ranked),
            (seed + 4, Policy::Ranked),
            (seed + 6, Policy::Ranked),
            (seed, Policy::Random(seed)),
            (seed, Policy::Random(seed + 16)),
        ] {
            let game = play(pair.clone(), seed, policy);
            let replay = play(pair.clone(), seed, policy);
            assert_eq!(game.transcript_sha256, replay.transcript_sha256);
            for (total, count) in choices.iter_mut().zip(game.mage_choices) {
                *total += count;
            }
            held += game.mage_held_names;
        }
    }
    println!("Mage letters and names chosen: {choices:?}, named cards held: {held}");
    assert!(
        choices.iter().all(|count| *count > 0),
        "no Mage letter or name was chosen from the action list: {choices:?}"
    );
    assert!(held > 0, "no decision listed a Mage name its actor held");
}
