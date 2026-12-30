//! Compact JSON for training records. Trajectories contain long arrays of
//! integer indices and binary32 bit patterns. Single digits can be emitted
//! directly, and short writes can use constant-length copies.
//!
//! [`CompactFastIntegersV1`] writes the ASCII digits 0 through 9 and delegates
//! other values of those integer types to [`CompactFormatter`]. All other
//! methods use the same `Formatter` defaults as the compact formatter.
//! [`VecSinkV1`] uses `extend_from_slice` once per write, preserving the
//! vector growth policy that determines the record cache charge.
//!
//! The trajectory writer batches the integer arrays in decisions. It keeps
//! the derived field order and omission rules, delegating other values to
//! the generic writer. Tests compare both writers to serde_json directly.
//!
//! The generic path uses derived serializers or delegates to serializer methods,
//! including the borrowed checkpoint tensors' `collect_seq` over raw bits.
//! A custom implementation inspecting the serializer's concrete type could
//! distinguish this writer from `serde_json::to_writer`.

use super::{DecisionRecordV1, ExpandedTrajectoryV1, TensorBitsV1};
use serde::Serialize;
use serde_json::ser::{CompactFormatter, Formatter};
use std::io;

/// Append a compact document to an existing buffer.
pub(super) fn to_vec_into_v1<T: ?Sized + Serialize>(
    bytes: &mut Vec<u8>,
    value: &T,
) -> serde_json::Result<()> {
    let mut serializer =
        serde_json::Serializer::with_formatter(VecSinkV1(bytes), CompactFastIntegersV1);
    value.serialize(&mut serializer)
}

/// `serde_json`'s compact formatter, with one-digit integers written
/// directly. See the module documentation.
#[derive(Clone, Copy, Debug, Default)]
struct CompactFastIntegersV1;

macro_rules! one_digit_unsigned_v1 {
    ($($method:ident: $ty:ty),* $(,)?) => {$(
        #[inline]
        fn $method<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: $ty) -> io::Result<()> {
            if value < 10 {
                writer.write_all(&[b'0' + value as u8])
            } else {
                CompactFormatter.$method(writer, value)
            }
        }
    )*};
}

macro_rules! one_digit_signed_v1 {
    ($($method:ident: $ty:ty),* $(,)?) => {$(
        #[inline]
        fn $method<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: $ty) -> io::Result<()> {
            if (0..10).contains(&value) {
                writer.write_all(&[b'0' + value as u8])
            } else {
                CompactFormatter.$method(writer, value)
            }
        }
    )*};
}

impl Formatter for CompactFastIntegersV1 {
    one_digit_unsigned_v1!(write_u8: u8, write_u16: u16, write_u32: u32, write_u64: u64);
    one_digit_signed_v1!(write_i8: i8, write_i16: i16, write_i32: i32, write_i64: i64);
}

/// Appends to a `Vec<u8>` with the result of `impl Write for Vec<u8>`.
struct VecSinkV1<'a>(&'a mut Vec<u8>);

impl io::Write for VecSinkV1<'_> {
    #[inline]
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        append_v1(self.0, bytes);
        Ok(bytes.len())
    }

    #[inline]
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        append_v1(self.0, bytes);
        Ok(())
    }

    /// `Vec<u8>`'s own (serde_json does not call it).
    fn write_vectored(&mut self, bytes: &[io::IoSlice<'_>]) -> io::Result<usize> {
        io::Write::write_vectored(&mut *self.0, bytes)
    }

    #[inline]
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Each short arm gives the compiler a constant copy length. All arms
/// use the same reservation behavior as `Vec::extend_from_slice`.
#[inline(always)]
fn append_v1(out: &mut Vec<u8>, bytes: &[u8]) {
    macro_rules! fixed_lengths_v1 {
        ($($n:literal)*) => {
            match bytes.len() {
                $($n => {
                    let fixed: &[u8; $n] = bytes.try_into().expect("the arm's length");
                    out.extend_from_slice(fixed)
                })*
                _ => out.extend_from_slice(bytes),
            }
        };
    }
    fixed_lengths_v1!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16)
}

