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

// Two unchanged mainboards from jackmaiorino/spellbench at
// d9219cf78b1373feaec6671668ae7816a5c144f7, benchmarks/standard-metagame-v1.
// The original 18 Challenge fixtures and their sideboard rules stay separate.
mod standard_pair {
    use super::*;
    use mtg_kernel::actor_graph_v1::GraphErrorV1;
    use mtg_kernel::ids::PlayerId;
    use mtg_kernel::rl_session::{
        pauper_london_v1::PauperMulliganModeV1, FastActorResponseV1, FastActorSessionV1,
        RlSessionErrorCode,
    };
    use sha2::{Digest, Sha256};

    const SEED: u64 = 0x1886_2026_1227;
    const DECK_IDS: [&str; 2] = [
        "sha256:98e845867b868f33ca69944bd724caf3ae7120e837399e030957c093f2387c82",
        "sha256:9e8c29b29675930b61727a01ad476da4d3c06c27438663a1b28c17f462b5cfc3",
    ];

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Representative {
        name: String,
        decklist: Vec<CustomCardCountV1>,
    }

    fn pair() -> [CustomDeckV1; 2] {
        let lists: [Representative; 2] =
            serde_json::from_str(include_str!("popular_standard_pair_v1.json")).unwrap();
        assert_eq!(lists[0].name, "4c Control");
        assert_eq!(lists[1].name, "Dimir Midrange");
        for (list, expected) in lists.iter().zip(DECK_IDS) {
            // Spellbench deck_id hashes canonical count/name rows. Require the
            // actual import order too, instead of sorting a modified fixture.
            assert!(list.decklist.windows(2).all(|w| w[0].name < w[1].name));
            let rows: Vec<_> = list
                .decklist
                .iter()
                .map(|row| serde_json::json!({"count": row.count, "name": row.name}))
                .collect();
            let digest = Sha256::digest(serde_json::to_vec(&rows).unwrap());
            assert_eq!(format!("sha256:{digest:x}"), expected, "{}", list.name);
        }
        lists.map(|list| CustomDeckV1 {
            cards: list.decklist,
            companion: None,
        })
    }

    fn mainboards() -> [Vec<u16>; 2] {
        pair().map(|deck| {
            let ids = deck.resolve().unwrap();
            assert_eq!(ids.len(), 60);
            preflight_fully_supported_deck(&ids).unwrap();
            let names = ids.iter().map(|&id| CARD_DEFS[id as usize].name);
            let expected = deck
                .cards
                .iter()
                .flat_map(|row| std::iter::repeat_n(row.name.as_str(), row.count as usize));
            assert!(names.eq(expected));
            ids
        })
    }

    #[test]
    fn exact_mainboards_import_without_substitutions() {
        let academy = card_id_by_name("Ni'Var Science Academy").unwrap();
        let [control, dimir] = mainboards();
        assert!(!control.contains(&academy));
        assert_eq!(dimir.iter().filter(|&&id| id == academy).count(), 1);
    }

    #[test]
    fn both_seat_orders_finish_and_replay_in_public_sessions() {
        let mut decks = pair();
        for order in ["4c/Dimir", "Dimir/4c"] {
            let play = || play_with_outside(decks.clone(), None, SEED, Policy::Ranked);
            let game = play();
            let replay = play();
            assert_eq!(game.transcript_sha256, replay.transcript_sha256, "{order}");
            assert_eq!(game.winner, replay.winner, "{order}");
            println!(
                "{order} seed={SEED} transcript_sha256={}",
                game.transcript_sha256
            );
            decks.swap(0, 1);
        }
    }

    // Probe just the ordinary opening priority menu. This does not qualify
    // London choices or later triggers for the bounded direct graph profile.
    #[test]
    fn opening_graph_preserves_the_legal_menu_for_either_starter() {
        for starter in [PlayerId::P0, PlayerId::P1] {
            let mut actor = FastActorSessionV1::reset_with_explicit_decks_and_limits_flat_action_v3_environment_v2_with_starting_player_v1(
                1886,
                SEED,
                65536,
                131072,
                DECK_IDS.map(String::from),
                mainboards(),
                starter,
            )
            .unwrap();
            let FastActorResponseV1::Decision(d) = actor.current_response() else {
                panic!("missing opening decision for {starter:?}");
            };
            let before = actor.diagnostic_state_hash();
            let graph = actor.actor_graph_v1(d).unwrap();
            let actions = actor.diagnostic_current_action_semantics().unwrap();
            assert!(!actions.is_empty());
            assert_eq!(actions.len(), d.legal_action_count as usize);
            assert_eq!(graph.live_rows.len(), actions.len());
            let unique: BTreeSet<_> = graph.live_rows.iter().collect();
            assert_eq!(unique.len(), actions.len());

            let mut stale = d;
            stale.step += 1;
            assert_eq!(
                actor.actor_graph_v1(stale),
                Err(GraphErrorV1::InvalidDecision)
            );
            let error = actor
                .step(d.episode_id, d.step, d.legal_action_count)
                .unwrap_err();
            assert_eq!(error.code, RlSessionErrorCode::SelectedIndexOutOfRange);
            assert_eq!(actor.diagnostic_state_hash(), before);
            assert_eq!(actor.actor_graph_v1(d).unwrap(), graph);
            // The session takes original menu indices, never graph node IDs.
            for index in 0..d.legal_action_count {
                let mut probe = actor.clone();
                let next = probe.step(d.episode_id, d.step, index).unwrap();
                assert!(matches!(next, FastActorResponseV1::Decision(_)));
            }
        }
    }

