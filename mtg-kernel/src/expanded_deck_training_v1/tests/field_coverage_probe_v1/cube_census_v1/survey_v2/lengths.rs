//! Temporary. It measures made-up games, so that the rehearsal's limits can be
//! set from numbers. The next commit takes it away again.

use super::inputs::own_files;
use super::rehearsal::{
    count_names, not_recorded, print_files, program, sample_run, unchanged, walk, Kit, Names,
};
use super::*;
use std::sync::Mutex;
use std::time::Instant;

const GROUPS: [(&str, &str); 16] = [
    ("", "Colorless"),
    ("W", "White"),
    ("U", "Blue"),
    ("B", "Black"),
    ("R", "Red"),
    ("G", "Green"),
    ("WU", "Azorius"),
    ("UB", "Dimir"),
    ("BR", "Rakdos"),
    ("RG", "Gruul"),
    ("WG", "Selesnya"),
    ("WB", "Orzhov"),
    ("UR", "Izzet"),
    ("BG", "Golgari"),
    ("WR", "Boros"),
    ("UG", "Simic"),
];

#[derive(Default)]
struct Seen {
    /// By game number: how it ended, its physical decisions and policy steps.
    games: BTreeMap<u64, (String, u64, u64)>,
    decisions: u64,
    /// Decisions whose stop row would not have every name.
    incomplete: u64,
    names: Names,
    examples: BTreeMap<String, Vec<String>>,
}

impl Seen {
    fn add(&mut self, row: &Value) {
        self.decisions += 1;
        self.incomplete += u64::from(row["cards_complete"] != true);
        count_names(row, &mut self.names);
        for card in row["refs"].as_array().unwrap() {
            if card["name"].is_null() || card["live_name"].is_null() {
                let form = card["in"].as_str().unwrap();
                let action = &row[form][card["action"].as_u64().unwrap() as usize];
                let kind = format!("{form} {} {}", action["action_kind"], card["role"]);
                let examples = self.examples.entry(kind).or_default();
                if examples.len() < 2 {
                    examples.push(format!("{card} in {action}"));
                }
            }
        }
    }

    fn merge(&mut self, other: Self) {
        self.decisions += other.decisions;
        self.incomplete += other.incomplete;
        for (kind, counts) in other.names {
            let sums = self.names.entry(kind).or_default();
            for (sum, count) in sums.iter_mut().zip(counts) {
                *sum += count;
            }
        }
        for (kind, lines) in other.examples {
            let all = self.examples.entry(kind).or_default();
            all.extend(lines);
            all.truncate(2);
        }
    }
}

/// Every card that this build plays in full and that is not on the real list.
fn wide_kit(base: &FrozenPlayPolicyV1, first: u64, count: u64, limits: [u64; 2]) -> Kit {
    let mut kit = Kit::playable(base, first, count, limits);
    let real = inputs::real_rows().unwrap();
    let real: BTreeSet<&str> = real.iter().map(|row| row.0.as_str()).collect();
    let mut cards = Vec::new();
    let mut ids = Vec::new();
    for file in ["data/cards_v1.json", "data/eternal_v1/cards_v1.json"] {
        let file: Value = serde_json::from_slice(&repo_file(file)).unwrap();
        for card in file["cards"].as_array().unwrap() {
            let name = card["name"].as_str().unwrap();
            let usable = card["engine_capability"] == "full"
                && card["is_token"] != true
                && !real.contains(name)
                && !BASIC_NAMES.contains(&name);
            let Some((id, land)) = build_lookup(name).filter(|_| usable) else {
                continue;
            };
            let colours: String = ["W", "U", "B", "R", "G"]
                .into_iter()
                .filter(|colour| card["colors"].as_array().unwrap().contains(&json!(colour)))
                .collect();
            let group = GROUPS.iter().find(|group| group.0 == colours);
            let group = group.map_or("Multicolor", |group| group.1);
            cards.push(json!({"name": name, "group": group}));
            ids.push(json!({
                "name": name, "card_id": id, "is_land": land, "has_definition": true,
            }));
        }
    }
    println!("the wide list has {} rows", cards.len());
    for name in BASIC_NAMES {
        let (id, land) = build_lookup(name).unwrap();
        ids.push(json!({
            "name": name, "card_id": id, "is_land": land, "has_definition": true,
        }));
    }
    for (name, value) in [
        (
            "list.json",
            json!({"schema": "cube_list/v1", "cards": cards}),
        ),
        (
            "gaps.json",
            json!({
                "schema": "cube_coverage_gaps/v1",
                "partial": [], "fdn_only": [], "missing": [],
            }),
        ),
        ("removals.json", json!([])),
        (
            "ids.json",
            json!({
                "schema": "cube_card_ids/v1",
                "kernel_carddb_hash": format!("{KERNEL_CARDDB_HASH:016x}"),
                "cards": ids,
            }),
        ),
    ] {
        kit.files.insert(name, canonical(&value));
    }
    let case = kit.write(&unchanged);
    let (pool, decks) = own_files(&case.folder.join("deal.json"));
    kit.files.insert("pool.json", pool);
    kit.files.insert("decks.jsonl", decks);
    kit
}

