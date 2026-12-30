//! December Challenge lists for #1178. Each fixture identifies the additions
//! it needs over the eternal baseline. An indexed Full addition must resolve
//! in the compiled catalog. Pending sideboards never block mainboard play.
#![cfg(feature = "popular-202612-fixtures")]

use crate::eternal_catalog_v1::{in_parallel, play_with_outside, Policy};
use mtg_kernel::card_def::{
    card_id_by_name, preflight_fully_supported_deck, preflight_outside_the_game, CARD_DEFS,
};
use mtg_kernel::limited_session_v1::{resolve_outside_the_game, CustomCardCountV1, CustomDeckV1};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    label: String,
    format: String,
    targets: BTreeSet<String>,
    main: BTreeMap<String, u32>,
    sideboard: BTreeMap<String, u32>,
}

fn indexed_additions() -> BTreeSet<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/popular_202612_v1");
    let read = |file: &str| -> Value {
        serde_json::from_slice(&std::fs::read(dir.join(file)).unwrap()).unwrap()
    };
    let index = read("index.json");
    assert_eq!(index["version"], 1);
    let mut names = BTreeSet::new();
    for file in index["files"].as_array().unwrap() {
        let registry = read(file.as_str().unwrap());
        assert_eq!(registry["version"], 2);
        for card in registry["cards"].as_array().unwrap() {
            if card["engine_capability"] == "full" && card["is_token"] != true {
                let name = card["name"].as_str().unwrap();
                let id = card_id_by_name(name).unwrap_or_else(|| panic!("missing {name}"));
                let def = &CARD_DEFS[id as usize];
                assert!(def.has_full_support() && !def.is_token, "{name}");
                names.insert(name.to_string());
            }
        }
    }
    names
}

fn rows(zone: &BTreeMap<String, u32>) -> Vec<CustomCardCountV1> {
    zone.iter()
        .map(|(name, &count)| CustomCardCountV1 {
            name: name.clone(),
            count,
        })
        .collect()
}

struct Admitted {
    label: String,
    deck: CustomDeckV1,
    outside: Vec<CustomCardCountV1>,
}

fn representatives() -> Vec<Admitted> {
    let additions = indexed_additions();
    let fixtures: Vec<Fixture> =
        serde_json::from_str(include_str!("popular_decks_v1.json")).unwrap();
    let mut admitted = Vec::new();
    for fixture in fixtures {
        let label = format!("{} {}", fixture.format, fixture.label);
        let pending = |name: &String| fixture.targets.contains(name) && !additions.contains(name);
        if fixture.main.keys().any(pending) {
            println!("{label}: pending mainboard");
            continue;
        }
        // The sample has no companion declarations. Only lists without
        // potential companions are selected (checked by the Python census).
        let deck = CustomDeckV1 {
            cards: rows(&fixture.main),
            companion: None,
        };
        let (ids, companion) = deck
            .resolve_with_companion()
            .unwrap_or_else(|error| panic!("{label}: {error}"));
        assert_eq!(ids.len(), 60, "{label}");
        assert_eq!(companion, None, "{label}");
        preflight_fully_supported_deck(&ids).unwrap_or_else(|error| panic!("{label}: {error}"));

        let outside = if fixture.sideboard.keys().any(pending) {
            println!("{label}: admitted mainboard only");
            Vec::new()
        } else {
            let side = resolve_outside_the_game(&rows(&fixture.sideboard))
                .unwrap_or_else(|error| panic!("{label}: {error}"));
            assert_eq!(side.len(), 15, "{label}");
            preflight_outside_the_game(&side).unwrap_or_else(|error| panic!("{label}: {error}"));
            println!("{label}: admitted mainboard and outside cards");
            rows(&fixture.sideboard)
        };
        admitted.push(Admitted {
            label,
            deck,
            outside,
        });
    }
    admitted
}

