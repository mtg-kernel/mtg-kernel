//! The example `cube_builder_decks_v1`, on a made-up list of 400 registry
//! cards: two drafts give 16 lines of 40 names, and a gap or fenced card is in
//! none of them. Wrong arguments and unusable files are refused.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::cube_draft_v1::{
    basic_land_ids, uniform_draft_and_build, CubePool, BASIC_LAND_NAMES,
};
use program::{deck_lines, USAGE};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::PathBuf;

// The program's own source; only its `main` stays unused here.
#[allow(dead_code)]
#[path = "../../examples/cube_builder_decks_v1.rs"]
mod program;

#[test]
fn a_made_up_list_gives_eight_decks_of_forty_names_per_draft() {
    let basics = basic_land_ids().unwrap();
    let names: Vec<&str> = (0u16..)
        .zip(CARD_DEFS.iter())
        .filter(|(id, def)| {
            !def.is_token && !basics.contains(id) && card_id_by_name(def.name) == Some(*id)
        })
        .map(|(_, def)| def.name)
        .take(400)
        .collect();
    // A draft opens 360 different cards, so it needs all that remain.
    let (gaps, rest) = names.split_at(20);
    let (fenced, open) = rest.split_at(20);
    assert_eq!(open.len(), 360);

    let folder = std::env::temp_dir().join(format!("cube-builder-decks-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let file = |name: &str, text: String| -> PathBuf {
        let path = folder.join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let cards = |names: &[&str]| -> Vec<_> {
        let card = |name: &&str| json!({"name": name, "reason": "made up"});
        names.iter().map(card).collect()
    };
    let list = json!({"cards": cards(&names)}).to_string();
    let gaps = json!({"missing": gaps}).to_string();
    let fence = json!({"cards": cards(fenced)}).to_string();
    let pool = CubePool::from_json_texts(&list, &gaps, Some(&fence)).unwrap();
    let list = file("list.json", list);
    let gaps = file("gaps.json", gaps);
    let fence = file("fence.json", fence);
    let absent = folder.join("absent.json");

    let files = [list.clone(), gaps.clone(), fence.clone()];
    let text = deck_lines(&files, 2).unwrap();
    assert!(text.ends_with('\n'));
    assert_eq!(text.lines().count(), 16);
    let known: BTreeSet<&str> = open.iter().copied().chain(BASIC_LAND_NAMES).collect();
    // deal.py seed(["golden", "draft", i]) for i = 0, 1. Check each seat
    // against its card ids. A repeated draft or swapped seats still give
    // the right counts and can agree on the first eight lines of a rerun.
    let mut lines = text.lines();
    for seed in [0x208b_4bc3_9e26_9fa2, 0x7eb9_a5ed_7730_1802] {
        let (_, decks) = uniform_draft_and_build(&pool, seed).unwrap();
        for (seat, deck) in decks.iter().enumerate() {
            let line = lines.next().unwrap();
            let names: Vec<_> = line.split('\t').collect();
            assert_eq!(names.len(), 40);
            assert!(names.iter().all(|name| known.contains(name)), "{line}");
            let expected: Vec<_> = deck
                .card_ids()
                .into_iter()
                .map(|id| CARD_DEFS[usize::from(id)].name)
                .collect();
            assert_eq!(names, expected, "seed {seed}, seat {seat}");
        }
    }
    // The first draft comes first, and a repeat gives the same bytes.
    let first = deck_lines(&files, 1).unwrap();
    assert_eq!(first.lines().count(), 8);
    assert!(text.starts_with(&first));

    // One argument too few or too many, a missing file, and the fence record
    // in the place of the list: its 20 cards are too few for a draft.
    let refused = |files: &[PathBuf]| deck_lines(files, 1).unwrap_err();
    assert_eq!(refused(&[]), USAGE);
    assert_eq!(refused(&files[..2]), USAGE);
    let extra = [list.clone(), gaps.clone(), fence.clone(), fence.clone()];
    assert_eq!(refused(&extra), USAGE);
    assert!(refused(&[list, gaps.clone(), absent]).contains("absent.json"));
    assert!(refused(&[fence.clone(), gaps, fence]).starts_with("draft 0: "));
    std::fs::remove_dir_all(&folder).unwrap();
}
