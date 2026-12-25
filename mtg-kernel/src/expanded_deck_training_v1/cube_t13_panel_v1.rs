//! Measurement-only collection for the Cube T13 acceptance panel.

use super::{
    bind_collection_training_math_v1, card_semantics_e1, collect_episode_hooked_with_options_v1,
    ensure, err, flat_v9_requested_v1, load_collection_policy_and_identity_v1,
    load_learner_from_source_bytes_v1, loaded_source_profile_v1, read_pinned_shared_v1, sha,
    CacheRememberV1, CardSemanticsConfigV1, CollectEpisodeErrorV1, CollectionEpisodeOptionsV1,
    CollectionSamplerV1, ExpandedEpisodeV1, ExpandedModelSourceV1, ExpandedSeatBehaviorV1,
    LoadRoleV1, PauperMulliganModeV1, PauperOpeningV1, PlayPolicyOriginV1, TrainingMathV1,
    UncachedLearnerLoadV1,
};
use crate::cube_worker_liveness_v1::{with_heartbeat, WorkerProgress, HEARTBEAT_INTERVAL};
use crate::encoder_checked_uniform_v1::UniformSelectionCountsV1;
use crate::priority_action_windows_v1::SeatPriorityWindowsV1;
use crate::sideboard::DeckFormatV1;
use crate::sideboard_play_policy_v1::{FRESH_FEATURE_IDENTITY_V4, FRESH_FEATURE_IDENTITY_V9};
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

const PART_V2: &str = "cube-t13-part/v2";
const PROFILE_V2: &str = "cube-hand/v2";

/// Independent of the sampling arm. Both variants pin the *unattached*
/// genesis tensor state. Attaching E changes the file and section hash,
/// while preserving the installed weights and Adam state.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
enum ExpectedModelV2 {
    IdOnly {
        checkpoint_sha256: String,
        tensor_state_sha256: String,
    },
    ArmE {
        checkpoint_sha256: String,
        tensor_state_sha256: String,
        card_semantics: CardSemanticsConfigV1,
        binding: String,
    },
}

struct SelectionV2 {
    expected: ExpectedModelV2,
    episode_sha256: Vec<String>,
}

struct EvidenceV2 {
    part_sha256: String,
    episode_sha256: Vec<String>,
    model: Value,
}

/// The worker entry point stays the same. Select the successor only by its
/// explicit schema. Legacy maps and sequences still go to the original decoder.
fn read_part(request: &[u8]) -> Result<(PartV1, Option<SelectionV2>), String> {
    #[derive(Deserialize)]
    struct Version {
        schema: String,
    }
    if !serde_json::from_slice::<Version>(request).is_ok_and(|v| v.schema == PART_V2) {
        let part: PartV1 = serde_json::from_slice(request).map_err(err)?;
        ensure(
            part.schema == "cube-t13-part/v1",
            "unsupported T13 part schema",
        )?;
        return Ok((part, None));
    }

    ensure(
        request.len() <= 16 * 1024 * 1024,
        "T13 request exceeds 16 MiB",
    )?;
    // Check duplicates recursively before consuming the T13-specific fields.
    // The original episode flag goes through the shared true-only reader.
    let mut document = serde_json::from_slice::<crate::rl::StrictJsonValue>(request)
        .map_err(err)?
        .0;
    let fields = document
        .as_object_mut()
        .ok_or("T13 v2 requires a named map")?;
    ensure(
        fields.remove("cube_hand_profile") == Some(json!(PROFILE_V2))
            && fields.remove("hand_knowledge_by_name_v2") == Some(Value::Bool(true)),
        "T13 v2 requires the by-name Cube hand profile",
    )?;
    let model = fields
        .remove("expected_model")
        .ok_or("missing T13 expected_model")?;
    ensure(
        model.get("kind").is_some_and(Value::is_string)
            && model.get("card_semantics").is_none_or(Value::is_object)
            && fields.get("arm").is_some_and(Value::is_string)
            && fields.get("source").is_some_and(|source| {
                ["play_import", "feature_transfer", "checkpoint"]
                    .iter()
                    .all(|field| source[*field].is_object())
            }),
        "T13 v2 requires a named source and model and a sampling arm",
    )?;
    let expected = serde_json::from_value(model).map_err(err)?;
    let episodes = fields
        .get_mut("episodes")
        .and_then(Value::as_array_mut)
        .ok_or("T13 v2 requires an episode list")?;
    ensure(
        (1..=10_000).contains(&episodes.len()),
        "T13 part is outside the signed key range",
    )?;
    let mut episode_sha256 = Vec::with_capacity(episodes.len());
    for episode in episodes {
        // Hash the complete named episode, including its profile, as compact
        // sorted-key UTF-8 JSON without a trailing newline.
        episode.sort_all_objects();
        episode_sha256.push(sha(&serde_json::to_vec(episode).map_err(err)?));
        let map = episode
            .as_object_mut()
            .ok_or("T13 v2 requires named episodes")?;
        ensure(
            map.remove("cube_hand_profile") == Some(json!(PROFILE_V2)),
            "T13 v2 episode hand profile differs",
        )?;
        // A positional deck also decodes as ExpandedDeckListV1. It would
        // give the same game a different digest in the named v2 request.
        for key in ["registered", "selected"] {
            ensure(
                map.get(key)
                    .and_then(Value::as_array)
                    .is_some_and(|decks| decks.len() == 2 && decks.iter().all(Value::is_object)),
                "T13 v2 requires two named decks in each list",
            )?;
        }
    }
    let part = serde_json::from_value(document).map_err(err)?;
    Ok((
        part,
        Some(SelectionV2 {
            expected,
            episode_sha256,
        }),
    ))
}

