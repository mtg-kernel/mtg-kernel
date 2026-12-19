//! Measurement-only collection for the Cube T13 acceptance panel.

use super::{
    bind_collection_training_math_v1, collect_episode_hooked_with_options_v1, ensure, err,
    flat_v9_requested_v1, load_collection_policy_and_identity_v1, CollectEpisodeErrorV1,
    CollectionEpisodeOptionsV1, CollectionSamplerV1, ExpandedEpisodeV1, ExpandedModelSourceV1,
    ExpandedSeatBehaviorV1, PauperMulliganModeV1, PauperOpeningV1, TrainingMathV1,
};
use crate::cube_worker_liveness_v1::{with_heartbeat, WorkerProgress, HEARTBEAT_INTERVAL};
use crate::encoder_checked_uniform_v1::UniformSelectionCountsV1;
use crate::priority_action_windows_v1::SeatPriorityWindowsV1;
use crate::sideboard::DeckFormatV1;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ArmV1 {
    InitialWeights,
    Uniform,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PartV1 {
    schema: String,
    first_key: u64,
    arm: ArmV1,
    source: ExpandedModelSourceV1,
    episodes: Vec<ExpandedEpisodeV1>,
}

pub(super) fn check_episode(episode: &ExpandedEpisodeV1) -> Result<(), String> {
    ensure(
        !episode.hand_knowledge_by_name_v2
            && episode.flat_v9
            && episode.cube_flat_action_contract
            && episode.deck_format == Some(DeckFormatV1::Limited40V1)
            && episode.opening == Some(PauperOpeningV1::LondonV1)
            && episode.mulligan_modes == Some([PauperMulliganModeV1::Learned; 2])
            && episode.priority_windows == Some([SeatPriorityWindowsV1::EngineWindowsV1; 2])
            && episode.starting_player == 0
            && episode.max_physical_decisions == 16_384
            && episode.max_policy_steps == 32_768
            && episode.max_stack_objects == Some(128),
        "T13 requires the declared Cube episode contract and caps",
    )?;
    ensure(
        episode.opponent.is_none()
            && episode.opponent_kind.is_none()
            && episode.opponent_search.is_none()
            && episode.runtime_rules.is_none()
            && episode.reset.is_none()
            && episode.london_keep_offset.is_none()
            && !episode.postboard,
        "T13 requires fresh game-one self-play",
    )?;
    episode.configurations()?;
    Ok(())
}

/// Play a pinned contiguous partition exactly once. The supervisor owns the
/// process and treats a missing result, refusal or process death as a failure.
/// The same stdout journal records ordinary halts and natural outcomes.
pub fn play_part_v1(
    request: &[u8],
    progress_path: &Path,
    mut journal: impl Write,
) -> Result<(), String> {
    let part: PartV1 = serde_json::from_slice(request).map_err(err)?;
    ensure(
        part.schema == "cube-t13-part/v1",
        "unsupported T13 part schema",
    )?;
    ensure(
        !part.episodes.is_empty()
            && part.episodes.len() <= 10_000
            && part
                .first_key
                .checked_add(part.episodes.len() as u64)
                .is_some_and(|end| end <= 10_000),
        "T13 part is outside the signed key range",
    )?;
    let mut ids = BTreeSet::new();
    for episode in &part.episodes {
        check_episode(episode)?;
        ensure(ids.insert(&episode.id), "duplicate T13 episode id")?;
    }
    ensure(
        part.source.checkpoint.is_some() && flat_v9_requested_v1(&part.source)?,
        "T13 requires a pinned FlatV9 genesis",
    )?;
    let (mut policy, identity, transfer) =
        load_collection_policy_and_identity_v1(&part.source, None)?;
    ensure(
        transfer.is_none() && identity.adam_step == 0 && policy.input_contract_v1().is_none(),
        "T13 requires an untransferred optimizer step-zero genesis",
    )?;
    bind_collection_training_math_v1(&part.source, None, TrainingMathV1::PortableV1, &mut policy)?;
    let sampler = match part.arm {
        ArmV1::InitialWeights => CollectionSamplerV1::Legacy,
        ArmV1::Uniform => CollectionSamplerV1::EncoderCheckedUniformV1,
    };
    // B21's opt-in recorded states (`flat_policy_v6::recorder_v1`): with the
    // directory set, every decision FlatV9 encodes is recorded, one record
    // per episode, labeled by arm, key and episode id.
    let record_dir = std::env::var_os(crate::flat_policy_v6::recorder_v1::RECORD_DIR_ENV_V1)
        .map(std::path::PathBuf::from);
    let arm = match part.arm {
        ArmV1::InitialWeights => "initial-weights",
        ArmV1::Uniform => "uniform",
    };
    sampler.apply_to_learner_v1(&mut policy)?;
    let learner = ExpandedSeatBehaviorV1 {
        source: part.source,
        identity,
    };
    let progress = WorkerProgress::new(part.first_key);
    with_heartbeat(progress_path, &progress, HEARTBEAT_INTERVAL, || {
        for (offset, episode) in part.episodes.iter().enumerate() {
            let key = part.first_key + offset as u64;
            progress.begin(key);
            write_row(
                &mut journal,
                &json!({"event": "start", "key": key, "id": episode.id}),
            )?;
            if let Some(dir) = &record_dir {
                crate::flat_policy_v6::recorder_v1::begin_episode_v1(
                    dir,
                    &format!("{arm}-{key:05}-{}", episode.id),
                    crate::flat_policy_v6::recorder_v1::SESSION_T13_V1,
                )?;
            }
            let played = collect_episode_hooked_with_options_v1(
                &mut policy,
                &learner,
                None,
                episode,
                None,
                CollectionEpisodeOptionsV1 {
                    typed_refusals: true,
                    progress: Some(progress.decision_counter()),
                    ..Default::default()
                },
            );
            let (_, decisions) = progress.sample();
            let (status, outcome) = match played {
                Ok(game) => ("natural", json!(game.terminal)),
                Err(CollectEpisodeErrorV1::NonNatural(terminal)) => {
                    ("ordinary_halt", json!(terminal))
                }
                Err(CollectEpisodeErrorV1::EncoderRefusal(refusal)) => {
                    ("encoder_refusal", json!(refusal))
                }
                Err(CollectEpisodeErrorV1::Other(error)) => ("technical_stop", json!(error)),
            };
            let mut row = json!({
                "event": "result", "key": key, "id": episode.id, "seed": episode.seed,
                "status": status, "outcome": outcome, "decisions": decisions,
            });
            record_uniform_counts(&mut row, policy.uniform_selection_counts_v1().transpose());
            let recorded = record_dir.as_ref().map(|_| {
                let status = row["status"].as_str().unwrap_or("unknown").to_owned();
                crate::flat_policy_v6::recorder_v1::end_episode_v1(&status)
            });
            match &recorded {
                Some(Ok(visits)) => row["b21_record"] = json!({"visits": visits}),
                Some(Err(error)) => row["b21_record"] = json!({"error": error}),
                None => {}
            }
            write_row(&mut journal, &row)?;
            if let Some(Err(error)) = recorded {
                return Err(format!("T13 key {key}: B21 record: {error}"));
            }
            if let Some(status @ ("encoder_refusal" | "technical_stop")) = row["status"].as_str() {
                return Err(format!("T13 key {key}: {status}"));
            }
        }
        Ok(())
    })
}

fn record_uniform_counts(
    row: &mut Value,
    counts: Result<Option<UniformSelectionCountsV1>, String>,
) {
    match counts {
        Ok(counts) => row["uniform"] = json!(counts),
        Err(error) => {
            // A scorer check can precede a failing selection. Keep the
            // original failure in the journal even if its counts are partial.
            row["uniform"] = Value::Null;
            row["uniform_counts_error"] = json!(error);
            if row["status"] != "encoder_refusal" {
                row["status"] = json!("technical_stop");
            }
        }
    }
}

fn write_row(journal: &mut impl Write, row: &serde_json::Value) -> Result<(), String> {
    serde_json::to_writer(&mut *journal, row).map_err(err)?;
    journal
        .write_all(b"\n")
        .and_then(|()| journal.flush())
        .map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_uniform_counts_keep_the_original_failure() {
        for status in [
            "technical_stop",
            "encoder_refusal",
            "ordinary_halt",
            "natural",
        ] {
            let mut row = json!({"status": status, "outcome": {"reason": "original"}});
            record_uniform_counts(&mut row, Err("selection pending".into()));
            assert_eq!(row["outcome"]["reason"], "original");
            assert_eq!(row["uniform_counts_error"], "selection pending");
            assert!(row["uniform"].is_null());
            assert_eq!(
                row["status"],
                if status == "encoder_refusal" {
                    "encoder_refusal"
                } else {
                    "technical_stop"
                }
            );
        }
    }
}
