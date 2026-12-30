//! Training admission, checkpoint state and offline import/export tools.
//!
//! Arm E trains two learners: the ordinary net-8 (33 tensors) and the FlatV9
//! net (`native_policy_value_net_v1::v9_cube_v1`, 37 tensors), each with the
//! projection P beside them (34 and 38 tensors in all, M3 amendment 1). The
//! V8 inclusion net (also 37 tensors) is not admitted. A FlatV9 genesis
//! (`v8_inclusion_conversion_v1`, then `flat_v9_conversion_v1`) gets its
//! zero P from the `attach` tool mode.
use super::*;

/// Tensor count of the ordinary net-8 learner.
pub(crate) const ORDINARY_TENSORS_V1: usize = 33;
/// Tensor count of the FlatV9 learner (the V8 inclusion net's 37, widened).
pub(crate) const FLAT_V9_TENSORS_V1: usize = 37;

/// Whether arm E trains `model`: the ordinary net-8 or the FlatV9 net.
pub(crate) fn admitted_learner_v1(model: &NativePolicyValueNetV1) -> bool {
    let tensors = model.parameter_snapshot_v1().len();
    if model.is_v9_cube_v1() {
        tensors == FLAT_V9_TENSORS_V1
    } else {
        tensors == ORDINARY_TENSORS_V1 && !model.is_v8_inclusion_v1()
    }
}

/// The tensor count arm E expects for a source's checkpoints.
fn expected_tensors_v1(source: &ExpandedModelSourceV1) -> Result<usize, String> {
    Ok(if flat_v9_requested_v1(source)? {
        FLAT_V9_TENSORS_V1
    } else {
        ORDINARY_TENSORS_V1
    })
}

pub(crate) fn validate_update_v1(
    config: Option<&CardSemanticsConfigV1>,
    source: &ExpandedModelSourceV1,
    backend: ExpandedUpdateBackendV1,
    loss: &ExpandedLossSelectionV1,
    auxiliary: bool,
) -> Result<(), String> {
    if let Some(config) = config {
        validate_table_pin_v1(source, config)?;
        ensure(
            source.s_learner.is_none()
                && source.w_learner.is_none()
                && !flat_v8_requested_v1(source)?
                && matches!(backend, ExpandedUpdateBackendV1::Cpu)
                && matches!(loss, ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. })
                && !auxiliary,
            "card semantics requires ordinary net8 CPU GAE",
        )?;
    }
    Ok(())
}

/// The Eternal catalog is the Cube build. Arm E on FlatV9 there always uses
/// the declared table, including when Update is called outside the run driver.
pub(super) fn validate_table_pin_v1(
    _source: &ExpandedModelSourceV1,
    _config: &CardSemanticsConfigV1,
) -> Result<(), String> {
    #[cfg(feature = "eternal-fixtures")]
    if flat_v9_requested_v1(_source)? {
        crate::card_semantics_e1_cube_v1::validate_table_pin_v1(_config)?;
    }
    Ok(())
}

pub(crate) fn model_architecture_version_v1(
    model: &NativePolicyValueNetV1,
    with_projection: bool,
) -> Option<String> {
    (with_projection && model.is_v9_cube_v1())
        .then(|| format!("{}+cse1", model.architecture_identity_v1()))
}

/// Missing members default to None; an explicitly present null is invalid.
pub(crate) fn deserialize_present_v1<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)?
        .map(Some)
        .ok_or_else(|| serde::de::Error::custom("card_semantics must not be null"))
}

/// The caller supplies the section from its existing checkpoint parse or
/// loaded-source cache. This admission never performs another checkpoint read.
pub(crate) fn load_training_v1(
    source: &ExpandedModelSourceV1,
    config: Option<&CardSemanticsConfigV1>,
    saved: Option<&CardSemanticsSectionV1>,
) -> Result<Option<CardSemanticsV1>, String> {
    bind_training_v1(
        config.map(CardSemanticsConfigV1::load_v1).transpose()?,
        saved,
        source.checkpoint.is_some(),
    )
}

fn bind_training_v1(
    mut state: Option<CardSemanticsV1>,
    saved: Option<&CardSemanticsSectionV1>,
    checkpoint: bool,
) -> Result<Option<CardSemanticsV1>, String> {
    match (&mut state, saved) {
        (Some(state), Some(saved)) => state.restore_v1(saved)?,
        (None, Some(_)) => return Err("card semantics checkpoint requires card_semantics config (export for flag-off training)".into()),
        (Some(_), None) if checkpoint => return Err("card semantics checkpoint section missing; use fork-import (net-8) or attach (FlatV9)".into()),
        _ => {}
    }
    Ok(state)
}

// A one-shot tool command; the size difference between variants is irrelevant.
#[allow(clippy::large_enum_variant)]
#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case", deny_unknown_fields)]
enum ToolV1 {
    Export {
        source: ExpandedModelSourceV1,
        output_directory: PathBuf,
    },
    ForkImport {
        source: ExpandedModelSourceV1,
        initial_source: ExpandedModelSourceV1,
        tokens: Vec<usize>,
        card_semantics: CardSemanticsConfigV1,
        output_directory: PathBuf,
    },
    /// Switches arm E on for a FlatV9 checkpoint (M2 T8b): the same tensors,
    /// moments and Adam step with a zero P section beside them.
    Attach {
        source: ExpandedModelSourceV1,
        card_semantics: CardSemanticsConfigV1,
        output_directory: PathBuf,
    },
}

pub fn tool_json_v1(text: &str) -> Result<Value, String> {
    crate::rl::parse_strict_json_value(text).map_err(err)?;
    match serde_json::from_str(text).map_err(err)? {
        ToolV1::Export {
            source,
            output_directory,
        } => {
            let (_, state) = initialize_any_math_v1(&source)?;
            let pin = source
                .checkpoint
                .as_ref()
                .ok_or("export requires checkpoint")?;
            let mut saved = read_checkpoint_v1(pin)?;
            ensure(
                saved.card_semantics.is_some(),
                "export requires card semantics section",
            )?;
            saved.card_semantics = None;
            saved.model_architecture_version = None;
            saved.state_sha256 = hex(&state.state_sha256_v1().map_err(err)?);
            ensure(
                !output_directory.exists(),
                "output directory already exists",
            )?;
            fs::create_dir(&output_directory).map_err(err)?;
            let output = publish_json(&output_directory, "checkpoint.json", &saved)?;
            let back = readback_v1(&source, &output, None)?;
            ensure(
                same_tensors_v1(&saved, &back),
                "export readback tensor identity differs",
            )?;
            Ok(json!({"checkpoint":output}))
        }
        ToolV1::ForkImport {
            source,
            initial_source,
            tokens,
            card_semantics,
            output_directory,
        } => {
            let pin = source
                .checkpoint
                .as_ref()
                .ok_or("fork-import requires checkpoint")?;
            let admission: ForkAdmissionV1 = read_checkpoint_metadata_v1(pin)?;
            admission.validate_v1()?;
            let mut saved = read_checkpoint_v1(pin)?;
            admit_fork_v1(&saved)?;
            ensure(
                source.s_learner.is_none()
                    && source.w_learner.is_none()
                    && !flat_v8_requested_v1(&source)?
                    && !flat_v9_requested_v1(&source)?,
                "fork-import requires an ordinary 33-tensor source",
            )?;
            let (policy, state, transfer) = initialize_with_transfer_context(&source)?;
            ensure(
                transfer.is_none() && policy.input_contract_v1().is_none(),
                "fork-import requires an ordinary input contract without registry transfer",
            )?;
            ensure(
                initial_source.checkpoint.is_none()
                    && initial_source.s_learner.is_none()
                    && initial_source.w_learner.is_none(),
                "initial source must be fresh initialization",
            )?;
            let bytes = read_pinned_bytes(&initial_source.play_import)?;
            let descriptor = fresh_initialization_source::parse_source_v1(&bytes)?;
            let initial = fresh_initialization_source::load_policy_v1(
                &descriptor,
                &initial_source.feature_transfer,
            )?;
            ensure(
                initial.identity_v1() == &saved.source_import,
                "initialization source differs from checkpoint lineage",
            )?;
            let parameters = initial.training_parameters_v3();
            let index = saved
                .parameters
                .iter()
                .position(|t| t.name == "card_embedding.weight")
                .ok_or("missing card embedding")?;
            ensure(
                saved.parameters[index].shape.len() == 2 && saved.parameters[index].shape[1] == 16,
                "card semantics refuses wide network",
            )?;
            let initial_table = parameters
                .iter()
                .find(|t| t.name == "card_embedding.weight")
                .ok_or("missing initial card embedding")?;
            ensure(
                initial_table.shape == saved.parameters[index].shape,
                "initial card table shape differs",
            )?;
            let mut seen = BTreeSet::new();
            ensure(!tokens.is_empty(), "fork-import requires card tokens")?;
            for token in tokens {
                ensure(
                    token > 0 && token < initial_table.shape[0] && seen.insert(token),
                    "invalid or duplicate card token",
                )?;
                let range = token * 16..(token + 1) * 16;
                for (out, value) in saved.parameters[index].values[range.clone()]
                    .iter_mut()
                    .zip(&initial_table.values[range.clone()])
                {
                    *out = value.to_bits();
                }
                saved.first_moments[index].values[range.clone()].fill(0);
                saved.second_moments[index].values[range].fill(0);
            }
            let semantics = card_semantics.load_v1()?;
            let tensor_hash = checkpoint_tensors_v1(&saved, state.model_v1())?
                .state_sha256_v1()
                .map_err(err)?;
            saved.state_sha256 = hex(&tensor_hash);
            let mut enabled = saved.clone();
            enabled.card_semantics = Some(semantics.section_v1());
            enabled.state_sha256 =
                checkpoint_hash_v1(&tensor_hash, enabled.card_semantics.as_ref())?;
            let identical = saved.parameters == enabled.parameters
                && saved.first_moments == enabled.first_moments
                && saved.second_moments == enabled.second_moments
                && saved.adam_step == enabled.adam_step;
            ensure(
                identical && saved.parameters.len() == 33,
                "fork tensor identity differs",
            )?;
            ensure(
                !output_directory.exists(),
                "output directory already exists",
            )?;
            fs::create_dir(&output_directory).map_err(err)?;
            let off = publish_json(&output_directory, "flag_off.json", &saved)?;
            let on = publish_json(&output_directory, "card_semantics.json", &enabled)?;
            let off_back = readback_v1(&source, &off, None)?;
            let on_back = readback_v1(&source, &on, Some(&card_semantics))?;
            ensure(
                same_tensors_v1(&saved, &off_back)
                    && same_tensors_v1(&enabled, &on_back)
                    && same_tensors_v1(&off_back, &on_back),
                "fork readback tensor identity differs",
            )?;
            Ok(
                json!({"flag_off":off, "card_semantics":on, "tensors_and_moments_identical":identical}),
            )
        }
        ToolV1::Attach {
            source,
            card_semantics,
            output_directory,
        } => attach_v1(&source, &card_semantics, &output_directory),
    }
}

