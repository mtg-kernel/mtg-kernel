//! Timing probe only, not for merging: writes the inputs of a made-up Cube
//! training run. The weights are a fixed synthetic set. No trained model, card
//! pool or schedule goes in. There are two kinds of decks:
//!
//! - `recording` or `timing`: every pair of games gets its own two decks from
//!   that half of `tools/ci/two_trainers_cards.json`. The halves share no
//!   card. The file also holds the first game number, the number of updates
//!   and the games left out because the engine stops them early.
//!   These cards are missing from the timing half because games with them
//!   often stop early or never end: Mirrex; Portent; Nomads en-Kor; Consign to
//!   Memory; Birchlore Rangers; Subterranean Schooner; Katilda, Dawnhart Prime;
//!   Quirion Beastcaller; Essence Channeler; Meddling Mage.
//! - a first game number: the two fixed forty-card lists of the checked-in
//!   deck format test, with twelve different spells.
#![recursion_limit = "512"]

use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::expanded_deck_training_v1 as training;
use mtg_kernel::mana::{ManaColor, Pip};
use mtg_kernel::native_expanded_training_run_v1::NativeExpandedTrainingRunV1;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const USAGE: &str =
    "usage: cube_update_profile_inputs_v1 REPOSITORY OUTPUT_DIRECTORY recording|timing|FIRST_NUMBER";
const CARDS: &str = "tools/ci/two_trainers_cards.json";
const FIXED_DECK_UPDATES: usize = 64;
const PAIRS: usize = 8;

const BASICS: [(ManaColor, &str); 5] = [
    (ManaColor::W, "Plains"),
    (ManaColor::U, "Island"),
    (ManaColor::B, "Swamp"),
    (ManaColor::R, "Mountain"),
    (ManaColor::G, "Forest"),
];
const SPELLS: usize = 23;
const LANDS: usize = 17;
const MOST_COLORLESS_SPELLS: usize = 5;
const MOST_LARGE_SPELLS: usize = 4;
const MOST_NONBASIC_LANDS: usize = 5;
const MOST_COLORLESS_LANDS: usize = 2;

/// One half of the cards. `left_out` names the games that the engine stops
/// early, with its message. The whole pair of such a game is skipped.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Half {
    first_number: usize,
    updates: usize,
    left_out: BTreeMap<usize, String>,
    cards: Vec<String>,
}

/// SplitMix64, so the decks depend only on the game number and the card file.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((value ^ (value >> 31)) % limit as u64) as usize
    }

    fn shuffle(&mut self, cards: &mut [u16]) {
        for last in (1..cards.len()).rev() {
            cards.swap(last, self.below(last + 1));
        }
    }
}

fn card_id(name: &str) -> Result<u16, String> {
    card_id_by_name(name).ok_or(format!("unknown card {name}"))
}

/// The colors of a spell, or those that a land makes. None means colorless.
fn colors(id: u16) -> Vec<ManaColor> {
    let card = &CARD_DEFS[usize::from(id)];
    let mut found = if card.is_land {
        card.produces_mana.to_vec()
    } else {
        card.colors.to_vec()
    };
    for pip in card.cost.pips {
        match *pip {
            Pip::Colored(one) | Pip::Phyrexian(one) | Pip::PhyrexianAnyColor(one) => {
                found.push(one);
            }
            Pip::Hybrid(one, other) => found.extend([one, other]),
        }
    }
    found.retain(|color| *color != ManaColor::C);
    found
}

