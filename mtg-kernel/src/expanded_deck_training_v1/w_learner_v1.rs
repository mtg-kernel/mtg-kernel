//! The wide net-8 learner in RT1 (`kernel-policy-value-net-8w128`, collab
//! LANES/w128-20261113/DESIGN.md): an `ExpandedModelSourceV1` with
//! `w_learner` collects, updates and resumes with the wide net in place of
//! net-8, the way W5's native S learner (`s_learner_v1`) does.
//!
//! **Source.** The play import and feature transfer load the plain FlatV4
//! shell (a fresh-initialization import, as every FlatV4 lineage's): its
//! encoder, tensorizer, samplers and RNG streams are used unchanged, and the
//! wide net is installed on it (`install_wide_model_v1`), so every forward of
//! the learner is the wide net's. `w_learner.initial` pins the lineage's
//! starting train state, a [`W_STATE_MAGIC_V1`] container. Unlike S's,
//! it is a whole train state, used as is: parameters, both Adam moments,
//! `adam_step` and the scorer-bias anchor (a widened net-8 state keeps its
//! old coordinates' optimizer history; a fresh start carries zero moments).
//! With a checkpoint, `checkpoint` pins a wide checkpoint record
//! ([`WLearnerCheckpointV1`]) that names the update's container and binds
//! its inputs.
//!
//! **Opponents.** Net-8 opponents load and play exactly as in a net-8 run;
//! a wide source as an opponent (the current or a segment-start learner)
//! loads through [`load_inference_v1`].
//!
//! **Update.** The ordinary CPU GAE update (`gae_advantage_value/v1`,
//! entropy 0) with the wide train state (`NativePolicyValueTrainStateWideV1`,
//! the generic core at `Net8W128DimsV1`): the same trajectory checks and
//! replay as net-8's (serial or prepared), the same GAE targets, and the core
//! checks every learner row's collected logits and value against its own
//! forward. The receipt has the net-8 update's fields, so the run driver
//! validates and chains it unchanged.
//!
//! **Platform libm only** (the wide net has no other math). **Refused**
//! (explicit errors): portable math, line (b), E supervision, SQ1, TP1
//! search targets, EX1 and W5 search, the CUDA backend, fixed-partition
//! backward, the terminal and recovery losses, checkpoint record format v2,
//! verified replay, FlatV7 and FlatV8, the no-state-digest contract,
//! registry-transfer and registry-evolution shells, the line (b) collection
//! sampler, and every net-8-only command.

use super::record_envelope_v1::{self, open_v1};
use super::{
    compute_gae_targets_of_values_v1, ensure, err, inference_schema_v1, ordered_update_preparation,
    publish_json, publish_json_bytes_v1, read_pinned_bytes, read_trajectory_batch_bounded_v1,
    replay_learner_groups_v1, validate_actual_behaviors_v1, validate_trajectory,
    CheckpointInputExpectationV1, CheckpointRecordFormatV1, CollectionSamplerV1,
    ExpandedInferenceIdentityV1, ExpandedLossSelectionV1, ExpandedModelSourceV1,
    ExpandedSeatBehaviorV1, ExpandedUpdateBackendV1, OpponentCacheV1, PinnedFileV1,
    RecordEnvelopeV1, UpdateBackwardExecutionV1, GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1,
    MAX_BATCH_BYTES, MAX_FILE_BYTES,
};
use crate::card_def::KERNEL_CARDDB_HASH;
use crate::native_flat_tensorizer_v4::{FEATURE_CONTRACT_DIGEST_V4, FEATURE_ENCODING_DIGEST_V4};
use crate::native_policy_train_step_v1::{
    NativePolicyForwardInputV1, NativePolicyPhysicalDecisionV1, NativePolicySubstepV1,
    NativePolicyValueTrainStateWideV1,
};
use crate::native_policy_value_net_v1::{
    NativePolicyValueModelConfigV1, NativePolicyValueNetWideV1, W_MODEL_ARCHITECTURE_VERSION_V1,
};
use crate::native_train_state_payload_v1::{
    decode_native_train_state_payload_wide_v1, encode_native_train_state_payload_wide_v1,
};
use crate::native_training_phase_diagnostic_v1::NativeTrainingPhaseRecorderV1;
use crate::sideboard_play_policy_v1::{
    FreshLineageGenerationV1, FrozenPlayPolicyV1, PlayPolicyOriginV1, FRESH_FEATURE_IDENTITY_V4,
};
use crate::training_math_v1::TrainingMathV1;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;

/// `WLearnerSourceV1::schema`.
pub const W_LEARNER_SOURCE_SCHEMA_V1: &str = "w128-learner/v1";
/// The wide checkpoint record's schema.
pub const W_LEARNER_CHECKPOINT_SCHEMA_V1: &str = "w128-learner-checkpoint/v1";
/// The wide container file each update publishes beside its record.
pub const W_LEARNER_STATE_FILE_V1: &str = "w128-train-state.bin";
/// The net-8 loader's refusal of a wide source.
pub(super) const W_LEARNER_NET8_REFUSAL_V1: &str =
    "a wide (net-8w128) learner source loads only through the wide learner paths (Collect, \
     CollectParallel, Update, UpdatePrepared and inference); this command is net-8's";

/// The wide train-state container: this magic, then `u32` version 1, the
/// `u32` scorer-bias anchor bits, the `u64` Adam step (all little-endian),
/// then the wide payload (`encode_native_train_state_payload_wide_v1`:
/// parameters, first and second moments, f32le, no header).
pub const W_STATE_MAGIC_V1: &[u8; 8] = b"MTGW128\0";
const W_STATE_VERSION_V1: u32 = 1;
const W_STATE_HEADER_BYTES_V1: usize = 24;

/// Encodes a wide train state as its container.
pub(crate) fn encode_w_state_v1(
    state: &NativePolicyValueTrainStateWideV1,
) -> Result<Vec<u8>, String> {
    let snapshot = state.snapshot_v1().map_err(err)?;
    let payload = encode_native_train_state_payload_wide_v1(&snapshot).map_err(err)?;
    let mut bytes = Vec::with_capacity(W_STATE_HEADER_BYTES_V1 + payload.bytes.len());
    bytes.extend_from_slice(W_STATE_MAGIC_V1);
    bytes.extend_from_slice(&W_STATE_VERSION_V1.to_le_bytes());
    bytes.extend_from_slice(&snapshot.scorer_bias_anchor_bits.to_le_bytes());
    bytes.extend_from_slice(&snapshot.adam_step.to_le_bytes());
    bytes.extend_from_slice(&payload.bytes);
    Ok(bytes)
}