/// Append the compact trajectory in derived field order. Delegate nested
/// values and fallible fields to the same serializer as before. The only
/// combined writes are integer runs that cannot grow the output buffer.
pub(super) fn trajectory_into_v1(
    out: &mut Vec<u8>,
    trajectory: &ExpandedTrajectoryV1,
) -> serde_json::Result<()> {
    // Destructure exhaustively so a new field requires revisiting the writer.
    let ExpandedTrajectoryV1 {
        schema,
        feature_contract_digest,
        feature_encoding_digest,
        card_db_hash,
        source_import,
        behavior_state_sha256,
        seat_behaviors,
        episode,
        configuration_sha256,
        decisions,
        terminal,
        learner_sampler,
        training_math,
        input_contract,
        opening_record,
        search_played,
        opponent_tensors_omitted,
    } = trajectory;
    append_v1(out, b"{");
    key_v1(out, true, "schema");
    to_vec_into_v1(out, schema)?;
    key_v1(out, false, "feature_contract_digest");
    to_vec_into_v1(out, feature_contract_digest)?;
    key_v1(out, false, "feature_encoding_digest");
    to_vec_into_v1(out, feature_encoding_digest)?;
    key_v1(out, false, "card_db_hash");
    to_vec_into_v1(out, card_db_hash)?;
    key_v1(out, false, "source_import");
    to_vec_into_v1(out, source_import)?;
    key_v1(out, false, "behavior_state_sha256");
    to_vec_into_v1(out, behavior_state_sha256)?;
    if seat_behaviors.is_some() {
        key_v1(out, false, "seat_behaviors");
        to_vec_into_v1(out, seat_behaviors)?;
    }
    key_v1(out, false, "episode");
    to_vec_into_v1(out, episode)?;
    key_v1(out, false, "configuration_sha256");
    to_vec_into_v1(out, configuration_sha256)?;
    key_v1(out, false, "decisions");
    append_v1(out, b"[");
    let mut scratch = [0; ARRAY_BYTES_V1];
    for (index, decision) in decisions.iter().enumerate() {
        if index > 0 {
            append_v1(out, b",");
        }
        decision_into_v1(out, decision, &mut scratch)?;
    }
    append_v1(out, b"]");
    key_v1(out, false, "terminal");
    to_vec_into_v1(out, terminal)?;
    if learner_sampler.is_some() {
        key_v1(out, false, "learner_sampler");
        to_vec_into_v1(out, learner_sampler)?;
    }
    if !training_math.is_platform_libm() {
        key_v1(out, false, "training_math");
        to_vec_into_v1(out, training_math)?;
    }
    if input_contract.is_some() {
        key_v1(out, false, "input_contract");
        to_vec_into_v1(out, input_contract)?;
    }
    if opening_record.is_some() {
        key_v1(out, false, "opening_record");
        to_vec_into_v1(out, opening_record)?;
    }
    if search_played.is_some() {
        key_v1(out, false, "search_played");
        to_vec_into_v1(out, search_played)?;
    }
    if *opponent_tensors_omitted {
        key_v1(out, false, "opponent_tensors_omitted");
        to_vec_into_v1(out, opponent_tensors_omitted)?;
    }
    append_v1(out, b"}");
    Ok(())
}

/// A `DecisionRecordV1` as its derived implementation writes it.
fn decision_into_v1(
    out: &mut Vec<u8>,
    decision: &DecisionRecordV1,
    scratch: &mut [u8; ARRAY_BYTES_V1],
) -> serde_json::Result<()> {
    let DecisionRecordV1 {
        step,
        physical_decision_id,
        substep_index,
        substep_count,
        actor,
        selected,
        logits,
        value,
        tensor,
        sampler_identity,
    } = decision;
    append_v1(out, b"{");
    key_v1(out, true, "step");
    to_vec_into_v1(out, step)?;
    key_v1(out, false, "physical_decision_id");
    to_vec_into_v1(out, physical_decision_id)?;
    key_v1(out, false, "substep_index");
    to_vec_into_v1(out, substep_index)?;
    key_v1(out, false, "substep_count");
    to_vec_into_v1(out, substep_count)?;
    key_v1(out, false, "actor");
    to_vec_into_v1(out, actor)?;
    key_v1(out, false, "selected");
    to_vec_into_v1(out, selected)?;
    key_v1(out, false, "logits");
    integer_array_v1(out, logits, scratch)?;
    key_v1(out, false, "value");
    to_vec_into_v1(out, value)?;
    key_v1(out, false, "tensor");
    tensor_into_v1(out, tensor, scratch)?;
    if sampler_identity.is_some() {
        key_v1(out, false, "sampler_identity");
        to_vec_into_v1(out, sampler_identity)?;
    }
    append_v1(out, b"}");
    Ok(())
}

