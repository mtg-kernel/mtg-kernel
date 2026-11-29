//! The FlatV9 conversion of a FlatV8 checkpoint (M2 task T6): the V8
//! inclusion net's state becomes the FlatV9 net's by the zero-column
//! conversion (`native_policy_train_step_v1::v9_cube_v1`). With the V8
//! conversion (`v8_inclusion_conversion_v1`) this gives a FlatV9 genesis
//! from any V4 fresh-lineage checkpoint: V4, then FlatV8, then FlatV9.
//!
//! The converted checkpoint is the parent's with the FlatV9 identity, the
//! widened parameters and moments (every new coordinate +0, `adam_step` and
//! the gauge anchor kept) and its own state digest; its source import, loss
//! and optimizer scalars are the parent's, so it resumes under a FlatV9
//! source (`flat_v9_requested_v1`).

use super::*;
use crate::native_policy_train_step_v1::v9_cube_v1::{
    convert_v8_snapshot_to_v9_v1, V9ConversionProvenanceV1, V9_CONVERSION_CONSTRUCTION_VERSION_V1,
};

pub const V9_CONVERSION_REQUEST_SCHEMA_V1: &str = "mtg-kernel-flat-v9-conversion-request/v1";
pub const V9_CONVERSION_RECEIPT_SCHEMA_V1: &str = "mtg-kernel-flat-v9-conversion-receipt/v1";

/// One conversion: the FlatV8 parent checkpoint and the output path.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlatV9ConversionRequestV1 {
    pub schema: String,
    pub parent_checkpoint: PinnedFileV1,
    pub output_checkpoint: PathBuf,
}

/// The parent's admission: an ordinary fresh-lineage FlatV8 checkpoint under
/// the platform libm, with no input contract, transfer, distillation or
/// auxiliary continuation.
fn admit_parent_v1(saved: &ExpandedCheckpointV1) -> Result<(), String> {
    ensure(
        saved.schema == FRESH_CHECKPOINT_SCHEMA && saved.source_import.is_fresh_v1(),
        "the FlatV9 conversion takes a fresh-lineage checkpoint",
    )?;
    ensure(
        (
            saved.feature_contract_digest.as_str(),
            saved.feature_encoding_digest.as_str(),
        ) == (
            crate::native_flat_tensorizer_v8::FEATURE_CONTRACT_DIGEST_V8,
            crate::native_flat_tensorizer_v8::FEATURE_ENCODING_DIGEST_V8,
        ),
        "the FlatV9 conversion takes a FlatV8 checkpoint",
    )?;
    ensure(
        saved.card_semantics.is_none()
            && saved.input_contract.is_none()
            && saved.registry_transfer.is_none()
            && saved.archive_distillation.is_none()
            && saved.e_supported.is_none()
            && saved.soft_q.is_none()
            && saved.search_targets.is_none()
            && saved.ex1.is_none()
            && saved.training_math.is_platform_libm(),
        "the FlatV9 conversion takes an ordinary platform-libm checkpoint",
    )
}

/// The parent's train snapshot (V8 inclusion layout), checked against its
/// digest.
fn parent_snapshot_v1(
    saved: &ExpandedCheckpointV1,
) -> Result<NativePolicyValueTrainSnapshotV1, String> {
    let template = NativePolicyValueNetV1::v8_inclusion_template_v1()
        .map_err(err)?
        .parameter_snapshot_v1();
    let snapshot = NativePolicyValueTrainSnapshotV1 {
        adam_step: saved.adam_step,
        scorer_bias_anchor_bits: saved.scorer_bias_anchor_bits,
        parameters: restore_parameters(&saved.parameters, &template)?,
        first_moments: restore_parameters(&saved.first_moments, &template)?,
        second_moments: restore_parameters(&saved.second_moments, &template)?,
    };
    ensure(
        hex(&snapshot.state_sha256_v1().map_err(err)?) == saved.state_sha256,
        "parent checkpoint state hash differs",
    )?;
    Ok(snapshot)
}