/// Decodes a container written by [`encode_w_state_v1`] into a validated
/// wide train state. Any other bytes are refused, and the bytes must be the
/// state's own encoding.
pub(crate) fn decode_w_state_v1(bytes: &[u8]) -> Result<NativePolicyValueTrainStateWideV1, String> {
    ensure(
        bytes.len() > W_STATE_HEADER_BYTES_V1 && &bytes[..8] == W_STATE_MAGIC_V1,
        "not a wide (net-8w128) train-state container",
    )?;
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    ensure(
        word(8) == W_STATE_VERSION_V1,
        "unknown wide train-state container version",
    )?;
    let anchor = word(12);
    let adam_step = u64::from_le_bytes(bytes[16..24].try_into().unwrap());
    let decoded = decode_native_train_state_payload_wide_v1(
        &bytes[W_STATE_HEADER_BYTES_V1..],
        adam_step,
        anchor,
    )
    .map_err(err)?;
    // The state's gauge anchor is its template's scorer bias, so the template
    // carries the decoded parameters (as the widening construction does).
    let mut template = NativePolicyValueNetWideV1::runner_fixed_wide_v1(
        NativePolicyValueModelConfigV1::contract_wide_v1(),
    )
    .map_err(err)?;
    template
        .replace_parameter_snapshot_wide_v1(&decoded.snapshot.parameters)
        .map_err(err)?;
    let state =
        NativePolicyValueTrainStateWideV1::from_snapshot_wide_v1(template, &decoded.snapshot)
            .map_err(err)?;
    ensure(
        encode_w_state_v1(&state)? == bytes,
        "wide train-state container is not its state's encoding",
    )?;
    Ok(state)
}

/// The hex `state_sha256` of a wide train state.
pub(crate) fn w_state_sha256_v1(
    state: &NativePolicyValueTrainStateWideV1,
) -> Result<String, String> {
    Ok(hex_v1(&state.state_sha256_v1().map_err(err)?))
}

/// Decoded wide containers this process has read, keyed by the container
/// file's pinned sha256, with the state's `state_sha256`. A decode is a pure
/// function of the file's bytes, and every load still reads the file and
/// verifies it against its pin (`read_pinned_bytes`) before a lookup, so a hit
/// is exactly what a decode of those bytes returns. A run driver iteration
/// loads the same state for its recovery check, its collection and its
/// update; this decodes it once. Holds the last two containers (a lineage's
/// initial state and its latest).
///
/// "Reads the file" is as strong as the process's verified-reads mode makes
/// any pinned read: with resident reads on (`verified_bytes_cache_v1`, an
/// opt-in run setting), `read_pinned_bytes` may serve bytes this process
/// already verified against that pin, after checking the file's metadata,
/// instead of reading the file again. That holds for every pinned read here,
/// the update's readback of the files it has just written included.
type WDecodedEntryV1 = Arc<(NativePolicyValueTrainStateWideV1, String)>;
static W_DECODED_V1: std::sync::Mutex<Vec<(String, WDecodedEntryV1)>> =
    std::sync::Mutex::new(Vec::new());
const W_DECODED_CAPACITY_V1: usize = 2;

/// The pinned sha256s of wide containers this process has decoded
/// successfully (a decode refuses anything that is not a valid container's
/// own encoding). A continuation checks its lineage's initial container
/// against this set instead of decoding it on every load.
static W_VALID_V1: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());

/// The pinned sha256s of containers an update held as its own state
/// (`hold_written_w_state_v1`), so a test can tell that from a later load's
/// decode filling the cache.
#[cfg(test)]
static W_HELD_BY_UPDATE_FOR_TEST_V1: std::sync::Mutex<BTreeSet<String>> =
    std::sync::Mutex::new(BTreeSet::new());

fn mark_valid_w_container_v1(sha256: &str) -> Result<(), String> {
    W_VALID_V1
        .lock()
        .map_err(|_| "wide container validation set poisoned")?
        .insert(sha256.to_owned());
    Ok(())
}

/// Reads the container `pin` names, verifies it against the pin, and refuses
/// it unless it decodes as a wide container: decoded here the first time this
/// process sees those bytes, recognized by its pinned sha256 afterwards.
fn validate_pinned_w_container_v1(pin: &PinnedFileV1) -> Result<(), String> {
    let bytes = read_pinned_bytes(pin)?;
    let known = W_VALID_V1
        .lock()
        .map_err(|_| "wide container validation set poisoned")?
        .contains(&pin.sha256);
    if !known {
        decode_w_state_v1(&open_v1(&bytes, MAX_FILE_BYTES)?)?;
        mark_valid_w_container_v1(&pin.sha256)?;
    }
    Ok(())
}

/// The wide state in the container `pin` names, with its `state_sha256`.
/// With `fresh`, the bytes are decoded even if this process holds them (an
/// update's readback of the container it just wrote).
fn decode_pinned_w_state_v1(
    pin: &PinnedFileV1,
    fresh: bool,
) -> Result<(NativePolicyValueTrainStateWideV1, String), String> {
    let bytes = read_pinned_bytes(pin)?;
    if !fresh {
        let held = W_DECODED_V1
            .lock()
            .map_err(|_| "wide decode cache poisoned")?
            .iter()
            .find(|(key, _)| *key == pin.sha256)
            .map(|(_, entry)| Arc::clone(entry));
        if let Some(entry) = held {
            return Ok((entry.0.clone(), entry.1.clone()));
        }
    }
    let state = decode_w_state_v1(&open_v1(&bytes, MAX_FILE_BYTES)?)?;
    mark_valid_w_container_v1(&pin.sha256)?;
    let state_sha256 = w_state_sha256_v1(&state)?;
    let entry = Arc::new((state, state_sha256));
    {
        let mut cache = W_DECODED_V1
            .lock()
            .map_err(|_| "wide decode cache poisoned")?;
        cache.retain(|(key, _)| *key != pin.sha256);
        if cache.len() >= W_DECODED_CAPACITY_V1 {
            cache.remove(0);
        }
        cache.push((pin.sha256.clone(), Arc::clone(&entry)));
    }
    Ok((entry.0.clone(), entry.1.clone()))
}

/// Holds `state` as the decode of the container `pin` names, for an update
/// that has just written that container and verified, by reading the file
/// back against its pin, that it opens to exactly `encode_w_state_v1(state)`.
/// A decode refuses any bytes that are not its result's own encoding, so the
/// decode of those bytes is `state`. A process that does not hold it (every
/// segment's first load) decodes the file.
fn hold_written_w_state_v1(
    pin: &PinnedFileV1,
    state: &NativePolicyValueTrainStateWideV1,
    state_sha256: &str,
) -> Result<(), String> {
    let entry = Arc::new((state.clone(), state_sha256.to_owned()));
    let mut cache = W_DECODED_V1
        .lock()
        .map_err(|_| "wide decode cache poisoned")?;
    cache.retain(|(key, _)| *key != pin.sha256);
    if cache.len() >= W_DECODED_CAPACITY_V1 {
        cache.remove(0);
    }
    cache.push((pin.sha256.clone(), entry));
    #[cfg(test)]
    W_HELD_BY_UPDATE_FOR_TEST_V1
        .lock()
        .map_err(|_| "wide held-by-update set poisoned")?
        .insert(pin.sha256.clone());
    Ok(())
}

