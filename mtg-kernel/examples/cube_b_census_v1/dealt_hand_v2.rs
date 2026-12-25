//! Supervisor and workers independently admit exactly the same bytes.
//! No v2 part can be completed by a replacement worker.
use super::{card_names, Args, Fallible, Part, Run, Source, WORKER_STACK_BYTES};
use mtg_kernel::cube_b_census_v1::authorization_v1::MAX_BYTES;
use mtg_kernel::cube_b_census_v1::dealt_hand_v2::{Census, MODE, RUN};
use mtg_kernel::cube_b_census_v1::ProcessDeath;
use mtg_kernel::cube_draft_v1::GameCaps;
use mtg_kernel::cube_worker_liveness_v1::LIVENESS;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

/// The signed file and the digest that the caller brings for it. One without
/// the other is an error, not a run without a signed file.
fn signed_file(args: &Args) -> Fallible<Option<(&str, &str)>> {
    let (file, digest) = ("--authorization", "--authorization-sha256");
    match (args.get(file), args.get(digest)) {
        (None, None) => Ok(None),
        (Some(path), Some(sha256)) => {
            if args.get("--allow-non-a2-caps").is_some() {
                return Err(format!("--allow-non-a2-caps does not apply with {file}"));
            }
            Ok(Some((path, sha256)))
        }
        _ => Err(format!("{file} and {digest} belong together")),
    }
}

pub(super) fn load(
    args: &Args,
    bytes: &[u8],
    card_db: &str,
    caps: GameCaps,
    caps_record: Value,
    mut binary: Value,
) -> Fallible<Run> {
    let mut census = Census::read(
        bytes,
        args.required("--schedule-sha256")?,
        args.required("--dealer-sha256")?,
        card_db,
        caps,
    )?;
    let count = census.game_count();
    let start = args.number("--episode-start")?.unwrap_or(0);
    let end = args.number("--episode-end")?.unwrap_or(count);
    if end <= start || end > count {
        return Err(format!(
            "invalid profiled episode range [{start}, {end}) of {count}"
        ));
    }
    let watchdog = args.watchdog_seconds()?;
    if let Some((path, sha256)) = signed_file(args)? {
        let mut file = Vec::new();
        File::open(path)
            .and_then(|open| open.take(MAX_BYTES as u64 + 1).read_to_end(&mut file))
            .map_err(|e| format!("{path}: {e}"))?;
        binary["executable_sha256"] = json!((args.build.executable_sha256)()?);
        census
            .authorize(&file, sha256, &(start..end), &binary, watchdog)
            .map_err(|e| format!("{path}: {e}"))?;
    }
    let metadata = census.metadata();
    let mut record = json!({
        "schema": RUN, "mode": MODE, "qualification": census.qualifies(),
        "binary": binary, "card_db_hash": card_db, "caps": caps_record,
        "liveness": LIVENESS, "worker_stack_bytes": WORKER_STACK_BYTES,
        "namespace": metadata["namespace"], "schedule": metadata,
        "admission": census.binding(), "episode_start": start, "episode_end": end,
        "index_start": start, "index_end": end, "games": end - start,
        "card_names": card_names(census.card_ids(start, end)),
    });
    if let Some((range, starter)) = census.signed_parts() {
        record["watchdog_seconds"] = json!(watchdog);
        record["signed_range"] = json!(range);
        record["starter_not_checked_here"] = json!(starter);
    }
    Ok(Run {
        source: Source::Profiled(census),
        caps,
        start,
        end,
        unit: 1,
        record,
    })
}

// A completed cursor binds the exact bytes written by this worker. A
// schedule pin alone cannot detect an edit to a tally in an otherwise
// correctly placed result. The part and its cursor need trusted custody.
fn finished(census: &Census, end: u64, digest: &str) -> String {
    format!("{} complete {digest}", census.progress(end))
}

