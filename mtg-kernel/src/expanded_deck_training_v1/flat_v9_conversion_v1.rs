//! The FlatV9 conversion of a FlatV8 checkpoint (M2 task T6): the V8
//! inclusion net's state becomes the FlatV9 net's by the zero-column
//! conversion (`native_policy_train_step_v1::v9_cube_v1`). With the V8
//! conversion (`v8_inclusion_conversion_v1`) this gives a FlatV9 genesis
//! from a V4 fresh-lineage checkpoint: V4, then FlatV8, then FlatV9.
//! Portable genesis uses a fresh V4 import and skips the checkpoint parents.
//!
//! The converted checkpoint is the parent's with the FlatV9 identity, the
//! widened parameters and moments (every new coordinate +0, `adam_step` and
//! the gauge anchor kept) and its own state digest; its source import, loss
//! and optimizer scalars are the parent's, so it resumes under a FlatV9
//! source (`flat_v9_requested_v1`).

use super::*;
use crate::native_policy_train_step_v1::v8_inclusion_v1::convert_net8_snapshot_to_v8_v1;
use crate::native_policy_train_step_v1::v9_cube_v1::{
    convert_v8_snapshot_to_v9_v1, V9ConversionProvenanceV1, V9_CONVERSION_CONSTRUCTION_VERSION_V1,
};
use crate::native_policy_train_step_v1::widening_v1::TORCH_DEFAULT_UNIFORM_V1;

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
        saved.schema == FRESH_CHECKPOINT_SCHEMA
            && matches!(
                saved.source_import,
                PlayPolicyOriginV1::FreshInitialization(_)
            ),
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
        saved.card_db_hash == format!("{KERNEL_CARDDB_HASH:016x}")
            && saved.card_db_hash == saved.source_import.destination_card_db_hash_v1(),
        "parent checkpoint registry differs",
    )?;
    check_checkpoint_loss_fields_v1(saved)?;
    card_wave_transfer_v1::check_loss_scalars_v1(saved)?;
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
    publish_output_v1(output, &child_bytes)?;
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

/// Publishes a conversion artifact only if the destination is new.
fn publish_output_v1(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = path
        .file_name()
        .ok_or("conversion output must name a file")?;
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(directory).map_err(err)?;
    let parent = capture_existing_publication_parent_v1(directory).map_err(err)?;
    let mut stage = std::ffi::OsString::from(".");
    stage.push(name);
    stage.push(".stage");
    publish_new_bytes_v1(&parent, &stage, name, bytes).map_err(err)?;
    Ok(())
}

/// Publishes the receipt without replacing a checkpoint, request or past receipt.
pub fn write_flat_v9_receipt_v1(path: &Path, receipt: &Value) -> Result<(), String> {
    publish_output_v1(path, &serde_json::to_vec_pretty(receipt).map_err(err)?)
}

pub const V9_PORTABLE_GENESIS_REQUEST_SCHEMA_V1: &str =
    "mtg-kernel-flat-v9-portable-genesis-request/v1";

/// A fresh V4 import to widen with the V8 pairing initializer and then
/// the FlatV9 columns. Pairing uses the verified source's model-init seed.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlatV9PortableGenesisRequestV1 {
    pub schema: String,
    pub source: ExpandedModelSourceV1,
    pub output_checkpoint: PathBuf,
}

fn pristine_adam_v1(snapshot: &NativePolicyValueTrainSnapshotV1) -> bool {
    snapshot.adam_step == 0
        && snapshot
            .first_moments
            .iter()
            .chain(&snapshot.second_moments)
            .all(|tensor| tensor.values.iter().all(|value| value.to_bits() == 0))
}