fn hex_v1(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The `w_learner` member of a source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WLearnerSourceV1 {
    pub schema: String,
    /// The lineage's starting train state, a [`W_STATE_MAGIC_V1`]
    /// container, used whole (parameters and optimizer state).
    pub initial: PinnedFileV1,
}

/// The record `checkpoint` pins in a wide source: the container and the
/// update that produced it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WLearnerCheckpointV1 {
    pub schema: String,
    pub architecture: String,
    /// `w_learner.initial`'s sha256: the lineage's start.
    pub initial_sha256: String,
    /// The shell's import identity.
    pub source_import: PlayPolicyOriginV1,
    pub feature_contract_digest: String,
    pub feature_encoding_digest: String,
    pub card_db_hash: String,
    /// The wide container.
    pub state: PinnedFileV1,
    pub state_sha256: String,
    pub adam_step: u64,
    pub trajectories: Vec<PinnedFileV1>,
    pub loss_identity: String,
    pub gamma_bits: u32,
    pub gae_lambda_bits: u32,
    pub entropy_coefficient_bits: u32,
    pub learning_rate_bits: u32,
    pub value_coefficient_bits: u32,
}

/// A loaded wide learner: the shell with the wide net installed, the wide
/// train state, and the checkpoint record it resumed from.
pub(super) struct LoadedWV1 {
    pub(super) policy: FrozenPlayPolicyV1,
    pub(super) state: NativePolicyValueTrainStateWideV1,
    /// `state`'s `state_sha256`, computed once per decode.
    pub(super) state_sha256: String,
    pub(super) checkpoint: Option<WLearnerCheckpointV1>,
}

fn w_member_v1(source: &ExpandedModelSourceV1) -> Result<&WLearnerSourceV1, String> {
    let member = source
        .w_learner
        .as_deref()
        .ok_or("the source has no wide learner")?;
    ensure(
        member.schema == W_LEARNER_SOURCE_SCHEMA_V1,
        "unknown wide learner source schema",
    )?;
    ensure(
        source.s_learner.is_none(),
        "a source has at most one of the S and wide learners",
    )?;
    Ok(member)
}

/// Loads `source`'s shell, wide train state and checkpoint record. With
/// `inputs`, the record must bind exactly those trajectories and scalars.
pub(super) fn load_w_v1(
    source: &ExpandedModelSourceV1,
    inputs: Option<&CheckpointInputExpectationV1<'_>>,
) -> Result<LoadedWV1, String> {
    load_w_fresh_v1(source, inputs, false)
}

/// [`load_w_v1`]; with `fresh`, the container is decoded from its bytes even
/// if this process holds it.
fn load_w_fresh_v1(
    source: &ExpandedModelSourceV1,
    inputs: Option<&CheckpointInputExpectationV1<'_>>,
    fresh: bool,
) -> Result<LoadedWV1, String> {
    let member = w_member_v1(source)?;
    ensure(
        source.feature_transfer.expected_feature_contract_digest == FEATURE_CONTRACT_DIGEST_V4
            && source.feature_transfer.expected_feature_encoding_digest
                == FEATURE_ENCODING_DIGEST_V4,
        "a wide learner runs on the plain FlatV4 contract; FlatV7 and FlatV8 are refused",
    )?;
    let bytes = read_pinned_bytes(&source.play_import)?;
    let probe: Value = serde_json::from_slice(&bytes).map_err(err)?;
    let schema = probe.get("schema").and_then(Value::as_str);
    ensure(
        schema == Some(super::fresh_initialization_source::SOURCE_SCHEMA),
        "a wide learner's shell is a fresh-initialization (FlatV4) import; ordinary V3, \
         transfer, registry-evolution, BO3 and no-state-digest imports are refused",
    )?;
    let mut policy = super::load_ordinary_policy_v1(source, &bytes)?;
    ensure(
        policy.feature_identity_v1() == FRESH_FEATURE_IDENTITY_V4
            && policy.input_contract_v1().is_none(),
        "a wide learner's shell must load with the plain FlatV4 identity",
    )?;
    // In both arms the lineage's initial container is read, verified against
    // its pin and refused unless it is a wide container before anything else
    // in the arm, so every refusal keeps its order.
    let (state, state_sha256, checkpoint) = match &source.checkpoint {
        None => {
            let (initial, initial_sha256) = decode_pinned_w_state_v1(&member.initial, fresh)?;
            ensure(inputs.is_none(), "update requires checkpoint")?;
            (initial, initial_sha256, None)
        }
        Some(pin) => {
            // A continuation does not use the initial state: the container
            // is read and verified against its pin, and refused unless it is
            // a valid container, decoded once per process.
            validate_pinned_w_container_v1(&member.initial)?;
            let record: WLearnerCheckpointV1 =
                serde_json::from_slice(&read_pinned_bytes(pin)?).map_err(err)?;
            let identity = policy.feature_identity_v1();
            ensure(
                record.schema == W_LEARNER_CHECKPOINT_SCHEMA_V1
                    && record.architecture == W_MODEL_ARCHITECTURE_VERSION_V1
                    && record.initial_sha256 == member.initial.sha256
                    && record.source_import == *policy.identity_v1()
                    && record.feature_contract_digest == identity.feature_contract_digest
                    && record.feature_encoding_digest == identity.feature_encoding_digest
                    && record.card_db_hash == format!("{KERNEL_CARDDB_HASH:016x}")
                    && record.loss_identity == GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1,
                "wide checkpoint record does not belong to this source",
            )?;
            if let Some(inputs) = inputs {
                inputs.validate_v1(
                    &record.trajectories,
                    record.learning_rate_bits,
                    record.value_coefficient_bits,
                )?;
            }
            let (state, state_sha256) = decode_pinned_w_state_v1(&record.state, fresh)?;
            ensure(
                state_sha256 == record.state_sha256 && state.adam_step_v1() == record.adam_step,
                "wide checkpoint record and container differ",
            )?;
            (state, state_sha256, Some(record))
        }
    };
    ensure(
        policy.training_math_v1().is_platform_libm(),
        "a wide learner runs under the platform libm only",
    )?;
    policy.install_wide_model_v1(Arc::new(state.model_v1().clone()))?;
    Ok(LoadedWV1 {
        policy,
        state,
        state_sha256,
        checkpoint,
    })
}