/// The `attach` mode: a FlatV9 checkpoint with no optional training section
/// gains a zero P section. Every tensor, both moment arrays, the Adam step
/// and the gauge anchor are kept; only the state digest changes (it then
/// covers the section). The output is read back through the normal loader
/// with the configuration.
fn attach_v1(
    source: &ExpandedModelSourceV1,
    card_semantics: &CardSemanticsConfigV1,
    output_directory: &Path,
) -> Result<Value, String> {
    let pin = source
        .checkpoint
        .as_ref()
        .ok_or("attach requires checkpoint")?;
    ensure(
        source.s_learner.is_none() && source.w_learner.is_none() && flat_v9_requested_v1(source)?,
        "attach requires a FlatV9 source",
    )?;
    let admission: ForkAdmissionV1 = read_checkpoint_metadata_v1(pin)?;
    admission.validate_v1()?;
    let saved = read_checkpoint_v1(pin)?;
    ensure(
        saved.card_semantics.is_none()
            && saved.archive_distillation.is_none()
            && saved.e_supported.is_none()
            && saved.soft_q.is_none()
            && saved.search_targets.is_none()
            && saved.ex1.is_none()
            && saved.exploration.is_none()
            && saved.registry_transfer.is_none()
            && saved.input_contract.is_none()
            && saved.parameters.len() == FLAT_V9_TENSORS_V1,
        "attach requires a FlatV9 checkpoint without optional training sections",
    )?;
    let (policy, state, transfer) = initialize_with_transfer_context(source)?;
    ensure(
        transfer.is_none()
            && policy.input_contract_v1().is_none()
            && state.model_v1().is_v9_cube_v1()
            && admitted_learner_v1(state.model_v1()),
        "attach requires a FlatV9 learner without registry transfer or input contract",
    )?;
    validate_table_pin_v1(source, card_semantics)?;
    let semantics = card_semantics.load_v1()?;
    let tensor_hash = state.state_sha256_v1().map_err(err)?;
    ensure(
        hex(&tensor_hash) == saved.state_sha256,
        "attach source state digest differs",
    )?;
    let mut enabled = saved.clone();
    enabled.card_semantics = Some(semantics.section_v1());
    enabled.model_architecture_version = model_architecture_version_v1(state.model_v1(), true);
    enabled.state_sha256 = checkpoint_hash_v1(&tensor_hash, enabled.card_semantics.as_ref())?;
    let bytes = serde_json::to_vec(&enabled).map_err(err)?;
    // Write and verify the checkpoint in a fresh hidden staging directory
    // beside the output, then publish the verified directory with one atomic
    // no-replace move and a parent sync. The output never exists unverified
    // and is never replaced (an existing one, even empty, is refused). An
    // attach interrupted before the move leaves only its staging directory,
    // so a retry is not refused; one interrupted after the move but before
    // the parent sync may leave the verified output in place, which a retry
    // then refuses as existing. A failure before the move removes the
    // staging directory and syncs the parent (a cleanup failure is reported
    // with its path); a failed sync after the move keeps the output.
    let paths = AttachPathsV1::new_v1(output_directory)?;
    ensure(
        !output_directory.exists(),
        "output directory already exists",
    )?;
    let parent =
        crate::durable_publication_v1::capture_existing_publication_parent_v1(&paths.parent)
            .map_err(|error| error.to_string())?;
    let stage_name = attach_stage_name_v1();
    let stage = paths.parent.join(&stage_name);
    fs::create_dir(&stage).map_err(|error| format!("{}: {error}", stage.display()))?;
    let published = (|| -> Result<String, String> {
        let staged = publish_json_bytes_v1(&stage, ATTACH_OUTPUT_FILE_V1, &bytes)?;
        #[cfg(test)]
        if ATTACH_HOOK_FOR_TEST.with(std::cell::Cell::get) == AttachHookV1::FailReadback {
            return Err("injected attach readback failure".into());
        }
        let back = readback_v1(source, &staged, Some(card_semantics))?;
        ensure(
            same_tensors_v1(&saved, &back) && back.card_semantics == enabled.card_semantics,
            "attach readback differs",
        )?;
        #[cfg(test)]
        if ATTACH_HOOK_FOR_TEST.with(std::cell::Cell::get) == AttachHookV1::CompeteBeforeMove {
            fs::create_dir(output_directory).map_err(err)?;
        }
        crate::durable_move_publication_v2::publish_directory_by_move_no_replace_v2(
            &parent,
            std::ffi::OsStr::new(&stage_name),
            &paths.name,
        )
        .map_err(|error| match error {
            crate::durable_move_publication_v2::DirectoryMoveErrorV2::NotMoved(error) => {
                if error.kind()
                    == crate::durable_publication_v1::DurablePublicationErrorKindV1::FinalCollision
                {
                    "output directory already exists".to_owned()
                } else {
                    error.to_string()
                }
            }
            crate::durable_move_publication_v2::DirectoryMoveErrorV2::MovedUnsynced {
                final_path,
                error,
            } => format!(
                "{ATTACH_MOVED_UNSYNCED_V1}: {} holds the verified checkpoint, but its parent sync failed ({error}), so its durability is uncertain; it was kept",
                final_path.display()
            ),
        })?;
        Ok(staged.sha256)
    })();
    let sha256 = match published {
        Ok(sha256) => sha256,
        // The verified output is in place: keep it and say so.
        Err(error) if error.starts_with(ATTACH_MOVED_UNSYNCED_V1) => return Err(error),
        Err(error) => {
            let cleanup = fs::remove_dir_all(&stage)
                .map_err(|cleanup| format!("cleanup of {} failed: {cleanup}", stage.display()))
                .and_then(|()| {
                    crate::durable_publication_v1::sync_parent_namespace_v1(&parent)
                        .map_err(|sync| format!("cleanup parent sync failed: {sync}"))
                });
            return Err(match cleanup {
                Ok(()) => error,
                Err(cleanup) => format!("{error}; {cleanup}"),
            });
        }
    };
    let on = PinnedFileV1 {
        path: output_directory.join(ATTACH_OUTPUT_FILE_V1),
        sha256,
    };
    Ok(
        json!({"card_semantics":on, "binding": semantics.binding_v1(),
        "state_sha256": enabled.state_sha256,
        "model_architecture_version": enabled.model_architecture_version,
        "tensors_and_moments_identical": true}),
    )
}

/// The checkpoint file `attach` writes in its output directory.
const ATTACH_OUTPUT_FILE_V1: &str = "card_semantics.json";
/// Start of the error when the output was published but its parent sync
/// failed; that output is kept, never cleaned up.
const ATTACH_MOVED_UNSYNCED_V1: &str = "attach published its output but could not sync it";
/// Prefix of `attach`'s hidden staging directories beside the output. One
/// left by an interrupted attach is never reused and may be deleted by hand.
const ATTACH_STAGE_PREFIX_V1: &str = ".cse1-attach-";

