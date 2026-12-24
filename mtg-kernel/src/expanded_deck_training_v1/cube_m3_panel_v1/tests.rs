//! Names and weights are made up, and the decks are single basic lands or
//! checked-in lists. `by_hand` plays every game a second time without the
//! player's code. The dealer's numbers come from `tools/cube_v1/deal.py`.

use super::super::cube_d9_collector_v1::D9_EXPORT_SCHEMA_V1;
use super::super::cube_m3_dev_panel_v1::checkpoint;
use super::super::encoder_refusal_voids_v1::inject_panic_for_test_v1;
use super::super::m3_supervision_v1::Moment;
use super::super::{
    episode_session_for_test_v1, inject_refusal_for_test_v1,
    validate_trajectory_with_play_seeds_v1, CollectionSamplerV1, WideCategoricalScratchV1,
};
use super::*;
use crate::card_def::card_id_by_name;
use crate::flat_policy_v2::FlatDecisionErrorV2::UnsupportedVisibleObservation;
use crate::native_flat_tensorizer_v9::FEATURE_DESCRIPTOR_SHA256_V9;
use crate::rl_session::pauper_london_v1::counted_step_v1::BEFORE_ADVANCE;
use crate::rl_session::{FastActorResponseV1, RlSessionTerminalV1};
use crate::state::SplitMix64;
use crate::test_temp_dir_v1::TempTestDir;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Barrier, Mutex};
use std::time::{Duration, Instant};

const PANEL: &str = "made-up-check";
const UPDATE: u64 = 5;
const TRAINER: &str = "5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e";