#[test]
fn popular_decks_finish_and_replay_through_public_sessions() {
    let decks = representatives();
    assert_eq!(decks.len(), 18);
    assert!(decks.iter().all(|d| !d.outside.is_empty()));
    let mut games = Vec::new();
    for (index, first) in decks.iter().enumerate() {
        let second = &decks[(index + 1) % decks.len()];
        let seed = 0x1178_2026_1200 + index as u64;
        for policy in [Policy::Ranked, Policy::Random(seed)] {
            games.push((first, second, seed, policy));
        }
    }
    // The shared helper requires natural_game_over, including on replay.
    let outcomes = in_parallel(&games, |&(first, second, seed, policy)| {
        let play = || {
            play_with_outside(
                [first.deck.clone(), second.deck.clone()],
                Some([first.outside.clone(), second.outside.clone()]),
                seed,
                policy,
            )
        };
        let game = play();
        let replay = play();
        assert_eq!(
            game.transcript_sha256, replay.transcript_sha256,
            "{} / {} {seed} {policy:?}",
            first.label, second.label
        );
        assert_eq!(game.winner, replay.winner);
        assert_eq!(game.companion_actions, 0);
        game
    });
    let mut ranked_casts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut random_activations = 0usize;
    for (&(first, second, seed, policy), game) in games.iter().zip(outcomes) {
        println!(
            "{} / {} seed={seed} {policy:?} transcript_sha256={}",
            first.label, second.label, game.transcript_sha256
        );
        if let Policy::Ranked = policy {
            *ranked_casts.entry(&first.label).or_default() += game.casts_by_seat[0];
            *ranked_casts.entry(&second.label).or_default() += game.casts_by_seat[1];
        } else {
            random_activations += game.action_counts.get("activate_ability").unwrap_or(&0);
        }
    }
    assert_eq!(ranked_casts.len(), decks.len());
    assert!(ranked_casts.values().all(|&n| n > 0), "{ranked_casts:?}");
    assert!(
        random_activations > 0,
        "random games activated no abilities"
    );
}

#[test]
fn popular_deck_import_resolves_printing_aliases_in_both_zones_only() {
    use mtg_kernel::card_def::card_id_by_visible_name;
    let aliases = [
        ("L\u{f3}rien Revealed", "Lorien Revealed"),
        ("Troll of Khazad-d\u{fb}m", "Troll of Khazad-dum"),
        ("Wear/Tear", "Wear // Tear"),
        ("Dead/Gone", "Dead // Gone"),
        ("Rough/Tumble", "Rough // Tumble"),
        ("Fire/Ice", "Fire // Ice"),
        ("Detect Intrusion", "Spider-Sense"),
        ("Kavaero, Mind-Bitten", "Superior Spider-Man"),
        (
            "Makdee and Itla, Skysnarers",
            "Spider-Woman, Stunning Savior",
        ),
        ("Skittering Kitten", "Masked Meower"),
    ];
    let deck = |name: &str| CustomDeckV1 {
        cards: vec![CustomCardCountV1 {
            name: name.to_owned(),
            count: 40,
        }],
        companion: None,
    };
    for (alias, canonical) in aliases {
        let expected = card_id_by_name(canonical).unwrap();
        assert_eq!(deck(alias).resolve().unwrap(), vec![expected; 40]);
        let side = [CustomCardCountV1 {
            name: alias.to_owned(),
            count: 1,
        }];
        assert_eq!(resolve_outside_the_game(&side).unwrap(), vec![expected]);
        assert_eq!(card_id_by_name(alias), None);
        assert_eq!(card_id_by_visible_name(alias), None);
    }
    for (front, back) in [
        ("The Legend of Roku", "Avatar Roku"),
        ("Darkbore Pathway", "Slitherbore Pathway"),
    ] {
        let id = card_id_by_name(front).unwrap();
        assert_eq!(card_id_by_visible_name(back), Some((id, 1)));
    }
    for name in [
        "Wear",
        "Tear",
        "Rough",
        "Tumble",
        "Dead",
        "Gone",
        "Fire",
        "Ice",
        "Avatar Roku",
        "Slitherbore Pathway",
        "WearTear",
        "Detect-Intrusion",
    ] {
        assert!(deck(name).resolve().is_err(), "{name}");
        assert!(
            resolve_outside_the_game(&deck(name).cards).is_err(),
            "{name}"
        );
    }
}

