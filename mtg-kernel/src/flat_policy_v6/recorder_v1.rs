//! B21 recorded states for the unscored rehearsal (design v8 B21 and B36):
//! an opt-in recorder of every decision FlatV9 encodes for scoring, in the
//! B3 corpus form that `flat_v9_b21_on_recorded_states` reads.
//!
//! Off unless an episode is open on the thread: the T13 panel opens one per
//! episode only when `MTG_KERNEL_FLAT_V9_B21_RECORD_DIR` names a directory.
//! While off, the scoring encode reads one thread-local flag and nothing
//! else, so no decision, tensor or journal byte changes.
//!
//! Each episode streams one JSON file as the game is played. Plain labels
//! retain `<dir>/<label>.json`. For other T13 labels the filename retains
//! the arm and key, followed by `-~` and the lowercase SHA-256 of the full
//! UTF-8 label, then `.json`. The record always carries the original label:
//!
//! ```text
//! {"label": <label>, "session": <kind>, "visits": [
//!  {"index", "step", "physical_decision_id", "substep_index", "substep_count",
//!   "seat", "pregame", "menu", "menu_sha256", "substeps", "state", "answer"},
//!  ...],
//!  "visit_count": <visits>, "end": {"status", "refusal", "error"}}
//! ```
//!
//! `session` names the session settings the reader rebuilds each decision
//! with (`SESSION_T13_V1` for the T13 panel's episodes), and `pregame` marks
//! a London pregame decision.
//!
//! A visit is a decision FlatV9 encoded: the game state with its real object
//! ids, the decision's ids, the SHA-256 of its exact menu (`menu_sha256_v1`),
//! the answers given earlier within its physical decision (`substeps`, a
//! partially selected trigger order or combat inclusion prefix), which the
//! reader replays, and the row the session then applied (`answer`). Each
//! answer is recorded explicitly when the session applies it
//! (`observe_answer_v1`, from `FastActorSessionV1::step`), never inferred
//! from the next menu (final review, finding 4), so a visit is written once
//! its answer is known; a final visit the episode never answered has a null
//! `answer`. A refusal ends the applied prefix: `end.refusal` names its step
//! and substep. A file cut off before its `end` is not valid JSON, and an
//! `end` with an error is not a complete record; the reader rejects both.

use crate::flat_policy_v2::FlatDecisionErrorV2;
use crate::rl::ActionSemanticV1;
use crate::rl_session::{FastActorDecisionV1, FastActorSessionV1};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::Path;

/// The directory the T13 panel records into, when set.
pub(crate) const RECORD_DIR_ENV_V1: &str = "MTG_KERNEL_FLAT_V9_B21_RECORD_DIR";

/// The T13 panel's session settings: the Cube London reset with engine
/// windows for both seats, limited40 (the staged trigger order) and a stack
/// cap of 128 (`cube_t13_panel_v1`'s episode contract).
pub(crate) const SESSION_T13_V1: &str = "cube-t13-v1";

/// The SHA-256 of a menu's rows in JSON: the exact decision a recorded visit
/// names, its targets and options included.
pub(crate) fn menu_sha256_v1(menu: &[ActionSemanticV1]) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(menu).expect("action semantics serialize"))
    )
}

/// The menu's row kinds, in first appearance, and its row count.
fn menu_label_v1(menu: &[ActionSemanticV1]) -> String {
    let mut kinds: Vec<String> = Vec::new();
    for row in menu {
        let kind = serde_json::to_value(row)
            .ok()
            .and_then(|value| value["action_kind"].as_str().map(str::to_owned))
            .unwrap_or_default();
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    format!("{} x{}", kinds.join("+"), menu.len())
}

/// A recorded visit waiting for the answer the session applies to it.
struct PendingV1 {
    decision: FastActorDecisionV1,
    visit: serde_json::Value,
}

struct EpisodeV1 {
    label: String,
    file: std::io::BufWriter<std::fs::File>,
    visits: u64,
    /// The last recorded decision.
    last: Option<FastActorDecisionV1>,
    /// The last recorded visit, until its answer is applied.
    pending: Option<PendingV1>,
    /// The answers applied so far within the current physical decision.
    substeps: Vec<u32>,
    refusal: Option<serde_json::Value>,
    error: Option<String>,
}

thread_local! {
    static EPISODE: RefCell<Option<EpisodeV1>> = const { RefCell::new(None) };
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
}

fn io_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Whether an episode is being recorded on this thread.
pub(crate) fn recording_v1() -> bool {
    ACTIVE.with(Cell::get)
}

// Standard Cube ids contain ':' and '/'. Keep them in the record, never
// in a path component. '~' is outside the alphabet of all plain labels.
fn record_filename(label: &str, session: &str) -> Result<String, String> {
    if !label.is_empty()
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Ok(format!("{label}.json"));
    }
    if session == SESSION_T13_V1 {
        for arm in ["initial-weights", "uniform"] {
            let Some((key, id)) = label
                .strip_prefix(arm)
                .and_then(|rest| rest.strip_prefix('-'))
                .and_then(|rest| rest.split_once('-'))
            else {
                continue;
            };
            if key.len() == 5 && key.bytes().all(|b| b.is_ascii_digit()) && !id.is_empty() {
                let digest = Sha256::digest(label.as_bytes());
                return Ok(format!("{arm}-{key}-~{digest:x}.json"));
            }
        }
    }
    Err(format!("recorder label {label:?} is not a plain file name"))
}