/// The inference identity of a wide learner: the shell's ancestry and
/// feature identity, the wide net's model identity, state hash and Adam step.
pub(super) fn w_identity_v1(
    source: &ExpandedModelSourceV1,
    policy: &FrozenPlayPolicyV1,
    state: &NativePolicyValueTrainStateWideV1,
    state_sha256: &str,
) -> Result<ExpandedInferenceIdentityV1, String> {
    let feature_identity = policy.feature_identity_v1();
    Ok(ExpandedInferenceIdentityV1 {
        schema: inference_schema_v1(policy.identity_v1()).into(),
        source_import: policy.identity_v1().clone(),
        checkpoint_sha256: source.checkpoint.as_ref().map(|pin| pin.sha256.clone()),
        model: policy.actual_model_identity_v1(),
        state_sha256: state_sha256.into(),
        adam_step: state.adam_step_v1(),
        feature_schema_version: feature_identity.feature_schema_version.into(),
        feature_registry_version: feature_identity.feature_registry_version.into(),
        features_source_sha256: feature_identity.features_source_sha256.into(),
        feature_descriptor_sha256: feature_identity.feature_descriptor_sha256.into(),
    })
}

/// `load_expanded_inference_any_math_v1` for a wide source: the policy plays
/// under the platform libm.
pub(super) fn load_inference_v1(
    source: &ExpandedModelSourceV1,
) -> Result<(FrozenPlayPolicyV1, ExpandedInferenceIdentityV1), String> {
    let loaded = load_w_v1(source, None)?;
    let identity = w_identity_v1(source, &loaded.policy, &loaded.state, &loaded.state_sha256)?;
    Ok((loaded.policy, identity))
}

/// `load_expanded_update_inference_v1` for a wide source.
pub(super) fn load_update_inference_v1(
    source: &ExpandedModelSourceV1,
    inputs: &CheckpointInputExpectationV1<'_>,
) -> Result<ExpandedInferenceIdentityV1, String> {
    let loaded = load_w_v1(source, Some(inputs))?;
    w_identity_v1(source, &loaded.policy, &loaded.state, &loaded.state_sha256)
}

/// The run driver's recovery check of a wide checkpoint's GAE settings: the
/// record must carry exactly the run's gamma, lambda and zero entropy. A
/// source without the wide learner passes unchanged.
pub(crate) fn validate_update_loss_v1(
    source: &ExpandedModelSourceV1,
    loss_selection: &ExpandedLossSelectionV1,
) -> Result<(), String> {
    if source.w_learner.is_none() {
        return Ok(());
    }
    let pin = source
        .checkpoint
        .as_ref()
        .ok_or("a wide update requires its checkpoint")?;
    let record: WLearnerCheckpointV1 =
        serde_json::from_slice(&read_pinned_bytes(pin)?).map_err(err)?;
    let ExpandedLossSelectionV1::GaeAdvantageValueV1 {
        gamma,
        lambda,
        entropy_coefficient,
        pregame_advantage,
    } = loss_selection
    else {
        return Err("a wide learner trains only the GAE loss (gae_advantage_value/v1)".into());
    };
    ensure(
        pregame_advantage.is_gae(),
        "a wide learner refuses the terminal pregame advantage",
    )?;
    ensure(
        record.gamma_bits == gamma.to_bits()
            && record.gae_lambda_bits == lambda.to_bits()
            && entropy_coefficient.to_bits() == 0
            && record.entropy_coefficient_bits == 0,
        "wide checkpoint GAE settings differ from the run's",
    )
}

/// The learner of a collection: the policy, its behavior and state hash.
pub(super) fn collection_learner_v1(
    source: &ExpandedModelSourceV1,
    training_math: TrainingMathV1,
    collection_sampler: CollectionSamplerV1,
) -> Result<(FrozenPlayPolicyV1, ExpandedSeatBehaviorV1, String), String> {
    ensure(
        collection_sampler.is_legacy(),
        "a wide learner collects with the legacy sampler; the line (b) sampler is refused",
    )?;
    ensure(
        training_math.is_platform_libm(),
        "a wide learner runs under the platform libm only",
    )?;
    let loaded = load_w_v1(source, None)?;
    let identity = w_identity_v1(source, &loaded.policy, &loaded.state, &loaded.state_sha256)?;
    let state_hash = identity.state_sha256.clone();
    Ok((
        loaded.policy,
        ExpandedSeatBehaviorV1 {
            source: source.clone(),
            identity,
        },
        state_hash,
    ))
}

/// Update options a wide learner refuses, as flags.
pub(super) struct WUnsupportedOptionsV1 {
    pub(super) line_b: bool,
    pub(super) e_supported: bool,
    pub(super) soft_q: bool,
    pub(super) search_targets: bool,
    pub(super) ex1: bool,
    pub(super) verified_replay: bool,
}

/// The update command's inputs.
pub(super) struct WUpdateInputsV1 {
    pub(super) source: ExpandedModelSourceV1,
    pub(super) trajectories: Vec<PinnedFileV1>,
    pub(super) learning_rate: f32,
    pub(super) value_coefficient: f32,
    pub(super) update_backend: ExpandedUpdateBackendV1,
    pub(super) backward_execution: UpdateBackwardExecutionV1,
    pub(super) loss_selection: ExpandedLossSelectionV1,
    pub(super) output_directory: std::path::PathBuf,
    pub(super) preparation_workers: Option<usize>,
    pub(super) max_prepared_tensor_mebibytes: usize,
    /// The trajectory batch bound in bytes (`max_trajectory_batch_mebibytes`).
    pub(super) max_batch_bytes: u64,
    pub(super) unsupported: WUnsupportedOptionsV1,
    pub(super) training_math: TrainingMathV1,
    pub(super) record_format: CheckpointRecordFormatV1,
    /// Seals the update's container (`record_envelope_v1`); the record and
    /// receipt stay plain, as net-8's receipts do.
    pub(super) record_envelope: RecordEnvelopeV1,
    pub(super) started: std::time::Instant,
}