/// Two colors plus colorless: 23 different spells, few of them colorless or
/// with a mana value of five or more, and 17 lands, up to five of them
/// nonbasic. A land fits if it makes no other color, or both of the deck's.
/// The basic lands are shared out by the colors of the spells.
fn random_deck(half: &[u16], random: &mut Random) -> Result<Value, String> {
    let first = random.below(BASICS.len());
    let second = (first + 1 + random.below(BASICS.len() - 1)) % BASICS.len();
    let pair = [BASICS[first.min(second)], BASICS[first.max(second)]];
    let own = |color: &ManaColor| pair.iter().any(|(one, _)| one == color);
    let mut pool = half.to_vec();
    random.shuffle(&mut pool);

    let mut mainboard = Vec::new();
    let (mut colorless, mut large, mut weight) = (0, 0, [0, 0]);
    for &id in &pool {
        let card = &CARD_DEFS[usize::from(id)];
        let named = colors(id);
        if card.is_land || !named.iter().all(own) || mainboard.len() == SPELLS {
            continue;
        }
        let is_colorless = usize::from(named.is_empty());
        let is_large = usize::from(card.cost.pips.len() + usize::from(card.cost.generic) >= 5);
        if colorless + is_colorless > MOST_COLORLESS_SPELLS || large + is_large > MOST_LARGE_SPELLS
        {
            continue;
        }
        colorless += is_colorless;
        large += is_large;
        for (count, (color, _)) in weight.iter_mut().zip(&pair) {
            *count += usize::from(named.contains(color));
        }
        mainboard.push(id);
    }
    if mainboard.len() != SPELLS {
        return Err(format!("only {} spells fit {pair:?}", mainboard.len()));
    }

    let (mut nonbasic, mut colorless) = (0, 0);
    for &id in &pool {
        let named = colors(id);
        let fits = named.iter().all(own) || pair.iter().all(|(color, _)| named.contains(color));
        let is_colorless = usize::from(named.is_empty());
        if CARD_DEFS[usize::from(id)].is_land
            && fits
            && nonbasic < MOST_NONBASIC_LANDS
            && colorless + is_colorless <= MOST_COLORLESS_LANDS
        {
            nonbasic += 1;
            colorless += is_colorless;
            mainboard.push(id);
        }
    }
    // At least a third of the basic lands for each color.
    let basics = LANDS - nonbasic;
    let share =
        (basics * weight[0] / (weight[0] + weight[1])).clamp(basics / 3, basics - basics / 3);
    mainboard.extend(vec![card_id(pair[0].1)?; share]);
    mainboard.extend(vec![card_id(pair[1].1)?; basics - share]);
    let label = format!("Cube{}{}", pair[0].1, pair[1].1);
    Ok(json!({"label": label, "mainboard": mainboard, "sideboard": []}))
}

fn random_decks(half: &[u16], number: usize) -> Result<[Value; 2], String> {
    let mut random = Random(number as u64);
    Ok([
        random_deck(half, &mut random)?,
        random_deck(half, &mut random)?,
    ])
}

fn fixed_deck(label: &str, basic: &str, cards: [&str; 6]) -> Result<Value, String> {
    let mut mainboard = vec![card_id(basic)?; 16];
    for name in cards {
        mainboard.extend([card_id(name)?; 4]);
    }
    Ok(json!({"label": label, "mainboard": mainboard, "sideboard": []}))
}

fn fixed_decks() -> Result<[Value; 2], String> {
    Ok([
        fixed_deck(
            "CubeRed",
            "Mountain",
            [
                "Lightning Bolt",
                "Chain Lightning",
                "Firebolt",
                "Flame Slash",
                "Monastery Swiftspear",
                "Burst Lightning",
            ],
        )?,
        fixed_deck(
            "CubeGreen",
            "Forest",
            [
                "Llanowar Elves",
                "Elvish Mystic",
                "Birds of Paradise",
                "Noble Hierarch",
                "Ignoble Hierarch",
                "Delighted Halfling",
            ],
        )?,
    ])
}

/// Two games of a pair use the same decks for the same players in swapped
/// seats. The learner's deck depends on the pair's own number, so leaving out
/// a pair does not change any other game.
fn game(
    number: usize,
    update: usize,
    game: usize,
    learner_deck: usize,
    decks: &[Value; 2],
) -> Value {
    let learner_seat = game % 2;
    let seats = [0, 1].map(|seat| {
        let own = seat == learner_seat;
        decks[if own { learner_deck } else { 1 - learner_deck }].clone()
    });
    json!({
        "episode": {
            "id": format!("profile-u{update:02}-g{game:02}"),
            "seed": number,
            "starting_player": 0,
            "learner_seat": learner_seat,
            "registered": seats,
            "selected": seats,
            "postboard": false,
            "max_physical_decisions": 100_000,
            "max_policy_steps": 1_000_000,
            "opening": "london-v1",
            "mulligan_modes": ["learned", "learned"],
            "priority_windows": ["engine-windows-v1", "engine-windows-v1"],
            "deck_format": "limited40-v1",
            "cube_flat_action_contract": true,
            "flat_v9": true,
            "hand_knowledge_by_name_v2": true
        },
        "opponent": {"kind": "current"}
    })
}

/// The games of a run. A pair takes two numbers in a row.
fn iterations(
    first_number: usize,
    updates: usize,
    left_out: &BTreeMap<usize, String>,
    decks: impl Fn(usize) -> Result<[Value; 2], String>,
) -> Result<Vec<Value>, String> {
    let mut numbers = (first_number..).step_by(2).filter(|number| {
        ![*number, number + 1]
            .iter()
            .any(|n| left_out.contains_key(n))
    });
    (0..updates)
        .map(|update| {
            let mut games = Vec::new();
            for (pair, number) in numbers.by_ref().take(PAIRS).enumerate() {
                let decks = decks(number)?;
                let learner_deck = (number - first_number) / 2 % 2;
                games.extend([0, 1].map(|side| {
                    game(number + side, update, 2 * pair + side, learner_deck, &decks)
                }));
            }
            Ok(json!({"episodes": games}))
        })
        .collect()
}