/// Where `attach` publishes: the output's parent (`.` for a single-component
/// output) and its final component.
#[derive(Debug, PartialEq, Eq)]
struct AttachPathsV1 {
    parent: PathBuf,
    name: std::ffi::OsString,
}

impl AttachPathsV1 {
    fn new_v1(output_directory: &Path) -> Result<Self, String> {
        let name = output_directory
            .file_name()
            .ok_or("attach output directory needs a final path component")?
            .to_owned();
        let parent = match output_directory.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
            _ => PathBuf::from("."),
        };
        Ok(Self { parent, name })
    }
}

/// A staging name no earlier attempt used: the prefix, the process id and
/// a process-wide counter with the wall clock (short, so output names near
/// the component-length limit still work).
fn attach_stage_name_v1() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!(
        "{ATTACH_STAGE_PREFIX_V1}{}-{}-{nanos:x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AttachHookV1 {
    None,
    /// Fails after the staged publication, before readback.
    FailReadback,
    /// Creates an empty output directory just before the final move.
    CompeteBeforeMove,
}

#[cfg(test)]
thread_local! {
    static ATTACH_HOOK_FOR_TEST: std::cell::Cell<AttachHookV1> = const { std::cell::Cell::new(AttachHookV1::None) };
}

#[derive(Deserialize)]
struct ForkAdmissionV1 {
    #[serde(default, deserialize_with = "present_value_v1")]
    archive_distillation: Option<Value>,
    #[serde(default, deserialize_with = "present_value_v1")]
    e_supported: Option<Value>,
    #[serde(default, deserialize_with = "present_value_v1")]
    soft_q: Option<Value>,
    #[serde(default, deserialize_with = "present_value_v1")]
    search_targets: Option<Value>,
    #[serde(default, deserialize_with = "present_value_v1")]
    ex1: Option<Value>,
    #[serde(default, deserialize_with = "present_value_v1")]
    exploration: Option<Value>,
    #[serde(default, deserialize_with = "present_value_v1")]
    registry_transfer: Option<Value>,
    #[serde(default, deserialize_with = "present_value_v1")]
    input_contract: Option<Value>,
    #[serde(default, deserialize_with = "present_value_v1")]
    card_semantics: Option<Value>,
}
impl ForkAdmissionV1 {
    fn validate_v1(&self) -> Result<(), String> {
        ensure(self.archive_distillation.is_none()
            && self.e_supported.is_none()
            && self.soft_q.is_none()
            && self.search_targets.is_none()
            && self.ex1.is_none()
            && self.exploration.is_none()
            && self.registry_transfer.is_none()
            && self.input_contract.is_none()
            && self.card_semantics.is_none()
            , "fork-import requires an ordinary 33-tensor checkpoint without optional training sections")
    }
}

fn admit_fork_v1(saved: &ExpandedCheckpointV1) -> Result<(), String> {
    ensure(
        saved.card_semantics.is_none()
            && saved.archive_distillation.is_none()
            && saved.e_supported.is_none()
            && saved.soft_q.is_none()
            && saved.search_targets.is_none()
            && saved.ex1.is_none()
            && saved.exploration.is_none()
            && saved.registry_transfer.is_none()
            && saved.input_contract.is_none()
            && saved.parameters.len() == 33,
        "fork-import requires an ordinary 33-tensor checkpoint without optional training sections",
    )
}

fn same_tensors_v1(a: &ExpandedCheckpointV1, b: &ExpandedCheckpointV1) -> bool {
    matches!(a.parameters.len(), ORDINARY_TENSORS_V1 | FLAT_V9_TENSORS_V1)
        && a.parameters.len() == b.parameters.len()
        && a.parameters == b.parameters
        && a.first_moments == b.first_moments
        && a.second_moments == b.second_moments
        && a.adam_step == b.adam_step
}

fn readback_v1(
    source: &ExpandedModelSourceV1,
    pin: &PinnedFileV1,
    config: Option<&CardSemanticsConfigV1>,
) -> Result<ExpandedCheckpointV1, String> {
    let resumed = ExpandedModelSourceV1 {
        checkpoint: Some(pin.clone()),
        ..source.clone()
    };
    let (_, state) = initialize_any_math_v1(&resumed)?;
    load_training_v1(&resumed, config, state.loaded_card_semantics.as_ref())?;
    let saved = read_checkpoint_v1(pin)?;
    let snapshot = state.snapshot_v1().map_err(err)?;
    let parameters: Vec<_> = snapshot
        .parameters
        .iter()
        .map(ParameterBitsV1::from_native)
        .collect();
    let first: Vec<_> = snapshot
        .first_moments
        .iter()
        .map(ParameterBitsV1::from_native)
        .collect();
    let second: Vec<_> = snapshot
        .second_moments
        .iter()
        .map(ParameterBitsV1::from_native)
        .collect();
    ensure(
        parameters.len() == expected_tensors_v1(source)?
            && parameters == saved.parameters
            && first == saved.first_moments
            && second == saved.second_moments
            && snapshot.adam_step == saved.adam_step,
        "normal checkpoint loader readback differs from published tensors",
    )?;
    Ok(saved)
}

/// Run preflight reuses the source's normal checkpoint load and source cache:
/// the run's initial load (`load_initial_for_run_v1`) passes the policy and
/// train state it loaded, with whether the source is a registry transfer.
/// The run's projection, loaded once by its validation, takes the
/// checkpoint's section.
pub(crate) fn admit_run_initial_v1(
    source: &ExpandedModelSourceV1,
    policy: &FrozenPlayPolicyV1,
    state: &NativePolicyValueTrainStateV1,
    transfer: bool,
    semantics: &mut Option<CardSemanticsV1>,
) -> Result<(), String> {
    if semantics.is_some() {
        ensure(
            !transfer
                && policy.input_contract_v1().is_none()
                && admitted_learner_v1(state.model_v1()),
            "card semantics requires an ordinary 33-tensor learner",
        )?;
    }
    *semantics = bind_training_v1(
        semantics.clone(),
        state.loaded_card_semantics.as_ref(),
        source.checkpoint.is_some(),
    )?;
    Ok(())
}

/// The run's initial load at a fresh start, as the run driver calls it.
#[cfg(test)]
pub(crate) fn load_run_initial_v1(
    source: &ExpandedModelSourceV1,
    math: TrainingMathV1,
    semantics: &mut Option<CardSemanticsV1>,
) -> Result<ExpandedInferenceIdentityV1, String> {
    load_initial_for_run_v1(source, math, true, semantics).map(|loaded| loaded.identity)
}

/// Bind both the update receipt and the loaded checkpoint to the run. The
/// checkpoint section comes from the normal loader, including cache hits.
pub(crate) fn validate_binding_v1(
    section: Option<&CardSemanticsSectionV1>,
    binding: Option<&str>,
) -> Result<(), String> {
    ensure(
        section.map(|s| s.binding.as_str()) == binding
            && section.is_none_or(|s| s.schema == "card_semantics_e1"),
        "checkpoint card semantics binding differs from the run",
    )
}

pub(crate) fn validate_receipt_v1(document: &Value, binding: Option<&str>) -> Result<(), String> {
    let expected = binding.map(|binding| json!({"binding": binding}));
    ensure(
        document.get("card_semantics") == expected.as_ref(),
        "update card semantics binding differs from the run",
    )
}

#[cfg(test)]
pub(crate) fn checkpoint_test_bytes_v1(
    state: &NativePolicyValueTrainStateV1,
    semantics: Option<&CardSemanticsV1>,
) -> Vec<u8> {
    let (_, _, mut saved) = super::tests::checkpoint_fixture_v1();
    let snapshot = state.snapshot_v1().unwrap();
    saved.adam_step = snapshot.adam_step;
    saved.scorer_bias_anchor_bits = snapshot.scorer_bias_anchor_bits;
    saved.parameters = snapshot
        .parameters
        .iter()
        .map(ParameterBitsV1::from_native)
        .collect();
    saved.first_moments = snapshot
        .first_moments
        .iter()
        .map(ParameterBitsV1::from_native)
        .collect();
    saved.second_moments = snapshot
        .second_moments
        .iter()
        .map(ParameterBitsV1::from_native)
        .collect();
    saved.card_semantics = semantics.map(CardSemanticsV1::section_v1);
    saved.state_sha256 = checkpoint_hash_v1(
        &snapshot.state_sha256_v1().unwrap(),
        saved.card_semantics.as_ref(),
    )
    .unwrap();
    serde_json::to_vec(&saved).unwrap()
}

#[cfg(test)]
pub(crate) fn restore_test_bytes_v1(
    bytes: &[u8],
    semantics: Option<CardSemanticsV1>,
) -> Result<(NativePolicyValueTrainStateV1, Option<CardSemanticsV1>), String> {
    let (mut policy, model, _) = super::tests::checkpoint_fixture_v1();
    let saved: ExpandedCheckpointV1 = serde_json::from_slice(bytes).map_err(err)?;
    let semantics = bind_training_v1(semantics, saved.card_semantics.as_ref(), true)?;
    let state = restore_checkpoint_fields_v1(&saved, &mut policy, model)?;
    Ok((state, semantics))
}

