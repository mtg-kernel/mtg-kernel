//! Converts saved FlatV8 state, or creates a portable FlatV9 genesis from
//! a fresh V4 import without taking an update.
//!
//! Usage: `flat_v9_convert_v1 <requests.json> <receipt.json>`
//! or `flat_v9_convert_v1 --portable-genesis <request.json> <receipt.json>`.

use mtg_kernel::expanded_deck_training_v1::flat_v9_conversion_v1::{
    convert_checkpoint_to_flat_v9_v1, write_flat_v9_portable_genesis_v1, write_flat_v9_receipt_v1,
    FlatV9ConversionRequestV1, FlatV9PortableGenesisRequestV1,
};
use std::path::Path;

fn run(requests: &str, receipt: &Path, portable_genesis: bool) -> Result<(), String> {
    if receipt.exists() {
        return Err("the FlatV9 receipt output already exists".into());
    }
    let text = std::fs::read_to_string(requests).map_err(|error| error.to_string())?;
    let document = if portable_genesis {
        let request: FlatV9PortableGenesisRequestV1 =
            serde_json::from_str(&text).map_err(|error| error.to_string())?;
        write_flat_v9_portable_genesis_v1(&request)?
    } else {
        let requests: Vec<FlatV9ConversionRequestV1> =
            serde_json::from_str(&text).map_err(|error| error.to_string())?;
        let entries = requests
            .iter()
            .map(|request| {
                convert_checkpoint_to_flat_v9_v1(request).map_err(|error| {
                    format!(
                        "conversion of {} failed: {error}",
                        request.parent_checkpoint.path.display()
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        serde_json::json!({
            "schema": "mtg-kernel-flat-v9-conversion-receipts/v1",
            "entries": entries,
        })
    };
    write_flat_v9_receipt_v1(receipt, &document)
}

fn run_cli() -> Result<(), String> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (requests, receipt, portable_genesis) = match arguments.as_slice() {
        [requests, receipt] => (requests, receipt, false),
        [mode, request, receipt] if mode == "--portable-genesis" => (request, receipt, true),
        _ => {
            eprintln!(
                "usage: flat_v9_convert_v1 [--portable-genesis] <requests.json> <receipt.json>"
            );
            std::process::exit(2);
        }
    };
    run(requests, Path::new(receipt), portable_genesis)
}

fn main() {
    // Loading and widening the native model needs more stack than the
    // default Windows executable stack provides.
    let result = std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(run_cli)
        .map_err(|error| error.to_string())
        .and_then(|handle| {
            handle
                .join()
                .map_err(|_| "checkpoint conversion worker panicked".to_owned())?
        });
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
