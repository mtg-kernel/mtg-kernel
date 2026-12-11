//! Append the December Challenge catalog without renumbering the three input
//! registries. The order list assigns IDs, independently of which file owns
//! a recipe. Extend it at the end, including tokens.
use super::{CardJson, CardsFile, EXPECTED_SCHEMA_VERSION};
use serde::Deserialize;
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    version: u32,
    files: Vec<String>,
    order: Vec<String>,
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> T {
    println!("cargo:rerun-if-changed={}", path.display());
    let bytes = fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

pub(super) fn append(root: &Path, cards: &mut Vec<CardJson>) {
    let dir = root.join("data/popular_202612_v1");
    let index: Index = read(&dir.join("index.json"));
    assert_eq!(index.version, 1, "unknown December registry index");
    let mut pending = BTreeMap::new();
    for file in index.files {
        assert_eq!(Path::new(&file).file_name(), Some(file.as_ref()));
        let registry: CardsFile = read(&dir.join(&file));
        assert_eq!(registry.version, EXPECTED_SCHEMA_VERSION, "{file}");
        for card in registry.cards {
            let name = card.name.clone();
            assert!(
                pending.insert(name.clone(), card).is_none(),
                "duplicate {name}"
            );
        }
    }
    for name in index.order {
        cards.push(
            pending
                .remove(&name)
                .unwrap_or_else(|| panic!("missing or repeated December definition {name}")),
        );
    }
    assert!(
        pending.is_empty(),
        "missing December IDs: {:?}",
        pending.keys()
    );
}

/// Exact spellings observed in the Challenge exports. These are import keys,
/// never alternate game names, independent definitions or new face IDs.
pub(super) fn deck_aliases(cards: &[CardJson]) -> BTreeMap<String, String> {
    let aliases: BTreeMap<String, String> =
        serde_json::from_str(include_str!("../data/popular_202612_v1/deck_aliases.json"))
            .expect("invalid December deck import aliases");
    for (source, target) in &aliases {
        assert!(
            !cards.iter().any(|c| c.name == *source),
            "alias shadows {source}"
        );
        assert!(
            cards.iter().any(|c| c.name == *target
                && !c.is_token
                && c.engine_capability == super::EngineCapabilityJson::Full),
            "alias {source} has no supported deck definition {target}"
        );
    }
    aliases
}