pub(super) fn check_episode(episode: &ExpandedEpisodeV1) -> Result<(), String> {
    check_episode_contract(episode, false)
}

fn check_episode_contract(episode: &ExpandedEpisodeV1, by_name: bool) -> Result<(), String> {
    ensure(
        episode.hand_knowledge_by_name_v2 == by_name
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

/// One ordinary FlatV9 restore supplies all three of policy, state and
/// identity. The collection-only shortcut discards the checkpoint section.
fn load_v2(
    source: &ExpandedModelSourceV1,
    expected: &ExpectedModelV2,
) -> Result<(UncachedLearnerLoadV1, Value), String> {
    if let ExpectedModelV2::ArmE { card_semantics, .. } = expected {
        card_semantics_e1::validate_table_pin_v1(source, card_semantics)?;
    }
    let loaded = loaded_source_profile_v1::scoped_v1(LoadRoleV1::CollectLearner, || {
        let bytes = read_pinned_shared_v1(&source.play_import)?;
        load_learner_from_source_bytes_v1(source, &bytes, None, CacheRememberV1::PolicyOnly)
    })?;
    let model = verify_loaded_v2(source, expected, &loaded)?;
    Ok((loaded, model))
}

fn verify_loaded_v2(
    source: &ExpandedModelSourceV1,
    expected: &ExpectedModelV2,
    loaded: &UncachedLearnerLoadV1,
) -> Result<Value, String> {
    let identity = &loaded.identity;
    let state = &loaded.state;
    let policy = &loaded.policy;
    let (checkpoint, tensor_state, config, binding) = match expected {
        ExpectedModelV2::IdOnly {
            checkpoint_sha256,
            tensor_state_sha256,
        } => (checkpoint_sha256, tensor_state_sha256, None, None),
        ExpectedModelV2::ArmE {
            checkpoint_sha256,
            tensor_state_sha256,
            card_semantics,
            binding,
        } => (
            checkpoint_sha256,
            tensor_state_sha256,
            Some(card_semantics),
            Some(binding.as_str()),
        ),
    };
    // The installed model retains its V4 import digests. Only the effective
    // policy features and restored checkpoint have the V9 contract.
    let features = policy.feature_identity_v1();
    let PlayPolicyOriginV1::FreshInitialization(import) = policy.identity_v1() else {
        return Err("T13 v2 requires a fresh V4 import".into());
    };
    ensure(
        source.checkpoint.as_ref().map(|pin| &pin.sha256) == Some(checkpoint)
            && identity.checkpoint_sha256.as_ref() == Some(checkpoint)
            && identity.state_sha256 == *tensor_state
            && identity.state_sha256 == super::hex(&state.state_sha256_v1().map_err(err)?)
            && identity.source_import == *policy.identity_v1()
            && import.feature_contract_digest == FRESH_FEATURE_IDENTITY_V4.feature_contract_digest
            && import.feature_encoding_digest == FRESH_FEATURE_IDENTITY_V4.feature_encoding_digest
            && identity.model.feature_contract_digest == import.feature_contract_digest
            && identity.model.feature_encoding_digest == import.feature_encoding_digest
            && state.model_v1().is_v9_cube_v1()
            && state.training_math_v1() == TrainingMathV1::PortableV1
            && features == FRESH_FEATURE_IDENTITY_V9
            && identity.feature_schema_version == features.feature_schema_version
            && identity.feature_registry_version == features.feature_registry_version
            && identity.features_source_sha256 == features.features_source_sha256
            && identity.feature_descriptor_sha256 == features.feature_descriptor_sha256
            && policy.collection_sampler_identity_v1().is_none(),
        "T13 v2 loaded checkpoint or FlatV9 model differs from the selection",
    )?;
    let tensors = state.tensors_v1().map_err(err)?;
    ensure(
        tensors.adam_step == 0
            && tensors.parameters.len() == card_semantics_e1::FLAT_V9_TENSORS_V1
            && tensors
                .first_moments
                .iter()
                .chain(&tensors.second_moments)
                .all(|row| row.values.iter().all(|value| value.to_bits() == 0)),
        "T13 v2 requires pristine FlatV9 optimizer state",
    )?;
    // Compare every named tensor, shape and value to the installed policy.
    ensure(
        identity.model.model_parameter_sha256 == state.model_v1().parameter_manifest_sha256_v1()
            && identity.model == policy.actual_model_identity_v1(),
        "T13 v2 installed model differs from the restored tensors",
    )?;

    let section = state.loaded_card_semantics.as_ref();
    card_semantics_e1::validate_binding_v1(section, binding)?;
    // Restore against the actual table bytes and dimensions. A valid hash
    // alone also covers a nonzero or previously trained projection.
    let projection = card_semantics_e1::load_training_v1(source, config, section)?;
    let mut model = json!({
        "checkpoint_sha256": identity.checkpoint_sha256,
        "tensor_state_sha256": identity.state_sha256,
        "weights_sha256": identity.model.weights_sha256,
        "play_import_sha256": source.play_import.sha256,
        "import_feature_contract_digest": identity.model.feature_contract_digest,
        "import_feature_encoding_digest": identity.model.feature_encoding_digest,
        "feature_contract_digest": features.feature_contract_digest,
        "feature_encoding_digest": features.feature_encoding_digest,
    });
    match (config, projection, section) {
        (None, None, None) => model["kind"] = json!("id-only"),
        (Some(table), Some(projection), Some(saved)) => {
            ensure(
                projection.p_step_v1() == 0
                    && saved
                        .weight
                        .iter()
                        .chain(&saved.first_moments)
                        .chain(&saved.second_moments)
                        .all(|&bits| bits == 0),
                "T13 v2 requires the zero-step Arm E projection",
            )?;
            model["kind"] = json!("arm-e");
            model["table_sha256"] = json!(table.table_sha256);
            model["binding"] = json!(projection.binding_v1());
        }
        _ => return Err("T13 v2 projection differs from the selected model".into()),
    }
    Ok(model)
}

/// Validate the whole partition before opening any model or starting a game.
/// The caller owns coverage, matching and uniqueness across worker partitions.
fn check_part(request: &[u8]) -> Result<(PartV1, Option<SelectionV2>), String> {
    let (part, selection) = read_part(request)?;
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
        if selection.is_some() {
            check_episode_contract(episode, true)?;
        } else {
            check_episode(episode)?;
        }
        ensure(ids.insert(&episode.id), "duplicate T13 episode id")?;
    }
    ensure(
        part.source.checkpoint.is_some() && flat_v9_requested_v1(&part.source)?,
        "T13 requires a pinned FlatV9 genesis",
    )?;
    Ok((part, selection))
}

/// Play a pinned contiguous partition exactly once. The supervisor owns the
/// process and treats a missing result, refusal or process death as a failure.
/// The same stdout journal records ordinary halts and natural outcomes.
pub fn play_part_v1(
    request: &[u8],
    progress_path: &Path,
    mut journal: impl Write,
) -> Result<(), String> {
    let (part, selection) = check_part(request)?;
    let (mut policy, identity, transfer, evidence) = if let Some(selection) = selection {
        let (loaded, model) = load_v2(&part.source, &selection.expected)?;
        let evidence = EvidenceV2 {
            part_sha256: sha(request),
            episode_sha256: selection.episode_sha256,
            model,
        };
        (
            loaded.policy,
            loaded.identity,
            loaded.transfer,
            Some(evidence),
        )
    } else {
        let (policy, identity, transfer) =
            load_collection_policy_and_identity_v1(&part.source, None)?;
        (policy, identity, transfer, None)
    };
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
    let runtime_sampler = policy.runtime_sampler_identity_v1();
    if evidence.is_some() {
        ensure(
            policy.collection_sampler_identity_v1() == sampler.identity_v1()
                && runtime_sampler
                    == sampler
                        .identity_v1()
                        .unwrap_or(super::WIDE_CATEGORICAL_SAMPLER_VERSION_V1),
            "T13 v2 loaded sampler differs from the selected arm",
        )?;
    }
    let learner = ExpandedSeatBehaviorV1 {
        source: part.source,
        identity,
    };
    let progress = WorkerProgress::new(part.first_key);
    let proof = evidence
        .as_ref()
        .map(|e| {
            worker_proof::Run::create(
                progress_path,
                &e.part_sha256,
                part.first_key..part.first_key + part.episodes.len() as u64,
            )
        })
        .transpose()?;
    let play = || {
        for (offset, episode) in part.episodes.iter().enumerate() {
            let key = part.first_key + offset as u64;
            progress.begin(key);
            let mut active = proof.as_ref().map(|run| run.begin(key)).transpose()?;
            let mut row = json!({"event": "start", "key": key, "id": episode.id});
            if let Some(evidence) = &evidence {
                row["schema"] = json!("cube-t13-row/v2");
                row["part_sha256"] = json!(evidence.part_sha256);
                row["episode_sha256"] = json!(evidence.episode_sha256[offset]);
                row["cube_hand_profile"] = json!(PROFILE_V2);
                row["hand_knowledge_by_name_v2"] = json!(episode.hand_knowledge_by_name_v2);
                row["model"] = evidence.model.clone();
                row["arm"] = json!(arm);
                row["sampler"] = json!(runtime_sampler);
                row["seed"] = json!(episode.seed);
                row["learner_seat"] = json!(episode.learner_seat);
                row["starting_player"] = json!(episode.starting_player);
            }
            let played = write_row(&mut journal, &row).and_then(|()| {
                if let Some(dir) = &record_dir {
                    crate::flat_policy_v6::recorder_v1::begin_episode_v1(
                        dir,
                        &format!("{arm}-{key:05}-{}", episode.id),
                        crate::flat_policy_v6::recorder_v1::SESSION_T13_V1,
                    )?;
                }
                let mut notify = |n| {
                    if let Some(active) = &mut active {
                        active.accepted(n);
                    }
                };
                #[cfg(test)]
                let mut changed = episode.clone();
                #[cfg(test)]
                let episode = {
                    if std::env::var("C_MUTANT").as_deref() == Ok("panel-old") {
                        changed.hand_knowledge_by_name_v2 = false;
                    }
                    &changed
                };
                Ok(collect_episode_hooked_with_options_v1(
                    &mut policy,
                    &learner,
                    None,
                    episode,
                    None,
                    CollectionEpisodeOptionsV1 {
                        typed_refusals: true,
                        progress: Some(progress.decision_counter()),
                        accepted_policy_step: if proof.is_some() {
                            Some(&mut notify)
                        } else {
                            None
                        },
                        ..Default::default()
                    },
                ))
            });
            // Reconcile after the final successful action, even on a typed
            // stop or a zero-step game. Defer propagation until the original
            // journal and B21 paths have recorded this outcome.
            let counted = progress.sample();
            let decisions = counted.1;
            let seal = match (&proof, active) {
                (Some(run), Some(active)) => run.finish(active, counted),
                (None, None) => Ok(()),
                _ => Err(format!("T13 key {key}: proof handle lost")),
            };
            // A start-row or recorder error still closes the timing interval
            // at zero. It remains fatal and cannot create a result row.
            let (status, outcome) = match played? {
                Ok(game) => ("natural", json!(game.terminal)),
                Err(error) => failure_outcome(error),
            };
            // Carry exactly the same identity on every outcome, including
            // typed stops. For v1 the seed first appears on the result.
            row["event"] = json!("result");
            row["seed"] = json!(episode.seed);
            row["status"] = json!(status);
            row["outcome"] = outcome;
            row["decisions"] = json!(decisions);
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
            check_result(key, &row)?;
            seal?;
        }
        Ok(())
    };
    with_heartbeat(progress_path, &progress, HEARTBEAT_INTERVAL, || {
        worker_proof::with_inspector(proof.as_ref(), &progress, play)
    })
}

fn failure_outcome(error: CollectEpisodeErrorV1) -> (&'static str, Value) {
    match error {
        CollectEpisodeErrorV1::NonNatural(terminal) => ("ordinary_halt", json!(terminal)),
        CollectEpisodeErrorV1::EncoderRefusal(refusal) => ("encoder_refusal", json!(refusal)),
        CollectEpisodeErrorV1::Other(error) => ("technical_stop", json!(error)),
    }
}

fn check_result(key: u64, row: &Value) -> Result<(), String> {
    if let Some(status @ ("encoder_refusal" | "technical_stop")) = row["status"].as_str() {
        return Err(format!("T13 key {key}: {status}"));
    }
    Ok(())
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

mod decision_progress;
pub mod worker_proof;

#[cfg(test)]
mod hand_tests;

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
