//! Timing probe only, not for merging: writes the inputs of a made-up Cube
//! training run. The weights are a fixed synthetic set, the two forty-card
//! lists are those of the checked-in deck format test and the seeds are
//! invented. No trained model, card pool or schedule goes in.
#![recursion_limit = "512"]

use mtg_kernel::expanded_deck_training_v1 as training;
use mtg_kernel::native_expanded_training_run_v1::NativeExpandedTrainingRunV1;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: cube_update_profile_inputs_v1 REPOSITORY OUTPUT_DIRECTORY";
const FIRST_SEED: usize = 2_026_122_200_001;
const UPDATES: usize = 64;
const PAIRS: usize = 8;

fn deck(label: &str, basic: &str, cards: [&str; 6]) -> Result<Value, String> {
    let id = |name: &str| {
        mtg_kernel::card_def::card_id_by_name(name).ok_or(format!("unknown card {name}"))
    };
    let mut mainboard = vec![id(basic)?; 16];
    for name in cards {
        mainboard.extend([id(name)?; 4]);
    }
    Ok(json!({"label": label, "mainboard": mainboard, "sideboard": []}))
}

/// Two games of a pair use the same decks for the same players in swapped
/// seats. The learner's deck alternates from pair to pair.
fn game(update: usize, game: usize, decks: &[Value; 2]) -> Value {
    let learner_seat = game % 2;
    let learner_deck = game / 2 % 2;
    let seats = [0, 1].map(|seat| {
        let own = seat == learner_seat;
        decks[if own { learner_deck } else { 1 - learner_deck }].clone()
    });
    json!({
        "episode": {
            "id": format!("profile-u{update:02}-g{game:02}"),
            "seed": FIRST_SEED + update * 2 * PAIRS + game,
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

fn write_run(path: &Path, run: &Value) -> Result<(), String> {
    let text = serde_json::to_string(run).map_err(|error| error.to_string())?;
    NativeExpandedTrainingRunV1::from_json_v1(&text)?.validate_v1()?;
    std::fs::write(path, text).map_err(|error| error.to_string())
}

fn main() -> Result<(), String> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [repository, output] = arguments.as_slice() else {
        return Err(USAGE.into());
    };
    let repository = repository
        .canonicalize()
        .map_err(|error| error.to_string())?;
    std::fs::create_dir(output).map_err(|error| error.to_string())?;
    let output = output.canonicalize().map_err(|error| error.to_string())?;

    let source = training::cube_d9_collector_v1::write_fixture_export_v1(
        &output.join("weights"),
        &"0".repeat(64),
    )?
    .source;
    let decks = [
        deck(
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
        deck(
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
    ];
    let iterations: Vec<Value> = (0..UPDATES)
        .map(|update| {
            let games: Vec<Value> = (0..2 * PAIRS)
                .map(|index| game(update, index, &decks))
                .collect();
            json!({"episodes": games})
        })
        .collect();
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

    run["verified_reads"] = json!("resident");
    write_run(&output.join("resident.json"), &run)?;
    run.as_object_mut().unwrap().remove("verified_reads");

    run["update_backward_execution"] = json!("fixed_partition_4");
    write_run(&output.join("partition4.json"), &run)?;
    run.as_object_mut()
        .unwrap()
        .remove("update_backward_execution");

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
