//! The made-up Cube of the tests, and whole rehearsals on it.

use super::inputs::{measured_policy, own_files};
use super::stop_row::{stop_row, Open, Stop};
use super::*;
use crate::test_temp_dir_v1::TempTestDir;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::io::Write;
use std::sync::Mutex;

/// No build knows this card. Its accent checks that names stay as they are.
const UNKNOWN: &str = "S\u{e9}ance of the Unwritten";

/// Cards that this build knows, in invented groups, and one that it does not
/// know. No card is on the real Cube list. The list order is this order. Random
/// games must end soon, so most cards are cheap creatures and burn, or hurt a
/// player every turn.
const MADE_UP_CUBE: [(&str, &[&str]); 12] = [
    (
        "White",
        &[
            "Journey to Nowhere",
            "Kor Skyfisher",
            "Nova Cleric",
            "Raffine's Informant",
            "Sacred Cat",
            "Samwise the Stouthearted",
            "Sand Scout",
            UNKNOWN,
            "Soltari Monk",
            "Soltari Priest",
            "Squadron Hawk",
            "Thraben Charm",
            "True Believer",
            "White Orchid Phantom",
            "Glint Hawk",
            "Ancient Den",
        ],
    ),
    (
        "Blue",
        &[
            "Augur of Bolas",
            "Azure Beastbinder",
            "Brinebarrow Intruder",
            "Delver of Secrets",
            "Faerie Miscreant",
            "Faerie Seer",
            "Harrier Strix",
            "Humbling Elder",
            "Loki, God of Mischief",
            "Mental Note",
            "Moon-Circuit Hacker",
            "Murmuring Mystic",
            "Narcomoeba",
            "Spellstutter Sprite",
            "Cephalid Coliseum",
        ],
    ),
    (
        "Black",
        &[
            "Cast Down",
            "Cauldron Familiar",
            "Dark Matter Manipulator",
            "Gixian Infiltrator",
            "Knight of Stromgald",
            "Mai, Scornful Striker",
            "Mesmeric Fiend",
            "Nantuko Shade",
            "Ravenous Rats",
            "Stitcher's Supplier",
            "Tourach, Dread Cantor",
            "Vampire's Kiss",
            "Withered Wretch",
            "Eumidian Hatchery",
        ],
    ),
    (
        "Red",
        &[
            "Amped Raptor",
            "Blazing Rootwalla",
            "Clockwork Percussionist",
            "End the Festivities",
            "Galvanic Blast",
            "Goblin Bushwhacker",
            "Goblin Lackey",
            "Goblin Tomb Raider",
            "Gut Shot",
            "Hexing Squelcher",
            "Incinerate",
            "Jackal Pup",
            "K'un-Lun Warrior",
            "Pyrostatic Pillar",
            "Sulfuric Vortex",
            "Veteran Brawlers",
            "Barbarian Ring",
        ],
    ),
    (
        "Green",
        &[
            "Basking Rootwalla",
            "Collector Ouphe",
            "Elves of Deep Shadow",
            "Gladecover Scout",
            "Jaspera Sentinel",
            "Multani's Acolyte",
            "Nyxborn Hydra",
            "Outland Liberator",
            "Scattershot Archer",
            "Thornscape Familiar",
            "Troublemaker Ouphe",
            "Veteran Explorer",
            "Vintara Snapper",
            "Wild Mongrel",
            "Treetop Village",
        ],
    ),
    (
        "Colorless",
        &[
            "Black Vise",
            "Hunter's Blowgun",
            "It That Heralds the End",
            "Lembas",
            "Patchwork Automaton",
            "Phyrexian Revoker",
            "Viridian Longbow",
            "Wastescape Battlemage",
            "City of Brass",
            "Forbidden Orchard",
            "Urza's Tower",
        ],
    ),
    ("Azorius", &["Azorius Guildgate", "Idyllic Beachfront"]),
    ("Dimir", &["Sneaky Snacker", "Contaminated Aquifer"]),
    ("Rakdos", &["Terminate", "Drossforge Bridge"]),
    ("Gruul", &["Burning-Tree Emissary", "Slagwoods Bridge"]),
    ("Izzet", &["Abandon Attachments", "Silverbluff Bridge"]),
    (
        "Multicolor",
        &[
            "Writhing Chrysalis",
            "Bonder's Ornament",
            "Of One Mind",
            "Conduit Pylons",
        ],
    ),
];