pub(super) fn play(
    census: &Census,
    range: std::ops::Range<u64>,
    out: &mut impl Write,
    progress: &Path,
    current: &super::WorkerProgress,
) -> Fallible<()> {
    let end = range.end;
    let mut hash = Sha256::new();
    for index in range {
        let row = census.play(index)?;
        let text = format!("{row}\n");
        out.write_all(text.as_bytes())
            .and_then(|()| out.flush())
            .map_err(|e| format!("writing game {index}: {e}"))?;
        if row["reset_status"] != "applied" {
            return Err(format!("game {index}: unconfirmed census reset"));
        }
        hash.update(text.as_bytes());
        current.begin(index + 1);
        let cursor = if index + 1 == end {
            finished(census, end, &format!("{:x}", hash.finalize_reset()))
        } else {
            census.progress(index + 1)
        };
        std::fs::write(progress, cursor).map_err(|e| format!("{}: {e}", progress.display()))?;
    }
    Ok(())
}

pub(super) fn progress_index(census: &Census, cursor: &str, part: &Part) -> Option<u64> {
    let index = cursor.split_once(' ')?.0.parse::<u64>().ok()?;
    ((part.start..part.end).contains(&index) && cursor == census.progress(index)).then_some(index)
}

// A final incomplete write is retained as evidence, never promoted to a
// game. Only a verified prefix and a matching cursor can name a lost slot.
fn prefix(census: &Census, part: &Part, bytes: &[u8]) -> Fallible<u64> {
    let mut next = part.start;
    for raw in bytes.split_inclusive(|&b| b == b'\n') {
        let Some(line) = raw.strip_suffix(b"\n") else {
            break;
        };
        if next >= part.end {
            return Err("extra row in census part".into());
        }
        census.verify_played(next, std::str::from_utf8(line).map_err(|e| e.to_string())?)?;
        next += 1;
    }
    Ok(next)
}

pub(super) fn failure(census: &Census, worker: usize, part: &Part, death: ProcessDeath) -> String {
    let mut event = json!({
        "event": "worker_failed", "worker": worker, "index": null,
        "admission": census.binding(), "status": format!("{death:?}"),
        "worker_verified": false, "reset_status": "unknown",
    });
    let cursor = std::fs::read_to_string(&part.progress).unwrap_or_default();
    let verified = progress_index(census, &cursor, part).and_then(|index| {
        let bytes = std::fs::read(&part.out).ok()?;
        (prefix(census, part, &bytes).ok()? == index).then_some(index)
    });
    if let Some(index) = verified {
        // Exit 2 is also the worker's explicit refusal. Do not attribute
        // that ambiguous exit to the next scheduled game.
        event["worker_verified"] = json!(true);
        if death != ProcessDeath::Exit(2) {
            event["event"] = json!("process_died");
            event["index"] = json!(index);
            event["stop_kind"] = json!(death.stop_kind());
            event["game"] = census
                .death(index, death, &cursor)
                .expect("verified game and cursor");
        }
    }
    event.to_string()
}

fn fresh(path: &Path, bytes: &[u8]) -> Fallible<()> {
    File::create_new(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Publish the same bytes we checked, without opening any input a second time.
pub(super) fn publish(
    census: &Census,
    run: &Run,
    parts: &[Part],
    output: &Path,
    record: &Path,
) -> Fallible<u64> {
    let mut verified = Vec::new();
    let mut next = run.start;
    for part in parts {
        let bytes = std::fs::read(&part.out).map_err(|e| format!("{}: {e}", part.out.display()))?;
        let cursor = std::fs::read_to_string(&part.progress)
            .map_err(|e| format!("{}: {e}", part.progress.display()))?;
        if part.start != next
            || part.end <= part.start
            || part.end > run.end
            || cursor != finished(census, part.end, &super::sha256_hex(&bytes))
            || !bytes.ends_with(b"\n")
            || prefix(census, part, &bytes)? != part.end
        {
            return Err(format!(
                "{}: incomplete or misplaced census part",
                part.out.display()
            ));
        }
        verified.extend_from_slice(&bytes);
        next = part.end;
    }
    if next != run.end || output == record {
        return Err("incomplete census or conflicting outputs".into());
    }
    fresh(output, &verified)?;
    fresh(record, run.record_text().as_bytes())?;
    Ok(next - run.start)
}
