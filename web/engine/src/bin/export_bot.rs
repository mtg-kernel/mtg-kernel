use std::{env, fs, path::Path};

use mtg_kernel::card_def::CARD_DEFS;
use mtg_kernel::expanded_deck_training_v1::{load_expanded_inference_v1, ExpandedModelSourceV1};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

const STATE_SHA256: &str = "36ac3d34e7a7a87acc1a08193f83e6e94ba741b7908bb1197c1309919d5f0553";
const KERNEL_COMMIT: &str = "b10699af92d264783ad3d8ecb7188afb8c5f13ce";
const EMBEDDING_DIM: usize = 16;

#[derive(Deserialize)]
struct Checkpoint {
    parameters: Vec<Parameter>,
}

#[derive(Deserialize)]
struct Parameter {
    name: String,
    shape: Vec<usize>,
    values: Vec<u32>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [source_path, output] = args.as_slice() else {
        return Err("usage: export_bot <native-model-source.json> <output-directory>".into());
    };
    let source: ExpandedModelSourceV1 = serde_json::from_slice(&fs::read(source_path)?)?;
    let (policy, identity) = load_expanded_inference_v1(&source)?;
    if identity.state_sha256 != STATE_SHA256 {
        return Err("Basilisk checkpoint state SHA-256 differs".into());
    }
    let checkpoint = source.checkpoint.ok_or("full checkpoint required")?;
    let bytes = fs::read(checkpoint.path)?;
    if format!("{:x}", Sha256::digest(&bytes)) != checkpoint.sha256 {
        return Err("checkpoint changed after loading".into());
    }

    let saved: Checkpoint = serde_json::from_slice(&bytes)?;
    let registry_rows = CARD_DEFS.len() + 1;
    let mut lean = Vec::new();
    let mut weights_hash = Sha256::new();
    let mut saw_embedding = false;
    for parameter in saved.parameters {
        if parameter.shape.iter().product::<usize>() != parameter.values.len() {
            return Err("checkpoint tensor shape differs".into());
        }
        let keep = if parameter.name == "card_embedding.weight" {
            if saw_embedding || parameter.shape != [65_537, EMBEDDING_DIM] {
                return Err("checkpoint embedding shape differs".into());
            }
            saw_embedding = true;
            let keep = registry_rows * EMBEDDING_DIM;
            if parameter.values[..keep]
                .iter()
                .zip(policy.embedding_rows_v1())
                .any(|(&bits, value)| bits != value.to_bits())
            {
                return Err("exported embedding bits differ from the loaded policy".into());
            }
            keep
        } else {
            parameter.values.len()
        };
        for (index, bits) in parameter.values.into_iter().enumerate() {
            let bytes = bits.to_le_bytes();
            weights_hash.update(bytes);
            if index < keep {
                lean.extend(bytes);
            }
        }
    }
    let trained_weights_sha256 = format!("{:x}", weights_hash.finalize());
    if !saw_embedding || trained_weights_sha256 != identity.model.weights_sha256 {
        return Err("flattened trained weight SHA-256 differs from the loaded policy".into());
    }
    if lean.len() >= 1_500_000 {
        return Err("bot exceeds the 1.5 MB target".into());
    }

    let output = Path::new(output);
    fs::create_dir_all(output)?;
    let manifest = json!({
        "schema": "mtgk-live-bot/1",
        "bot": "Basilisk 3",
        "kernel_commit": KERNEL_COMMIT,
        "state_sha256": STATE_SHA256,
        "trained_weights_sha256": trained_weights_sha256,
        "bot_sha256": format!("{:x}", Sha256::digest(&lean)),
        "bot_bytes": lean.len(),
        "embedding_rows": registry_rows,
        "embedding_width": EMBEDDING_DIM,
    });
    fs::write(output.join("basilisk-3.bin"), lean)?;
    let mut receipt = serde_json::to_vec_pretty(&manifest)?;
    receipt.push(b'\n');
    fs::write(output.join("basilisk-3.manifest.json"), receipt)?;
    println!("{manifest}");
    Ok(())
}

// The kernel declares these mimalloc tuning hooks on native targets. The
// exporter uses the system allocator and performs no allocator tuning.
#[no_mangle]
pub extern "C" fn mi_option_get(_option: std::ffi::c_int) -> std::ffi::c_long {
    0
}

#[no_mangle]
pub extern "C" fn mi_option_set(_option: std::ffi::c_int, _value: std::ffi::c_long) {}
