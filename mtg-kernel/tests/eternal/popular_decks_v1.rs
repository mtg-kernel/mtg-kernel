//! December Challenge lists for #1178. Each fixture identifies the additions
//! it needs over the eternal baseline. An indexed Full addition must resolve
//! in the compiled catalog. Pending sideboards never block mainboard play.
#![cfg(feature = "popular-202612-fixtures")]

use crate::eternal_catalog_v1::{in_parallel, play_with_outside, Policy};
use mtg_kernel::card_def::{
    card_id_by_name, preflight_fully_supported_deck, preflight_outside_the_game, CARD_DEFS,
};
use mtg_kernel::limited_session_v1::{CustomCardCountV1, CustomDeckV1};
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
            let mut side = Vec::new();
            for (name, &count) in &fixture.sideboard {
                let id = card_id_by_name(name).unwrap_or_else(|| panic!("{label}: missing {name}"));
                let def = &CARD_DEFS[id as usize];
                assert!(
                    count > 0 && def.has_full_support() && !def.is_token,
                    "{label}: {name}"
                );
                side.extend(std::iter::repeat_n(id, count as usize));
            }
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
    // Two lists have baseline mains and gain sideboards in G06 and G09.
    assert!(decks.len() >= 2);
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
