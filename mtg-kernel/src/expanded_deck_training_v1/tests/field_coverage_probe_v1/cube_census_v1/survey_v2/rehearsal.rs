//! The made-up Cube of the tests, and the files of a rehearsal on it.

use super::inputs::{measured_policy, own_files};
use super::*;
use crate::test_temp_dir_v1::TempTestDir;

/// No build knows this card. Its accent checks that names stay as they are.
const UNKNOWN: &str = "S\u{e9}ance of the Unwritten";

/// Cards that this build knows, in invented groups, and one that it does not
/// know. No card is on the real Cube list. The list order is this order.
const MADE_UP_CUBE: [(&str, &[&str]); 12] = [
    (
        "White",
        &[
            "Dust to Dust",
            "Guardian of the Guildpact",
            "Journey to Nowhere",
            "Outlaw Medic",
            "Prismatic Strands",
            "Sacred Cat",
            UNKNOWN,
            "Squadron Hawk",
            "Thraben Charm",
            "Glint Hawk",
        ],
    ),
    (
        "Blue",
        &[
            "Annul",
            "Cryptic Serpent",
            "Deep Analysis",
            "Delver of Secrets",
            "Envelop",
            "Faerie Miscreant",
            "Faerie Seer",
            "Force Spike",
            "Harrier Strix",
            "Hydroblast",
            "Mental Note",
            "Murmuring Mystic",
            "Spellstutter Sprite",
            "Tolarian Terror",
            "Seat of the Synod",
        ],
    ),
    (
        "Black",
        &[
            "Blood Fountain",
            "Cast Down",
            "Dread Return",
            "Extract a Confession",
            "Faerie Macabre",
            "Fanatical Offering",
            "Fume Spitter",
            "Gixian Infiltrator",
            "Gurmag Angler",
            "Lotleth Giant",
            "Mesmeric Fiend",
            "Refurbished Familiar",
            "Suffocating Fumes",
            "Vault of Whispers",
            "Bojuka Bog",
        ],
    ),
    (
        "Red",
        &[
            "Breath Weapon",
            "Clockwork Percussionist",
            "End the Festivities",
            "Experimental Synthesizer",
            "Fiery Temper",
            "Galvanic Blast",
            "Goblin Bushwhacker",
            "Goblin Tomb Raider",
            "Gut Shot",
            "Guttersnipe",
            "Highway Robbery",
            "Kessig Flamebreather",
            "Masked Meower",
            "Reckless Impulse",
            "Great Furnace",
        ],
    ),
    (
        "Green",
        &[
            "Avenging Hunter",
            "Fyndhorn Elves",
            "Lead the Stampede",
            "Masked Vandal",
            "Nyxborn Hydra",
            "Overgrown Battlement",
            "Priest of Titania",
            "Sagu Wildling",
            "Spinewoods Paladin",
            "Timberwatch Elf",
            "Vitu-Ghazi Inspector",
            "Wall of Roots",
            "Wellwisher",
            "Winding Way",
            "Gingerbread Cabin",
        ],
    ),
    (
        "Colorless",
        &[
            "Barrels of Blasting Jelly",
            "Hunter's Blowgun",
            "Ichor Wellspring",
            "Lembas",
            "Myr Enforcer",
            "Nihil Spellbomb",
            "Relic of Progenitus",
            "Viridian Longbow",
            "Twisted Landscape",
            "Urza's Mine",
            "Urza's Power Plant",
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
            files: BTreeMap::from([(
                "rules.json",
                repo_file("tools/cube_v1/survey_rules_draft.json"),
            )]),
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

    /// A rehearsal on the made-up Cube, with the pool and decks that the
    /// program itself would write.
    pub(super) fn made_up(base: &FrozenPlayPolicyV1, first: u64, count: u64) -> Self {
        let mut kit = Self::new(
            base,
            json!({
                "schema": "cube_survey_deal/v1",
                "purpose": "rehearsal",
                "first": first,
                "count": count,
                "max_physical_decisions": 100,
                "max_policy_steps": 200,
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
        let case = kit.write(&|_, _| {});
        let (pool, decks) = own_files(&case.folder.join("deal.json"));
        kit.files.insert("pool.json", pool);
        kit.files.insert("decks.jsonl", decks);
        kit
    }

    /// Writes every file into a new folder. `edit` gets each one by name before
    /// its digest is taken, and a file is written after those that it names. So
    /// every digest fits, whatever was edited.
    pub(super) fn write(&self, edit: &dyn Fn(&str, &mut Vec<u8>)) -> Case {
        let folder = TempTestDir::new_v1("cube-survey");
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
        let own = put("permit.json", canonical(&permit));
        Case {
            permit: folder.join("permit.json"),
            sha256: own["sha256"].as_str().unwrap().to_owned(),
            run: folder.join("run"),
            folder,
        }
    }
}

/// The real program with `play` in place of the play loop, as in a hosted job.
/// A small committed file stands in for the executable, because only its digest
/// is used.
pub(super) fn program<'a>(base: &'a FrozenPlayPolicyV1, play: &'a Play<'a>) -> Program<'a> {
    Program {
        hosted: true,
        executable: Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tools/cube_v1/survey_rules_draft.json"),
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