/// The refusals of a wide update, before any input is read.
fn refuse_unsupported_v1(inputs: &WUpdateInputsV1) -> Result<(f32, f32), String> {
    let u = &inputs.unsupported;
    ensure(
        !u.line_b,
        "a wide learner refuses line (b) options (net-8's head-only mask and teacher)",
    )?;
    ensure(
        !u.e_supported && !u.soft_q && !u.search_targets,
        "a wide learner refuses E, SQ1 and TP1 search-target supervision",
    )?;
    ensure(!u.ex1, "a wide learner refuses EX1 and W5 search updates")?;
    ensure(!u.verified_replay, "a wide learner refuses verified replay")?;
    ensure(
        inputs.training_math.is_platform_libm(),
        "a wide learner runs under the platform libm only",
    )?;
    ensure(
        matches!(inputs.update_backend, ExpandedUpdateBackendV1::Cpu),
        "a wide learner updates on the CPU; the CUDA backend is refused",
    )?;
    ensure(
        inputs.backward_execution.is_sequential(),
        "a wide learner refuses fixed-partition backward",
    )?;
    ensure(
        !inputs.record_format.is_v2(),
        "a wide learner writes its own checkpoint record and container; record format v2 is \
         refused",
    )?;
    match inputs.loss_selection {
        ExpandedLossSelectionV1::GaeAdvantageValueV1 {
            gamma,
            lambda,
            entropy_coefficient,
            pregame_advantage,
        } => {
            ensure(
                entropy_coefficient.to_bits() == 0,
                "a wide learner's GAE loss has no entropy term",
            )?;
            ensure(
                pregame_advantage.is_gae(),
                "a wide learner refuses the terminal pregame advantage",
            )?;
            Ok((gamma, lambda))
        }
        _ => Err(
            "a wide learner trains only the GAE loss (gae_advantage_value/v1); the terminal and \
             recovery losses are refused"
                .into(),
        ),
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "isolates preparation locals from execute_w_update_v1's stack frame"
)]
#[inline(never)]
fn prepare_w_update_groups_v1<'a>(
    episodes: &'a [super::ExpandedTrajectoryV1],
    policy: &FrozenPlayPolicyV1,
    learner: &ExpandedSeatBehaviorV1,
    preparation_workers: Option<usize>,
    max_prepared_tensor_mebibytes: usize,
    max_groups: usize,
    training_math: TrainingMathV1,
    defer_learner_rows: bool,
) -> Result<
    (
        Vec<super::LearnerTensorGroupV1<'a>>,
        Option<ordered_update_preparation::PreparationTelemetryV1>,
        bool,
    ),
    String,
> {
    if let Some(workers) = preparation_workers {
        if defer_learner_rows {
            if let Ok(prepared) =
                ordered_update_preparation::prepare_deferring_learner_rows_with_cache_v1(
                    episodes,
                    policy,
                    learner,
                    workers,
                    max_prepared_tensor_mebibytes,
                    max_groups,
                    training_math,
                    ordered_update_preparation::replay_other_seat_rows_cached_v1(),
                    &[],
                )
            {
                if !prepared.groups.is_empty() {
                    return Ok((prepared.groups, Some(prepared.telemetry), true));
                }
            }
        }
        let prepared = ordered_update_preparation::prepare_v1(
            episodes,
            policy,
            learner,
            workers,
            max_prepared_tensor_mebibytes,
            max_groups,
            training_math,
        )?;
        Ok((prepared.groups, Some(prepared.telemetry), false))
    } else {
        let mut tensor_groups = Vec::new();
        let mut opponent_cache =
            OpponentCacheV1::for_replay_v1().with_training_math_v1(training_math);
        for (episode_ordinal, episode) in episodes.iter().enumerate() {
            let opponent = episode
                .episode
                .opponent
                .as_ref()
                .map(|s| opponent_cache.load(s))
                .transpose()?;
            validate_actual_behaviors_v1(episode, learner, opponent.as_ref().map(|o| &o.behavior))?;
            tensor_groups.extend(replay_learner_groups_v1(
                episode_ordinal,
                episode,
                policy,
                opponent.as_ref().map(|o| &o.policy),
            )?);
        }
        Ok((tensor_groups, None, false))
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "isolates reference fallback replay from execute_w_update_v1's stack frame"
)]
#[inline(never)]
fn fallback_w_reference_preparation_v1(
    episodes: &[super::ExpandedTrajectoryV1],
    policy: &FrozenPlayPolicyV1,
    learner: &ExpandedSeatBehaviorV1,
    workers: usize,
    max_prepared_tensor_mebibytes: usize,
    max_groups: usize,
    training_math: TrainingMathV1,
) -> Result<(), String> {
    let _ = ordered_update_preparation::prepare_v1(
        episodes,
        policy,
        learner,
        workers,
        max_prepared_tensor_mebibytes,
        max_groups,
        training_math,
    )?;
    Ok(())
}