/// Opens the episode's file (which must not exist) and records every
/// decision FlatV9 encodes on this thread until `end_episode_v1`; `session`
/// names the session settings the episode plays under.
pub(crate) fn begin_episode_v1(dir: &Path, label: &str, session: &str) -> Result<(), String> {
    let filename = record_filename(label, session)?;
    EPISODE.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_some() {
            return Err("a recorded episode is already open".to_owned());
        }
        std::fs::create_dir_all(dir).map_err(io_error)?;
        let path = dir.join(filename);
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let mut file = std::io::BufWriter::new(file);
        write!(
            file,
            "{{\"label\":{},\"session\":{},\"visits\":[",
            serde_json::to_string(label).map_err(io_error)?,
            serde_json::to_string(session).map_err(io_error)?
        )
        .map_err(io_error)?;
        *slot = Some(EpisodeV1 {
            label: label.to_owned(),
            file,
            visits: 0,
            last: None,
            pending: None,
            substeps: Vec::new(),
            refusal: None,
            error: None,
        });
        ACTIVE.with(|active| active.set(true));
        Ok(())
    })
}

/// Closes the open episode with its outcome `status` and returns its visit
/// count; an error recorded on the way is returned instead (the file still
/// ends with it, so the reader rejects the record). A last visit the episode
/// never answered is written with a null `answer`.
pub(crate) fn end_episode_v1(status: &str) -> Result<u64, String> {
    ACTIVE.with(|active| active.set(false));
    EPISODE.with(|cell| {
        let mut episode = cell
            .borrow_mut()
            .take()
            .ok_or("no recorded episode is open")?;
        if let Some(pending) = episode.pending.take() {
            if episode.error.is_none() {
                let mut visit = pending.visit;
                visit["answer"] = serde_json::Value::Null;
                if let Err(error) = write_visit_v1(&mut episode, &visit) {
                    episode.error = Some(error);
                }
            }
        }
        let end = json!({
            "status": status,
            "refusal": episode.refusal,
            "error": episode.error,
        });
        write!(
            episode.file,
            "
],\"visit_count\":{},\"end\":{end}}}
",
            episode.visits
        )
        .and_then(|()| episode.file.flush())
        .map_err(io_error)?;
        match episode.error {
            Some(error) => Err(format!("{}: {error}", episode.label)),
            None => Ok(episode.visits),
        }
    })
}

/// Records `session`'s decision `expected` once FlatV9 has encoded it for
/// scoring, or its refusal (`refusal`). Only the open episode's own decisions
/// are recorded, once each: a decision of the same step again (a second
/// encode, a session rebuilt at it) is skipped.
pub(crate) fn observe_v1(
    session: &FastActorSessionV1,
    expected: FastActorDecisionV1,
    refusal: Option<&FlatDecisionErrorV2>,
) {
    EPISODE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let Some(episode) = slot.as_mut() else {
            return;
        };
        if episode.error.is_some() {
            return;
        }
        if let Err(error) = record_v1(episode, session, expected, refusal) {
            episode.error = Some(error);
        }
    });
}

/// Records the row `answer` the session applies at `step` of `episode_id`
/// (from `FastActorSessionV1::step`, once the step is applied): the open
/// episode's waiting visit takes it as its `answer` and is written, and the
/// answer joins the substeps of its physical decision. A step of another
/// decision (one never encoded for scoring, or another session's) records
/// nothing.
pub(crate) fn observe_answer_v1(episode_id: u64, step: u64, answer: u32) {
    if !recording_v1() {
        return;
    }
    EPISODE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let Some(episode) = slot.as_mut() else {
            return;
        };
        if episode.error.is_some() {
            return;
        }
        let Some(pending) = episode.pending.take() else {
            return;
        };
        if pending.decision.episode_id != episode_id || pending.decision.step != step {
            episode.pending = Some(pending);
            return;
        }
        let mut visit = pending.visit;
        visit["answer"] = json!(answer);
        match write_visit_v1(episode, &visit) {
            Ok(()) => episode.substeps.push(answer),
            Err(error) => episode.error = Some(error),
        }
    });
}

fn write_visit_v1(episode: &mut EpisodeV1, visit: &serde_json::Value) -> Result<(), String> {
    let separator: &[u8] = if episode.visits == 0 {
        b"
"
    } else {
        b",
"
    };
    episode.file.write_all(separator).map_err(io_error)?;
    serde_json::to_writer(&mut episode.file, visit).map_err(io_error)?;
    episode.visits += 1;
    Ok(())
}