/// The files that a deal names, by its keys.
const DEAL_FILES: [(&str, &str); 4] = [
    ("cube_list", "list.json"),
    ("gaps", "gaps.json"),
    ("removals", "removals.json"),
    ("card_ids", "ids.json"),
];

/// The files that a permit names besides the deal.
const PERMIT_FILES: [(&str, &str); 3] = [
    ("pool", "pool.json"),
    ("decks", "decks.jsonl"),
    ("rules", "rules.json"),
];

const DRAFT_RULES: &str = "tools/cube_v1/survey_rules_draft.json";

/// The two deals of a whole rehearsal: the phase and the first game.
const CHAIN_DEALS: [(&str, u64); 2] = [("screen", 2000), ("final", 3000)];

/// The most physical decisions and policy steps of their games. Some of them
/// must end before that.
const CHAIN_LIMITS: [u64; 2] = [500, 2000];

/// One committed run, for tests that cannot play.
const SAMPLE_RUN: &str = "tools/cube_v1/tests/fixtures/survey_run_v1";
/// Its first game, the number of games and the limits. One game ends by itself
/// just before the limit, and the others reach it.
const SAMPLE_DEAL: (u64, u64, [u64; 2]) = (4000, 3, [300, 1200]);

/// The files of a run folder that depend only on the inputs.
const INPUT_ONLY: [&str; 4] = [
    "start_checks.json",
    "games.jsonl",
    "stops.jsonl",
    "ledger.jsonl",
];

/// One permit and all its files, before they are written.
pub(super) struct Kit {
    /// The files of the two tables above.
    pub(super) files: BTreeMap<&'static str, Vec<u8>>,
    /// Without the four references, which [`Kit::write`] adds.
    pub(super) deal: Value,
    pub(super) permit: Value,
}

/// A kit on disk, in a folder of its own.
pub(super) struct Case {
    pub(super) folder: TempTestDir,
    pub(super) permit: PathBuf,
    pub(super) sha256: String,
    /// The run folder that the permit names.
    pub(super) run: PathBuf,
}

impl Kit {
    fn new(base: &FrozenPlayPolicyV1, deal: Value) -> Self {
        Self {
            files: BTreeMap::from([("rules.json", repo_file(DRAFT_RULES))]),
            deal,
            permit: json!({
                "schema": "cube_survey_permit/v1",
                "phase": "screen",
                "workers": 1,
                "source_commit": null,
                "executable_sha256": null,
                "policy": measured_policy(base),
                "approvals": [],
                "out_dir": "run",
            }),
        }
    }

    /// The committed sample deal. Its cards are invented, so no build can play
    /// it.
    pub(super) fn sample(base: &FrozenPlayPolicyV1) -> Self {
        let file = |name: &str| {
            repo_file(&format!(
                "tools/cube_v1/tests/fixtures/survey_deal_v1/{name}"
            ))
        };
        let mut kit = Self::new(base, serde_json::from_slice(&file("deal.json")).unwrap());
        for name in [
            "list.json",
            "gaps.json",
            "removals.json",
            "ids.json",
            "pool.json",
            "decks.jsonl",
        ] {
            kit.files.insert(name, file(name));
        }
        kit
    }

    /// A rehearsal on the made-up Cube, for tests that play no real game.
    pub(super) fn made_up(base: &FrozenPlayPolicyV1, first: u64, count: u64) -> Self {
        Self::playable(base, first, count, [100, 200])
    }