#[test]
fn popular_pauper_registration_resolves_aliases_before_counting_exchanges() {
    use mtg_kernel::eternal_bo3_v1::{
        EternalConfigurationV1, EternalFormatV1, EternalRegisteredDeckV1,
    };
    let fixtures: Vec<Fixture> =
        serde_json::from_str(include_str!("popular_decks_v1.json")).unwrap();
    let mut fixture = fixtures
        .into_iter()
        .find(|f| f.label == "G06 sideboard")
        .unwrap();
    let canonical = "Lorien Revealed";
    let alias = "L\u{f3}rien Revealed";
    let shinobi = "Okiba-Gang Shinobi";
    assert_eq!(fixture.format, "pauper");
    assert_eq!(fixture.main.remove(canonical), Some(4));
    fixture.main.insert(alias.to_owned(), 4);
    let registered = EternalRegisteredDeckV1::from_rows_v1(
        EternalFormatV1::Pauper,
        &fixture.label,
        &rows(&fixture.main),
        &rows(&fixture.sideboard),
        None,
    )
    .unwrap();
    // Change exactly one of the four copies across the sideboard boundary.
    fixture.main.insert(alias.to_owned(), 3);
    fixture.main.insert(shinobi.to_owned(), 1);
    assert_eq!(fixture.sideboard.remove(shinobi), Some(1));
    fixture.sideboard.insert(alias.to_owned(), 1);
    let swapped = EternalRegisteredDeckV1::from_rows_v1(
        EternalFormatV1::Pauper,
        &fixture.label,
        &rows(&fixture.main),
        &rows(&fixture.sideboard),
        None,
    )
    .unwrap();
    let configuration: &EternalConfigurationV1 = swapped.registered_configuration();
    let incoming = card_id_by_name(shinobi).unwrap();
    let outgoing = card_id_by_name(canonical).unwrap();
    assert_eq!(
        configuration.exchanges_from(registered.registered_configuration()),
        (vec![incoming], vec![outgoing])
    );
    assert!(registered.admit_configuration_v1(1, configuration).is_err());
    let second = registered.game_deck_v1(2, configuration).unwrap();
    let ids = second.deck.resolve().unwrap();
    assert!(ids.contains(&incoming));
    assert_eq!(ids.iter().filter(|&&id| id == outgoing).count(), 3);
    assert!(second.outside_the_game.contains(&outgoing));
    assert!(!second.outside_the_game.contains(&incoming));
}

#[test]
fn popular_postboard_pioneer_casts_and_replays_a_boarded_in_card() {
    let fixtures: Vec<Fixture> =
        serde_json::from_str(include_str!("popular_decks_v1.json")).unwrap();
    let mut fixture = fixtures
        .into_iter()
        .find(|f| f.label == "G12 Darkbore Pathway")
        .unwrap();
    let incoming = "Ashiok, Dream Render";
    let outgoing = "Fatal Push";
    let ashiok = card_id_by_name(incoming).unwrap();
    assert!(!fixture.main.contains_key(incoming));
    assert!(!fixture.sideboard.contains_key(outgoing));
    assert_eq!(fixture.sideboard.remove(incoming), Some(4));
    assert_eq!(fixture.main.remove(outgoing), Some(4));
    fixture.main.insert(incoming.to_owned(), 4);
    fixture.sideboard.insert(outgoing.to_owned(), 4);
    let deck = CustomDeckV1 {
        cards: rows(&fixture.main),
        companion: None,
    };
    let outside = rows(&fixture.sideboard);
    let ids = deck.resolve().unwrap();
    assert_eq!(ids.len(), 60);
    preflight_fully_supported_deck(&ids).unwrap();
    let side = resolve_outside_the_game(&outside).unwrap();
    assert_eq!(side.len(), 15);
    preflight_outside_the_game(&side).unwrap();
    // Both seats play the post-board configuration. Count a spell only
    // when the public session records the actual cast, never just a draw.
    for seed in 0x1178_2026_1218..0x1178_2026_121c {
        let play = || {
            play_with_outside(
                [deck.clone(), deck.clone()],
                Some([outside.clone(), outside.clone()]),
                seed,
                Policy::Ranked,
            )
        };
        let game = play();
        if game
            .cast_cards
            .iter()
            .any(|casts| casts.contains_key(&ashiok))
        {
            let replay = play();
            assert_eq!(game.cast_cards, replay.cast_cards);
            assert_eq!(game.winner, replay.winner);
            assert_eq!(game.transcript_sha256, replay.transcript_sha256);
            println!(
                "Pioneer post-board {incoming} seed={seed} transcript_sha256={}",
                game.transcript_sha256
            );
            return;
        }
    }
    panic!("no public session cast the boarded-in Ashiok");
}