fn record_v1(
    episode: &mut EpisodeV1,
    session: &FastActorSessionV1,
    d: FastActorDecisionV1,
    refusal: Option<&FlatDecisionErrorV2>,
) -> Result<(), String> {
    if let Some(last) = &episode.last {
        if d.episode_id != last.episode_id || d.step <= last.step {
            // Another session, or a decision already recorded.
            return Ok(());
        }
    }
    if let Some(pending) = &episode.pending {
        return Err(format!(
            "step {}: the recorded decision at step {} has no applied answer",
            d.step, pending.decision.step
        ));
    }
    if let Some(error) = refusal {
        // The game stops at a refusal: the visits so far are its applied
        // prefix.
        if episode.refusal.is_none() {
            episode.refusal = Some(json!({
                "step": d.step,
                "physical_decision_id": d.physical_decision_id,
                "substep_index": d.substep_index,
                "error": format!("{error:?}"),
            }));
        }
        return Ok(());
    }
    let menu = session
        .diagnostic_current_action_semantics()
        .ok_or_else(|| format!("step {}: a scored decision has no menu", d.step))?;
    match &episode.last {
        Some(last) if last.physical_decision_id == d.physical_decision_id => {
            if d.step != last.step + 1 {
                return Err(format!(
                    "step {}: a substep after an unrecorded decision",
                    d.step
                ));
            }
        }
        _ => episode.substeps.clear(),
    }
    if episode.substeps.len() != d.substep_index as usize {
        return Err(format!(
            "step {}: {} recorded answers at substep index {}",
            d.step,
            episode.substeps.len(),
            d.substep_index
        ));
    }
    let visit = json!({
        "index": episode.visits,
        "step": d.step,
        "physical_decision_id": d.physical_decision_id,
        "substep_index": d.substep_index,
        "substep_count": d.substep_count,
        "seat": d.acting_player,
        "pregame": matches!(
            crate::rl_session::pauper_london_v1::london_pregame_view_v1(session.game_state()),
            Ok(Some(_))
        ),
        "menu": menu_label_v1(&menu),
        "menu_sha256": menu_sha256_v1(&menu),
        "substeps": episode.substeps,
        "state": session.game_state(),
    });
    episode.pending = Some(PendingV1 { decision: d, visit });
    episode.last = Some(d);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const STANDARD: &str = "uniform-00007-3:toy/3:run/u0/j0/s0";

    #[test]
    fn only_t13_can_store_nonplain_episode_ids() {
        let fixture = "cube-engine-windows-fixture";
        for session in [fixture, SESSION_T13_V1] {
            for label in [
                "",
                "../x",
                "uniform-../x",
                "uniform-000/1-foo",
                "other-00001-a/b",
            ] {
                assert!(record_filename(label, session).is_err());
            }
            let plain = "initial-weights-00007-safe_1.0";
            assert_eq!(
                record_filename(plain, session).unwrap(),
                format!("{plain}.json")
            );
        }
        assert!(record_filename(STANDARD, fixture).is_err());
        let name = record_filename(STANDARD, SESSION_T13_V1).unwrap();
        assert_eq!(
            name,
            "uniform-00007-~96c71df12f8e3274a7f2d7936cd8a320b6ef41f309328f3e8dc949668be78bd9.json"
        );
        let hostile = "uniform-00007-../../other:dir\\file";
        let safe = record_filename(hostile, SESSION_T13_V1).unwrap();
        assert_eq!(Path::new(&safe).components().count(), 1);
        assert!(safe.starts_with("uniform-00007-~"));
        assert!(!safe.contains(['/', '\\', ':']));
    }

    #[test]
    fn t13_keeps_logical_labels_and_never_replaces_an_episode() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("t13-records-{pid}-{nonce}"));
        fs::create_dir(&dir).unwrap();
        let mut paths = Vec::new();
        let id = format!("112:{}/0:/u0/j0/s0", "x".repeat(112));
        assert_eq!(id.len(), 128);
        let longest = format!("initial-weights-00007-{id}");
        for label in [
            STANDARD,
            longest.as_str(),
            "uniform-00007-3:\u{e9}\0/3:a\nb/u0/j0/s0",
            "initial-weights-00007-3:toy/3:run/u0/j0/s0",
            "uniform-00007-3:a/b/3:run/u0/j0/s0",
            "uniform-00007-3:a:b/3:run/u0/j0/s0",
            "uniform-00007-legacy",
        ] {
            assert!(!recording_v1());
            begin_episode_v1(&dir, label, SESSION_T13_V1).unwrap();
            assert!(recording_v1());
            assert_eq!(end_episode_v1("fixture").unwrap(), 0);
            let path = dir.join(record_filename(label, SESSION_T13_V1).unwrap());
            let bytes = fs::read(&path).unwrap();
            let record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(record["label"], label);
            assert_eq!(record["session"], SESSION_T13_V1);
            assert_eq!(record["visit_count"], 0);
            assert!(begin_episode_v1(&dir, label, SESSION_T13_V1).is_err());
            assert!(!recording_v1());
            assert_eq!(fs::read(&path).unwrap(), bytes);
            paths.push(path);
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), paths.len());
        for path in paths {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
}