    #[test]
    fn direct_graph_refuses_the_live_london_menu_without_answering_it() {
        use mtg_kernel::rl::{ActionSemanticV1, PlayerSeatV1};

        for starter in [PlayerId::P0, PlayerId::P1] {
            let actor = FastActorSessionV1::reset_pauper_london_v1(
                1886,
                SEED,
                65536,
                131072,
                DECK_IDS.map(String::from),
                mainboards(),
                starter,
                [PauperMulliganModeV1::Learned; 2],
            )
            .unwrap();
            let response = actor.current_response();
            let FastActorResponseV1::Decision(d) = response else {
                panic!("missing London decision for {starter:?}");
            };
            assert!(actor.pauper_london_pending_v1());
            let actions = actor.diagnostic_current_action_semantics().unwrap();
            assert_eq!(actions.len(), 2);
            assert_eq!(d.acting_player, PlayerSeatV1::from(starter));
            for mulligan in [false, true] {
                assert!(actions.contains(&ActionSemanticV1::ChooseLondonMulligan {
                    actor: d.acting_player,
                    mulligan_count: 0,
                    mulligan,
                }));
            }
            let before = actor.diagnostic_state_hash();
            assert_eq!(
                actor.actor_graph_v1(d),
                Err(GraphErrorV1::UnsupportedObservation)
            );
            assert_eq!(actor.current_response(), response);
            assert_eq!(actor.diagnostic_state_hash(), before);
        }
    }

    // Original sideboards accompany the Spellbench mainboards only at
    // registration. The ordinary expanded game-one reset uses the registered
    // mainboards in canonical card-ID order, without an outside-the-game pool.
    const SIDEBOARDS: [&[(&str, usize)]; 2] = [
        // 4c Control (game one, no substitutions), https://www.mtggoldfish.com/deck/download/8081953
        &[
            ("Ancient Vendetta", 1),
            ("Day of Judgment", 2),
            ("Emeritus of Ideation", 2),
            ("Flashfreeze", 2),
            ("Negate", 2),
            ("Outrageous Robbery", 1),
            ("Spell Snare", 2),
            ("Strategic Betrayal", 2),
            ("Thor, God of Thunder", 1),
        ],
        // Dimir Midrange (game one, no substitutions), https://www.mtggoldfish.com/deck/download/8072943
        &[
            ("Annul", 2),
            ("Day of Black Sun", 2),
            ("Disdainful Stroke", 2),
            ("Duress", 3),
            ("Flashfreeze", 1),
            ("Requiting Hex", 1),
            ("Shoot the Sheriff", 1),
            ("Spell Snare", 1),
            ("Strategic Betrayal", 1),
            ("Tishana's Tidebinder", 1),
        ],
    ];

    fn registered_mains() -> [Vec<u16>; 2] {
        use mtg_kernel::sideboard::RegisteredDeckV1;

        let mut mains = mainboards().into_iter();
        std::array::from_fn(|i| {
            let side = SIDEBOARDS[i]
                .iter()
                .flat_map(|&(name, count)| {
                    let id = card_id_by_name(name).unwrap_or_else(|| panic!("missing {name}"));
                    assert_eq!(CARD_DEFS[id as usize].name, name);
                    std::iter::repeat_n(id, count)
                })
                .collect();
            let deck =
                RegisteredDeckV1::new_executable_v1(DECK_IDS[i], mains.next().unwrap(), side)
                    .unwrap();
            let registered = deck.registered_configuration();
            assert_eq!(registered.sideboard().len(), 15);
            registered.mainboard().to_vec()
        })
    }

