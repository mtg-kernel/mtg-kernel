//! Converts FlatV8 checkpoints to the FlatV9 net
//! (`mtg_kernel::expanded_deck_training_v1::flat_v9_conversion_v1`). With
//! `v8_inclusion_convert_v1` first, this makes a FlatV9 genesis from a V4
//! fresh-lineage checkpoint.
//!
//! Usage: `flat_v9_convert_v1 <requests.json> <receipt.json>`, where
//! `requests.json` is a JSON array of
//! `mtg-kernel-flat-v9-conversion-request/v1` objects. The receipt is written
//! once every conversion has succeeded; the first failure stops the run.

use mtg_kernel::expanded_deck_training_v1::flat_v9_conversion_v1::{
    convert_checkpoint_to_flat_v9_v1, FlatV9ConversionRequestV1,
};

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let [_, requests, receipt] = arguments.as_slice() else {
        eprintln!("usage: flat_v9_convert_v1 <requests.json> <receipt.json>");
        std::process::exit(2);
    };
    let text = std::fs::read_to_string(requests).expect("read the requests");
    let requests: Vec<FlatV9ConversionRequestV1> =
        serde_json::from_str(&text).expect("parse the requests");
    let mut entries = Vec::with_capacity(requests.len());
    for request in &requests {
        match convert_checkpoint_to_flat_v9_v1(request) {
            Ok(entry) => entries.push(entry),
            Err(error) => {
                eprintln!(
                    "conversion of {} failed: {error}",
                    request.parent_checkpoint.path.display()
                );
                std::process::exit(1);
            }
        }
    }
    let document = serde_json::json!({
        "schema": "mtg-kernel-flat-v9-conversion-receipts/v1",
        "entries": entries,
    });
    std::fs::write(
        receipt,
        serde_json::to_vec_pretty(&document).expect("serialize the receipt"),
    )
    .expect("write the receipt");
}