fn tensor_into_v1(
    out: &mut Vec<u8>,
    tensor: &TensorBitsV1,
    scratch: &mut [u8; ARRAY_BYTES_V1],
) -> serde_json::Result<()> {
    let TensorBitsV1 {
        state,
        object_features,
        object_card_ids,
        object_groups,
        object_node_ids,
        edge_features,
        edge_source_indices,
        edge_target_indices,
        action_features,
        action_ref_features,
        action_ref_card_ids,
        action_ref_action_indices,
        action_ref_node_indices,
        pairing_node_indices,
    } = tensor;
    append_v1(out, b"{");
    key_v1(out, true, "state");
    integer_array_v1(out, state, scratch)?;
    key_v1(out, false, "object_features");
    integer_array_v1(out, object_features, scratch)?;
    key_v1(out, false, "object_card_ids");
    integer_array_v1(out, object_card_ids, scratch)?;
    key_v1(out, false, "object_groups");
    integer_array_v1(out, object_groups, scratch)?;
    key_v1(out, false, "object_node_ids");
    integer_array_v1(out, object_node_ids, scratch)?;
    key_v1(out, false, "edge_features");
    integer_array_v1(out, edge_features, scratch)?;
    key_v1(out, false, "edge_source_indices");
    integer_array_v1(out, edge_source_indices, scratch)?;
    key_v1(out, false, "edge_target_indices");
    integer_array_v1(out, edge_target_indices, scratch)?;
    key_v1(out, false, "action_features");
    integer_array_v1(out, action_features, scratch)?;
    key_v1(out, false, "action_ref_features");
    integer_array_v1(out, action_ref_features, scratch)?;
    key_v1(out, false, "action_ref_card_ids");
    integer_array_v1(out, action_ref_card_ids, scratch)?;
    key_v1(out, false, "action_ref_action_indices");
    integer_array_v1(out, action_ref_action_indices, scratch)?;
    key_v1(out, false, "action_ref_node_indices");
    integer_array_v1(out, action_ref_node_indices, scratch)?;
    if !pairing_node_indices.is_empty() {
        key_v1(out, false, "pairing_node_indices");
        integer_array_v1(out, pairing_node_indices, scratch)?;
    }
    append_v1(out, b"}");
    Ok(())
}

/// The fixed field names need no escaping. Keep serde_json's separate writes
/// for the separator, quotes, name and colon to preserve growth at each step.
#[inline]
fn key_v1(out: &mut Vec<u8>, first: bool, name: &'static str) {
    if !first {
        append_v1(out, b",");
    }
    append_v1(out, b"\"");
    append_v1(out, name.as_bytes());
    append_v1(out, b"\"");
    append_v1(out, b":");
}

// One reusable block per trajectory. The longest element is i64::MIN
// (20 bytes), with a possible leading comma.
const ARRAY_SEGMENT_V1: usize = 256;
const ARRAY_BYTES_V1: usize = ARRAY_SEGMENT_V1 * 21;

trait ArrayIntegerV1: Copy {
    const MAX_TEXT: usize;
    fn write_decimal(self, to: &mut impl io::Write) -> io::Result<()>;
}

impl ArrayIntegerV1 for u32 {
    const MAX_TEXT: usize = 10;

    #[inline]
    fn write_decimal(self, to: &mut impl io::Write) -> io::Result<()> {
        CompactFastIntegersV1.write_u32(to, self)
    }
}

impl ArrayIntegerV1 for i64 {
    const MAX_TEXT: usize = 20;

    #[inline]
    fn write_decimal(self, to: &mut impl io::Write) -> io::Result<()> {
        CompactFastIntegersV1.write_i64(to, self)
    }
}

#[inline]
fn write_segment_v1<T: ArrayIntegerV1>(
    to: &mut impl io::Write,
    values: &[T],
    first: bool,
) -> io::Result<()> {
    for (i, value) in values.iter().enumerate() {
        if !first || i != 0 {
            to.write_all(b",")?;
        }
        value.write_decimal(to)?;
    }
    Ok(())
}

/// The parse-ahead cache charges capacity. Batch a segment only if even
/// its longest possible encoding fits in the spare space. Otherwise emit
/// each comma and number separately so growth occurs on the same writes
/// as with serde_json. Recheck after every segment.
fn integer_array_v1<T: ArrayIntegerV1>(
    out: &mut Vec<u8>,
    values: &[T],
    scratch: &mut [u8; ARRAY_BYTES_V1],
) -> serde_json::Result<()> {
    append_v1(out, b"[");
    for (i, segment) in values.chunks(ARRAY_SEGMENT_V1).enumerate() {
        if out.capacity() - out.len() >= segment.len() * (T::MAX_TEXT + 1) {
            let mut remaining = &mut scratch[..];
            write_segment_v1(&mut remaining, segment, i == 0).map_err(serde_json::Error::io)?;
            let used = ARRAY_BYTES_V1 - remaining.len();
            out.extend_from_slice(&scratch[..used]);
        } else {
            write_segment_v1(&mut VecSinkV1(out), segment, i == 0)
                .map_err(serde_json::Error::io)?;
        }
    }
    append_v1(out, b"]");
    Ok(())
}

#[cfg(test)]
mod tests;