/// The games with many cards. Prints how many of the cards they use.
fn many_card_iterations(repository: &Path, name: &str) -> Result<Vec<Value>, String> {
    let text =
        std::fs::read_to_string(repository.join(CARDS)).map_err(|error| error.to_string())?;
    let halves: BTreeMap<String, Half> =
        serde_json::from_str(&text).map_err(|error| format!("{CARDS}: {error}"))?;
    let names: Vec<&String> = halves.values().flat_map(|half| &half.cards).collect();
    if names.iter().collect::<BTreeSet<_>>().len() != names.len() {
        return Err(format!("{CARDS}: a card is listed twice"));
    }
    let half = halves.get(name).ok_or(USAGE)?;
    let cards = half
        .cards
        .iter()
        .map(|name| card_id(name))
        .collect::<Result<Vec<u16>, String>>()?;
    let used = std::cell::RefCell::new(BTreeSet::new());
    let made = iterations(half.first_number, half.updates, &half.left_out, |number| {
        let decks = random_decks(&cards, number)?;
        for deck in &decks {
            let ids = deck["mainboard"].as_array().into_iter().flatten();
            used.borrow_mut().extend(ids.filter_map(Value::as_u64));
        }
        Ok(decks)
    })?;
    let used = used.into_inner();
    println!(
        "{name}: {} updates, {} of {} cards in decks besides basic lands, {} games left out",
        half.updates,
        cards
            .iter()
            .filter(|id| used.contains(&u64::from(**id)))
            .count(),
        cards.len(),
        half.left_out.len()
    );
    Ok(made)
}

fn write_run(path: &Path, run: &Value) -> Result<(), String> {
    let text = serde_json::to_string(run).map_err(|error| error.to_string())?;
    NativeExpandedTrainingRunV1::from_json_v1(&text)?.validate_v1()?;
    std::fs::write(path, text).map_err(|error| error.to_string())
}

fn main() -> Result<(), String> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [repository, output, choice] = arguments.as_slice() else {
        return Err(USAGE.into());
    };
    let choice = choice.to_str().ok_or(USAGE)?;
    let repository = repository
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let iterations = match choice.parse() {
        Ok(first_number) => {
            let decks = fixed_decks()?;
            iterations(first_number, FIXED_DECK_UPDATES, &BTreeMap::new(), |_| {
                Ok(decks.clone())
            })?
        }
        Err(_) => many_card_iterations(&repository, choice)?,
    };
    std::fs::create_dir(output).map_err(|error| error.to_string())?;
    let output = output.canonicalize().map_err(|error| error.to_string())?;

    let source = training::cube_d9_collector_v1::write_fixture_export_v1(
        &output.join("weights"),
        &"0".repeat(64),
    )?
    .source;
    let mut run = json!({
        "schema": "mtg-kernel-native-expanded-training-run/cube-hand-v2",
        "initial_source": source,
        "opponents": [],
        "iterations": iterations,
        "learning_rate": 0.0003,
        "value_coefficient": 0.5,
        "record_envelope": "zstd1",
        "loss_selection": {
            "kind": "gae_advantage_value_v1",
            "gamma": 1.0,
            "lambda": 0.9,
            "entropy_coefficient": 0.0
        },
        "collection_workers": 4,
        "preparation_workers": 4,
        "max_prepared_tensor_mebibytes": 4096,
        "training_math": "portable-math-v1",
        "trajectory_format": "binary_v1",
        "output_directory": output.join("run"),
        "max_trajectory_batch_mebibytes": 4096,
        "trajectory_archive": {"mode": "light", "sample_interval": 4, "sample_seed": 7},
        "cube_hand_profile": "cube-hand/v2",
        "hand_knowledge_by_name_v2": true
    });
    write_run(&output.join("plain.json"), &run)?;

    // The card table widens the same synthetic weights by one tensor.
    let table = mtg_kernel::card_semantics_e1_cube_v1::declared_config_v1(&repository);
    let request = json!({
        "mode": "attach",
        "source": source,
        "card_semantics": table,
        "output_directory": output.join("table-weights")
    });
    let attached = training::card_semantics_tool_json_v1(&request.to_string())?;
    run["initial_source"]["checkpoint"] = attached["card_semantics"].clone();
    run["card_semantics"] = json!(table);
    write_run(&output.join("table.json"), &run)
}