/// M3.5 portable-math genesis. No update or scoring forward is needed
/// to initialize either the pairing path or the added FlatV9 columns.
pub fn write_flat_v9_portable_genesis_v1(
    request: &FlatV9PortableGenesisRequestV1,
) -> Result<Value, String> {
    ensure(
        request.schema == V9_PORTABLE_GENESIS_REQUEST_SCHEMA_V1,
        "unknown FlatV9 portable genesis request schema",
    )?;
    ensure(
        request.source.checkpoint.is_none()
            && request.source.s_learner.is_none()
            && request.source.w_learner.is_none(),
        "FlatV9 portable genesis requires a fresh ordinary import without a checkpoint",
    )?;
    let (policy, state, transfer) = initialize_with_transfer_context(&request.source)?;
    let PlayPolicyOriginV1::FreshInitialization(origin) = policy.identity_v1() else {
        return Err("FlatV9 portable genesis requires a plain fresh initialization".into());
    };
    ensure(
        transfer.is_none()
            && policy.feature_identity_v1()
                == crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
        "FlatV9 portable genesis requires a fresh V4 import",
    )?;
    let parent = state.snapshot_v1().map_err(err)?;
    ensure(
        pristine_adam_v1(&parent),
        "fresh optimizer bootstrap differs",
    )?;
    let v8 =
        convert_net8_snapshot_to_v8_v1(&parent, TORCH_DEFAULT_UNIFORM_V1, origin.model_init_seed)
            .map_err(err)?;
    let v9 = convert_v8_snapshot_to_v9_v1(&v8.state.snapshot_v1().map_err(err)?).map_err(err)?;
    let child = v9.state.snapshot_v1().map_err(err)?;
    ensure(
        pristine_adam_v1(&child),
        "FlatV9 genesis optimizer is not pristine",
    )?;
    let tensors = |values: &[NativeNamedParameterV1]| -> Vec<ParameterBitsV1> {
        values.iter().map(ParameterBitsV1::from_native).collect()
    };
    let checkpoint = ExpandedCheckpointV1 {
        schema: FRESH_CHECKPOINT_SCHEMA.into(),
        feature_contract_digest: crate::native_flat_tensorizer_v9::FEATURE_CONTRACT_DIGEST_V9
            .into(),
        feature_encoding_digest: crate::native_flat_tensorizer_v9::FEATURE_ENCODING_DIGEST_V9
            .into(),
        card_db_hash: format!("{KERNEL_CARDDB_HASH:016x}"),
        source_import: policy.identity_v1().clone(),
        state_sha256: v9.provenance.child_state_sha256.clone(),
        card_semantics: None,
        model_architecture_version: None,
        e_supported: None,
        soft_q: None,
        search_targets: None,
        ex1: None,
        adam_step: child.adam_step,
        scorer_bias_anchor_bits: child.scorer_bias_anchor_bits,
        parameters: tensors(&child.parameters),
        first_moments: tensors(&child.first_moments),
        second_moments: tensors(&child.second_moments),
        trajectories: Vec::new(),
        loss_identity: GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1.into(),
        gamma_bits: Some(1.0_f32.to_bits()),
        gae_lambda_bits: Some(0.9_f32.to_bits()),
        entropy_coefficient_bits: Some(0),
        exploration: None,
        learning_rate_bits: 0.0001_f32.to_bits(),
        value_coefficient_bits: 0.5_f32.to_bits(),
        registry_transfer: None,
        archive_distillation: None,
        training_math: TrainingMathV1::PortableV1,
        input_contract: None,
    };
    let bytes = serde_json::to_vec(&checkpoint).map_err(err)?;
    publish_output_v1(&request.output_checkpoint, &bytes)?;
    Ok(json!({
        "schema": "mtg-kernel-flat-v9-portable-genesis-receipt/v1",
        "source_import": request.source.play_import,
        "checkpoint": {"path": request.output_checkpoint, "sha256": sha(&bytes)},
        "card_db_hash": checkpoint.card_db_hash,
        "feature_contract_digest": checkpoint.feature_contract_digest,
        "feature_encoding_digest": checkpoint.feature_encoding_digest,
        "training_math": checkpoint.training_math,
        "state_sha256": checkpoint.state_sha256,
        "base_seed": origin.base_seed,
        "pairing_seed": origin.model_init_seed,
        "adam_step": checkpoint.adam_step,
        "zero_moments": true,
        "pairing_conversion": v8.provenance,
        "flat_v9_conversion": v9.provenance,
    }))
}