#[cfg(test)]
pub(crate) fn fixture_files_v1(
    label: &str,
) -> (
    PathBuf,
    ExpandedModelSourceV1,
    CardSemanticsConfigV1,
    ExpandedCheckpointV1,
) {
    let root = std::env::temp_dir().join(format!(
        "projection-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4;
    let descriptor = fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
        &root.join("source"),
        identity,
        |_| {},
    );
    let source = ExpandedModelSourceV1 {
        play_import: publish_json(&root, "source.json", &descriptor).unwrap(),
        checkpoint: None,
        s_learner: None,
        w_learner: None,
        feature_transfer: FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: identity.feature_contract_digest.into(),
            expected_feature_encoding_digest: identity.feature_encoding_digest.into(),
        },
    };
    let (policy, state) = initialize_any_math_v1(&source).unwrap();
    let mut saved: ExpandedCheckpointV1 =
        serde_json::from_slice(&checkpoint_test_bytes_v1(&state, None)).unwrap();
    saved.schema = ordinary_checkpoint_schema_v1(policy.identity_v1()).into();
    saved.source_import = policy.identity_v1().clone();
    saved.feature_contract_digest = identity.feature_contract_digest.into();
    saved.feature_encoding_digest = identity.feature_encoding_digest.into();
    let config = fixture_table_v1(&root);
    (root, source, config, saved)
}

#[cfg(test)]
pub(crate) fn fixture_plain_checkpoint_v1(
    root: &Path,
    source: &ExpandedModelSourceV1,
) -> PinnedFileV1 {
    let (policy, state) = initialize_any_math_v1(source).unwrap();
    let mut saved: ExpandedCheckpointV1 =
        serde_json::from_slice(&checkpoint_test_bytes_v1(&state, None)).unwrap();
    saved.schema = ordinary_checkpoint_schema_v1(policy.identity_v1()).into();
    saved.source_import = policy.identity_v1().clone();
    let identity = policy.feature_identity_v1();
    saved.feature_contract_digest = identity.feature_contract_digest.into();
    saved.feature_encoding_digest = identity.feature_encoding_digest.into();
    publish_json(root, "plain-checkpoint.json", &saved).unwrap()
}

#[cfg(test)]
pub(crate) fn fixture_table_v1(root: &Path) -> CardSemanticsConfigV1 {
    fixture_table_for_cards_v1(root, [8, 58, 96, 120])
}

/// The fixture table's four rows on `cards`. Main plays different games
/// from the release line, so its end-to-end update test passes cards its
/// own game's learner decisions read.
#[cfg(test)]
pub(crate) fn fixture_table_for_cards_v1(root: &Path, cards: [u16; 4]) -> CardSemanticsConfigV1 {
    let rows: Vec<Value> = cards
        .into_iter()
        .zip([[2, 1], [-1, 0], [1, 2], [0, -1]])
        .map(|(card, vector)| json!({"card_id":card,"vector":vector}))
        .collect();
    let table = json!({"schema":"card_semantics_table/v1", "kernel_carddb_hash":format!("{KERNEL_CARDDB_HASH:016x}"),
        "vector_width":2, "card_count":4, "cards":rows});
    let pin = publish_json(root, "table.json", &table).unwrap();
    CardSemanticsConfigV1 {
        table_path: pin.path,
        table_sha256: pin.sha256,
    }
}