    /// The same with limits on the physical decisions and the policy steps. The
    /// pool and the decks are the ones that the program itself would write.
    pub(super) fn playable(
        base: &FrozenPlayPolicyV1,
        first: u64,
        count: u64,
        [physical, steps]: [u64; 2],
    ) -> Self {
        let mut kit = Self::new(
            base,
            json!({
                "schema": "cube_survey_deal/v1",
                "purpose": "rehearsal",
                "first": first,
                "count": count,
                "max_physical_decisions": physical,
                "max_policy_steps": steps,
                "reference_card_ids": null,
                "approvals": [],
            }),
        );
        let rows = || {
            MADE_UP_CUBE
                .iter()
                .flat_map(|(group, names)| names.iter().map(move |name| (*name, *group)))
        };
        let cards: Vec<Value> = rows()
            .map(|(name, group)| json!({"name": name, "group": group}))
            .collect();
        let ids: Vec<Value> = rows()
            .map(|row| row.0)
            .chain(BASIC_NAMES)
            .map(|name| {
                let own = build_lookup(name);
                json!({
                    "name": name,
                    "card_id": own.map(|own| own.0),
                    "is_land": own.is_some_and(|own| own.1),
                    "has_definition": own.is_some(),
                })
            })
            .collect();
        for (name, value) in [
            (
                "list.json",
                json!({"schema": "cube_list/v1", "cards": cards}),
            ),
            (
                "gaps.json",
                json!({
                    "schema": "cube_coverage_gaps/v1",
                    "partial": ["Murmuring Mystic", "Of One Mind"],
                    "fdn_only": ["Lembas"],
                    "missing": [UNKNOWN, "Bonder's Ornament"],
                }),
            ),
            // With the gaps and the last group, every mix of the three reasons
            // occurs.
            (
                "removals.json",
                json!([
                    "Glint Hawk",
                    "Murmuring Mystic",
                    "Urza's Tower",
                    "Bonder's Ornament",
                    "Conduit Pylons",
                ]),
            ),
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
        kit.files.insert("pool.json", Vec::new());
        kit.files.insert("decks.jsonl", Vec::new());
        let case = kit.write(&unchanged);
        let (pool, decks) = own_files(&case.folder.join("deal.json"));
        kit.files.insert("pool.json", pool);
        kit.files.insert("decks.jsonl", decks);
        kit
    }

    /// Writes every file but the permit into `folder`, and returns the permit,
    /// which names them. `edit` gets each file by name before its digest is
    /// taken, and a file is written after those that it names. So every digest
    /// fits, whatever was edited.
    fn write_files(&self, folder: &Path, edit: &dyn Fn(&str, &mut Vec<u8>)) -> Value {
        let put = |name: &str, mut bytes: Vec<u8>| {
            edit(name, &mut bytes);
            fs::write(folder.join(name), &bytes).unwrap();
            json!({"path": name, "sha256": sha(&bytes)})
        };
        let mut deal = self.deal.clone();
        for (key, name) in DEAL_FILES {
            deal[key] = put(name, self.files[name].clone());
        }
        let mut permit = self.permit.clone();
        permit["deal"] = put("deal.json", canonical(&deal));
        for (key, name) in PERMIT_FILES {
            permit[key] = put(name, self.files[name].clone());
        }
        permit
    }

    /// Writes everything into a new folder, the permit last.
    pub(super) fn write(&self, edit: &dyn Fn(&str, &mut Vec<u8>)) -> Case {
        let folder = TempTestDir::new_v1("cube-survey");
        let mut permit = canonical(&self.write_files(&folder, edit));
        edit("permit.json", &mut permit);
        fs::write(folder.join("permit.json"), &permit).unwrap();
        Case {
            permit: folder.join("permit.json"),
            sha256: sha(&permit),
            run: folder.join("run"),
            folder,
        }
    }
}

/// The edit that changes nothing.
pub(super) fn unchanged(_: &str, _: &mut Vec<u8>) {}

/// The real program with `play` in place of the play loop, as in a hosted job.
/// A small committed file stands in for the executable, because only its digest
/// is used.
pub(super) fn program<'a>(base: &'a FrozenPlayPolicyV1, play: &'a Play<'a>) -> Program<'a> {
    Program {
        hosted: true,
        executable: Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(DRAFT_RULES),
        play,
        ..Program::real(base).unwrap()
    }
}

/// The names in a folder, ascending.
pub(super) fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

