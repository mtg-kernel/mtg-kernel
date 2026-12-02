//! E3 pooled transport, M1-0: wire-codec qualification and per-record cost
//! (test-only tooling; ignored by default).
//!
//! In the pooled design a remote record travels as a `trajectory_container_v1`
//! `BinaryZstd1` container together with `D`, the SHA-256 of the canonical
//! sealed JSON bytes the in-process worker would publish. The receiver decodes
//! it, re-serializes and seals it with the in-process functions, and admits it
//! only when the result hashes to `D`. It then publishes those bytes and offers
//! `(bytes, trajectory)` to parse-ahead, which is the invariant the in-process
//! worker already relies on (`offer_serialized_v1`).
//!
//! For each archived trajectory this harness runs both paths on this build:
//!   JSON path:  sealed -> open -> parse -> serialize -> seal          (`a`)
//!   codec path: parse -> encode_v1 -> decode_v1 -> serialize -> seal (`b`)
//! and requires `b` to equal `a` byte for byte and the decoded trajectory to
//! equal the parsed one. It also reports whether `a` reproduces the archived
//! bytes, and reconciles every record against its collection receipt's pin.
//!
//! Input `E3_CODEC_CORPUS`: a file or FIFO holding members, each written as
//! `E3M1\t<name>\t<length>\n` followed by exactly `<length>` bytes.
//! Output `E3_CODEC_OUT`: one JSON line per member, then one summary line.
//! `E3_CODEC_WORKERS` (default 4) and `E3_CODEC_LIMIT` (default: all records).
//! Run: `cargo test --release --lib e3_codec_qualification -- --ignored --nocapture`.

use super::trajectory_container_v1::{decode_v1, encode_v1};
use super::*;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const WIRE_FORMAT: TrajectoryRecordFormatV1 = TrajectoryRecordFormatV1::BinaryZstd1;

struct MemberV1 {
    index: usize,
    name: String,
    bytes: Vec<u8>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex(&sha2::Sha256::digest(bytes))
}

fn nanos(started: Instant) -> u64 {
    started.elapsed().as_nanos() as u64
}