/// The wide update (see the module documentation). The caller has checked
/// the batch size, the optimizer scalars and that the output does not exist.
pub(super) fn execute_w_update_v1(inputs: WUpdateInputsV1) -> Result<Value, String> {
    let (gamma, lambda) = refuse_unsupported_v1(&inputs)?;
    let WUpdateInputsV1 {
        source,
        trajectories,
        learning_rate,
        value_coefficient,
        output_directory,
        preparation_workers,
        max_prepared_tensor_mebibytes,
        max_batch_bytes,
        training_math,
        record_envelope,
        started,
        ..
    } = inputs;
    let LoadedWV1 {
        policy,
        mut state,
        state_sha256: before,
        checkpoint,
    } = load_w_v1(&source, None)?;
    if let Some(record) = &checkpoint {
        ensure(
            record.gamma_bits == gamma.to_bits() && record.gae_lambda_bits == lambda.to_bits(),
            "wide continuation must keep the lineage's gamma and lambda",
        )?;
    }
    let identity = w_identity_v1(&source, &policy, &state, &before)?;
    let learner = ExpandedSeatBehaviorV1 {
        source: source.clone(),
        identity,
    };
    let mut hashes = BTreeSet::new();
    let mut total_bytes = 0u64;
    for pin in &trajectories {
        ensure(hashes.insert(&pin.sha256), "duplicate trajectory bytes")?;
        total_bytes = total_bytes
            .checked_add(fs::metadata(&pin.path).map_err(err)?.len())
            .ok_or("batch size overflow")?;
        if total_bytes > max_batch_bytes {
            return Err(record_envelope_v1::batch_bound_error_v1(max_batch_bytes));
        }
    }
    let episodes = read_trajectory_batch_bounded_v1(
        &trajectories,
        preparation_workers.unwrap_or(1),
        max_batch_bytes,
    )?;
    let mut ids = BTreeSet::new();
    for episode in &episodes {
        validate_trajectory(episode)?;
        // The London keep offset (one number or one per mulligan count) is
        // applied by the net-8 update only; this update would train without
        // it, off the distribution the rows were drawn from.
        ensure(
            episode.episode.london_keep_offset.is_none(),
            "a wide learner update refuses the London keep offset",
        )?;
        ensure(
            episode.search_played.is_none(),
            "a wide learner refuses search-played rows",
        )?;
        ensure(
            ids.insert(episode.episode.id.clone()),
            "duplicate episode id",
        )?;
        ensure(
            episode.behavior_state_sha256 == before,
            "stale trajectory: behavior optimizer/model state differs",
        )?;
        ensure(
            episode.source_import == *policy.identity_v1(),
            "trajectory source import differs",
        )?;
        ensure(
            episode.training_math == training_math,
            "trajectory training math differs from the command's",
        )?;
        ensure(
            episode.input_contract.is_none(),
            "a wide learner refuses the no-state-digest contract",
        )?;
    }
    let input_read_seconds = started.elapsed().as_secs_f64();
    let replay_started = std::time::Instant::now();
    // The replay recomputes every actor-visible row: the learner's with the
    // wide net, a net-8 opponent's with net-8. For prepared updates, the wide
    // GAE step recomputes every learner row's forward tape and verifies every
    // output bit before mutating state, so learner rows can be deferred with
    // exact reference fallback on any error.
    let defer_learner_rows = preparation_workers.is_some()
        && crate::deterministic_math_v1::verify_pinned_mxcsr_state_v1().is_ok()
        && episodes.iter().all(|episode| {
            super::trajectory_contract_v1(episode)
                .is_ok_and(|c| c.generation == FreshLineageGenerationV1::V4)
                && !episode.decisions.iter().any(|row| {
                    row.actor == episode.episode.learner_seat
                        && !row.tensor.pairing_node_indices.is_empty()
                })
        });
    let (tensor_groups, preparation_telemetry, used_deferred_learner_rows) =
        prepare_w_update_groups_v1(
            &episodes,
            &policy,
            &learner,
            preparation_workers,
            max_prepared_tensor_mebibytes,
            ordered_update_preparation::preparation_groups_bound_v1(max_batch_bytes),
            training_math,
            defer_learner_rows,
        )?;
    ensure(!tensor_groups.is_empty(), "no learner decisions")?;
    let mut values = Vec::with_capacity(tensor_groups.len());
    for (index, (_, _, rows)) in tensor_groups.iter().enumerate() {
        let (first, _) = rows
            .first()
            .ok_or_else(|| format!("gae group {index} has no substeps"))?;
        values.push(f32::from_bits(first.value));
    }
    let terminal_returns: Vec<i8> = tensor_groups.iter().map(|group| group.0).collect();
    let episode_ordinals: Vec<usize> = tensor_groups.iter().map(|group| group.1).collect();
    let gae = compute_gae_targets_of_values_v1(
        &values,
        &terminal_returns,
        &episode_ordinals,
        gamma,
        lambda,
    )?;
    let substeps: Vec<Vec<NativePolicySubstepV1<'_>>> = tensor_groups
        .iter()
        .map(|(_, _, group)| {
            group
                .iter()
                .map(|(row, t)| NativePolicySubstepV1 {
                    forward: NativePolicyForwardInputV1::Encoded(Box::new(
                        super::encoded_decision_view_generic_v1(t, FreshLineageGenerationV1::V4),
                    )),
                    selected_action_index: row.selected as usize,
                    expected_raw_action_logit_bits: &row.logits,
                    expected_value_bits: row.value,
                })
                .collect()
        })
        .collect();
    let groups: Vec<NativePolicyPhysicalDecisionV1<'_>> = substeps
        .iter()
        .zip(&tensor_groups)
        .map(
            |(substeps, (terminal_return, _, _))| NativePolicyPhysicalDecisionV1 {
                substeps,
                terminal_return: *terminal_return,
                baseline_bits: 0,
            },
        )
        .collect();
    let physical_decisions = groups.len();
    let behavior_replay_seconds = replay_started.elapsed().as_secs_f64();
    eprintln!(
        "native wide update: {} episodes, {} learner physical decisions",
        episodes.len(),
        groups.len()
    );
    let learner_started = std::time::Instant::now();
    let learner_workers = preparation_workers.unwrap_or(1);
    let step = match state.train_step_gae_feature_transfer_profiled_dims_v1(
        FreshLineageGenerationV1::V4,
        &groups,
        &gae.value_targets,
        &gae.advantages,
        value_coefficient,
        learning_rate,
        None,
        learner_workers,
        &mut NativeTrainingPhaseRecorderV1::disabled_v1(),
    ) {
        Ok(step) => step,
        Err(step_err) => {
            if used_deferred_learner_rows {
                if let Some(workers) = preparation_workers {
                    fallback_w_reference_preparation_v1(
                        &episodes,
                        &policy,
                        &learner,
                        workers,
                        max_prepared_tensor_mebibytes,
                        ordered_update_preparation::preparation_groups_bound_v1(max_batch_bytes),
                        training_math,
                    )?;
                }
            }
            return Err(err(step_err));
        }
    };
    let learner_update_seconds = learner_started.elapsed().as_secs_f64();
    drop(groups);
    drop(substeps);
    let after = w_state_sha256_v1(&state)?;
    ensure(
        step.adam_step == state.adam_step_v1(),
        "wide step's Adam step differs from the state's",
    )?;
    let checkpoint_started = std::time::Instant::now();
    fs::create_dir(&output_directory).map_err(err)?;
    let encoded = encode_w_state_v1(&state)?;
    let container = publish_json_bytes_v1(
        &output_directory,
        W_LEARNER_STATE_FILE_V1,
        &record_envelope.seal_v1(&encoded)?,
    )?;
    let feature_identity = policy.feature_identity_v1();
    let record = WLearnerCheckpointV1 {
        schema: W_LEARNER_CHECKPOINT_SCHEMA_V1.into(),
        architecture: W_MODEL_ARCHITECTURE_VERSION_V1.into(),
        initial_sha256: w_member_v1(&source)?.initial.sha256.clone(),
        source_import: policy.identity_v1().clone(),
        feature_contract_digest: feature_identity.feature_contract_digest.into(),
        feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
        card_db_hash: format!("{KERNEL_CARDDB_HASH:016x}"),
        state: container.clone(),
        state_sha256: after.clone(),
        adam_step: state.adam_step_v1(),
        trajectories: trajectories.clone(),
        loss_identity: GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1.into(),
        gamma_bits: gamma.to_bits(),
        gae_lambda_bits: lambda.to_bits(),
        entropy_coefficient_bits: 0.0f32.to_bits(),
        learning_rate_bits: learning_rate.to_bits(),
        value_coefficient_bits: value_coefficient.to_bits(),
    };
    let checkpoint_pin = publish_json(&output_directory, "checkpoint.json", &record)?;
    // Readback of both files as written, each verified against its pin: the
    // record reads back as this record with this update's inputs, and the
    // container opens to exactly this state's encoding. A decode of the
    // container (`decode_w_state_v1`) refuses any bytes that are not its
    // result's own encoding, so it would give this state; the next load in
    // this process holds it, and a new process decodes the file.
    let read_record: WLearnerCheckpointV1 =
        serde_json::from_slice(&read_pinned_bytes(&checkpoint_pin)?).map_err(err)?;
    ensure(
        read_record == record,
        "published wide checkpoint record round trip differs",
    )?;
    CheckpointInputExpectationV1 {
        trajectories: &trajectories,
        learning_rate_bits: learning_rate.to_bits(),
        value_coefficient_bits: value_coefficient.to_bits(),
    }
    .validate_v1(
        &read_record.trajectories,
        read_record.learning_rate_bits,
        read_record.value_coefficient_bits,
    )?;
    ensure(
        open_v1(&read_pinned_bytes(&container)?, MAX_FILE_BYTES)?.as_ref() == encoded.as_slice(),
        "published wide container is not the state's encoding",
    )?;
    drop(encoded);
    hold_written_w_state_v1(&container, &state, &after)?;
    let model = state.model_v1();
    let mut result = json!({"schema":"mtg-kernel-expanded-deck-update/v1", "complete":true,
        "source":source, "trajectories":trajectories, "checkpoint":checkpoint_pin,
        "before_state_sha256":before, "after_state_sha256":after,
        "adam_step":state.adam_step_v1(), "physical_decisions":physical_decisions,
        "policy_substeps":step.selected_outputs.len(), "loss":step.loss,
        "policy_sum":step.policy_sum, "value_sum":step.value_sum,
        "checkpoint_readback":true, "numerical_backend":"native-cpu-sequential",
        "loss_identity":GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1,
        "claim":"engineering update only; no playing-strength or production-throughput claim",
        "w_learner":{"architecture":W_MODEL_ARCHITECTURE_VERSION_V1,
            "parameter_manifest_sha256":model.parameter_manifest_sha256_wide_v1(),
            "state":container}});
    training_math.record_v1(&mut result);
    result["advantage_statistics"] = json!(gae.statistics);
    if let Some(telemetry) = preparation_telemetry {
        result["update_preparation"] = serde_json::to_value(telemetry).map_err(err)?;
    }
    result["input_read_seconds"] = json!(input_read_seconds);
    result["behavior_replay_seconds"] = json!(behavior_replay_seconds);
    result["learner_update_seconds"] = json!(learner_update_seconds);
    if learner_workers > 1 {
        result["w_learner_workers_requested"] = json!(learner_workers);
    }
    result["checkpoint_io_seconds"] = json!(checkpoint_started.elapsed().as_secs_f64());
    result["update_elapsed_seconds"] = json!(started.elapsed().as_secs_f64());
    publish_json(&output_directory, "update.json", &result)?;
    Ok(result)
}

