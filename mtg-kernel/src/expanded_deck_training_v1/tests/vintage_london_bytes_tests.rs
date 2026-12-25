//! A `london-v1` game of a build with `eternal-fixtures` keeps the bytes it
//! had before `vintage-london-v1` existed: its states, state hashes, FlatV9
//! numbers, exported observations, opening record and terminal. The digests
//! were made by this same test on the commit before the Vintage opening.

use super::deck_format_tests::episode;
use super::{episode_session_v1, ExpandedDeckListV1};
use crate::card_def::card_id_by_name;
use crate::priority_action_windows_v1::SeatPriorityWindowsV1::EngineWindowsV1;
use crate::rl_session::FastActorResponseV1;
use crate::sideboard::DeckFormatV1::Limited40V1;
use crate::state::SplitMix64;
use sha2::{Digest, Sha256};

/// By seed: the digest of the game's first 220 decisions, and how many of
/// them were pregame.
const BEFORE: [(u64, &str, u32); 3] = [
    (
        5,
        "c96d71a130114a5337adb378efac5fb94cd580819d189ff43c4706178c427074",
        2,
    ),
    (
        6,
        "1277ebf6d9a0f2ae9bf7d554c5847aab1854a804f6f8be1def4eb919a30e9c54",
        4,
    ),
    (
        7,
        "1c60ba37361a8ea0755791f12832a26364524ec469013c3d4bd08418ec7b4b69",
        7,
    ),
];

fn list(label: &str, main: &[(&str, usize)], side: &[(&str, usize)]) -> ExpandedDeckListV1 {
    let cards = |counts: &[(&str, usize)]| {
        let mut list: Vec<u16> = counts
            .iter()
            .flat_map(|&(name, count)| {
                std::iter::repeat_n(card_id_by_name(name).expect("fixture card"), count)
            })
            .collect();
        list.sort_unstable();
        list
    };
    ExpandedDeckListV1 {
        label: label.into(),
        mainboard: cards(main),
        sideboard: cards(side),
    }
}

#[test]
fn vintage_start_london_games_keep_their_bytes() {
    // Both sideboards hold a companion whose condition the deck meets.
    let side = [("Lurrus of the Dream-Den", 1), ("Dismember", 3)];
    let lists = [
        list(
            "black",
            &[
                ("Swamp", 24),
                ("Thoughtseize", 4),
                ("Dark Confidant", 4),
                ("Fatal Push", 4),
                ("Mox Jet", 4),
            ],
            &side,
        ),
        list(
            "white",
            &[
                ("Plains", 24),
                ("Swords to Plowshares", 4),
                ("Thalia, Guardian of Thraben", 4),
                ("Portable Hole", 4),
                ("Mox Pearl", 4),
            ],
            &side,
        ),
    ];
    let mut found = Vec::new();
    for (seed, _, _) in BEFORE {
        let mut spec = episode(lists.clone(), true, Some(Limited40V1));
        spec.seed = seed;
        spec.starting_player = u8::try_from(seed % 2).unwrap();
        spec.cube_flat_action_contract = true;
        spec.flat_v9 = true;
        spec.hand_knowledge_by_name_v2 = true;
        spec.priority_windows = Some([EngineWindowsV1; 2]);
        spec.max_stack_objects = Some(128);
        let mut game = episode_session_v1(&spec, &spec.configurations().unwrap()).unwrap();
        let mut hash = Sha256::new();
        let mut write = |bytes: &[u8]| {
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        let mut picks = SplitMix64::seed(seed);
        let mut pregame = 0;
        for _ in 0..220 {
            let FastActorResponseV1::Decision(d) = game.current_response() else {
                break;
            };
            pregame += u32::from(game.pauper_london_pending_v1());
            write(&serde_json::to_vec(game.game_state()).unwrap());
            write(&game.diagnostic_state_hash().to_le_bytes());
            write(&serde_json::to_vec(&game.flat_v9_observation_json_v1(d).unwrap()).unwrap());
            let tensor = crate::flat_policy_v6::tests::v9_tensors_v1(&game)
                .unwrap()
                .1;
            write(format!("{tensor:?}").as_bytes());
            let pick = picks.next_u64() % u64::from(d.legal_action_count);
            game.step(d.episode_id, d.step, u32::try_from(pick).unwrap())
                .unwrap();
        }
        write(&serde_json::to_vec(game.pauper_opening_record_v1().unwrap()).unwrap());
        write(format!("{:?}", game.current_response()).as_bytes());
        found.push((seed, format!("{:x}", hash.finalize()), pregame));
    }
    // More than two pregame decisions: seeds 6 and 7 take mulligans. Seed 5
    // is the game in which both players keep.
    let before = BEFORE.map(|(seed, digest, pregame)| (seed, digest.to_string(), pregame));
    assert_eq!(found, before);
}