/// Directory of a member name, with `/` separators.
fn dir_of(name: &str) -> &str {
    name.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn base_of(name: &str) -> &str {
    name.rsplit_once(['/', '\\']).map_or(name, |(_, base)| base)
}

/// One episode record through both paths. Returns its result line. A record
/// whose sealed bytes were already qualified is counted, not run again.
fn qualify_record_v1(
    member: &MemberV1,
    seen: &Mutex<std::collections::HashSet<String>>,
) -> serde_json::Value {
    let name = base_of(&member.name).to_string();
    let sealed = &member.bytes;
    let mut out = json!({"i": member.index, "name": member.name, "sealed_bytes": sealed.len()});
    let started = Instant::now();
    let archived_sha = sha256_hex(sealed);
    out["t_sha_archived"] = json!(nanos(started));
    out["sha256"] = json!(archived_sha);
    if !seen.lock().unwrap().insert(archived_sha) {
        out["duplicate"] = json!(true);
        return out;
    }
    let envelope = if record_envelope_v1::is_sealed_v1(sealed) {
        RecordEnvelopeV1::Zstd1
    } else {
        RecordEnvelopeV1::None
    };
    out["envelope"] = json!(if envelope.is_none() { "none" } else { "zstd1" });
    let started = Instant::now();
    let json_bytes = match record_envelope_v1::open_v1(sealed, MAX_FILE_BYTES) {
        Ok(bytes) => bytes.into_owned(),
        Err(error) => {
            out["error"] = json!(format!("open: {error}"));
            return out;
        }
    };
    out["t_open"] = json!(nanos(started));
    out["json_bytes"] = json!(json_bytes.len());
    let started = Instant::now();
    let parsed: ExpandedTrajectoryV1 = match serde_json::from_slice(&json_bytes) {
        Ok(value) => value,
        Err(error) => {
            out["error"] = json!(format!("parse: {error}"));
            return out;
        }
    };
    out["t_parse"] = json!(nanos(started));
    // JSON path on this build (what the in-process worker publishes, and D).
    let started = Instant::now();
    let json_a = match serialize_json_v1(&name, &parsed) {
        Ok(bytes) => bytes,
        Err(error) => {
            out["error"] = json!(format!("serialize a: {error}"));
            return out;
        }
    };
    out["t_serialize_a"] = json!(nanos(started));
    let started = Instant::now();
    let sealed_a = match envelope.seal_owned_v1(json_a.clone()) {
        Ok(bytes) => bytes,
        Err(error) => {
            out["error"] = json!(format!("seal a: {error}"));
            return out;
        }
    };
    out["t_seal_a"] = json!(nanos(started));
    let started = Instant::now();
    let digest_a = sha256_hex(&sealed_a);
    out["t_sha_a"] = json!(nanos(started));
    out["json_a_equals_archived"] = json!(json_a == json_bytes);
    out["sealed_a_equals_archived"] = json!(sealed_a == *sealed);
    // Codec path: the actor encodes, the receiver decodes, re-serializes and seals.
    let started = Instant::now();
    let wire = match encode_v1(&parsed, WIRE_FORMAT) {
        Ok(bytes) => bytes,
        Err(error) => {
            out["error"] = json!(format!("encode: {error}"));
            return out;
        }
    };
    out["t_encode"] = json!(nanos(started));
    out["wire_bytes"] = json!(wire.len());
    let started = Instant::now();
    let decoded = match decode_v1(&wire, MAX_FILE_BYTES) {
        Ok(value) => value,
        Err(error) => {
            out["error"] = json!(format!("decode: {error}"));
            return out;
        }
    };
    out["t_decode"] = json!(nanos(started));
    let started = Instant::now();
    let json_b = match serialize_json_v1(&name, &decoded) {
        Ok(bytes) => bytes,
        Err(error) => {
            out["error"] = json!(format!("serialize b: {error}"));
            return out;
        }
    };
    out["t_serialize_b"] = json!(nanos(started));
    let started = Instant::now();
    let sealed_b = match envelope.seal_owned_v1(json_b) {
        Ok(bytes) => bytes,
        Err(error) => {
            out["error"] = json!(format!("seal b: {error}"));
            return out;
        }
    };
    out["t_seal_b"] = json!(nanos(started));
    let started = Instant::now();
    let digest_b = sha256_hex(&sealed_b);
    out["t_sha_b"] = json!(nanos(started));
    out["codec_sealed_equals_json_path"] = json!(sealed_b == sealed_a);
    out["codec_digest_equals_d"] = json!(digest_b == digest_a);
    out["decoded_equals_parsed"] = json!(decoded == parsed);
    out
}

fn read_member_v1<R: BufRead>(reader: &mut R) -> Option<(String, Vec<u8>)> {
    let mut header = Vec::new();
    if reader.read_until(b'\n', &mut header).ok()? == 0 {
        return None;
    }
    let text = String::from_utf8(header).expect("member header is UTF-8");
    let mut fields = text.trim_end_matches('\n').split('\t');
    assert_eq!(fields.next(), Some("E3M1"), "bad member header {text:?}");
    let name = fields.next().expect("member name").to_string();
    let length: usize = fields
        .next()
        .expect("member length")
        .parse()
        .expect("length");
    let mut bytes = vec![0u8; length];
    reader.read_exact(&mut bytes).expect("member bytes");
    Some((name, bytes))
}

fn percentile(sorted: &[u64], q: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    sorted[((sorted.len() - 1) as f64 * q).round() as usize]
}

#[test]
#[ignore = "M1-0 tooling: needs E3_CODEC_CORPUS and E3_CODEC_OUT"]
fn e3_codec_qualification_v1() {
    let corpus = std::env::var("E3_CODEC_CORPUS").expect("E3_CODEC_CORPUS");
    let out_path = std::env::var("E3_CODEC_OUT").expect("E3_CODEC_OUT");
    let workers: usize =
        std::env::var("E3_CODEC_WORKERS").map_or(4, |v| v.parse().expect("workers"));
    let limit: usize =
        std::env::var("E3_CODEC_LIMIT").map_or(usize::MAX, |v| v.parse().expect("limit"));
    let out = Arc::new(Mutex::new(std::io::BufWriter::new(
        fs::File::create(&out_path).unwrap(),
    )));
    let results: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    // Pins from collection receipts: (collect directory, file name) -> sha256.
    let mut pins: BTreeMap<(String, String), String> = BTreeMap::new();
    let (sender, receiver) = sync_channel::<MemberV1>(workers * 2);
    let receiver = Arc::new(Mutex::new(receiver));
    let seen = Arc::new(Mutex::new(std::collections::HashSet::new()));
    let started = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let receiver = Arc::clone(&receiver);
            let out = Arc::clone(&out);
            let results = Arc::clone(&results);
            let seen = Arc::clone(&seen);
            std::thread::Builder::new()
                .stack_size(16 << 20)
                .spawn_scoped(scope, move || loop {
                    let member = match receiver.lock().unwrap().recv() {
                        Ok(member) => member,
                        Err(_) => break,
                    };
                    let line = qualify_record_v1(&member, &seen);
                    writeln!(out.lock().unwrap(), "{line}").unwrap();
                    results.lock().unwrap().push(line);
                })
                .unwrap();
        }
        let mut reader = BufReader::with_capacity(8 << 20, fs::File::open(&corpus).unwrap());
        let mut episodes = 0usize;
        let mut index = 0usize;
        while let Some((name, bytes)) = read_member_v1(&mut reader) {
            let base = base_of(&name);
            if base == "collection.json" {
                let document: serde_json::Value =
                    serde_json::from_slice(&bytes).expect("collection.json");
                for pin in document["trajectories"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                {
                    let path = pin["path"].as_str().unwrap_or_default();
                    let sha = pin["sha256"].as_str().unwrap_or_default();
                    pins.insert(
                        (dir_of(&name).to_string(), base_of(path).to_string()),
                        sha.to_string(),
                    );
                }
                continue;
            }
            if !(base.starts_with("episode-") && base.ends_with(".json")) || episodes >= limit {
                continue;
            }
            episodes += 1;
            sender.send(MemberV1 { index, name, bytes }).unwrap();
            index += 1;
        }
        drop(sender);
    });
    let wall = started.elapsed().as_secs_f64();
    let results = results.lock().unwrap();
    let flag = |key: &str| results.iter().filter(|r| r[key] == json!(false)).count();
    let errors: Vec<&serde_json::Value> = results
        .iter()
        .filter(|r| r.get("error").is_some())
        .collect();
    let mut pinned = 0usize;
    let mut pin_mismatch = Vec::new();
    for r in results.iter() {
        let name = r["name"].as_str().unwrap();
        if let Some(pin) = pins.get(&(dir_of(name).to_string(), base_of(name).to_string())) {
            pinned += 1;
            if r["sha256"].as_str() != Some(pin.as_str()) {
                pin_mismatch.push(name.to_string());
            }
        }
    }
    let mut timing = serde_json::Map::new();
    for key in [
        "t_sha_archived",
        "t_open",
        "t_parse",
        "t_serialize_a",
        "t_seal_a",
        "t_sha_a",
        "t_encode",
        "t_decode",
        "t_serialize_b",
        "t_seal_b",
        "t_sha_b",
    ] {
        let mut xs: Vec<u64> = results.iter().filter_map(|r| r[key].as_u64()).collect();
        xs.sort_unstable();
        let mean = if xs.is_empty() {
            0.0
        } else {
            xs.iter().sum::<u64>() as f64 / xs.len() as f64
        };
        timing.insert(
            key.into(),
            json!({"n": xs.len(), "mean_ms": mean / 1e6,
                                          "p50_ms": percentile(&xs, 0.5) as f64 / 1e6,
                                          "p95_ms": percentile(&xs, 0.95) as f64 / 1e6}),
        );
    }
    let duplicates = results
        .iter()
        .filter(|r| r.get("duplicate").is_some())
        .count();
    let summary = json!({
        "summary": true, "corpus": corpus, "workers": workers, "wall_s": wall, "records": results.len(),
        "unique_records_qualified": results.len() - duplicates, "duplicate_records": duplicates,
        "errors": errors.len(), "first_errors": errors.iter().take(20).map(|r| json!([r["name"], r["error"]])).collect::<Vec<_>>(),
        "codec_sealed_differs_from_json_path": flag("codec_sealed_equals_json_path"),
        "codec_digest_differs_from_d": flag("codec_digest_equals_d"),
        "decoded_differs_from_parsed": flag("decoded_equals_parsed"),
        "json_path_differs_from_archived_json": flag("json_a_equals_archived"),
        "json_path_differs_from_archived_sealed": flag("sealed_a_equals_archived"),
        "receipt_pins": pins.len(), "records_pinned": pinned, "pin_mismatches": pin_mismatch.len(),
        "first_pin_mismatches": pin_mismatch.iter().take(20).collect::<Vec<_>>(),
        "timing": timing,
    });
    writeln!(out.lock().unwrap(), "{summary}").unwrap();
    out.lock().unwrap().flush().unwrap();
    println!("{}", serde_json::to_string_pretty(&summary).unwrap());
    assert_eq!(
        summary["errors"],
        json!(0),
        "records that could not be qualified"
    );
    assert_eq!(summary["codec_sealed_differs_from_json_path"], json!(0));
    assert_eq!(summary["codec_digest_differs_from_d"], json!(0));
    assert_eq!(summary["decoded_differs_from_parsed"], json!(0));
    assert_eq!(summary["pin_mismatches"], json!(0));
}