/// How a widening treats the optimizer (collab LANES/w128-20261113/DESIGN.md
/// section 2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WideningOptimizerV1 {
    /// Old coordinates keep both moments; new coordinates start at +0; the
    /// Adam step and the gauge anchor are kept (the PR 4a construction).
    #[serde(rename = "keep")]
    Keep,
    /// Every moment +0 and the Adam step 0 (a fresh optimizer); the gauge
    /// anchor is kept.
    #[serde(rename = "fresh")]
    Fresh,
}

/// The widening seed of `label`: the first 8 bytes, little-endian, of
/// SHA-256 of its UTF-8 bytes (the width pre-screen's rule).
pub fn widening_seed_v1(label: &str) -> u64 {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(label.as_bytes());
    u64::from_le_bytes(digest[..8].try_into().unwrap())
}

/// The fork's starting train state: a net-8 checkpoint source (`parent`, a
/// plain FlatV4 fresh-lineage source with its checkpoint) widened by the
/// function-preserving construction
/// (`native_policy_train_step_v1::widening_v1`), with `optimizer`'s
/// treatment and the seed of `seed_label`. Writes, into the fresh directory
/// `output`, the container `w128-initial.bin` and the receipt
/// `widening.json`: the parent pins, the construction's provenance, the wide
/// source that starts from it, and the equality check: on every learner row
/// of the parent checkpoint's own update trajectories, the widened net's
/// logits and value equal the parent's under IEEE `==`. Refuses unless they
/// do.
pub fn widen_source_v1(
    parent: &ExpandedModelSourceV1,
    seed_label: &str,
    optimizer: WideningOptimizerV1,
    output: &std::path::Path,
) -> Result<Value, String> {
    widen_source_with_rows_v1(parent, seed_label, optimizer, None, output)
}