pub(super) fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn issue1342_survey_rehearsal_cube_is_made_up_and_playable() {
    let real = inputs::real_rows().unwrap();
    assert_eq!(real.len(), 540);
    let real_names: BTreeSet<&str> = real.iter().map(|row| row.0.as_str()).collect();
    let mut seen = BTreeSet::new();
    for (group, names) in MADE_UP_CUBE {
        for name in names {
            assert!(seen.insert(*name), "{name} is there twice");
            assert!(!real_names.contains(name), "{name} is on the real list");
            assert_eq!(build_lookup(name).is_none(), *name == UNKNOWN, "{name}");
        }
        assert!(group_colours(group).is_ok(), "{group}");
    }
}

fn draft_rules() -> Value {
    serde_json::from_slice(&repo_file(DRAFT_RULES)).unwrap()
}

fn widths(rules: &Value) -> Vec<u64> {
    serde_json::from_value(rules["screen_workers"].clone()).unwrap()
}

/// Writes the files of a whole rehearsal, as the draft rules ask for it. The
/// folder `screen` has one deal and a permit for every screen and repeat. The
/// folder `final` has another deal and a permit for every width that the screens
/// can choose. The run `w4` belongs to `w4.permit.json`.
fn write_chain(base: &FrozenPlayPolicyV1, folder: &Path) {
    let rules = draft_rules();
    for (phase, first) in CHAIN_DEALS {
        let folder = folder.join(phase);
        fs::create_dir(&folder).unwrap();
        let count = rules[format!("{phase}_count")].as_u64().unwrap();
        let kit = Kit::playable(base, first, count, CHAIN_LIMITS);
        let mut permit = kit.write_files(&folder, &unchanged);
        let mut runs: Vec<(String, &str, u64)> = widths(&rules)
            .into_iter()
            .map(|workers| (format!("w{workers}"), phase, workers))
            .collect();
        if phase == "screen" {
            let repeats = 1..=rules["repeats"].as_u64().unwrap();
            runs.extend(repeats.map(|repeat| (format!("r{repeat}"), "repeat", 1)));
        }
        for (out_dir, phase, workers) in runs {
            permit["out_dir"] = json!(out_dir);
            permit["phase"] = json!(phase);
            permit["workers"] = json!(workers);
            let name = format!("{out_dir}.permit.json");
            fs::write(folder.join(name), canonical(&permit)).unwrap();
        }
    }
}

/// Writes the files for the rehearsal in `tools/cube_v1/SURVEY_RUNBOOK.md`. It
/// is no test, and it plays nothing.
#[test]
#[ignore = "writes into the new folder CUBE_SURVEY_V2_REHEARSAL_DIR"]
fn cube_survey_v2_rehearsal_files() {
    let folder = std::env::var_os("CUBE_SURVEY_V2_REHEARSAL_DIR")
        .expect("the variable CUBE_SURVEY_V2_REHEARSAL_DIR is not set");
    fs::create_dir(&folder).unwrap();
    write_chain(&flat_v9_policy(), Path::new(&folder));
}

/// The rows of a JSON Lines file.
fn rows(bytes: &[u8]) -> Vec<Value> {
    bytes
        .split(|byte| *byte == b'\n')
        .filter(|row| !row.is_empty())
        .map(|row| serde_json::from_slice(row).unwrap())
        .collect()
}