/// The converted checkpoint: its pin, the parent's record and the
/// conversion's provenance.
pub(crate) struct WrittenV9CheckpointV1 {
    pub(crate) pin: PinnedFileV1,
    pub(crate) parent: ExpandedCheckpointV1,
    pub(crate) provenance: V9ConversionProvenanceV1,
}

/// Converts the pinned FlatV8 `parent` checkpoint and writes the FlatV9
/// checkpoint to `output`, which must not exist.
pub(crate) fn write_v9_checkpoint_v1(
    parent: &PinnedFileV1,
    output: &Path,
) -> Result<WrittenV9CheckpointV1, String> {
    ensure(
        !output.exists(),
        "the FlatV9 conversion output already exists",
    )?;
    let parent_bytes = read_pinned_bytes(parent)?;
    let saved = super::checkpoint_container_v1::parse_checkpoint_v1(&parent_bytes)?;
    admit_parent_v1(&saved)?;
    let snapshot = parent_snapshot_v1(&saved)?;
    let converted = convert_v8_snapshot_to_v9_v1(&snapshot).map_err(|error| error.to_string())?;
    let child = converted.state.snapshot_v1().map_err(err)?;
    let tensors = |values: &[NativeNamedParameterV1]| -> Vec<ParameterBitsV1> {
        values.iter().map(ParameterBitsV1::from_native).collect()
    };
    let child_checkpoint = ExpandedCheckpointV1 {
        feature_contract_digest: crate::native_flat_tensorizer_v9::FEATURE_CONTRACT_DIGEST_V9
            .into(),
        feature_encoding_digest: crate::native_flat_tensorizer_v9::FEATURE_ENCODING_DIGEST_V9
            .into(),
        state_sha256: converted.provenance.child_state_sha256.clone(),
        adam_step: child.adam_step,
        scorer_bias_anchor_bits: child.scorer_bias_anchor_bits,
        parameters: tensors(&child.parameters),
        first_moments: tensors(&child.first_moments),
        second_moments: tensors(&child.second_moments),
        ..saved.clone()
    };
    let child_bytes = serde_json::to_vec(&child_checkpoint).map_err(err)?;
    if let Some(directory) = output.parent() {
        fs::create_dir_all(directory).map_err(err)?;
    }
    fs::write(output, &child_bytes).map_err(err)?;
    Ok(WrittenV9CheckpointV1 {
        pin: PinnedFileV1 {
            path: output.to_path_buf(),
            sha256: sha(&child_bytes),
        },
        parent: saved,
        provenance: converted.provenance,
    })
}

/// Converts `request.parent_checkpoint`; returns the receipt entry (the
/// caller's to publish).
pub fn convert_checkpoint_to_flat_v9_v1(
    request: &FlatV9ConversionRequestV1,
) -> Result<Value, String> {
    ensure(
        request.schema == V9_CONVERSION_REQUEST_SCHEMA_V1,
        "unknown FlatV9 conversion request schema",
    )?;
    let written = write_v9_checkpoint_v1(&request.parent_checkpoint, &request.output_checkpoint)?;
    Ok(json!({
        "schema": V9_CONVERSION_RECEIPT_SCHEMA_V1,
        "construction_version": V9_CONVERSION_CONSTRUCTION_VERSION_V1,
        "parent": {"path": request.parent_checkpoint.path,
                   "sha256": request.parent_checkpoint.sha256,
                   "state_sha256": written.parent.state_sha256,
                   "feature_contract_digest": written.parent.feature_contract_digest},
        "output": {"path": written.pin.path, "sha256": written.pin.sha256,
                   "state_sha256": written.provenance.child_state_sha256,
                   "feature_contract_digest":
                       crate::native_flat_tensorizer_v9::FEATURE_CONTRACT_DIGEST_V9},
        "provenance": written.provenance,
    }))
}

/// [`convert_checkpoint_to_flat_v9_v1`] of one JSON request.
pub fn convert_checkpoint_to_flat_v9_json_v1(text: &str) -> Result<Value, String> {
    crate::rl::parse_strict_json_value(text).map_err(err)?;
    let request: FlatV9ConversionRequestV1 = serde_json::from_str(text).map_err(err)?;
    convert_checkpoint_to_flat_v9_v1(&request)
}