/// The first and the second player's deck in a pair's first game.
type Decks = [&'static str; 2];
/// Nothing but lands, so the games are short and end when a library is empty.
const LANDS: Decks = ["Forest", "Island"];

fn list(name: &str) -> Value {
    let cards: Vec<u16> = if LANDS.contains(&name) {
        vec![card_id_by_name(name).unwrap(); 40]
    } else {
        let deck = crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(name).unwrap();
        let cards = deck.registered_configuration().mainboard();
        (0..40).map(|i| cards[i * cards.len() / 40]).collect()
    };
    json!({"label": name, "mainboard": cards, "sideboard": []})
}

/// The request's row for a checkpoint. A player reads only four of its values.
fn row(checkpoint: &str, after_state: &str) -> Value {
    json!({
        "run": "made-up",
        "mark": 1,
        "update": 3,
        "runtime_sha256": "7a".repeat(32),
        "trainer_sha256": TRAINER,
        "artifacts": {
            "checkpoint": checkpoint,
            "metadata": "7b".repeat(32),
            "archive_manifest": "7c".repeat(32),
            "after_state": after_state,
        },
    })
}

/// One opponent's request over whole pairs, as the launcher writes it.
fn request(run: &str, tag: &str, pairs: &[Decks]) -> Value {
    let slots: Vec<Value> = (0..2 * pairs.len())
        .map(|slot| {
            let seat = slot % 2;
            let mut lists = pairs[slot / 2].map(list);
            let mut policies = ["candidate", "opponent"];
            if seat == 1 {
                lists.swap(0, 1);
                policies.swap(0, 1);
            }
            let seed = dealer_seed(json!([PANEL, "game", run, UPDATE, slot, tag]));
            json!({
                "pair": slot / 2,
                "slot": slot,
                "dealer_seed": dealer_seed(json!([PANEL, run, UPDATE, slot])),
                "episode": {
                    "id": format!("13:{PANEL}/{}:{run}/u{UPDATE}/j{slot}/s{seat}", run.len()),
                    "seed": seed,
                    "starting_player": 0,
                    "learner_seat": seat,
                    "registered": lists,
                    "selected": lists,
                    "postboard": false,
                    "max_physical_decisions": 16_384,
                    "max_policy_steps": 32_768,
                    "opening": "london-v1",
                    "mulligan_modes": ["learned", "learned"],
                    "priority_windows": ["engine-windows-v1", "engine-windows-v1"],
                    "deck_format": "limited40-v1",
                    "max_stack_objects": 128,
                    "cube_flat_action_contract": true,
                    "flat_v9": true,
                    "hand_knowledge_by_name_v2": true,
                },
                "environment_seed": seed,
                "policy_seeds": paired_policy_seeds_v1(seed),
                "policies": policies,
            })
        })
        .collect();
    let opponent = match tag {
        "uniform" => json!({
            "kind": "UniformPilot",
            "selector": "cube_draft_v1::uniform_index",
        }),
        _ => json!({"kind": "frozen", "checkpoint": row(&"2a".repeat(32), &"2b".repeat(32))}),
    };
    json!({
        "schema": "cube-m3-dev-panel/v1",
        "kind": "read",
        "freeze_sha256": "6a".repeat(32),
        "mark_sha256": "6b".repeat(32),
        "schedule_sha256": "6c".repeat(32),
        "generation": 1,
        "panel": PANEL,
        "run": run,
        "role": 0,
        "update": UPDATE,
        "opp_tag": tag,
        "purpose": "scheduled",
        "chain": "made-up",
        "lineage": {"run": "made-up"},
        "certification_games": 2_000,
        "bootstrap_ns": format!("{PANEL}/{run}/u{UPDATE}/{tag}"),
        "candidate": row(&"1a".repeat(32), &"1b".repeat(32)),
        "opponent": opponent,
        "limits": {
            "max_decisions": 16_384,
            "max_physical_decisions": 16_384,
            "max_policy_steps": 32_768,
            "max_stack_objects": 128,
            "max_replays": 0,
        },
        "liveness": "per-decision-v1",
        "watchdog_seconds": 600,
        "cube_hand_profile": "cube-hand/v2",
        "hand_knowledge_by_name_v2": true,
        "runtime": {
            "arm": "ID",
            "card_db_hash": format!("{KERNEL_CARDDB_HASH:016x}"),
            "decoder": "m3-sample-temp1-wide-v1",
            "training_math": "portable-math-v1",
            "profile": {
                "cube_hand_profile": "cube-hand/v2",
                "hand_knowledge_by_name_v2": true,
            },
            "pins": {
                "trainer": TRAINER,
                "descriptor": FEATURE_DESCRIPTOR_SHA256_V9,
                "table": "7d".repeat(32),
            },
        },
        "slots": slots,
    })
}

fn checked(request: &Value) -> Result<Read, String> {
    Read::check(&serde_json::to_vec(request).unwrap())
}

fn read_json(path: &Path) -> Value {
    let bytes = fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_slice(&bytes).unwrap()
}

fn write_json(path: &Path, document: &Value) {
    fs::write(path, serde_json::to_vec(document).unwrap()).unwrap();
}

/// A new folder for one start.
fn new_folder(root: &Path, start: u32) -> PathBuf {
    let folder = root.join(format!("start-{start}"));
    fs::create_dir(&folder).unwrap();
    let document = json!({
        "schema": "mtg-kernel-m3-start/v1",
        "run_id": "made-up-read",
        "start": start,
    });
    write_json(&folder.join("start.json"), &document);
    folder
}

/// A checkpoint on disk. The two kinds differ in their weights.
fn export(root: &Path, frozen: bool) -> D9ExportV1 {
    D9ExportV1 {
        schema: D9_EXPORT_SCHEMA_V1.into(),
        source: checkpoint(root, frozen).0,
        card_semantics: None,
        source_binary_sha256: TRAINER.into(),
    }
}

fn open(export: &D9ExportV1) -> (PilotPin, Model) {
    let loaded = M2FastSessionCollectorV1::load_v1(export).unwrap();
    let (pin, behavior, policy) = loaded.into_parts_v1().unwrap();
    (pin, Model { policy, behavior })
}

// ---- One game by hand --------------------------------------------------------------

/// What one game shows without the player's code.
#[derive(Default)]
struct ByHand {
    terminal: Option<RlSessionTerminalV1>,
    decisions: [u64; 2],
    last_action: Option<(Option<u16>, u8)>,
    actions: Vec<u8>,
    /// The uniform chair's menus: how wide, and how many words it drew.
    uniform: Vec<(u64, usize)>,
    /// Where both streams stand at the end.
    streams: Vec<u8>,
}

/// Plays `episode` until its end or for `limit` decisions.
fn by_hand(
    episode: &ExpandedEpisodeV1,
    seeds: [u64; 2],
    candidate: &Model,
    frozen: Option<&Model>,
    limit: u64,
) -> ByHand {
    let mut candidate = candidate.policy.fork_for_collection_v3().unwrap();
    let mut frozen = frozen.map(|model| model.policy.fork_for_collection_v3().unwrap());
    let mut streams = seeds.map(SplitMix64::seed);
    let mut sampler = WideCategoricalScratchV1::default();
    let mut session = episode_session_for_test_v1(episode).unwrap();
    let mut hand = ByHand::default();
    for step in 0..limit {
        let d = match session.current_response() {
            FastActorResponseV1::Decision(d) => d,
            FastActorResponseV1::Terminal(terminal) => {
                hand.terminal = Some(terminal);
                break;
            }
        };
        assert_eq!(d.step, step);
        let actor = seat(d.acting_player);
        let width = u64::from(d.legal_action_count);
        let stream = &mut streams[usize::from(actor)];
        let policy = if actor == episode.learner_seat {
            Some(&mut candidate)
        } else {
            frozen.as_mut()
        };
        let selected = if let Some(policy) = policy {
            let scores = policy.score_fast_session_v1(&session).unwrap();
            sampler.sample(&scores.logits, stream.next_u64()).unwrap() as u32
        } else {
            // The first words would come up once more than the others.
            let surplus = (1u128 << 64) % u128::from(width);
            let mut words = 1;
            let mut word = stream.next_u64();
            while u128::from(word) < surplus {
                word = stream.next_u64();
                words += 1;
            }
            hand.uniform.push((width, words));
            (word % width) as u32
        };
        let source = |index| session.current_action_source_card_v1(index);
        hand.last_action = Some((source(selected), actor));
        hand.decisions[usize::from(actor)] += 1;
        let mut numbers = vec![
            d.step,
            d.physical_decision_id,
            d.substep_index.into(),
            d.substep_count.into(),
            actor.into(),
            width,
        ];
        numbers.extend((0..d.legal_action_count).map(|i| source(i).map_or(u64::MAX, u64::from)));
        numbers.push(selected.into());
        for number in numbers {
            hand.actions.extend(number.to_le_bytes());
        }
        session.step(d.episode_id, d.step, selected).unwrap();
    }
    hand.streams = serde_json::to_vec(&streams).unwrap();
    hand
}

impl ByHand {
    /// Everything that the player says about a natural game.
    fn result(&self, slot: &Value) -> Value {
        let terminal = self.terminal.as_ref().expect("a finished game");
        let decks = [0, 1].map(|seat| {
            let mut cards: Vec<u16> =
                serde_json::from_value(slot["episode"]["selected"][seat]["mainboard"].clone())
                    .unwrap();
            cards.sort_unstable();
            explicit_deck_hash_v1(&cards)
        });
        json!({
            "focal_seat": slot["episode"]["learner_seat"],
            "policy_seeds": slot["policy_seeds"],
            "start": {
                "starting_player": 0,
                "hand_knowledge_by_name_v2": true,
                "hand_departures_by_name_v1": false,
                "deck_hashes": decks,
            },
            "end": "natural",
            "terminal": terminal,
            "winner": terminal.winner.map_or(json!("draw"), |winner| json!(seat(winner))),
            "last_action": LastActionV1::of(self.last_action),
            "driver_decisions": self.decisions[0] + self.decisions[1],
            "driver_decisions_by_seat": self.decisions,
            "policy_steps": terminal.policy_step_count,
            "physical_decisions": terminal.physical_decision_count,
            "actions_sha256": hex(&Sha256::digest(&self.actions)),
        })
    }
}

// ---- Whole reads ---------------------------------------------------------------------

/// Both executions of one read, from the launcher's files to the final record.
/// Every game is compared with the same game by hand.
fn play_twice(label: &str, tag: &str) -> Vec<ByHand> {
    let root = TempTestDir::new_v1(label);
    let mut request = request("x30", tag, &[LANDS, ["Burn", "Elves"]]);
    let candidate = export(&root.join("candidate"), false);
    let (pin, model) = open(&candidate);
    request["candidate"] = row(&pin.checkpoint_sha256, &pin.after_state_sha256);
    let frozen = (tag != "uniform").then(|| {
        let export = export(&root.join("opponent"), true);
        let (other, model) = open(&export);
        assert_ne!(other.after_state_sha256, pin.after_state_sha256);
        request["opponent"]["checkpoint"] =
            row(&other.checkpoint_sha256, &other.after_state_sha256);
        (export, model)
    });
    let bytes = serde_json::to_vec(&request).unwrap();
    let pinned = json!({"path": root.join("request.json"), "sha256": hex(&Sha256::digest(&bytes))});
    fs::write(root.join("request.json"), &bytes).unwrap();
    let mut head = request.clone();
    let slots = head.as_object_mut().unwrap().remove("slots").unwrap();
    let slots = slots.as_array().unwrap();
    let hands: Vec<ByHand> = slots
        .iter()
        .map(|slot| {
            let episode = serde_json::from_value(slot["episode"].clone()).unwrap();
            let seeds = serde_json::from_value(slot["policy_seeds"].clone()).unwrap();
            let frozen = frozen.as_ref().map(|(_, model)| model);
            by_hand(&episode, seeds, &model, frozen, u64::MAX)
        })
        .collect();

    for (execution, workers) in [(0, 1), (1, 3)] {
        let folder = new_folder(&root, execution);
        let order = json!({
            "schema": "mtg-kernel-m3-read/v1",
            "request": pinned,
            "execution": execution,
            "workers": workers,
            "candidate": candidate,
            "opponent": frozen.as_ref().map(|(export, _)| export),
        });
        write_json(&folder.join("read.json"), &order);
        play_read_v1(&folder).unwrap();

        let identity = json!({
            "request_sha256": pinned["sha256"],
            "execution": execution,
            "request": head,
        });
        let last = read_json(&folder.join("final-5.json"));
        assert_eq!(last["read"], identity);
        assert_eq!(last["outcome"], "played");
        assert_eq!(last["causes"], json!([]));
        assert_eq!(last["faults"], json!([]));
        assert_eq!(last["slots"].as_array().unwrap().len(), slots.len());
        for (index, (slot, hand)) in slots.iter().zip(&hands).enumerate() {
            let bytes = fs::read(folder.join(format!("game-5-{index}.json"))).unwrap();
            let shown = &last["slots"][index];
            assert_eq!(shown["outcome"], "completed");
            assert_eq!(shown["game_sha256"], hex(&Sha256::digest(&bytes)));
            let game: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(game["schema"], "mtg-kernel-m3-game/v1");
            assert_eq!(game["read"], identity);
            assert_eq!(game["slot"], index);
            assert_eq!(game["episode_id"], slot["episode"]["id"]);
            assert_eq!(game["result"], hand.result(slot), "slot {index}");
            let attempts = game["attempts"].as_array().unwrap();
            assert_eq!(attempts.len(), 1);
            assert_eq!(attempts[0]["end"], "natural");
            for member in ["physical_decisions", "driver_decisions"] {
                assert_eq!(attempts[0][member], game["result"][member], "{member}");
            }
        }
        let names: BTreeSet<_> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        let games = (0..slots.len()).map(|slot| format!("game-5-{slot}.json"));
        let others = ["final-5", "progress", "read", "start", "trainer"];
        let expected = games.chain(others.map(|name| format!("{name}.json")));
        assert_eq!(names, expected.collect::<BTreeSet<_>>());
    }
    hands
}

/// The candidate sits in both chairs. The other chair draws by its own rule,
/// also at the London prompts: it takes one mulligan, bottoms a card and keeps.
#[test]
fn a_read_against_the_uniform_player() {
    let hands = play_twice("m3-read-uniform", "uniform");
    for hand in &hands[..2] {
        assert_eq!(hand.uniform[..3], [(2, 1), (7, 1), (2, 1)]);
    }
    let widths: BTreeSet<u64> = hands
        .iter()
        .flat_map(|hand| hand.uniform.iter().map(|(width, _)| *width))
        .collect();
    assert!(widths.contains(&1) && widths.len() > 3, "{widths:?}");
}

#[test]
fn a_read_against_a_frozen_checkpoint() {
    let hands = play_twice("m3-read-frozen", "made-up");
    assert!(hands.iter().all(|hand| hand.uniform.is_empty()));
}

// ---- What the player checks first ----------------------------------------------------

/// `seed` in `tools/cube_v1/deal.py` gave these numbers.
#[test]
fn the_numbers_are_the_dealers() {
    let dealt: [u64; 4] = [
        2_882_983_590_584_448_557,
        1_570_649_320_018_858_866,
        6_545_997_073_325_471_459,
        3_979_416_061_641_998_899,
    ];
    let uniform: [u64; 4] = [
        4_595_349_073_111_474_534,
        7_862_934_163_951_892_687,
        1_157_776_217_561_440_933,
        4_235_120_730_333_401_726,
    ];
    let frozen: [u64; 4] = [
        6_610_668_156_254_360_384,
        5_815_264_330_780_723_005,
        8_885_151_013_665_012_244,
        6_945_844_270_494_953_951,
    ];
    for (slot, dealt) in dealt.into_iter().enumerate() {
        assert_eq!(dealer_seed(json!([PANEL, "x30", UPDATE, slot])), dealt);
        for (tag, expected) in [("uniform", uniform), ("made-up", frozen)] {
            let parts = json!([PANEL, "game", "x30", UPDATE, slot, tag]);
            assert_eq!(dealer_seed(parts), expected[slot], "{tag}");
        }
    }
}

/// Every edit breaks one thing in a good request.
#[test]
fn a_request_is_checked_member_by_member() {
    type Edit = fn(&mut Value);
    let good = request("x30", "uniform", &[LANDS, LANDS]);
    assert!(checked(&good).is_ok());
    let cases: [(&str, Edit); 47] = [
        ("no slots", |r| {
            r.as_object_mut().unwrap().remove("slots");
        }),
        ("other members", |r| {
            r.as_object_mut().unwrap().remove("lineage");
        }),
        ("other members", |r| r["more"] = json!(1)),
        ("/schema", |r| r["schema"] = json!("cube-m3-dev-panel/v2")),
        ("/kind", |r| r["kind"] = json!("look")),
        ("/limits", |r| r["limits"]["max_replays"] = json!(1)),
        ("/limits", |r| r["limits"]["max_decisions"] = json!(16_383)),
        ("/limits", |r| r["limits"]["more"] = json!(1)),
        ("/liveness", |r| r["liveness"] = json!("per-game-v1")),
        ("/watchdog_seconds", |r| r["watchdog_seconds"] = json!(601)),
        ("/cube_hand_profile", |r| {
            r["cube_hand_profile"] = json!("cube-hand/v1");
        }),
        ("/hand_knowledge_by_name_v2", |r| {
            r["hand_knowledge_by_name_v2"] = json!(false);
        }),
        ("/runtime/profile", |r| {
            r["runtime"]["profile"]["hand_knowledge_by_name_v2"] = json!(false);
        }),
        ("/runtime/card_db_hash", |r| {
            r["runtime"]["card_db_hash"] = json!("0".repeat(16));
        }),
        ("/runtime/training_math", |r| {
            r["runtime"]["training_math"] = json!("platform-libm");
        }),
        ("/runtime/decoder", |r| {
            r["runtime"]["decoder"] = json!("greedy");
        }),
        ("no update", |r| r["update"] = json!("5")),
        ("panel is not a name", |r| r["panel"] = json!("")),
        ("run is not a name", |r| r["run"] = json!(30)),
        ("differs from its tag", |r| r["opp_tag"] = json!("made-up")),
        ("differs from its tag", |r| {
            r["opponent"]["selector"] = json!("floor(u * n)");
        }),
        ("differs from its tag", |r| {
            r["opponent"] = json!({"kind": "frozen", "checkpoint": {}});
        }),
        // The names and the update are part of every number.
        ("slot 0: wrong dealer_seed", |r| r["panel"] = json!("other")),
        ("slot 0: wrong dealer_seed", |r| r["run"] = json!("x31")),
        ("slot 0: wrong dealer_seed", |r| r["update"] = json!(6)),
        ("unknown field", |r| r["slots"][0]["more"] = json!(1)),
        ("slot 1: wrong place", |r| r["slots"][1]["pair"] = json!(1)),
        ("slot 3: wrong place", |r| r["slots"][3]["slot"] = json!(1)),
        ("slot 0: wrong place", |r| {
            r["slots"].as_array_mut().unwrap().swap(0, 2);
        }),
        ("slot 2: wrong dealer_seed", |r| {
            r["slots"][2]["dealer_seed"] = json!(1);
        }),
        ("slot 2: wrong environment_seed", |r| {
            r["slots"][2]["environment_seed"] = json!(1);
        }),
        ("slot 2: wrong policy_seeds", |r| {
            r["slots"][2]["policy_seeds"][1] = json!(1);
        }),
        ("slot 1: wrong policies", |r| {
            r["slots"][1]["policies"] = json!(["candidate", "opponent"]);
        }),
        ("slot 1: wrong episode", |r| {
            r["slots"][1]["episode"]["id"] = r["slots"][3]["episode"]["id"].clone();
        }),
        ("slot 1: wrong episode", |r| {
            r["slots"][1]["episode"]["seed"] = r["slots"][1]["dealer_seed"].clone();
        }),
        ("slot 1: wrong episode", |r| {
            r["slots"][1]["episode"]["starting_player"] = json!(1);
        }),
        ("slot 1: wrong episode", |r| {
            r["slots"][1]["episode"]["learner_seat"] = json!(0);
        }),
        ("slot 1: wrong episode", |r| {
            r["slots"][1]["episode"]["max_physical_decisions"] = json!(16_383);
        }),
        ("slot 1: wrong episode", |r| {
            r["slots"][1]["episode"]["mulligan_modes"][0] = json!("keep_seven");
        }),
        ("slot 1: wrong episode", |r| {
            let episode = r["slots"][1]["episode"].as_object_mut().unwrap();
            episode.remove("flat_v9");
        }),
        ("slot 1: wrong episode", |r| {
            let episode = r["slots"][1]["episode"].as_object_mut().unwrap();
            episode.remove("hand_knowledge_by_name_v2");
        }),
        ("slot 1: wrong episode", |r| {
            r["slots"][1]["episode"]["registered"][0]["label"] = json!("other");
        }),
        ("slot 0: wrong sideboard", |r| {
            for kind in ["registered", "selected"] {
                let deck = &mut r["slots"][0]["episode"][kind][1];
                deck["sideboard"] = json!([deck["mainboard"][0]]);
            }
        }),
        ("slot 1: wrong pair of decks", |r| {
            for kind in ["registered", "selected"] {
                let decks = r["slots"][1]["episode"][kind].as_array_mut().unwrap();
                decks.swap(0, 1);
            }
        }),
        ("got 39", |r| {
            for (slot, seat) in [(0, 0), (1, 1)] {
                for kind in ["registered", "selected"] {
                    let deck = &mut r["slots"][slot]["episode"][kind][seat];
                    deck["mainboard"].as_array_mut().unwrap().pop();
                }
            }
        }),
        ("whole pairs", |r| {
            r["slots"].as_array_mut().unwrap().pop();
        }),
        ("whole pairs", |r| r["slots"] = json!([])),
    ];
    for (expected, edit) in cases {
        let mut wrong = good.clone();
        edit(&mut wrong);
        let error = checked(&wrong).err().expect(expected);
        assert!(error.contains(expected), "{expected}: {error}");
    }

    // A parser that keeps the last of two members would hide the first.
    let text = good.to_string();
    let twice = text.replacen("{", r#"{"kind":"look","#, 1);
    assert_ne!(twice, text);
    let error = Read::check(twice.as_bytes()).err().unwrap();
    assert!(error.contains("duplicate"), "{error}");
}

/// The dealer and the player write exactly these characters the same way.
#[test]
fn a_name_is_printable_ascii() {
    // Also from `seed` in `tools/cube_v1/deal.py`.
    let every: String = (' '..='~').collect();
    assert_eq!(dealer_seed(json!([every, 1])), 8_174_557_645_089_521_028);
    let good = request("~ \"\\", "uniform", &[LANDS]);
    assert!(checked(&good).is_ok());
    for member in ["panel", "run", "opp_tag"] {
        for wrong in ["", "caf\u{e9}", "a\nb", "a\u{7f}"] {
            let mut request = good.clone();
            request[member] = json!(wrong);
            let error = checked(&request).err().expect(wrong);
            let expected = format!("the request's {member} is not a name in printable ASCII");
            assert_eq!(error, expected, "{wrong:?}");
        }
    }
}

/// Each value of a loaded checkpoint against the one that the request names.
#[test]
fn a_checkpoint_has_to_be_the_requested_one() {
    let names = ["checkpoint", "state", "trainer", "descriptor", "table"];
    let mut pin = PilotPin {
        checkpoint_sha256: names[0].into(),
        after_state_sha256: names[1].into(),
        card_database_sha256: String::new(),
        table_sha256: names[4].into(),
        training_math: String::new(),
        source_binary_sha256: names[2].into(),
        decoding: String::new(),
    };
    let runtime = json!({
        "arm": "E",
        "pins": {"trainer": names[2], "descriptor": names[3], "table": names[4]},
    });
    let row = json!({
        "trainer_sha256": names[2],
        "artifacts": {"checkpoint": names[0], "after_state": names[1]},
    });
    let check = |pin: &PilotPin, has_table, runtime: &Value, row: &Value| {
        check_model(pin, names[3], has_table, runtime, row)
    };
    check(&pin, true, &runtime, &row).unwrap();
    for (what, in_row, place) in [
        ("checkpoint", true, "/artifacts/checkpoint"),
        ("after-state", true, "/artifacts/after_state"),
        ("trainer", true, "/trainer_sha256"),
        ("trainer", false, "/pins/trainer"),
        ("feature descriptor", false, "/pins/descriptor"),
        ("card table", false, "/pins/table"),
        ("unknown arm", false, "/arm"),
    ] {
        for wrong in [json!("other"), Value::Null] {
            let (mut runtime, mut row) = (runtime.clone(), row.clone());
            let changed = if in_row { &mut row } else { &mut runtime };
            *changed.pointer_mut(place).unwrap() = wrong;
            let error = check(&pin, true, &runtime, &row).unwrap_err();
            assert!(error.contains(what), "{place}: {error}");
        }
    }
    // Without the card table the pin holds the descriptor in its place.
    let mut runtime = runtime;
    runtime["arm"] = json!("ID");
    assert!(check(&pin, false, &runtime, &row).is_err());
    pin.table_sha256 = names[3].into();
    check(&pin, false, &runtime, &row).unwrap();
    let error = check(&pin, true, &runtime, &row).unwrap_err();
    assert!(error.contains("arm ID one without"), "{error}");
}

/// A request for arm E can name the descriptor's digest as its card table. Then
/// every digest fits a checkpoint that has no table at all.
#[test]
fn a_checkpoint_without_the_card_table_never_plays_as_arm_e() {
    let root = TempTestDir::new_v1("m3-read-arm");
    let mut head = request("x30", "made-up", &[LANDS]);
    let pins = &mut head["runtime"]["pins"];
    pins["table"] = pins["descriptor"].clone();
    for (role, frozen) in [("candidate", false), ("opponent", true)] {
        let export = export(&root.join(role), frozen);
        let pin = open(&export).0;
        let row = row(&pin.checkpoint_sha256, &pin.after_state_sha256);
        head["runtime"]["arm"] = json!("ID");
        load(&export, &head, &row).unwrap();
        head["runtime"]["arm"] = json!("E");
        let error = load(&export, &head, &row).err().expect(role);
        assert!(error.contains("arm E needs"), "{role}: {error}");
    }
}

/// The files of the made-up checkpoints don't exist, so only the last order
/// gets as far as opening one. Each refusal says why in one file.
#[test]
fn an_order_is_checked_before_a_checkpoint_opens() {
    let root = TempTestDir::new_v1("m3-read-order");
    let request = request("x30", "uniform", &[LANDS]);
    let bytes = serde_json::to_vec(&request).unwrap();
    fs::write(root.join("request.json"), &bytes).unwrap();
    let missing = |name: &str| json!({"path": root.join(name), "sha256": "1a".repeat(32)});
    let good = json!({
        "schema": "mtg-kernel-m3-read/v1",
        "request": {"path": root.join("request.json"), "sha256": hex(&Sha256::digest(&bytes))},
        "execution": 0,
        "workers": 1,
        "candidate": {
            "schema": D9_EXPORT_SCHEMA_V1,
            "source": {
                "play_import": missing("import.json"),
                "feature_transfer": {
                    "expected_feature_contract_digest": "2a",
                    "expected_feature_encoding_digest": "2b",
                },
                "checkpoint": missing("checkpoint.bin"),
            },
            "source_binary_sha256": TRAINER,
        },
        "opponent": null,
    });
    type Edit = fn(&mut Value);
    let cases: [(&str, Edit); 8] = [
        ("another schema", |o| {
            o["schema"] = json!("mtg-kernel-m3-read/v2");
        }),
        ("unknown field", |o| o["more"] = json!(1)),
        ("missing field `execution`", |o| {
            o.as_object_mut().unwrap().remove("execution");
        }),
        ("repeated at most once", |o| o["execution"] = json!(2)),
        ("workers must be", |o| o["workers"] = json!(0)),
        ("file SHA differs", |o| {
            o["request"]["sha256"] = json!("0".repeat(64));
        }),
        ("different kinds of opponents", |o| {
            o["opponent"] = o["candidate"].clone();
        }),
        ("FlatV9", |_| {}),
    ];
    for (start, (expected, edit)) in cases.into_iter().enumerate() {
        let folder = new_folder(&root, start as u32);
        let mut order = good.clone();
        edit(&mut order);
        write_json(&folder.join("read.json"), &order);
        let error = play_read_v1(&folder).unwrap_err();
        assert!(error.contains(expected), "{expected}: {error}");
        let fatal = read_json(&folder.join("fatal-start.json"));
        assert_eq!(fatal["error"], error);
        assert!(!folder.join("final-5.json").exists());
    }
    let folder = new_folder(&root, 100);
    let error = play_read_v1(&folder).unwrap_err();
    assert_eq!(error, "read.json: missing");
}

// ---- How games end ---------------------------------------------------------------------

/// One start against the uniform player. Its judge doesn't end this process.
/// Every test has its own run, because injected failures go by game number.
struct Table {
    folder: PathBuf,
    supervision: SupervisionV1,
    candidate: Model,
    read: Read,
    _root: TempTestDir,
}

impl Table {
    fn new(run: &str, pairs: usize) -> Self {
        let root = TempTestDir::new_v1(&format!("m3-read-{run}-model"));
        Self::with(run, pairs, open(&export(&root, false)).1)
    }

    fn with(run: &str, pairs: usize, candidate: Model) -> Self {
        let root = TempTestDir::new_v1(&format!("m3-read-{run}"));
        let folder = new_folder(&root, 0);
        Self {
            supervision: SupervisionV1::open_for_test_v1(&folder).unwrap(),
            candidate,
            read: checked(&request(run, "uniform", &vec![LANDS; pairs])).unwrap(),
            folder,
            _root: root,
        }
    }

    fn play(&mut self, workers: usize) -> Result<(), String> {
        let identity = json!("made-up");
        let Self {
            supervision,
            candidate,
            read,
            ..
        } = self;
        read.play(supervision, identity, candidate, None, workers)
    }

    fn fork(&self) -> Model {
        Model {
            policy: self.candidate.policy.fork_for_collection_v3().unwrap(),
            behavior: self.candidate.behavior.clone(),
        }
    }

    fn file(&self, name: &str) -> Value {
        read_json(&self.folder.join(name))
    }

    fn outcomes(&self) -> Vec<String> {
        let last = self.file("final-5.json");
        let slots = last["slots"].as_array().unwrap().iter();
        slots
            .map(|slot| slot["outcome"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The game in `slot` by hand, for at most `limit` decisions.
    fn by_hand(&self, slot: usize, limit: u64) -> ByHand {
        let game = &self.read.games[slot];
        let mut episode = game.episode.clone();
        episode.max_physical_decisions = 16_384;
        by_hand(&episode, game.policy_seeds, &self.candidate, None, limit)
    }
}

/// Neither the driver's limit nor a limit of the engine is an error. The game
/// has no winner, and the read goes on.
#[test]
fn an_ordinary_halt_has_a_result_without_a_winner() {
    let mut table = Table::new("halts", 1);
    table.read.max_decisions = 40;
    table.read.games[1].episode.max_physical_decisions = 30;
    table.play(1).unwrap();
    assert_eq!(table.outcomes(), ["halted", "halted"]);
    assert_eq!(table.supervision.exit_code_for_test_v1(), None);
    let last = table.file("final-5.json");
    assert_eq!(last["outcome"], "played");
    assert_eq!(last["causes"], json!([]));

    let capped = &table.file("game-5-0.json")["result"];
    assert_eq!(capped["end"], "driver_decision_cap");
    assert_eq!(capped["terminal"], Value::Null);
    let halted = &table.file("game-5-1.json")["result"];
    assert_eq!(halted["end"], "terminal");
    assert_eq!(halted["terminal"]["terminal_classification"], "truncated");
    assert_eq!(halted["physical_decisions"], 30);
    for (slot, result) in [capped, halted].into_iter().enumerate() {
        let attempt = &last["slots"][slot]["attempts"][0];
        assert_eq!(attempt["end"], "non_natural");
        let failure = match slot {
            0 => json!({"error": "the driver's limit of decisions"}),
            _ => json!({"terminal": result["terminal"]}),
        };
        assert_eq!(attempt["failure"], failure);
        assert_eq!(result["winner"], Value::Null);
        let decisions = result["driver_decisions"].as_u64().unwrap();
        assert_eq!(result["policy_steps"], decisions);
        let hand = table.by_hand(slot, decisions);
        assert!(hand.terminal.is_none());
        assert_eq!(result["driver_decisions_by_seat"], json!(hand.decisions));
        let digest = hex(&Sha256::digest(&hand.actions));
        assert_eq!(result["actions_sha256"], digest);
        assert_eq!(
            result["last_action"],
            json!(LastActionV1::of(hand.last_action))
        );
    }
    assert_eq!(capped["driver_decisions"], 40);
}

/// With one worker the games play in order. The failed game stays on record
/// with what the player knew, and nothing starts after it.
#[test]
fn a_failed_game_ends_the_read_and_stays_on_file() {
    type Spoil = fn(&mut Read);
    let cases: [(&str, &str, &str, &str, Spoil); 3] = [
        (
            "refused",
            "fatal_refusal",
            "encoder_refusal",
            "encoder_refusal",
            |read| {
                let seed = read.games[1].episode.seed;
                inject_refusal_for_test_v1(seed, 9, UnsupportedVisibleObservation);
            },
        ),
        ("panics", "other_fatal", "panic", "panicked", |read| {
            inject_panic_for_test_v1(read.games[1].episode.seed);
        }),
        ("other-start", "other_fatal", "natural", "error", |read| {
            read.games[1].start["starting_player"] = json!(1);
        }),
    ];
    for (run, reason, code, end, spoil) in cases {
        let mut table = Table::new(run, 2);
        spoil(&mut table.read);
        let error = table.play(1).unwrap_err();
        assert_eq!(table.supervision.exit_code_for_test_v1(), None);
        assert_eq!(
            table.outcomes(),
            ["completed", "failed", "not_started", "not_started"]
        );
        let fatal = table.file("fatal-5-1.json");
        assert_eq!(fatal["read"], "made-up");
        assert_eq!(fatal["phase"], "playing");
        assert_eq!(fatal["reason"], reason);
        assert!(error.ends_with(fatal["error"].as_str().unwrap()), "{error}");
        assert_eq!(fatal["result"]["end"], code);
        assert_eq!(fatal["attempts"][0]["end"], end);
        assert!(!table.folder.join("game-5-1.json").exists());
        let last = table.file("final-5.json");
        assert_eq!(last["outcome"], "failed");
        assert_eq!(last["error"], error);
        assert_eq!(last["causes"].as_array().unwrap().len(), 1);
        assert_eq!(last["causes"][0]["file"], "fatal-5-1.json");
        assert_eq!(last["causes"][0]["reason"], reason);
        assert_eq!(last["causes"][0]["result"], fatal["result"]);
        let failure = match run {
            "refused" => json!({"refusal": fatal["result"]["refusal"]}),
            _ => json!({"error": fatal["error"]}),
        };
        assert_eq!(fatal["attempts"][0]["failure"], failure);
        if run == "refused" {
            let result = &fatal["result"];
            assert_eq!(result["refusal"]["kind"], "UnsupportedVisibleObservation");
            assert_eq!(result["refusal"]["step"], 9);
            assert_eq!(result["driver_decisions"], 9);
            let hand = table.by_hand(1, 9);
            let digest = hex(&Sha256::digest(&hand.actions));
            assert_eq!(result["actions_sha256"], digest);
        }
        table.supervision.finish_v1(Some(&error));
        assert!(!table.folder.join("fatal-5.json").exists());
    }
}

/// Waits for something that another thread does soon.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(120), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Slot 0 stands before its third decision until slot 1 has failed. It then
/// ends there, and that is no result.
#[test]
fn a_failed_game_cancels_the_others() {
    let mut table = Table::new("cancels", 2);
    let seed = table.read.games[1].episode.seed;
    inject_refusal_for_test_v1(seed, 1, UnsupportedVisibleObservation);
    let fatal = table.folder.join("fatal-5-1.json");
    let asked = [AtomicUsize::new(0), AtomicUsize::new(0)];
    let together = Barrier::new(2);
    table.supervision.pause_for_test_v1(move |slot| {
        match (slot, asked[slot].fetch_add(1, Ordering::SeqCst)) {
            (0, 2) => {
                together.wait();
                wait_until("slot 1 fails", || fatal.exists());
            }
            (1, 0) => {
                together.wait();
            }
            _ => {}
        }
    });
    let error = table.play(2).unwrap_err();
    assert!(error.contains("UnsupportedVisibleObservation"), "{error}");
    assert_eq!(
        table.outcomes(),
        ["cancelled", "failed", "not_started", "not_started"]
    );
    let last = table.file("final-5.json");
    assert_eq!(last["slots"][0]["attempts"][0]["end"], "cancelled");
    assert_eq!(last["slots"][0]["attempts"][0]["driver_decisions"], 2);
    assert_eq!(last["slots"][0]["game_sha256"], Value::Null);
    assert!(!table.folder.join("game-5-0.json").exists());
    assert_eq!(table.supervision.exit_code_for_test_v1(), None);
}

/// Slot 1 stands still for 630 s while the other games finish: before its
/// fourth decision, or right after that one is counted. The gap file lists
/// their results, and the process ends with code 75.
#[test]
fn a_gap_keeps_the_results_that_are_on_file() {
    for (run, stop, decisions) in [
        ("gap", Moment::Decision(1), 3),
        ("gap-counted", Moment::Counted(1), 4),
    ] {
        let mut table = Table::new(run, 2);
        let (reached, held) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        let times = AtomicUsize::new(0);
        table.supervision.hold_for_test_v1(move |moment| {
            if moment == stop && times.fetch_add(1, Ordering::SeqCst) == 3 {
                let _ = reached.send(BEFORE_ADVANCE.get());
                let _ = released.lock().unwrap().recv();
            }
        });
        let folder = table.folder.clone();
        let Table {
            supervision,
            candidate,
            read,
            ..
        } = &mut table;
        let supervision = &*supervision;
        let watched = &folder;
        std::thread::scope(|scope| {
            scope.spawn(move || {
                // Dropped at the end, also after a failed check.
                let _release = release;
                let counted = held.recv_timeout(Duration::from_secs(120)).unwrap();
                // The count comes before the way to the next decision.
                assert_eq!(counted, stop == Moment::Counted(1));
                wait_until("the other games end", || {
                    [0, 2, 3]
                        .iter()
                        .all(|slot| supervision.is_done_for_test_v1(*slot))
                });
                supervision.set_clock_for_test_v1(Duration::from_secs(600));
                wait_until("the gap", || watched.join("gap-5.json").exists());
                assert_eq!(supervision.exit_code_for_test_v1(), None);
                supervision.set_clock_for_test_v1(Duration::from_secs(630));
                wait_until("the judge", || {
                    supervision.exit_code_for_test_v1().is_some()
                });
            });
            let identity = json!("made-up");
            let played = read.play(supervision, identity, candidate, None, 2);
            let error = played.unwrap_err();
            assert!(error.contains("code 75"), "{error}");
        });
        assert_eq!(supervision.exit_code_for_test_v1(), Some(75));
        let gap = table.file("gap-5.json");
        assert_eq!(gap["read"], "made-up");
        assert_eq!(gap["deciding"]["slot"], 1);
        assert_eq!(gap["deciding"]["driver_decisions"], decisions);
        let expiry = &gap["deciding"]["first_expiry"];
        assert_eq!(expiry["driver_decisions"], decisions);
        assert_eq!(gap["others"], json!([]));
        assert_eq!(gap["causes"], json!([]));
        let results: Vec<_> = [0, 2, 3]
            .map(|slot| {
                let bytes = fs::read(folder.join(format!("game-5-{slot}.json"))).unwrap();
                json!({"slot": slot, "sha256": hex(&Sha256::digest(&bytes))})
            })
            .into();
        assert_eq!(gap["results"], json!(results));
        assert_eq!(table.file("final-5.json")["outcome"], "gap");
        let expected = ["completed", "open", "completed", "completed"];
        assert_eq!(table.outcomes(), expected);
    }
}

/// The driver's limit ends slot 0's game, and its worker is held right after
/// that for more than 600 s. A game that is over has no gap.
#[test]
fn the_drivers_limit_ends_the_clock_of_its_game() {
    let mut table = Table::new("capped", 1);
    table.read.max_decisions = 40;
    let Table {
        supervision,
        candidate,
        read,
        ..
    } = &mut table;
    let supervision = &*supervision;
    let (reached, held) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    supervision.hold_for_test_v1(move |moment| {
        if moment == Moment::Returned(0) {
            let _ = reached.send(());
            let _ = released.lock().unwrap().recv();
        }
    });
    std::thread::scope(|scope| {
        scope.spawn(move || {
            // Dropped at the end, also after a failed check.
            let _release = release;
            held.recv_timeout(Duration::from_secs(120)).unwrap();
            let late = Instant::now() + Duration::from_secs(5_000);
            assert_eq!(supervision.look_for_test_v1(late), None);
            // The next game starts by the real clock.
            assert_eq!(supervision.look_for_test_v1(Instant::now()), None);
        });
        let identity = json!("made-up");
        read.play(supervision, identity, candidate, None, 1)
            .unwrap();
    });
    assert!(!table.folder.join("gap-5.json").exists());
    assert_eq!(table.outcomes(), ["halted", "halted"]);
    let last = table.file("final-5.json");
    let attempt = &last["slots"][0]["attempts"][0];
    assert_eq!(attempt["first_expiry"], Value::Null);
}

/// Slot 0 is refused, and its worker is held before it can say so. Slots 1 and
/// 2 come to their ends meanwhile. The game that would start next has to wait,
/// and then it never starts.
#[test]
fn no_game_starts_before_a_failed_one_is_known() {
    let mut table = Table::new("unknown", 2);
    let seed = table.read.games[0].episode.seed;
    inject_refusal_for_test_v1(seed, 1, UnsupportedVisibleObservation);
    let seen = [(); 4].map(|()| AtomicBool::new(false));
    let results = [1, 2].map(|slot| table.folder.join(format!("game-5-{slot}.json")));
    table.supervision.hold_for_test_v1(move |moment| {
        let see = |slot: usize| seen[slot].store(true, Ordering::SeqCst);
        let all = |slots: &[usize]| slots.iter().all(|slot| seen[*slot].load(Ordering::SeqCst));
        match moment {
            Moment::Decision(0) => wait_until("two more games", || all(&[1, 2])),
            Moment::Decision(slot) => {
                see(slot);
                wait_until("slot 0 is refused", || all(&[0]));
            }
            Moment::Returned(0) => {
                see(0);
                wait_until("two results and a start that waits", || {
                    all(&[3]) && results.iter().all(|result| result.exists())
                });
            }
            Moment::Waits(3) => see(3),
            _ => {}
        }
    });
    let error = table.play(3).unwrap_err();
    assert!(error.contains("UnsupportedVisibleObservation"), "{error}");
    let expected = ["failed", "completed", "completed", "cancelled"];
    assert_eq!(table.outcomes(), expected);
    let last = table.file("final-5.json");
    assert_eq!(last["slots"][3]["attempts"], json!([]));
}

// ---- Every moment of a worker ------------------------------------------------------------

/// What slot 0 comes to while slot 1 stands still.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Comes {
    Game,
    /// A finished game whose name is taken on disk.
    BlockedGame,
    Halt,
    /// The driver's own limit.
    Cap,
    Refusal,
    /// Before its first decision.
    Panic,
}

impl Comes {
    fn prepare(self, table: &mut Table) {
        let first = &mut table.read.games[0].episode;
        match self {
            Self::Game | Self::BlockedGame => {}
            Self::Halt => first.max_physical_decisions = 5,
            Self::Cap => table.read.max_decisions = 5,
            Self::Refusal => {
                inject_refusal_for_test_v1(first.seed, 5, UnsupportedVisibleObservation);
            }
            Self::Panic => inject_panic_for_test_v1(first.seed),
        }
    }

    /// Where its worker gets to with it, in this order.
    fn moments(self) -> Vec<Moment<'static>> {
        use Moment::{Counted, Decision, GameOver, Over, Returned, Start, Write};
        let result = Write("game-5-0.json");
        let failure = Write("fatal-5-0.json");
        let before = [Start(0), Decision(0), Counted(0)];
        let after = [GameOver(0), Returned(0), Over(0)];
        match self {
            Self::Game => [&before[..], &after[..], &[result]].concat(),
            Self::BlockedGame => vec![result],
            Self::Halt | Self::Cap => [&after[..], &[result]].concat(),
            Self::Refusal => [&after[..], &[failure]].concat(),
            Self::Panic => [&after[1..], &[failure]].concat(),
        }
    }
}

/// Slot 1 stands still for good. Its 600 s are over while slot 0's worker stands
/// at `moment` with whatever slot 0 `comes` to. The judge writes the gap down at
/// once and waits, but not longer than 30 s from the stop. `goes_on`: the worker
/// does so in time.
fn stands_at(table: &mut Table, comes: Comes, moment: Moment<'static>, goes_on: bool) {
    let case = format!("{comes:?} at {moment:?}, goes on: {goes_on}");
    let playing = matches!(moment, Moment::Decision(_) | Moment::Counted(_));
    let (reached, stands) = mpsc::channel();
    let gates = [(); 3].map(|()| {
        let (release, released) = mpsc::channel::<()>();
        (release, Mutex::new(released))
    });
    let [(start_0, start), (go_0, go), (go_1, still)] = gates;
    let mut go_0 = Some(go_0);
    let times = [(); 3].map(|()| AtomicUsize::new(0));
    // Holds the thread that gets to `moment` for the `nth` time, but not for
    // good, because a look that stands still itself drops nothing.
    let hold = move |gate: usize, nth, released: &Mutex<mpsc::Receiver<()>>| {
        if times[gate].fetch_add(1, Ordering::SeqCst) == nth {
            let _ = reached.send(gate);
            let limit = Duration::from_secs(240);
            let released = released.lock().unwrap().recv_timeout(limit);
            assert_eq!(released, Err(mpsc::RecvTimeoutError::Disconnected));
        }
    };
    table.supervision.hold_for_test_v1(move |now| {
        if now == Moment::Decision(1) {
            hold(0, 3, &still);
        }
        if now == Moment::Start(0) {
            hold(1, 0, &start);
        }
        if now == moment {
            hold(2, if playing { 2 } else { 0 }, &go);
        }
    });
    let [gap, result] = &["gap-5.json", "game-5-0.json"].map(|name| table.folder.join(name));
    let Table {
        supervision,
        candidate,
        read,
        ..
    } = &mut *table;
    let (supervision, case) = (&*supervision, &case);
    let code = std::thread::scope(|scope| {
        // It drops the three senders at its end, also after a failed check.
        let looking = scope.spawn(move || {
            let wait_for = |gates: &[usize]| {
                let there = gates.iter().map(|_| {
                    let patience = Duration::from_secs(120);
                    stands.recv_timeout(patience).expect(case)
                });
                let there: BTreeSet<usize> = there.collect();
                assert!(there.iter().eq(gates), "{case}: {there:?}");
            };
            wait_for(&[0, 1]);
            if comes == Comes::BlockedGame {
                fs::create_dir(result).unwrap();
            }
            // Slot 1 has moved before, and slot 0 only moves from here on.
            let zero = Instant::now();
            let look = |seconds| {
                let now = zero + Duration::from_secs_f64(seconds);
                supervision.look_for_test_v1(now)
            };
            assert_eq!(look(590.0), None, "{case}");
            drop(start_0);
            wait_for(&[2]);
            assert!(!gap.exists(), "{case}");
            assert_eq!(look(600.0), None, "{case}");
            assert!(gap.exists(), "{case}");
            assert_eq!(look(619.9), None, "{case}");
            if goes_on {
                drop(go_0.take());
                wait_until(case, || supervision.is_done_for_test_v1(0));
            }
            let code = look(630.0);
            drop((go_0, go_1));
            code
        });
        let played = read.play(supervision, json!("made-up"), candidate, None, 2);
        let code = looking.join().unwrap();
        assert!(played.is_err(), "{case}");
        code
    });

    let (outcome, expected) = match comes {
        _ if playing && !goes_on => ("open", 75),
        _ if !goes_on => ("pending", 77),
        _ if playing || moment == Moment::Start(0) => ("cancelled", 75),
        Comes::Game => ("completed", 75),
        Comes::Halt | Comes::Cap => ("halted", 75),
        Comes::Refusal | Comes::Panic => ("failed", 76),
        Comes::BlockedGame => ("not_started", 77),
    };
    assert_eq!(code, Some(expected), "{case}");
    let last = table.file("final-5.json");
    assert_eq!(last["outcome"], "gap", "{case}");
    let slots = [outcome, "open", "not_started", "not_started"];
    assert_eq!(table.outcomes(), slots, "{case}");
    let faults = last["faults"].as_array().unwrap();
    assert_eq!(faults.is_empty(), expected != 77, "{case}: {faults:?}");
    if matches!(outcome, "completed" | "halted") {
        let game = fs::read(table.folder.join("game-5-0.json")).unwrap();
        let sha256 = hex(&Sha256::digest(&game));
        assert_eq!(last["slots"][0]["game_sha256"], sha256, "{case}");
    }

    // The gap names a cause as soon as the batch knows it, and with its result.
    let gap = table.file("gap-5.json");
    assert_eq!(gap["deciding"]["slot"], 1, "{case}");
    assert_eq!(gap["results"], json!([]), "{case}");
    let fails = matches!(comes, Comes::Refusal | Comes::Panic);
    let known = fails && matches!(moment, Moment::Over(_) | Moment::Write(_));
    for (file, is_named) in [(&gap, known), (&last, known || outcome == "failed")] {
        let causes = file["causes"].as_array().unwrap();
        assert_eq!(causes.len(), usize::from(is_named), "{case}");
        for cause in causes {
            let result = &cause["result"];
            assert_eq!(result["focal_seat"], 0, "{case}");
            assert_eq!(result["refusal"].is_null(), comes == Comes::Panic, "{case}");
        }
    }
    if outcome == "failed" {
        let own = table.file("fatal-5-0.json");
        assert_eq!(last["causes"][0]["file"], "fatal-5-0.json", "{case}");
        for member in ["reason", "error", "attempts", "result"] {
            assert_eq!(last["causes"][0][member], own[member], "{case}: {member}");
        }
    }
}

/// These go through every moment of a worker that has something in hand while
/// another game has its 600 s. The process ends with 75 exactly when no cause
/// follows, with 76 when one does, and with 77 when nobody can tell.
#[test]
fn a_gap_at_every_moment_of_a_reads_worker() {
    let root = TempTestDir::new_v1("m3-read-moments");
    let mut candidate = open(&export(&root, false)).1;
    let mut number = 0;
    for comes in [
        Comes::Game,
        Comes::BlockedGame,
        Comes::Halt,
        Comes::Cap,
        Comes::Refusal,
        Comes::Panic,
    ] {
        for moment in comes.moments() {
            for goes_on in [true, false] {
                number += 1;
                let mut table = Table::with(&format!("moment-{number}"), 2, candidate);
                comes.prepare(&mut table);
                stands_at(&mut table, comes, moment, goes_on);
                table.supervision.finish_v1(None);
                candidate = table.candidate;
            }
        }
    }
}

/// Only a read has such files, so only a read refuses them.
#[test]
fn a_folder_with_an_earlier_result_is_refused() {
    let mut table = Table::new("used", 1);
    fs::write(table.folder.join("game-4-0.json"), b"{}").unwrap();
    let error = table.play(1).unwrap_err();
    assert!(error.contains("used by an earlier start"), "{error}");
    assert!(!table.folder.join("final-5.json").exists());
}

/// A result that can't be written is a fault, never a missing game.
#[test]
fn a_result_that_cannot_be_written_ends_the_process() {
    let mut table = Table::new("unwritten", 1);
    let taken = table.folder.join("game-5-0.json");
    table.supervision.hold_for_test_v1(move |moment| {
        if moment == Moment::Start(0) {
            fs::create_dir(&taken).unwrap();
        }
    });
    let error = table.play(1).unwrap_err();
    assert!(error.contains("game-5-0.json not written"), "{error}");
    assert_eq!(table.supervision.exit_code_for_test_v1(), Some(77));
    let last = table.file("final-5.json");
    assert!(last["faults"][0]
        .as_str()
        .unwrap()
        .contains("game-5-0.json"));
    assert_eq!(table.outcomes()[1], "not_started");
}

/// What the player counts, before a game with these streams.
fn account(policy_seeds: [u64; 2]) -> Account {
    Account {
        policy_seeds,
        max_decisions: MAX_DECISIONS,
        start: Value::Null,
        counts: Counts::default(),
        submitted: None,
        capped: false,
    }
}

/// The player's own account, whose game fails while it applies decision `at`.
struct Fails<'a> {
    account: &'a mut Account,
    at: u64,
}

impl CollectionPlayHookV1 for Fails<'_> {
    fn started_v1(&mut self, session: &FastActorSessionV1) -> [u64; 2] {
        self.account.started_v1(session)
    }

    fn before_decision_v1(&mut self) -> Result<(), String> {
        self.account.before_decision_v1()
    }

    fn submitted_v1(
        &mut self,
        session: &FastActorSessionV1,
        d: &FastActorDecisionV1,
        selected: u32,
    ) {
        self.account.submitted_v1(session, d, selected);
        assert!(d.step < self.at, "made up");
    }

    fn accepted_v1(&mut self) {
        self.account.accepted_v1();
    }
}

/// Decision 9 is submitted, and then the game fails. It counts neither here nor
/// for the judge, but its source and its seat stay on record.
#[test]
fn a_decision_counts_once_the_game_has_accepted_it() {
    let mut table = Table::new("accepted", 1);
    let game = &table.read.games[0];
    let (episode, policy_seeds) = (game.episode.clone(), game.policy_seeds);
    let mut account = account(policy_seeds);
    let last_action = Cell::new(None);
    let (observer, starts) = m3_progress_v1::channel(UPDATE);
    let mut active = m3_progress_v1::begin(Some(&observer), 0, &episode, 1, episode.seed);
    let watched = starts.try_recv().unwrap();
    let mut fails = Fails {
        account: &mut account,
        at: 9,
    };
    let play = AssertUnwindSafe(|| {
        collect_episode_hooked_with_options_v1(
            &mut table.candidate.policy,
            &table.candidate.behavior,
            None,
            &episode,
            None,
            CollectionEpisodeOptionsV1 {
                omit_opponent_tensors: true,
                typed_refusals: true,
                physical_progress: active.as_mut(),
                last_submission: Some(&last_action),
                uniform_chair: Some(1),
                play: Some(&mut fails as &mut dyn CollectionPlayHookV1),
                ..Default::default()
            },
        )
        .map(|_| ())
    });
    assert!(catch_unwind(play).is_err());
    let counts = &account.counts;
    let hand = table.by_hand(0, 9);
    assert_eq!(counts.decisions, hand.decisions);
    assert_eq!(counts.policy_steps, 9);
    let digest = hex(&Sha256::digest(&hand.actions));
    assert_eq!(hex(&counts.actions.clone().finalize()), digest);
    let shown = watched.sample(Instant::now());
    assert_eq!(counts.physical_decisions, shown.physical_decisions);
    let next = table.by_hand(0, 10);
    assert_eq!(last_action.get(), next.last_action);
    let submitted = account.submitted.unwrap();
    assert_eq!(submitted.decisions, next.decisions);
}

/// Whole games under every counter at once. T13 and a read count each accepted
/// step, the trainer and a read each completed decision. The two differ once a
/// decision takes several steps, as an attack with several creatures does, so
/// the test plays the games of a read until that happens.
#[test]
fn every_counter_sees_the_same_game() {
    let root = TempTestDir::new_v1("m3-read-counters");
    let mut model = open(&export(&root, false)).1;
    // `a_read_against_the_uniform_player` plays these games too.
    let read = checked(&request("x30", "uniform", &[LANDS, ["Burn", "Elves"]])).unwrap();
    let (observer, starts) = m3_progress_v1::channel(UPDATE);
    let differ = read.games.iter().enumerate().any(|(slot, game)| {
        let episode = &game.episode;
        let mut account = account(game.policy_seeds);
        let mut active = m3_progress_v1::begin(Some(&observer), slot, episode, 1, episode.seed);
        let watched = starts.try_recv().unwrap();
        let t13 = AtomicU64::new(0);
        let mut told = 0;
        let mut accepted = |count: u64| {
            assert_eq!(count, told + 1);
            told = count;
        };
        let trajectory = collect_episode_hooked_with_options_v1(
            &mut model.policy,
            &model.behavior,
            None,
            episode,
            None,
            CollectionEpisodeOptionsV1 {
                omit_opponent_tensors: true,
                typed_refusals: true,
                progress: Some(&t13),
                accepted_policy_step: Some(&mut accepted),
                physical_progress: active.as_mut(),
                uniform_chair: Some(1 - episode.learner_seat),
                play: Some(&mut account as &mut dyn CollectionPlayHookV1),
                ..Default::default()
            },
        )
        .unwrap();
        let terminal = &trajectory.terminal;
        let (steps, decisions) = (terminal.policy_step_count, terminal.physical_decision_count);
        let counts = &account.counts;
        assert_eq!([t13.into_inner(), told, counts.policy_steps], [steps; 3]);
        assert_eq!(counts.decisions.iter().sum::<u64>(), steps);
        let shown = watched.sample(Instant::now()).physical_decisions;
        assert_eq!([shown, counts.physical_decisions], [decisions; 2]);
        decisions < steps
    });
    assert!(
        differ,
        "no game of this read has a decision of several steps"
    );
}

// ---- The uniform chair in the collector ------------------------------------------------

/// Starts a game with other streams than its own.
struct Streams([u64; 2]);

impl CollectionPlayHookV1 for Streams {
    fn started_v1(&mut self, _: &FastActorSessionV1) -> [u64; 2] {
        self.0
    }

    fn before_decision_v1(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn submitted_v1(&mut self, _: &FastActorSessionV1, _: &FastActorDecisionV1, _: u32) {}
}

fn trajectory(
    model: &mut Model,
    episode: &ExpandedEpisodeV1,
    seeds: [u64; 2],
) -> ExpandedTrajectoryV1 {
    collect_episode_hooked_with_options_v1(
        &mut model.policy,
        &model.behavior,
        None,
        episode,
        None,
        CollectionEpisodeOptionsV1 {
            omit_opponent_tensors: true,
            typed_refusals: true,
            uniform_chair: Some(1 - episode.learner_seat),
            play: Some(&mut Streams(seeds) as &mut dyn CollectionPlayHookV1),
            ..Default::default()
        },
    )
    .unwrap()
}

/// The collector plays the uniform chair's words again when a game is over.
/// Every change is refused, and so is such a game on the ordinary route.
#[test]
fn a_changed_row_is_refused() {
    let mut table = Table::new("rows", 1);
    let game = &table.read.games[0];
    let (episode, own) = (game.episode.clone(), game.policy_seeds);
    // Word k of this stream is zero. A menu refuses it if its width is no
    // power of two, so one of the first k does.
    let (seeds, hand) = (1..=64u64)
        .find_map(|k| {
            let zero = 0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(k).wrapping_neg();
            let seeds = [own[0], zero];
            let hand = by_hand(&episode, seeds, &table.candidate, None, u64::MAX);
            let refused = hand.uniform.iter().any(|(_, words)| *words > 1);
            refused.then_some((seeds, hand))
        })
        .expect("a menu that refuses a word");
    let good = trajectory(&mut table.candidate, &episode, seeds);
    assert_eq!(Some(&good.terminal), hand.terminal.as_ref());
    let drawn: Vec<_> = good.decisions.iter().filter(|row| row.actor == 1).collect();
    assert_eq!(drawn.len(), hand.uniform.len());
    // A rejected word moves its own chair's stream and not the other one.
    let streams = table
        .candidate
        .policy
        .sampling_stream_snapshot_for_test_v1();
    assert_eq!(streams, hand.streams);
    check_uniform_game_v1(&good, 1, seeds).unwrap();

    // Both chairs begin with a London prompt, which has two answers.
    let [mine, other] = [0, 1].map(|actor| {
        let rows = &good.decisions;
        rows.iter().position(|row| row.actor == actor).unwrap()
    });
    type Edit = fn(&mut ExpandedTrajectoryV1, usize, usize);
    let cases: [(&str, Edit); 8] = [
        ("recorded behavior sampler", |t, mine, _| {
            t.decisions[mine].selected ^= 1;
        }),
        ("the uniform chair's draw", |t, _, other| {
            t.decisions[other].selected ^= 1;
        }),
        ("names another sampler", |t, _, other| {
            t.decisions[other].sampler_identity = None;
        }),
        ("names another sampler", |t, mine, other| {
            let ordinary = t.decisions[mine].sampler_identity.clone();
            t.decisions[other].sampler_identity = ordinary;
        }),
        ("sampler identity differs", |t, mine, _| {
            t.decisions[mine].sampler_identity = Some(UNIFORM_INDEX_V1.into());
        }),
        ("seat tensor presence", |t, mine, other| {
            t.decisions[other].tensor = t.decisions[mine].tensor.clone();
        }),
        ("an ordinary FlatV9 learner", |t, _, _| {
            t.learner_sampler = Some("other".into());
        }),
        ("step count differs", |t, _, _| {
            t.decisions.pop();
        }),
    ];
    for (expected, edit) in cases {
        let mut wrong = good.clone();
        edit(&mut wrong, mine, other);
        let error = check_uniform_game_v1(&wrong, 1, seeds).unwrap_err();
        assert!(error.contains(expected), "{expected}: {error}");
    }
    let error = check_uniform_game_v1(&good, 0, seeds).unwrap_err();
    assert!(error.contains("an ordinary FlatV9 learner"), "{error}");
    let error = validate_trajectory_with_play_seeds_v1(&good, Some(seeds)).unwrap_err();
    assert!(error.contains("sampler identity differs"), "{error}");
}

/// The collector refuses the chair for the learner's own seat, for another
/// opponent and for any other rule than the learner's ordinary sampler.
#[test]
fn a_uniform_chair_has_a_route_of_its_own() {
    fn refused(
        model: &mut Model,
        opponent: Option<&mut Model>,
        episode: &ExpandedEpisodeV1,
        chair: u8,
        typed_refusals: bool,
    ) {
        let error = collect_episode_hooked_with_options_v1(
            &mut model.policy,
            &model.behavior,
            opponent,
            episode,
            None,
            CollectionEpisodeOptionsV1 {
                typed_refusals,
                uniform_chair: Some(chair),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("a uniform chair faces"), "{error}");
    }
    let mut table = Table::new("route", 1);
    let mut episode = table.read.games[0].episode.clone();
    let mut other = table.fork();
    let model = &mut table.candidate;
    refused(model, None, &episode, 0, true);
    refused(model, None, &episode, 2, true);
    refused(model, None, &episode, 1, false);
    episode.opponent = Some(other.behavior.source.clone());
    refused(model, Some(&mut other), &episode, 1, true);
    episode.opponent = None;
    episode.london_keep_offset = serde_json::from_value(json!(0.5)).unwrap();
    refused(model, None, &episode, 1, true);
    episode.london_keep_offset = None;
    CollectionSamplerV1::EncoderCheckedUniformV1
        .apply_to_learner_v1(&mut other.policy)
        .unwrap();
    refused(&mut other, None, &episode, 1, true);
}