/// Everything that a survey runs, with the real program: the screens, the
/// repeats, and one final run on the width of the fastest screen.
#[test]
fn issue1342_survey_rehearsal_plays_the_whole_chain() {
    let base = flat_v9_policy();
    let program = Program::real(&base).unwrap();
    let folder = TempTestDir::new_v1("cube-survey-chain");
    write_chain(&base, &folder);
    let run = |name: &str| {
        let permit = folder.join(format!("{name}.permit.json"));
        let sha256 = sha(&fs::read(&permit).unwrap());
        execute(&program, &permit, &sha256).unwrap_or_else(|error| panic!("{name}: {error}"));
        folder.join(name)
    };
    let read = |run: &Path, name: &str| fs::read(run.join(name)).unwrap();

    let rules = draft_rules();
    let widths = widths(&rules);
    let screens: Vec<PathBuf> = widths
        .iter()
        .map(|workers| run(&format!("screen/w{workers}")))
        .collect();
    let first = &screens[0];
    for name in INPUT_ONLY {
        let bytes = read(first, name);
        for screen in &screens[1..] {
            assert!(read(screen, name) == bytes, "{name}: {}", screen.display());
        }
    }
    for repeat in 1..=rules["repeats"].as_u64().unwrap() {
        let repeat = run(&format!("screen/r{repeat}"));
        for name in INPUT_ONLY {
            let mut due = read(first, name);
            // The rows of index 0. `start_checks.json` is the same as a whole.
            if name.ends_with(".jsonl") {
                let mut rows = rows(&due);
                rows.retain(|row| row["index"] == 0);
                let rows: Vec<Vec<u8>> = rows.iter().map(canonical).collect();
                due = rows.join(&b'\n');
            }
            assert!(read(&repeat, name) == due, "{name}: {}", repeat.display());
        }
    }
    // Section 8.2: the lower width, if two screens took equally long.
    let elapsed = |run: &Path| read_json(&run.join("timing.json"))["elapsed_ns"].as_u64();
    let fastest = widths
        .iter()
        .zip(&screens)
        .min_by_key(|(_, screen)| elapsed(screen))
        .unwrap();
    let last = run(&format!("final/w{}", fastest.0));

    let mut games = rows(&read(first, "games.jsonl"));
    games.extend(rows(&read(&last, "games.jsonl")));
    let classes: Vec<String> = games
        .iter()
        .map(|game| format!("{} {} {}", game["seed"], game["class"], game["counters"]))
        .collect();
    let count = |class: &str| games.iter().filter(|game| game["class"] == class).count();
    assert_eq!(count("broken_check"), 0, "{classes:#?}");
    // Some games reach a limit, and some end before it.
    let limit = count("terminal_limit");
    assert!((1..games.len()).contains(&limit), "{classes:#?}");
}

/// Plays a game again without the policy, whose own choice is never played.
/// `look` gets the stop row that each decision would leave.
pub(super) fn walk(game: &Game, look: &mut dyn FnMut(&Value)) -> RlSessionTerminalV1 {
    let decks = game.episode.configurations().unwrap();
    let mut session = episode_session_v1(&game.episode, &decks).unwrap();
    let mut uniform = SplitMix64::seed(game.episode.seed ^ UNIFORM_STREAM);
    let stop = Stop::new("terminal_limit", "terminal", "");
    loop {
        let decision = match session.current_response() {
            FastActorResponseV1::Decision(decision) => decision,
            FastActorResponseV1::Terminal(ending) => return ending,
        };
        let mut open = Open::new(&decision);
        open.read_menu(&session);
        open.read_shown(&session);
        let choice = (uniform.next_u64() % u64::from(decision.legal_action_count)) as u32;
        let last = [open.applied(choice), Value::Null];
        look(&stop_row(&stop, &Value::Null, open, last));
        session
            .step(decision.episode_id, decision.step, choice)
            .unwrap();
    }
}

/// What a play loop leaves that only looks at a game.
pub(super) fn not_recorded(game: &Game) -> Played {
    Played {
        game: json!({
            "index": game.index,
            "class": "natural",
            "ledger_rows": 0,
            "ledger_sha256": sha(b""),
        }),
        stop: None,
    }
}

/// By form of the menu and action kind: all references of section 7.5, those
/// without a `name` and those without a `live_name`. The same for the sources
/// of the chosen actions.
pub(super) type Names = BTreeMap<String, [u64; 3]>;

pub(super) fn count_names(row: &Value, names: &mut Names) {
    let mut add = |form: &str, action: &Value, card: &Value| {
        let kind = action["action_kind"].as_str().unwrap();
        let counts = names.entry(format!("{form} {kind}")).or_default();
        counts[0] += 1;
        counts[1] += u64::from(card["name"].is_null());
        counts[2] += u64::from(card["live_name"].is_null());
    };
    for card in row["refs"].as_array().unwrap() {
        let form = card["in"].as_str().unwrap();
        let action = card["action"].as_u64().unwrap() as usize;
        add(form, &row[form][action], card);
    }
    let last = &row["last_applied"];
    if !last["source"].is_null() {
        add("source", &last["semantic"], &last["source"]);
    }
}