fn observe(base: &FrozenPlayPolicyV1, name: &str, mut kit: Kit) -> Seen {
    let begin = Instant::now();
    kit.permit["workers"] = json!(4);
    let case = kit.write(&unchanged);
    let seen = Mutex::new(Seen::default());
    let play =
        |_: &FrozenPlayPolicyV1, game: &Game, _: &mut LedgerSink<'_>| -> Result<Played, String> {
            let mut own = Seen::default();
            let ending = catch_unwind(AssertUnwindSafe(|| walk(game, &mut |row| own.add(row))));
            let steps = own.decisions;
            let ending = match ending {
                Ok(ending) => (
                    format!("{:?}", ending.terminal_classification),
                    ending.physical_decision_count,
                    ending.policy_step_count,
                ),
                Err(payload) => (format!("panic {}", panic_message(&*payload)), 0, steps),
            };
            let mut seen = seen.lock().unwrap();
            seen.merge(own);
            seen.games.insert(game.episode.seed, ending);
            Ok(not_recorded(game))
        };
    execute(&program(base, &play), &case.permit, &case.sha256).unwrap();

    let seen = seen.into_inner().unwrap();
    let mut classes: BTreeMap<&str, u64> = BTreeMap::new();
    for game in seen.games.values() {
        *classes.entry(&game.0).or_default() += 1;
    }
    let mut lengths: Vec<[u64; 3]> = seen
        .games
        .iter()
        .filter(|(_, game)| game.0 == "Natural")
        .map(|(seed, game)| [game.1, game.2, *seed])
        .collect();
    lengths.sort_unstable();
    println!("== {name}: {classes:?} in {:?}", begin.elapsed());
    for part in 0..=10 {
        if let Some(last) = lengths.len().checked_sub(1) {
            let [physical, steps, seed] = lengths[last * part / 10];
            println!("{part}/10: {physical} physical decisions, {steps} steps, game {seed}");
        }
    }
    println!(
        "{} decisions, {} without every name",
        seen.decisions, seen.incomplete
    );
    println!("all, without name, without live_name:");
    for (kind, counts) in &seen.names {
        println!("  {kind}: {counts:?}");
    }
    println!("{:#?}", seen.examples);
    seen
}

/// Looks for a game that ends early by itself, and prints a run that starts
/// with it.
fn print_sample(base: &FrozenPlayPolicyV1, seen: &Seen) {
    let mut natural: Vec<(u64, u64)> = seen
        .games
        .iter()
        .filter(|(_, game)| game.0 == "Natural")
        .map(|(seed, game)| (game.2, *seed))
        .collect();
    natural.sort_unstable();
    println!("steps and game: {:?}", &natural[..natural.len().min(40)]);
    let mut printed = false;
    for (_, first) in natural.into_iter().take(6) {
        let limit = (seen.games[&first].1 / 10 + 1) * 10;
        for count in [4, 3, 2] {
            let run = sample_run(base, (first, count, [limit, 4 * limit]));
            let size: usize = run.values().map(Vec::len).sum();
            let classes: Vec<Value> = run["run/games.jsonl"]
                .split(|byte| *byte == b'\n')
                .map(|row| serde_json::from_slice::<Value>(row).unwrap())
                .map(|game| json!([game["class"], game["counters"], game["ledger_rows"]]))
                .collect();
            println!("sample {first} {count} [{limit}, {}]: {size}", 4 * limit);
            println!("  {}", json!(classes));
            if !printed && size <= 800_000 {
                printed = true;
                println!("this one:");
                print_files(&run);
                break;
            }
        }
    }
}

#[test]
fn issue1342_survey_lengths_of_made_up_games() {
    let base = flat_v9_policy();
    // No game of the made-up Cube should reach these.
    let far = [10_000, 40_000];
    for (name, first, count) in [("screen", 2000, 4), ("final", 3000, 8)] {
        let seen = observe(&base, name, Kit::playable(&base, first, count, far));
        println!("{:#?}", seen.games);
    }
    let seen = observe(&base, "search", Kit::playable(&base, 5000, 300, far));
    print_sample(&base, &seen);
    observe(&base, "wide", wide_kit(&base, 6000, 300, [2000, 8000]));
    panic!("this test only prints");
}