/// [`widen_source_v1`] with the equality check's games named explicitly:
/// `rows`, when given, are trajectories the parent state itself played (each
/// one's behavior state hash must be the parent's), for a parent whose own
/// update trajectories are no longer kept. Without `rows` the check reads the
/// parent checkpoint's own update trajectories, as `widen_source_v1` does.
pub fn widen_source_with_rows_v1(
    parent: &ExpandedModelSourceV1,
    seed_label: &str,
    optimizer: WideningOptimizerV1,
    rows: Option<&[PinnedFileV1]>,
    output: &std::path::Path,
) -> Result<Value, String> {
    use crate::native_policy_train_step_v1::widening_v1::{
        widen_net8_snapshot_v1, TORCH_DEFAULT_UNIFORM_V1,
    };
    ensure(
        parent.s_learner.is_none() && parent.w_learner.is_none(),
        "the widening parent is a net-8 source",
    )?;
    let checkpoint = parent
        .checkpoint
        .as_ref()
        .ok_or("the widening parent needs its checkpoint")?;
    ensure(!seed_label.is_empty(), "the widening seed label is empty")?;
    ensure(!output.exists(), "output directory already exists")?;
    let (narrow, state) = super::initialize(parent)?;
    ensure(
        narrow.feature_identity_v1() == FRESH_FEATURE_IDENTITY_V4
            && narrow.input_contract_v1().is_none()
            && narrow.training_math_v1().is_platform_libm(),
        "the widening parent must be a plain FlatV4 source under the platform libm",
    )?;
    let parent_snapshot = state.snapshot_v1().map_err(err)?;
    let seed = widening_seed_v1(seed_label);
    let widened = widen_net8_snapshot_v1(
        &parent_snapshot,
        W_MODEL_ARCHITECTURE_VERSION_V1,
        TORCH_DEFAULT_UNIFORM_V1,
        seed,
    )
    .map_err(err)?;
    let provenance = serde_json::to_value(&widened.provenance).map_err(err)?;
    let wide_state = match optimizer {
        WideningOptimizerV1::Keep => widened.state,
        WideningOptimizerV1::Fresh => {
            let mut snapshot = widened.state.snapshot_v1().map_err(err)?;
            for tensor in snapshot
                .first_moments
                .iter_mut()
                .chain(snapshot.second_moments.iter_mut())
            {
                tensor.values.fill(0.0);
            }
            snapshot.adam_step = 0;
            NativePolicyValueTrainStateWideV1::from_snapshot_wide_v1(
                widened.state.model_v1().clone(),
                &snapshot,
            )
            .map_err(err)?
        }
    };
    // The equality check, on the shell with the widened net installed.
    let (mut wide, _) = super::initialize(parent)?;
    wide.install_wide_model_v1(Arc::new(wide_state.model_v1().clone()))?;
    let parent_state_sha256 = hex_v1(&state.state_sha256_v1().map_err(err)?);
    let (trajectories, rows_source) = match rows {
        Some(pins) => {
            ensure(!pins.is_empty(), "the widening rows list is empty")?;
            (pins.to_vec(), "parent-played")
        }
        None => {
            let metadata: TrajectoryPinsV1 = super::read_checkpoint_metadata_v1(checkpoint)?;
            (metadata.trajectories, "parent-update-inputs")
        }
    };
    let episodes = read_trajectory_batch_bounded_v1(&trajectories, 1, MAX_BATCH_BYTES)?;
    if rows.is_some() {
        for episode in &episodes {
            ensure(
                episode.behavior_state_sha256 == parent_state_sha256,
                "a widening rows trajectory was not played by the parent state",
            )?;
        }
    }
    let mut rows_checked = 0usize;
    let mut logits = 0usize;
    for episode in &episodes {
        validate_trajectory(episode)?;
        for row in &episode.decisions {
            if row.actor != episode.episode.learner_seat {
                continue;
            }
            let a = narrow.score_replay_tensor_v1(
                FreshLineageGenerationV1::V4,
                row.tensor.tensor(),
                &[],
            )?;
            let b = wide.score_replay_tensor_v1(
                FreshLineageGenerationV1::V4,
                row.tensor.tensor(),
                &[],
            )?;
            // Explicit rows must be the parent's own: every recorded output
            // equals the parent's replay bit for bit (the update's replay
            // authentication).
            ensure(
                rows.is_none()
                    || (a.logits.len() == row.logits.len()
                        && a.logits
                            .iter()
                            .zip(&row.logits)
                            .all(|(x, bits)| x.to_bits() == *bits)
                        && a.value.to_bits() == row.value),
                "a widening rows decision's recorded output is not the parent's",
            )?;
            ensure(
                a.logits.len() == b.logits.len()
                    && a.logits.iter().zip(&b.logits).all(|(x, y)| x == y)
                    && a.value == b.value,
                "the widened net's outputs differ from the parent's",
            )?;
            rows_checked += 1;
            logits += a.logits.len();
        }
    }
    ensure(
        rows_checked > 0,
        "the equality check's trajectories have no learner rows",
    )?;
    fs::create_dir(output).map_err(err)?;
    let container =
        publish_json_bytes_v1(output, "w128-initial.bin", &encode_w_state_v1(&wide_state)?)?;
    let source = ExpandedModelSourceV1 {
        checkpoint: None,
        s_learner: None,
        w_learner: Some(Box::new(WLearnerSourceV1 {
            schema: W_LEARNER_SOURCE_SCHEMA_V1.into(),
            initial: container.clone(),
        })),
        ..parent.clone()
    };
    let receipt = json!({
        "schema": "w128-widening/v1",
        "parent": parent,
        "parent_checkpoint_sha256": checkpoint.sha256,
        "parent_state_sha256": parent_state_sha256,
        "construction": provenance,
        "seed_label": seed_label,
        "seed": seed,
        "optimizer": optimizer,
        "initial": container,
        "initial_state_sha256": w_state_sha256_v1(&wide_state)?,
        "initial_adam_step": wide_state.adam_step_v1(),
        "source": source,
        "equality": {"trajectories": trajectories.len(), "rows_source": rows_source,
            "learner_rows": rows_checked,
            "logits": logits, "comparison": "ieee-eq", "equal": true},
    });
    publish_json(output, "widening.json", &receipt)?;
    Ok(receipt)
}

/// The update inputs a checkpoint records.
#[derive(Deserialize)]
struct TrajectoryPinsV1 {
    trajectories: Vec<PinnedFileV1>,
}

/// Descriptive only (collab LANES/w128-20261113/READING.md section 5): how
/// far the parameters moved between two wide train states of one lineage, per
/// widening coordinate class (`widening_v1::WideCoordinateClassV1`): the
/// coordinate count, how many changed, the RMS and the maximum absolute
/// change, and the RMS of the earlier values. Reads states only.
pub fn w_movement_v1(from: &PinnedFileV1, to: &PinnedFileV1) -> Result<Value, String> {
    use crate::native_policy_train_step_v1::widening_v1::wide_coordinate_classes_v1;
    let read = |pin: &PinnedFileV1| -> Result<NativePolicyValueTrainStateWideV1, String> {
        decode_w_state_v1(&open_v1(&read_pinned_bytes(pin)?, MAX_FILE_BYTES)?)
    };
    let (a, b) = (read(from)?, read(to)?);
    let (a, b) = (a.snapshot_v1().map_err(err)?, b.snapshot_v1().map_err(err)?);
    #[derive(Default)]
    struct Sums {
        count: u64,
        changed: u64,
        square: f64,
        before_square: f64,
        max: f64,
    }
    let mut sums: std::collections::BTreeMap<&'static str, Sums> = Default::default();
    for (tensor, (x, y)) in a.parameters.iter().zip(&b.parameters).enumerate() {
        ensure(
            x.name == y.name && x.values.len() == y.values.len(),
            "the two states' layouts differ",
        )?;
        let classes = wide_coordinate_classes_v1(tensor);
        ensure(
            classes.len() == x.values.len(),
            "class map and tensor differ",
        )?;
        for ((before, after), class) in x.values.iter().zip(&y.values).zip(&classes) {
            let entry = sums.entry(class.name_v1()).or_default();
            let change = f64::from(*after) - f64::from(*before);
            entry.count += 1;
            entry.changed += u64::from(before.to_bits() != after.to_bits());
            entry.square += change * change;
            entry.before_square += f64::from(*before) * f64::from(*before);
            entry.max = entry.max.max(change.abs());
        }
    }
    let classes: serde_json::Map<String, Value> = sums
        .into_iter()
        .map(|(name, s)| {
            let n = s.count.max(1) as f64;
            (
                name.to_owned(),
                json!({"coordinates": s.count, "changed": s.changed,
                    "rms_change": (s.square / n).sqrt(), "max_abs_change": s.max,
                    "rms_before": (s.before_square / n).sqrt()}),
            )
        })
        .collect();
    Ok(json!({
        "schema": "w128-movement/v1",
        "from": from, "to": to,
        "adam_step_from": a.adam_step, "adam_step_to": b.adam_step,
        "classes": classes,
        "claim": "descriptive only; no gate and no tuning input",
    }))
}

#[cfg(test)]
mod tests;