/// Section 8.2 makes a stopped game void if one card in its menu has no name.
/// So in ordinary games no name may be missing.
#[test]
fn issue1342_survey_rehearsal_names_every_card() {
    let base = flat_v9_policy();
    let names = Mutex::new(Names::new());
    let play =
        |_: &FrozenPlayPolicyV1, game: &Game, _: &mut LedgerSink<'_>| -> Result<Played, String> {
            walk(game, &mut |row| {
                count_names(row, &mut names.lock().unwrap());
            });
            Ok(not_recorded(game))
        };
    let rules = draft_rules();
    for (phase, first) in CHAIN_DEALS {
        let count = rules[format!("{phase}_count")].as_u64().unwrap();
        let mut kit = Kit::playable(&base, first, count, CHAIN_LIMITS);
        kit.permit["workers"] = json!(4);
        let case = kit.write(&unchanged);
        execute(&program(&base, &play), &case.permit, &case.sha256).unwrap();
    }
    let names = names.into_inner().unwrap();
    assert!(!names.is_empty());
    assert!(
        names
            .values()
            .all(|[_, name, live_name]| name + live_name == 0),
        "all, without name, without live_name: {names:#?}"
    );
}

/// The files of one run by their paths: its inputs, its folder and what the
/// launcher adds.
fn files_of_run(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    for place in ["", "run/"] {
        // A folder that is not there has no files.
        for entry in fs::read_dir(folder.join(place)).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_file() {
                let name = path.file_name().unwrap().to_str().unwrap();
                files.insert(format!("{place}{name}"), fs::read(&path).unwrap());
            }
        }
    }
    files
}

/// Changes every row of one file. A row that is not canonical stays as it is.
fn edit_rows(files: &mut BTreeMap<String, Vec<u8>>, name: &str, edit: impl Fn(&mut Value)) {
    let Some(bytes) = files.get_mut(&format!("run/{name}")) else {
        return;
    };
    let rows: Vec<Vec<u8>> = bytes
        .split(|byte| *byte == b'\n')
        .map(|row| {
            let mut value: Value = serde_json::from_slice(row).unwrap_or_default();
            if canonical(&value) != row {
                return row.to_vec();
            }
            edit(&mut value);
            canonical(&value)
        })
        .collect();
    *bytes = rows.join(&b'\n');
}

/// The files without what two runs may differ in: the time, the digest of the
/// executable, and what `finished.json` says about files that hold one of them.
/// The scores use the system's own `tanh`, and the sample is from Linux on
/// x86-64. So any other system leaves out the scores too.
fn settled(mut files: BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    let mut free = vec![
        ("started.json", vec!["executable_sha256"]),
        ("timing.json", vec!["elapsed_ns"]),
    ];
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        let scores = vec!["logit_bits", "value_bits", "policy_choice"];
        free.push(("ledger.jsonl", scores));
        free.push(("games.jsonl", vec!["ledger_sha256"]));
    }
    let clear = |row: &mut Value, keys: &[&str]| {
        for key in keys {
            if let Some(value) = row.get_mut(key) {
                *value = Value::Null;
            }
        }
    };
    for (name, keys) in &free {
        edit_rows(&mut files, name, |row| clear(row, keys));
    }
    edit_rows(&mut files, "finished.json", |finished| {
        for row in finished["files"].as_array_mut().into_iter().flatten() {
            if free.iter().any(|(name, _)| row["name"] == *name) {
                clear(row, &["bytes", "sha256"]);
            }
        }
    });
    files
}

/// Prints files so that they can be taken from the log of a hosted job. What
/// follows the marks is one base64 text: the gzip of a JSON object with the
/// content of every path.
pub(super) fn print_files(files: &BTreeMap<String, Vec<u8>>) {
    let texts: BTreeMap<&String, &str> = files
        .iter()
        .map(|(name, bytes)| (name, std::str::from_utf8(bytes).unwrap()))
        .collect();
    let mut gzip = GzEncoder::new(Vec::new(), Compression::best());
    gzip.write_all(&canonical(&json!(texts))).unwrap();
    let text = STANDARD.encode(gzip.finish().unwrap());
    for line in text.as_bytes().chunks(1000) {
        println!("survey_run_v1:{}", std::str::from_utf8(line).unwrap());
    }
}