#[cfg(test)]
pub(crate) fn fixture_update_v1(
    source: &ExpandedModelSourceV1,
    config: &CardSemanticsConfigV1,
    output_directory: PathBuf,
) -> ExpandedTrainingCommandV1 {
    ExpandedTrainingCommandV1::Update {
        source: source.clone(),
        // Admission must precede reading any trajectory. If a gate vanishes,
        // this valid pin to a non-trajectory fails with a different error.
        trajectories: vec![source.play_import.clone()],
        card_semantics: Some(config.clone()),
        learning_rate: 0.0001,
        value_coefficient: 0.5,
        update_backend: ExpandedUpdateBackendV1::Cpu,
        update_backward_execution: UpdateBackwardExecutionV1::Sequential,
        loss_selection: ExpandedLossSelectionV1::GaeAdvantageValueV1 {
            gamma: 1.0,
            lambda: 0.9,
            entropy_coefficient: 0.0,
            pregame_advantage: Default::default(),
        },
        line_b: None,
        training_math: TrainingMathV1::PlatformLibm,
        record_format: CheckpointRecordFormatV1::V1,
        output_directory,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binding_off_load_and_integrity_are_enforced() {
        let (_, model, _) = super::super::tests::checkpoint_fixture_v1();
        let state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let semantics = CardSemanticsV1::fixture_v1();
        let bytes = checkpoint_test_bytes_v1(&state, Some(&semantics));
        assert!(restore_test_bytes_v1(&bytes, None).is_err());
        let absent = checkpoint_test_bytes_v1(&state, None);
        assert!(restore_test_bytes_v1(&absent, Some(semantics.clone())).is_err());
        let mut saved: ExpandedCheckpointV1 = serde_json::from_slice(&bytes).unwrap();
        saved.card_semantics.as_mut().unwrap().binding = "different".into();
        assert!(restore_test_bytes_v1(
            &serde_json::to_vec(&saved).unwrap(),
            Some(semantics.clone())
        )
        .unwrap_err()
        .contains("binding"));
        let mut saved: ExpandedCheckpointV1 = serde_json::from_slice(&bytes).unwrap();
        saved.card_semantics.as_mut().unwrap().p_step += 1;
        assert!(
            restore_test_bytes_v1(&serde_json::to_vec(&saved).unwrap(), Some(semantics))
                .unwrap_err()
                .contains("hash")
        );
    }
    #[test]
    fn other_learner_paths_refuse_configuration() {
        let config = CardSemanticsConfigV1 {
            table_path: PathBuf::new(),
            table_sha256: String::new(),
        };
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: PathBuf::new(),
                sha256: String::new(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V3.into(),
                expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V3.into(),
            },
        };
        assert!(validate_update_v1(
            Some(&config),
            &source,
            ExpandedUpdateBackendV1::Cpu,
            &ExpandedLossSelectionV1::TerminalReinforceValueV3,
            false
        )
        .is_err());
        let gae = ExpandedLossSelectionV1::GaeAdvantageValueV1 {
            gamma: 1.0,
            lambda: 1.0,
            entropy_coefficient: 0.0,
            pregame_advantage: PregameAdvantageV1::Gae,
        };
        assert!(validate_update_v1(
            Some(&config),
            &source,
            ExpandedUpdateBackendV1::Cpu,
            &gae,
            true
        )
        .is_err());
        assert!(validate_update_v1(
            Some(&config),
            &source,
            ExpandedUpdateBackendV1::Cuda { device_ordinal: 0 },
            &gae,
            false
        )
        .is_err());
    }
    #[test]
    fn update_dispatch_refuses_s_wide_and_flat_v8() {
        let (root, source, config, _) = fixture_files_v1("dispatch-refusals");
        for case in ["s-learner", "w-learner", "flat-v8"] {
            let output = root.join(case);
            let mut command = fixture_update_v1(&source, &config, output.clone());
            if let ExpandedTrainingCommandV1::Update { source, .. } = &mut command {
                match case {
                    "s-learner" => {
                        source.s_learner = Some(Box::new(s_learner_v1::SLearnerSourceV1 {
                            schema: s_learner_v1::S_LEARNER_SOURCE_SCHEMA_V1.into(),
                            initial: source.play_import.clone(),
                        }))
                    }
                    "w-learner" => {
                        source.w_learner = Some(Box::new(w_learner_v1::WLearnerSourceV1 {
                            schema: w_learner_v1::W_LEARNER_SOURCE_SCHEMA_V1.into(),
                            initial: source.play_import.clone(),
                        }))
                    }
                    _ => {
                        source.feature_transfer = FrozenPlayObservationTransferV3 {
                            expected_feature_contract_digest:
                                crate::native_flat_tensorizer_v8::FEATURE_CONTRACT_DIGEST_V8.into(),
                            expected_feature_encoding_digest:
                                crate::native_flat_tensorizer_v8::FEATURE_ENCODING_DIGEST_V8.into(),
                        }
                    }
                }
            }
            // Both public update routes must reach validate_update_v1. Check
            // its exact error so a later, unrelated refusal cannot pass.
            let plain = serde_json::to_value(&command).unwrap();
            let mut prepared = plain.clone();
            prepared["mode"] = json!("update_prepared");
            prepared["preparation_workers"] = json!(2);
            prepared["max_prepared_tensor_mebibytes"] =
                json!(DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES);
            for document in [plain, prepared] {
                let command = serde_json::from_value(document).unwrap();
                assert_eq!(
                    execute_v1(command).unwrap_err(),
                    "card semantics requires ordinary net8 CPU GAE",
                    "{case}"
                );
                assert!(!output.exists());
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn registry_transfer_is_refused_by_update_and_run_initial_load() {
        let transfer = fresh_registry_transfer_source::tests::fixture();
        let (root, _, config, _) = fixture_files_v1("transfer-refusal");
        let (_, _, context) = initialize_with_transfer_context(&transfer.source).unwrap();
        assert!(context.is_some());
        let output = root.join("update");
        assert_eq!(
            execute_v1(fixture_update_v1(&transfer.source, &config, output.clone())).unwrap_err(),
            "card semantics requires an ordinary 33-tensor learner"
        );
        assert!(!output.exists());
        assert_eq!(
            load_run_initial_v1(
                &transfer.source,
                TrainingMathV1::PlatformLibm,
                &mut Some(config.load_v1().unwrap())
            )
            .unwrap_err(),
            "card semantics requires an ordinary 33-tensor learner"
        );
        fs::remove_dir_all(root).unwrap();
    }

    fn write_saved(
        root: &Path,
        name: &str,
        source: &ExpandedModelSourceV1,
        saved: &mut ExpandedCheckpointV1,
    ) -> ExpandedModelSourceV1 {
        let (_, state) = initialize_any_math_v1(source).unwrap();
        let hash = checkpoint_tensors_v1(saved, state.model_v1())
            .unwrap()
            .state_sha256_v1()
            .unwrap();
        saved.state_sha256 = checkpoint_hash_v1(&hash, saved.card_semantics.as_ref()).unwrap();
        ExpandedModelSourceV1 {
            checkpoint: Some(publish_json(root, name, saved).unwrap()),
            ..source.clone()
        }
    }

    #[test]
    fn tools_export_and_fork_read_back_exact_tensors_moments_and_age() {
        let (root, initial, config, mut saved) = fixture_files_v1("tools");
        saved.adam_step = 17;
        saved.parameters[0].values[16] = 0.25f32.to_bits();
        saved.first_moments[0].values[16] = 0.5f32.to_bits();
        saved.second_moments[0].values[16] = 0.25f32.to_bits();
        // Token 2 is unlisted: all its weights and moments must survive.
        saved.parameters[0].values[32..48].fill((-0.375f32).to_bits());
        saved.first_moments[0].values[32..48].fill((-0.125f32).to_bits());
        saved.second_moments[0].values[32..48].fill(0.0625f32.to_bits());
        let source = write_saved(&root, "parent.json", &initial, &mut saved);
        let fork = tool_json_v1(
            &json!({"mode":"fork-import", "source":source,
            "initial_source":initial, "tokens":[1], "card_semantics":config,
            "output_directory":root.join("fork")})
            .to_string(),
        )
        .unwrap();
        let off: PinnedFileV1 = serde_json::from_value(fork["flag_off"].clone()).unwrap();
        let on: PinnedFileV1 = serde_json::from_value(fork["card_semantics"].clone()).unwrap();
        let a = readback_v1(&initial, &off, None).unwrap();
        let b = readback_v1(&initial, &on, Some(&config)).unwrap();
        assert!(same_tensors_v1(&a, &b));
        assert_eq!(a.adam_step, 17);
        let (_, initial_state) = initialize_any_math_v1(&initial).unwrap();
        let expected = initial_state.snapshot_v1().unwrap();
        assert_eq!(
            &a.parameters[0].values[16..32],
            &bits(&expected.parameters[0].values[16..32])
        );
        assert_eq!(&a.first_moments[0].values[16..32], &[0; 16]);
        assert_eq!(&a.second_moments[0].values[16..32], &[0; 16]);
        for output in [&a, &b] {
            assert_eq!(
                &output.parameters[0].values[32..48],
                &saved.parameters[0].values[32..48]
            );
            assert_eq!(
                &output.first_moments[0].values[32..48],
                &saved.first_moments[0].values[32..48]
            );
            assert_eq!(
                &output.second_moments[0].values[32..48],
                &saved.second_moments[0].values[32..48]
            );
        }
        let section = b.card_semantics.as_ref().unwrap();
        assert_eq!(section.p_step, 0);
        assert!(section
            .weight
            .iter()
            .chain(&section.first_moments)
            .chain(&section.second_moments)
            .all(|&v| v == 0));
        let mut export_checkpoint = b.clone();
        let section = export_checkpoint.card_semantics.as_mut().unwrap();
        section.weight[0] = 0.125f32.to_bits();
        section.p_step = 3;
        export_checkpoint.parameters[0].values[16] =
            (f32::from_bits(export_checkpoint.parameters[0].values[16]) + 0.125).to_bits();
        let enabled = write_saved(&root, "export-input.json", &initial, &mut export_checkpoint);
        let export = tool_json_v1(
            &json!({"mode":"export", "source":enabled,
            "output_directory":root.join("export")})
            .to_string(),
        )
        .unwrap();
        let pin: PinnedFileV1 = serde_json::from_value(export["checkpoint"].clone()).unwrap();
        let exported = readback_v1(&initial, &pin, None).unwrap();
        assert!(same_tensors_v1(&exported, &export_checkpoint));
        assert!(exported.card_semantics.is_none());
        // Container metadata has empty tensor lists. The ordinary tensor
        // count must come from its full decode, not from the metadata probe.
        checkpoint_container_v1::admit_writer_v1(&saved).unwrap();
        let encoded = checkpoint_container_v1::encode_v1(&saved).unwrap();
        let container = publish_checkpoint_file_v1(&root.join("parent.bin"), &encoded).unwrap();
        let container_source = ExpandedModelSourceV1 {
            checkpoint: Some(container),
            ..initial.clone()
        };
        let fork_v2 = tool_json_v1(
            &json!({"mode":"fork-import", "source":container_source,
            "initial_source":initial,"tokens":[1],"card_semantics":config,
            "output_directory":root.join("fork-v2")})
            .to_string(),
        )
        .unwrap();
        assert_eq!(fork_v2["flag_off"]["sha256"], fork["flag_off"]["sha256"]);
        assert_eq!(
            fork_v2["card_semantics"]["sha256"],
            fork["card_semantics"]["sha256"]
        );
        assert!(tool_json_v1(
            &json!({"mode":"fork-import", "source":source,
            "initial_source":initial,"tokens":[1],"card_semantics":null,
            "output_directory":root.join("null-config")})
            .to_string()
        )
        .is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fork_refuses_every_optional_training_section_and_flat_v8() {
        let (root, initial, config, saved) = fixture_files_v1("fork-refusals");
        for field in [
            "archive_distillation",
            "e_supported",
            "soft_q",
            "search_targets",
            "ex1",
            "exploration",
            "registry_transfer",
            "input_contract",
            "card_semantics",
            "flat_v8",
            "card_semantics_null",
        ] {
            let mut document = serde_json::to_value(&saved).unwrap();
            if field == "flat_v8" {
                let tensors = document["parameters"].as_array_mut().unwrap();
                for _ in 0..4 {
                    tensors.push(tensors[0].clone());
                }
            } else if field == "card_semantics_null" {
                document["card_semantics"] = Value::Null;
            } else {
                // Admission must precede following any unsupported section's
                // external references or trying to interpret its schema.
                document[field] = json!({"unsupported":true});
            }
            let pin = publish_json(&root, &format!("{field}.json"), &document).unwrap();
            let source = ExpandedModelSourceV1 {
                checkpoint: Some(pin),
                ..initial.clone()
            };
            let output = root.join(format!("out-{field}"));
            let error = tool_json_v1(
                &json!({"mode":"fork-import", "source":source,
                "initial_source":initial, "tokens":[1], "card_semantics":config,
                "output_directory":output})
                .to_string(),
            )
            .unwrap_err();
            assert!(error.contains("ordinary 33-tensor"), "{field}: {error}");
            assert!(!output.exists());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn production_loaders_refuse_missing_off_binding_and_schema_even_on_cache_hits() {
        let (root, initial, config, mut saved) = fixture_files_v1("admission");
        let plain = write_saved(&root, "plain.json", &initial, &mut saved);
        let error = load_run_initial_v1(
            &plain,
            TrainingMathV1::PlatformLibm,
            &mut Some(config.load_v1().unwrap()),
        )
        .err()
        .unwrap();
        assert!(error.contains("section missing"));
        saved.card_semantics = Some(config.load_v1().unwrap().section_v1());
        let enabled = write_saved(&root, "enabled.json", &initial, &mut saved);
        for _ in 0..2 {
            load_run_initial_v1(
                &enabled,
                TrainingMathV1::PlatformLibm,
                &mut Some(config.load_v1().unwrap()),
            )
            .unwrap();
            assert!(
                load_run_initial_v1(&enabled, TrainingMathV1::PlatformLibm, &mut None)
                    .err()
                    .unwrap()
                    .contains("requires")
            );
            assert!(initialize(&enabled)
                .err()
                .unwrap()
                .contains("card semantics"));
        }
        assert!(load_ordinary_bo3_parent_v1(&enabled)
            .err()
            .unwrap()
            .contains("BO3 transition refuses card semantics"));
        assert!(weights_snapshot_v1::weights_snapshot_v1(
            enabled.checkpoint.as_ref().unwrap(),
            &root.join("weights.bin")
        )
        .unwrap_err()
        .contains("weights snapshot refuses card semantics"));
        // The container carries the section (version 2).
        checkpoint_container_v1::admit_writer_v1(&saved).unwrap();
        for field in ["binding", "schema"] {
            let mut invalid = saved.clone();
            let section = invalid.card_semantics.as_mut().unwrap();
            if field == "binding" {
                section.binding = "wrong".into();
            } else {
                section.schema = "wrong".into();
            }
            let source = write_saved(&root, &format!("{field}.json"), &initial, &mut invalid);
            assert!(load_run_initial_v1(
                &source,
                TrainingMathV1::PlatformLibm,
                &mut Some(config.load_v1().unwrap())
            )
            .err()
            .unwrap()
            .contains("binding"));
        }
        fs::remove_dir_all(root).unwrap();
    }

    /// A flag-on checkpoint written as a container (version 2, P and both
    /// moment arrays in their own sections) loads into exactly the state its
    /// v1 JSON twin loads into, through the run's loader, the trainer's
    /// readback and the update's metadata probe; a changed P bit decodes but
    /// is refused by the state hash, as it is in JSON.
    #[test]
    fn a_flag_on_container_loads_the_state_its_v1_twin_loads() {
        let (root, initial, config, mut saved) = fixture_files_v1("container-twin");
        let mut section = config.load_v1().unwrap().section_v1();
        // Negative zero, the smallest subnormal and values with long
        // mantissas: bits a decimal detour through f32 arithmetic could lose.
        let bits = |i: usize| match i % 4 {
            0 => (-0.0f32).to_bits(),
            1 => 1,
            2 => (0.1f32 + i as f32).to_bits(),
            _ => (-(i as f32) / 3.0).to_bits(),
        };
        let lengths = card_semantics_lengths(&section);
        section.weight = (0..lengths[0]).map(bits).collect();
        section.first_moments = (0..lengths[1]).map(|i| bits(i + 1)).collect();
        section.second_moments = (0..lengths[2])
            .map(|i| (i as f32 / 7.0 + 0.5).to_bits())
            .collect();
        section.p_step = 5;
        saved.card_semantics = Some(section);
        let json = write_saved(&root, "twin.json", &initial, &mut saved);
        let v1 = fs::read(&json.checkpoint.as_ref().unwrap().path).unwrap();
        checkpoint_container_v1::admit_writer_v1(&saved).unwrap();
        let encoded = checkpoint_container_v1::encode_v1(&saved).unwrap();
        assert_eq!(encoded[8..12], 2u32.to_le_bytes());
        assert_eq!(checkpoint_container_v1::export_v1(&encoded).unwrap(), v1);
        assert_eq!(
            checkpoint_container_v1::convert_v1_bytes(&v1).unwrap(),
            encoded
        );
        let container = ExpandedModelSourceV1 {
            checkpoint: Some(
                publish_checkpoint_file_v1(&root.join("twin.ckpt"), &encoded).unwrap(),
            ),
            ..initial.clone()
        };
        let load = |source: &ExpandedModelSourceV1| {
            let mut projection = Some(config.load_v1().unwrap());
            let mut identity =
                load_run_initial_v1(source, TrainingMathV1::PlatformLibm, &mut projection).unwrap();
            // The file's own hash is the one member that names the format.
            assert_eq!(
                identity.checkpoint_sha256.take().as_ref(),
                Some(&source.checkpoint.as_ref().unwrap().sha256)
            );
            let (_, state) = initialize_any_math_v1(source).unwrap();
            let pin = source.checkpoint.as_ref().unwrap();
            let probe: CheckpointESupportedProbeV1 = read_checkpoint_metadata_v1(pin).unwrap();
            let readback = readback_v1(&initial, pin, Some(&config)).unwrap();
            (
                identity,
                projection.unwrap().section_v1(),
                state.loaded_card_semantics.clone(),
                state.state_sha256_v1().unwrap(),
                probe.card_semantics,
                serde_json::to_vec(&readback).unwrap(),
            )
        };
        let from_json = load(&json);
        let from_container = load(&container);
        assert_eq!(from_json.1.p_step, 5);
        assert_eq!(Some(&from_json.1), saved.card_semantics.as_ref());
        assert_eq!(from_json.2, saved.card_semantics);
        assert_eq!(from_json.4, saved.card_semantics);
        assert_eq!(from_json.5, v1);
        assert_eq!(from_container.0, from_json.0);
        assert_eq!(from_container.1, from_json.1);
        assert_eq!(from_container.2, from_json.2);
        assert_eq!(from_container.3, from_json.3);
        assert_eq!(from_container.4, from_json.4);
        assert_eq!(from_container.5, from_json.5);
        // The file ends with the last second-moment value: a changed bit
        // there is data to the container and a different state to the hash.
        let mut corrupted = encoded.clone();
        let last = corrupted.len() - 1;
        corrupted[last] ^= 1;
        assert!(checkpoint_container_v1::decode_v1(&corrupted).is_ok());
        let corrupted = ExpandedModelSourceV1 {
            checkpoint: Some(
                publish_checkpoint_file_v1(&root.join("corrupted.ckpt"), &corrupted).unwrap(),
            ),
            ..initial.clone()
        };
        assert!(initialize_any_math_v1(&corrupted)
            .err()
            .unwrap()
            .contains("state hash differs"));
        fs::remove_dir_all(root).unwrap();
    }

    fn card_semantics_lengths(section: &CardSemanticsSectionV1) -> [usize; 3] {
        [
            section.weight.len(),
            section.first_moments.len(),
            section.second_moments.len(),
        ]
    }

    #[test]
    fn recovered_update_checks_receipt_binding_projection_state_and_age() {
        let (root, source, config, mut saved) = fixture_files_v1("recovery");
        let (_, before) =
            load_expanded_inference_bound_v1(&source, TrainingMathV1::PlatformLibm).unwrap();
        saved.adam_step = 1;
        saved.trajectories.clear();
        let mut before_projection = config.load_v1().unwrap();
        let mut section = before_projection.section_v1();
        section.p_step = 7;
        before_projection.restore_v1(&section).unwrap();
        let mut prior = saved.clone();
        prior.adam_step = 0;
        prior.card_semantics = Some(section.clone());
        let prior_source = write_saved(&root, "before.json", &source, &mut prior);
        let mut loaded_projection = Some(config.load_v1().unwrap());
        load_run_initial_v1(
            &prior_source,
            TrainingMathV1::PlatformLibm,
            &mut loaded_projection,
        )
        .unwrap();
        let before_projection = loaded_projection.unwrap();
        assert_eq!(before_projection.section_v1().p_step, 7);
        section.p_step = 8;
        // The receipt always matches the declared run. Substitution of a
        // valid, correctly hashed checkpoint must still fail admission.
        for (case, run_binding, checkpoint_binding) in [
            (
                "on-ok",
                Some(section.binding.as_str()),
                Some(section.binding.as_str()),
            ),
            ("off-ok", None, None),
            ("missing", Some(section.binding.as_str()), None),
            ("unexpected", None, Some(section.binding.as_str())),
            ("wrong", Some(section.binding.as_str()), Some("different")),
            (
                "schema",
                Some(section.binding.as_str()),
                Some(section.binding.as_str()),
            ),
            (
                "stale-step",
                Some(section.binding.as_str()),
                Some(section.binding.as_str()),
            ),
            (
                "empty-weight",
                Some(section.binding.as_str()),
                Some(section.binding.as_str()),
            ),
            (
                "nan-weight",
                Some(section.binding.as_str()),
                Some(section.binding.as_str()),
            ),
            (
                "negative-second",
                Some(section.binding.as_str()),
                Some(section.binding.as_str()),
            ),
        ] {
            saved.card_semantics = checkpoint_binding.map(|binding| CardSemanticsSectionV1 {
                binding: binding.into(),
                ..section.clone()
            });
            if case == "schema" {
                saved.card_semantics.as_mut().unwrap().schema = "wrong".into();
            }
            if let Some(saved) = &mut saved.card_semantics {
                match case {
                    "stale-step" => saved.p_step = 7,
                    "empty-weight" => saved.weight.clear(),
                    "nan-weight" => saved.weight[0] = f32::NAN.to_bits(),
                    "negative-second" => saved.second_moments[0] = (-1.0f32).to_bits(),
                    _ => {}
                }
            }
            let next = write_saved(&root, &format!("cp-{case}.json"), &source, &mut saved);
            let (_, after) =
                load_expanded_inference_bound_v1(&next, TrainingMathV1::PlatformLibm).unwrap();
            let run_source = if run_binding.is_some() {
                &prior_source
            } else {
                &source
            };
            let mut document = json!({"schema":"mtg-kernel-expanded-deck-update/v1", "complete":true, "source":run_source, "trajectories":[],
                "checkpoint":next.checkpoint, "before_state_sha256":before.state_sha256,
                "after_state_sha256":after.state_sha256,"adam_step":1,"numerical_backend":"native-cpu-sequential"});
            if let Some(binding) = run_binding {
                document["card_semantics"] = json!({"binding":binding});
            }
            let pin = publish_json(&root, &format!("update-{case}.json"), &document).unwrap();
            let validate = |pin: &PinnedFileV1| {
                crate::native_expanded_training_run_v1::validate_update(
                    pin,
                    run_source,
                    &[],
                    &before,
                    f32::from_bits(saved.learning_rate_bits),
                    f32::from_bits(saved.value_coefficient_bits),
                    ExpandedUpdateBackendV1::Cpu,
                    1,
                    DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES,
                    1,
                    None,
                    None,
                    None,
                    None,
                    None,
                    TrainingMathV1::PlatformLibm,
                    None,
                    &ExpandedLossSelectionV1::TerminalReinforceValueV3,
                    run_binding.map(|_| &before_projection),
                )
            };
            let result = validate(&pin);
            if case.ends_with("ok") {
                let (_, _, restored) = result.unwrap();
                assert_eq!(restored.map(|p| p.section_v1()), saved.card_semantics);
            } else {
                let error = result.err().unwrap();
                let expected = match case {
                    "stale-step" => "exactly one P step",
                    "empty-weight" | "nan-weight" | "negative-second" => "rules-pathway",
                    _ => "card semantics binding",
                };
                assert!(error.contains(expected), "{case}: {error}");
            }
            for (label, invalid) in [("null", Value::Null), ("wrong", json!({"binding":"wrong"}))] {
                document["card_semantics"] = invalid;
                let invalid_pin =
                    publish_json(&root, &format!("receipt-{case}-{label}.json"), &document)
                        .unwrap();
                assert!(validate(&invalid_pin)
                    .err()
                    .unwrap()
                    .contains("update card semantics binding"));
            }
            if run_binding.is_some() {
                document.as_object_mut().unwrap().remove("card_semantics");
                let missing =
                    publish_json(&root, &format!("receipt-{case}-missing.json"), &document)
                        .unwrap();
                assert!(validate(&missing)
                    .err()
                    .unwrap()
                    .contains("update card semantics binding"));
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    /// The loaded-source cache serves update validation an identity without
    /// a train state. Its entry keeps the whole section, so a hit still
    /// checks it and restores and ages the run's projection from it.
    #[test]
    fn update_validation_checks_the_section_on_an_identity_only_cache_hit() {
        let (root, initial, config, mut saved) = fixture_files_v1("identity-hit");
        let projection = config.load_v1().unwrap();
        let mut section = projection.section_v1();
        section.p_step = 1;
        saved.card_semantics = Some(section.clone());
        let enabled = write_saved(&root, "enabled.json", &initial, &mut saved);
        // An inference load keeps a policy-only entry: no train state.
        load_expanded_inference_bound_v1(&enabled, TrainingMathV1::PlatformLibm).unwrap();
        let load = |before: Option<&CardSemanticsV1>| {
            let hits = loaded_source_cache_v1::matches_for_test_v1();
            let result = load_expanded_update_bound_projection_v1(
                &enabled,
                &saved.trajectories,
                f32::from_bits(saved.learning_rate_bits),
                f32::from_bits(saved.value_coefficient_bits),
                before,
            );
            assert_eq!(loaded_source_cache_v1::matches_for_test_v1(), hits + 1);
            result
        };
        let (_, restored) = load(Some(&projection)).unwrap();
        assert_eq!(restored.map(|p| p.section_v1()), Some(section));
        let other = CardSemanticsV1::fixture_v1();
        for before in [None, Some(&other)] {
            assert!(load(before).unwrap_err().contains("card semantics binding"));
        }
        fs::remove_dir_all(root).unwrap();
    }

    /// A FlatV9 hit gives back the checkpoint's whole section, by the
    /// identity-only lookup and in the served train state, and keeps every
    /// check of it. The full loads run with the cache switched off.
    #[test]
    fn a_flat_v9_cache_hit_keeps_the_card_semantics_section() {
        let (root, initial, config, _) = fixture_files_v1("v9-hit");
        let [_, _, v9] = v9_genesis_v1(&root, &initial);
        let projection = config.load_v1().unwrap();
        let mut section = projection.section_v1();
        section.p_step = 1;
        for (index, bits) in section.weight.iter_mut().enumerate() {
            *bits = (index as f32 * 0.125 - 1.0).to_bits();
        }
        for (index, bits) in section.first_moments.iter_mut().enumerate() {
            *bits = (0.5 - index as f32 * 0.0625).to_bits();
        }
        for (index, bits) in section.second_moments.iter_mut().enumerate() {
            *bits = (index as f32 * 0.25).to_bits();
        }
        let mut saved = read_checkpoint_v1(v9.checkpoint.as_ref().unwrap()).unwrap();
        saved.card_semantics = Some(section.clone());
        let enabled = write_saved(&root, "enabled-v9.json", &v9, &mut saved);
        let validate = |before: Option<&CardSemanticsV1>| {
            load_expanded_update_bound_projection_v1(
                &enabled,
                &saved.trajectories,
                f32::from_bits(saved.learning_rate_bits),
                f32::from_bits(saved.value_coefficient_bits),
                before,
            )
        };
        let state = || {
            let bytes = read_pinned_shared_v1(&enabled.play_import).unwrap();
            let remember = CacheRememberV1::WithState;
            load_learner_from_source_bytes_v1(&enabled, &bytes, None, remember).unwrap()
        };
        let full = loaded_source_cache_v1::bypassed_for_test_v1(|| validate(Some(&projection)));
        let (full_identity, full_projection) = full.unwrap();
        let full_state = loaded_source_cache_v1::bypassed_for_test_v1(state);
        state();
        let hits = loaded_source_cache_v1::flat_matches_for_test_v1();
        let (identity, restored) = validate(Some(&projection)).unwrap();
        let served = state();
        assert_eq!(
            loaded_source_cache_v1::flat_matches_for_test_v1(),
            hits + 2,
            "both loads are hits"
        );
        assert_eq!(identity, full_identity);
        assert_eq!(restored.unwrap().section_v1(), section);
        assert_eq!(full_projection.unwrap().section_v1(), section);
        for loaded in [&full_state, &served] {
            assert_eq!(loaded.state.loaded_card_semantics.as_ref(), Some(&section));
            assert_eq!(loaded.identity, full_identity);
        }
        let other = CardSemanticsV1::fixture_v1();
        for before in [None, Some(&other)] {
            let full = loaded_source_cache_v1::bypassed_for_test_v1(|| validate(before));
            let full = full.err().unwrap();
            assert!(full.contains("card semantics binding"));
            assert_eq!(validate(before).err().unwrap(), full);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn checkpoint_and_probe_refuse_explicit_null() {
        let (_, _, saved) = super::super::tests::checkpoint_fixture_v1();
        let mut document = serde_json::to_value(saved).unwrap();
        document["card_semantics"] = Value::Null;
        assert!(
            serde_json::from_value::<ExpandedCheckpointV1>(document.clone())
                .unwrap_err()
                .to_string()
                .contains("must not be null")
        );
        assert!(
            serde_json::from_value::<CheckpointESupportedProbeV1>(document)
                .err()
                .unwrap()
                .to_string()
                .contains("must not be null")
        );
    }
    #[test]
    fn flag_off_admission_reuses_loaded_checkpoint_without_metadata_probe() {
        let (root, source, _, _) = fixture_files_v1("off-reads");
        let source = ExpandedModelSourceV1 {
            checkpoint: Some(fixture_plain_checkpoint_v1(&root, &source)),
            ..source
        };
        for _ in 0..2 {
            take_checkpoint_metadata_reads_for_test_v1();
            initialize(&source).unwrap();
            assert_eq!(take_checkpoint_metadata_reads_for_test_v1(), 0);
        }
        fs::remove_dir_all(root).unwrap();
    }

    /// T6's FlatV9 genesis chain from the fixture's V4 checkpoint: the V4,
    /// FlatV8 and FlatV9 sources.
    fn v9_genesis_v1(root: &Path, initial: &ExpandedModelSourceV1) -> [ExpandedModelSourceV1; 3] {
        let transfer = |contract: &str, encoding: &str| FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: contract.into(),
            expected_feature_encoding_digest: encoding.into(),
        };
        let v4 = fixture_plain_checkpoint_v1(root, initial);
        let v8 = super::super::v8_inclusion_conversion_v1::write_v8_checkpoint_v1(
            &v4,
            &root.join("v8").join("checkpoint.json"),
            0x0009_00E1,
        )
        .unwrap();
        let v9 = super::super::flat_v9_conversion_v1::write_v9_checkpoint_v1(
            &v8.pin,
            &root.join("v9").join("checkpoint.json"),
        )
        .unwrap();
        [
            ExpandedModelSourceV1 {
                checkpoint: Some(v4),
                ..initial.clone()
            },
            ExpandedModelSourceV1 {
                feature_transfer: transfer(
                    crate::native_flat_tensorizer_v8::FEATURE_CONTRACT_DIGEST_V8,
                    crate::native_flat_tensorizer_v8::FEATURE_ENCODING_DIGEST_V8,
                ),
                checkpoint: Some(v8.pin),
                ..initial.clone()
            },
            ExpandedModelSourceV1 {
                feature_transfer: transfer(
                    crate::native_flat_tensorizer_v9::FEATURE_CONTRACT_DIGEST_V9,
                    crate::native_flat_tensorizer_v9::FEATURE_ENCODING_DIGEST_V9,
                ),
                checkpoint: Some(v9.pin),
                ..initial.clone()
            },
        ]
    }

    fn attach_json_v1(
        source: &ExpandedModelSourceV1,
        config: &CardSemanticsConfigV1,
        output: &Path,
    ) -> Result<Value, String> {
        tool_json_v1(
            &json!({"mode":"attach", "source":source, "card_semantics":config,
                "output_directory":output})
            .to_string(),
        )
    }

    /// M2 T8b: `attach` gives a FlatV9 genesis a zero P beside its 37
    /// tensors; the run admission then binds it, export gives the genesis
    /// back, and every other source or a second attach is refused.
    #[test]
    fn attach_switches_arm_e_on_for_a_flat_v9_genesis() {
        let (root, initial, config, _) = fixture_files_v1("attach-v9");
        let [v4, v8, v9] = v9_genesis_v1(&root, &initial);
        let error = load_run_initial_v1(
            &v9,
            TrainingMathV1::PlatformLibm,
            &mut Some(config.load_v1().unwrap()),
        )
        .unwrap_err();
        assert!(error.contains("attach"), "{error}");

        let attached = attach_json_v1(&v9, &config, &root.join("attached")).unwrap();
        assert_eq!(attached["binding"], config.load_v1().unwrap().binding_v1());
        let pin: PinnedFileV1 = serde_json::from_value(attached["card_semantics"].clone()).unwrap();
        let original = read_checkpoint_v1(v9.checkpoint.as_ref().unwrap()).unwrap();
        let saved = read_checkpoint_v1(&pin).unwrap();
        assert_eq!(saved.parameters.len(), FLAT_V9_TENSORS_V1);
        assert!(same_tensors_v1(&saved, &original));
        assert_eq!(
            saved.scorer_bias_anchor_bits,
            original.scorer_bias_anchor_bits
        );
        assert_eq!(
            saved.feature_contract_digest,
            original.feature_contract_digest
        );
        assert_ne!(saved.state_sha256, original.state_sha256);
        assert_eq!(attached["state_sha256"], saved.state_sha256);
        let section = saved.card_semantics.clone().unwrap();
        assert_eq!(section.p_step, 0);
        assert!(section.weight.iter().all(|&b| b == 0));
        assert!(section.first_moments.iter().all(|&b| b == 0));
        assert!(section.second_moments.iter().all(|&b| b == 0));

        let on = ExpandedModelSourceV1 {
            checkpoint: Some(pin),
            ..v9.clone()
        };
        let mut semantics = Some(config.load_v1().unwrap());
        load_run_initial_v1(&on, TrainingMathV1::PlatformLibm, &mut semantics).unwrap();
        assert_eq!(semantics.unwrap().section_v1(), section);
        // A flag-off load of the attached checkpoint is refused, as for net-8.
        assert!(load_run_initial_v1(&on, TrainingMathV1::PlatformLibm, &mut None).is_err());

        let exported = tool_json_v1(
            &json!({"mode":"export", "source":on, "output_directory":root.join("export")})
                .to_string(),
        )
        .unwrap();
        let back = read_checkpoint_v1(
            &serde_json::from_value::<PinnedFileV1>(exported["checkpoint"].clone()).unwrap(),
        )
        .unwrap();
        assert!(back.card_semantics.is_none());
        assert_eq!(back.state_sha256, original.state_sha256);
        assert!(same_tensors_v1(&back, &original));

        for (label, source) in [("twice", &on), ("v4", &v4), ("v8", &v8)] {
            let output = root.join(format!("refused-{label}"));
            assert!(attach_json_v1(source, &config, &output).is_err(), "{label}");
            assert!(!output.exists(), "{label}");
        }
        assert!(attach_json_v1(&v9, &config, &root.join("attached")).is_err());

        // Entries of `root` other than the fixture's: outputs and stages.
        let entries = |root: &Path, prefix: &str| -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(root)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with(prefix))
                .collect();
            names.sort();
            names
        };
        let with_hook = |hook: AttachHookV1, output: &Path| {
            ATTACH_HOOK_FOR_TEST.with(|cell| cell.set(hook));
            let result = attach_json_v1(&v9, &config, output);
            ATTACH_HOOK_FOR_TEST.with(|cell| cell.set(AttachHookV1::None));
            result
        };
        // A failure after the staged publication leaves no output and no
        // stage (the parent is synced after cleanup).
        let retried = root.join("retried");
        assert_eq!(
            with_hook(AttachHookV1::FailReadback, &retried).unwrap_err(),
            "injected attach readback failure"
        );
        assert!(entries(&root, "retried").is_empty());
        assert!(entries(&root, ATTACH_STAGE_PREFIX_V1).is_empty());
        // A stage left by an interrupted attach (here planted by hand) blocks
        // nothing: each attempt stages under a fresh name.
        let interrupted = root.join(format!("{ATTACH_STAGE_PREFIX_V1}interrupted"));
        fs::create_dir(&interrupted).unwrap();
        let ok = attach_json_v1(&v9, &config, &retried).unwrap();
        assert_eq!(
            ok["card_semantics"]["path"],
            json!(retried.join("card_semantics.json"))
        );
        assert_eq!(entries(&root, "retried"), ["retried"]);
        assert_eq!(
            entries(&root, ATTACH_STAGE_PREFIX_V1),
            [format!("{ATTACH_STAGE_PREFIX_V1}interrupted")]
        );
        assert_eq!(entries(&retried, ""), ["card_semantics.json"]);
        // A parent sync failure after the move keeps the published, verified
        // output and reports its uncertain durability; no stage remains.
        let unsynced = root.join("unsynced");
        crate::durable_move_publication_v2::FAIL_DIRECTORY_SYNC_FOR_TEST
            .with(|fail| fail.set(true));
        let error = attach_json_v1(&v9, &config, &unsynced).unwrap_err();
        crate::durable_move_publication_v2::FAIL_DIRECTORY_SYNC_FOR_TEST
            .with(|fail| fail.set(false));
        assert!(error.starts_with(ATTACH_MOVED_UNSYNCED_V1), "{error}");
        assert!(error.contains("durability is uncertain"), "{error}");
        assert_eq!(entries(&unsynced, ""), ["card_semantics.json"]);
        assert_eq!(
            read_checkpoint_v1(&PinnedFileV1 {
                path: unsynced.join("card_semantics.json"),
                sha256: ok["card_semantics"]["sha256"].as_str().unwrap().to_owned(),
            })
            .unwrap()
            .card_semantics,
            saved.card_semantics
        );
        assert_eq!(
            entries(&root, ATTACH_STAGE_PREFIX_V1),
            [format!("{ATTACH_STAGE_PREFIX_V1}interrupted")]
        );
        // A competing empty output directory is refused, never replaced:
        // present before attach, or created just before its final move.
        for (label, hook) in [
            ("competing-before", AttachHookV1::None),
            ("competing-at-move", AttachHookV1::CompeteBeforeMove),
        ] {
            let competing = root.join(label);
            if hook == AttachHookV1::None {
                fs::create_dir(&competing).unwrap();
            }
            assert_eq!(
                with_hook(hook, &competing).unwrap_err(),
                "output directory already exists",
                "{label}"
            );
            assert!(competing.is_dir(), "{label}");
            assert_eq!(fs::read_dir(&competing).unwrap().count(), 0, "{label}");
            assert_eq!(
                entries(&root, ATTACH_STAGE_PREFIX_V1),
                [format!("{ATTACH_STAGE_PREFIX_V1}interrupted")],
                "{label}"
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    /// A single-component output publishes beneath `.`, under the caller's
    /// spelling; an output without a final component is refused.
    #[test]
    fn attach_paths_take_dot_for_a_single_component_output() {
        assert_eq!(
            AttachPathsV1::new_v1(Path::new("attached")).unwrap(),
            AttachPathsV1 {
                parent: PathBuf::from("."),
                name: "attached".into(),
            }
        );
        assert_eq!(
            AttachPathsV1::new_v1(Path::new("runs/attached")).unwrap(),
            AttachPathsV1 {
                parent: PathBuf::from("runs"),
                name: "attached".into(),
            }
        );
        assert!(AttachPathsV1::new_v1(Path::new("/")).is_err());
        assert!(AttachPathsV1::new_v1(Path::new("runs/..")).is_err());
        assert_ne!(attach_stage_name_v1(), attach_stage_name_v1());
    }
}
