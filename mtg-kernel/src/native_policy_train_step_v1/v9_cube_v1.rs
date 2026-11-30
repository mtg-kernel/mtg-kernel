//! Conversion of a V8 inclusion train state into the FlatV9 net
//! (`native_policy_value_net_v1::v9_cube_v1`, M2 task T6).
//!
//! Every V8 coordinate keeps its parameter and both Adam moments bit for
//! bit. In `object_encoder.0.weight` (`[64, 114]` to `[64, 147]`) old column
//! `c < 98` stays at `c` and the embedding columns move up by 33; in
//! `state_encoder.0.weight` (`[64, 1499]` to `[64, 1550]`) old column
//! `c < 219` stays and the pooled object columns move past the FlatV9 extension. Every new
//! column is +0 with zero moments; `adam_step` and the gauge anchor are kept.
//!
//! No draws are needed: a new column's input is a live FlatV9 feature, so
//! its first update already has a gradient. With every new column +0 the
//! FlatV9 net computes the V8 net's function on the V8 part of each row, up
//! to the sign of an exact zero pre-activation.

use super::widening_v1::{hex_sha256_v1, WideningErrorV1};
use super::*;
use crate::flat_policy_v6::{FLAT_V9_OBJECT_EXTRA_DIM_V1, FLAT_V9_STATE_EXTRA_DIM_V1};
use crate::native_policy_value_net_v1::v9_cube_v1::V9_MODEL_ARCHITECTURE_VERSION_V1;
use serde::Serialize;

/// Version of the FlatV9 conversion; part of its provenance.
pub(crate) const V9_CONVERSION_CONSTRUCTION_VERSION_V1: &str =
    "net8-v8-inclusion-to-flat-v9-zero-column-conversion-v1";

/// What the conversion did, for the checkpoint's receipt.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct V9ConversionProvenanceV1 {
    pub(crate) construction_version: &'static str,
    pub(crate) parent_architecture: &'static str,
    pub(crate) child_architecture: &'static str,
    pub(crate) parent_state_sha256: String,
    pub(crate) child_state_sha256: String,
    pub(crate) adam_step: u64,
    /// New zero coordinates per widened tensor.
    pub(crate) new_object_columns: usize,
    pub(crate) new_state_columns: usize,
}

/// The converted state and its provenance.
pub(crate) struct ConvertedV9TrainStateV1 {
    pub(crate) state: NativePolicyValueTrainStateV1,
    pub(crate) provenance: V9ConversionProvenanceV1,
}

/// `values` (row-major `[rows, columns]`) with `extra` zero columns inserted
/// at column `at`.
fn widened_rows_v1(values: &[f32], columns: usize, at: usize, extra: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(values.len() / columns * (columns + extra));
    for row in values.chunks_exact(columns) {
        out.extend_from_slice(&row[..at]);
        out.extend(std::iter::repeat_n(0.0, extra));
        out.extend_from_slice(&row[at..]);
    }
    out
}

/// The FlatV9 snapshot of a V8 inclusion snapshot (module documentation).
pub(crate) fn v9_snapshot_v1(
    parent: &NativePolicyValueTrainSnapshotV1,
) -> NativePolicyValueTrainSnapshotV1 {
    let layout = parameter_layout_dims_v1::<Net8DimsV1>(NetVariantV1::V9Cube);
    let widen = |tensor: usize, values: &[f32]| -> Vec<f32> {
        match tensor {
            OBJECT_FIRST_WEIGHT => widened_rows_v1(
                values,
                OBJECT_FEATURE_DIM_V1 + CARD_EMBEDDING_DIM_V1,
                OBJECT_FEATURE_DIM_V1,
                FLAT_V9_OBJECT_EXTRA_DIM_V1,
            ),
            STATE_FIRST_WEIGHT => widened_rows_v1(
                values,
                STATE_DIM_V1 + HIDDEN_DIM_V1 * OBJECT_GROUP_COUNT_V1,
                STATE_DIM_V1,
                FLAT_V9_STATE_EXTRA_DIM_V1,
            ),
            _ => values.to_vec(),
        }
    };
    let convert = |tensors: &[NativeNamedParameterV1]| -> Vec<NativeNamedParameterV1> {
        layout
            .iter()
            .enumerate()
            .map(|(tensor, &(name, shape))| NativeNamedParameterV1 {
                name,
                shape: shape.to_vec(),
                values: widen(tensor, &tensors[tensor].values),
            })
            .collect()
    };
    NativePolicyValueTrainSnapshotV1 {
        adam_step: parent.adam_step,
        scorer_bias_anchor_bits: parent.scorer_bias_anchor_bits,
        parameters: convert(&parent.parameters),
        first_moments: convert(&parent.first_moments),
        second_moments: convert(&parent.second_moments),
    }
}

/// Converts a V8 inclusion train snapshot into a FlatV9 train state. The
/// parent must validate as the V8 inclusion net.
pub(crate) fn convert_v8_snapshot_to_v9_v1(
    parent: &NativePolicyValueTrainSnapshotV1,
) -> Result<ConvertedV9TrainStateV1, WideningErrorV1> {
    if NetVariantV1::of_manifest_v1(&parent.parameters) != NetVariantV1::V8Inclusion {
        return Err(WideningErrorV1::ParentNotNet8(
            NativePolicyTrainErrorV1::ParameterManifest,
        ));
    }
    let mut v8 = NativePolicyValueNetV1::v8_inclusion_template_v1()
        .map_err(|error| WideningErrorV1::Construction(error.into()))?;
    v8.replace_parameter_snapshot_v1(&parent.parameters)
        .map_err(|error| WideningErrorV1::ParentNotNet8(error.into()))?;
    let parent_state = NativePolicyValueTrainStateV1::from_snapshot_v1(v8, parent)
        .map_err(WideningErrorV1::ParentNotNet8)?;
    let parent_state_sha256 = parent_state
        .state_sha256_v1()
        .map_err(WideningErrorV1::ParentNotNet8)?;
    let snapshot = v9_snapshot_v1(parent);
    let mut template = NativePolicyValueNetV1::v9_cube_template_v1()
        .map_err(|error| WideningErrorV1::Construction(error.into()))?;
    template
        .replace_parameter_snapshot_v1(&snapshot.parameters)
        .map_err(|error| WideningErrorV1::Construction(error.into()))?;
    let state = NativePolicyValueTrainStateV1::from_snapshot_v1(template, &snapshot)
        .map_err(WideningErrorV1::Construction)?;
    let child_state_sha256 = state
        .state_sha256_v1()
        .map_err(WideningErrorV1::Construction)?;
    Ok(ConvertedV9TrainStateV1 {
        provenance: V9ConversionProvenanceV1 {
            construction_version: V9_CONVERSION_CONSTRUCTION_VERSION_V1,
            parent_architecture:
                crate::native_policy_value_net_v1::v8_inclusion_v1::V8_MODEL_ARCHITECTURE_VERSION_V1,
            child_architecture: V9_MODEL_ARCHITECTURE_VERSION_V1,
            parent_state_sha256: hex_sha256_v1(parent_state_sha256),
            child_state_sha256: hex_sha256_v1(child_state_sha256),
            adam_step: parent.adam_step,
            new_object_columns: FLAT_V9_OBJECT_EXTRA_DIM_V1,
            new_state_columns: FLAT_V9_STATE_EXTRA_DIM_V1,
        },
        state,
    })
}