    // Deterministic menu policy for exercising the live interface. Choose
    // one mulligan per seat so every replay includes real bottom decisions.
    fn rank(action: &mtg_kernel::rl::ActionSemanticV1) -> u8 {
        use mtg_kernel::rl::ActionSemanticV1 as A;

        match action {
            A::ChooseLondonMulligan {
                mulligan,
                mulligan_count,
                ..
            } => u8::from(*mulligan != (*mulligan_count == 0)),
            A::ChooseLondonBottom { .. } | A::PlayLand { .. } => 0,
            A::CastSpell { .. } => 1,
            A::ChooseAttackerInclusion { include: true, .. }
            | A::ChooseBlockerInclusion { include: true, .. } => 2,
            A::ChooseCombatDamageRange {
                upper_half: false, ..
            } => 3,
            A::Pass { .. } => 10,
            A::ActivateManaAbility { .. } | A::ActivateAbility { .. } => 11,
            _ => 5,
        }
    }

    #[test]
    fn game_one_replays_london_and_every_live_menu_in_both_seat_orders() {
        use mtg_kernel::rl::{ActionSemanticV1, TerminalSafeCodeV2};

        let mut boards = registered_mains();
        let mut ids = DECK_IDS;
        for order in ["4c/Dimir", "Dimir/4c"] {
            let start = || {
                FastActorSessionV1::reset_pauper_london_v1(
                    1,
                    SEED,
                    65536,
                    131072,
                    ids.map(String::from),
                    boards.clone(),
                    PlayerId::P0,
                    [PauperMulliganModeV1::Learned; 2],
                )
                .unwrap()
            };
            let (mut live, mut replay) = (start(), start());
            let mut transcript = Sha256::new();
            let mut steps = 0;
            let mut casts = [0; 2];
            let mut first_restricted = None;
            let mut first_emblem = None;
            let terminal = loop {
                let response = live.current_response();
                assert_eq!(response, replay.current_response(), "{order} step {steps}");
                assert_eq!(
                    live.diagnostic_state_hash(),
                    replay.diagnostic_state_hash(),
                    "{order} step {steps}"
                );
                let d = match response {
                    FastActorResponseV1::Terminal(end) => break end,
                    FastActorResponseV1::Decision(d) => d,
                };
                assert_eq!(d.step, steps);
                let actions = live.diagnostic_current_action_semantics().unwrap();
                assert_eq!(actions.len(), d.legal_action_count as usize);
                assert_eq!(
                    actions,
                    replay.diagnostic_current_action_semantics().unwrap()
                );
                let index = actions
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, a)| rank(a))
                    .unwrap()
                    .0;
                if let ActionSemanticV1::CastSpell { actor, .. } = &actions[index] {
                    casts[*actor as usize] += 1;
                }
                // Record possible scorer incompatibilities for diagnosis only.
                // Neither marker participates in selecting a menu index.
                let state = live.game_state();
                if state
                    .players
                    .iter()
                    .any(|p| !p.restricted_mana_pool.is_empty())
                {
                    first_restricted.get_or_insert(steps);
                }
                if first_emblem.is_none()
                    && state.standard_v1.as_ref().is_some_and(|s| {
                        serde_json::to_value(s)
                            .unwrap()
                            .get("ninja_emblems")
                            .is_some()
                    })
                {
                    first_emblem = Some(steps);
                }
                transcript.update(
                    serde_json::to_vec(&(steps, d.acting_player, &actions, index)).unwrap(),
                );
                for session in [&mut live, &mut replay] {
                    session.step(d.episode_id, steps, index as u32).unwrap();
                }
                steps += 1;
            };
            assert_eq!(
                terminal.terminal_code,
                TerminalSafeCodeV2::NaturalGameOver,
                "{order}: {terminal:?}"
            );
            assert_eq!(terminal.policy_step_count, steps);
            assert!(casts.iter().all(|&n| n > 0), "{order}: {casts:?}");
            let opening = live.pauper_opening_record_v1().unwrap();
            assert_eq!(Some(opening), replay.pauper_opening_record_v1());
            for seat in &opening.seats {
                assert_eq!(seat.mode, PauperMulliganModeV1::Learned);
                assert_eq!(seat.mulligans_taken, 1);
                assert_eq!(seat.kept_hand_size, 6);
                assert_eq!(seat.exposed_pregame_decisions, 3);
                assert!(!seat.forced_zero_card_keep);
            }
            println!(
                "{order} London seed={SEED} steps={steps} casts={casts:?} first_restricted={first_restricted:?} first_emblem={first_emblem:?} menu_sha256={:x}",
                transcript.finalize()
            );
            boards.swap(0, 1);
            ids.swap(0, 1);
        }
    }
}