/// One final run, which the reader can judge alone, as the launcher leaves it.
pub(super) fn sample_run(
    base: &FrozenPlayPolicyV1,
    (first, count, limits): (u64, u64, [u64; 2]),
) -> BTreeMap<String, Vec<u8>> {
    let mut kit = Kit::playable(base, first, count, limits);
    let mut rules = draft_rules();
    rules["final_count"] = json!(count);
    kit.files.insert("rules.json", canonical(&rules));
    kit.permit["phase"] = json!("final");
    kit.permit["workers"] = json!(2);
    let case = kit.write(&unchanged);
    let program = Program::real(base).unwrap();
    execute(&program, &case.permit, &case.sha256).unwrap();
    // The launcher's own log would hold times. This one has no line break, which
    // a checkout could change.
    let log = b"Made by a test, without the launcher.";
    let exit = json!({
        "schema": "cube_survey_exit/v1",
        "permit_sha256": case.sha256,
        "exit_code": 0,
        "log_sha256": sha(log),
    });
    fs::write(case.folder.join("run.log"), log).unwrap();
    fs::write(case.folder.join("run.exit.json"), canonical(&exit)).unwrap();
    files_of_run(&case.folder)
}

#[test]
fn issue1342_survey_rehearsal_remakes_the_committed_run() {
    let own = sample_run(&flat_v9_policy(), SAMPLE_DEAL);
    let sizes: Vec<(&String, usize)> = own.iter().map(|(name, file)| (name, file.len())).collect();
    let size: usize = sizes.iter().map(|(_, size)| size).sum();
    assert!(size <= 1_000_000, "{size} bytes: {sizes:#?}");
    let games = rows(&own["run/games.jsonl"]);
    let classes: BTreeSet<&str> = games
        .iter()
        .filter_map(|game| game["class"].as_str())
        .collect();
    assert!(
        classes.contains("natural") && classes.contains("terminal_limit"),
        "{classes:?}"
    );
    let committed = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(SAMPLE_RUN);
    let given = settled(files_of_run(&committed));
    let due = settled(own.clone());
    let names: BTreeSet<&String> = given.keys().chain(due.keys()).collect();
    let differ: Vec<&String> = names
        .into_iter()
        .filter(|name| given.get(*name) != due.get(*name))
        .collect();
    if !differ.is_empty() {
        print_files(&own);
        panic!(
            "{SAMPLE_RUN} differs in {differ:?}. If that is meant, replace the whole folder, \
             as the last section of tools/cube_v1/SURVEY_RUNBOOK.md says"
        );
    }
}

/// The launcher and the runbook name the two ignored entries. If one of them had
/// another name, no test would match and the program would still pass.
#[test]
fn issue1342_survey_rehearsal_tools_name_the_real_entries() {
    let here = module_path!().split_once("::").unwrap().1;
    let parent = here.strip_suffix("rehearsal").unwrap();
    let launcher = [
        format!("\"{parent}run::cube_survey_v2_run\""),
        "\"CUBE_SURVEY_V2_PERMIT\"".to_owned(),
        "\"CUBE_SURVEY_V2_PERMIT_SHA256\"".to_owned(),
    ];
    let runbook = [
        format!("{here}::cube_survey_v2_rehearsal_files"),
        "CUBE_SURVEY_V2_REHEARSAL_DIR".to_owned(),
        "tools/cube_v1/survey_launch.py".to_owned(),
    ];
    for (file, names) in [
        ("survey_launch.py", launcher),
        ("SURVEY_RUNBOOK.md", runbook),
    ] {
        let text = String::from_utf8(repo_file(&format!("tools/cube_v1/{file}"))).unwrap();
        for name in names {
            assert!(text.contains(&name), "{file} does not name {name}");
        }
    }
}
