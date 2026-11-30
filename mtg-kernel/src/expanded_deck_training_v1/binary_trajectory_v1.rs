//! Owned actor records. The local handoff moves typed binary32 bits and integer
//! vectors. A remote handoff can frame the same record as little-endian bytes.

use super::*;

const MAGIC: &[u8] = b"MTGTRJ\x01";

/// A full-seat trajectory. Slot, iteration, retry and peer identity belong
/// to the enclosing staged-slot protocol.
pub struct BinaryTrajectoryV1(pub(super) ExpandedTrajectoryV1);

// The same field order is used by both codec directions. Named construction
// below makes additions to the canonical tensor schema a compile-time check.
macro_rules! tensor_fields {
    ($operation:ident, $reader_or_writer:expr, $tensor:ident) => {
        $operation!(
            $reader_or_writer,
            $tensor,
            state: u32,
            object_features: u32,
            object_card_ids: i64,
            object_groups: i64,
            object_node_ids: i64,
            edge_features: u32,
            edge_source_indices: i64,
            edge_target_indices: i64,
            action_features: u32,
            action_ref_features: u32,
            action_ref_card_ids: i64,
            action_ref_action_indices: i64,
            action_ref_node_indices: i64,
            pairing_node_indices: i64,
        )
    };
}

macro_rules! write_tensor {
    ($out:expr, $tensor:ident, $($field:ident: $kind:ty,)*) => {
        $(write_words($out, &$tensor.$field, <$kind>::to_le_bytes)?;)*
    };
}

macro_rules! read_tensor {
    ($input:expr, $unused:ident, $($field:ident: $kind:ty,)*) => {
        TensorBitsV1 {
            $($field: $input.words(<$kind>::from_le_bytes)?,)*
        }
    };
}

macro_rules! tensor_bytes {
    ($total:expr, $tensor:ident, $($field:ident: $kind:ty,)*) => {
        $($total = $total.saturating_add($tensor.$field.len() as u64 * size_of::<$kind>() as u64);)*
    };
}

pub(super) fn tensor_payload_bytes_v1(trajectory: &ExpandedTrajectoryV1) -> u64 {
    let mut total = 0u64;
    for decision in &trajectory.decisions {
        let tensor = &decision.tensor;
        tensor_fields!(tensor_bytes, total, tensor);
        total = total.saturating_add(decision.logits.len() as u64 * 4);
    }
    total
}

impl BinaryTrajectoryV1 {
    /// Serializes the existing canonical record, including its pinned envelope.
    pub fn canonical_record_v1(&self, envelope: RecordEnvelopeV1) -> Result<Vec<u8>, String> {
        self.canonical_named_v1("binary-trajectory.json", envelope)
    }

    pub(super) fn canonical_named_v1(
        &self,
        name: &str,
        envelope: RecordEnvelopeV1,
    ) -> Result<Vec<u8>, String> {
        envelope.seal_owned_v1(serialize_json_v1(name, &self.0)?)
    }

    /// Decodes an existing unsealed or sealed record for an offline relay.
    pub fn from_canonical_record_v1(bytes: &[u8]) -> Result<Self, String> {
        let bytes = record_envelope_v1::open_v1(bytes, MAX_FILE_BYTES)?;
        ensure(
            bytes.len() as u64 <= MAX_FILE_BYTES,
            "trajectory exceeds file size limit",
        )?;
        serde_json::from_slice(&bytes).map(Self).map_err(err)
    }

    /// Encodes a versioned frame. Metadata keeps its strict existing JSON
    /// schema. All decision values and tensor columns use packed raw integers.
    pub fn encode_v1(&self) -> Result<Vec<u8>, String> {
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
        } = &self.0;
        let header = ExpandedTrajectoryV1 {
            schema: schema.clone(),
            feature_contract_digest: feature_contract_digest.clone(),
            feature_encoding_digest: feature_encoding_digest.clone(),
            card_db_hash: card_db_hash.clone(),
            source_import: source_import.clone(),
            behavior_state_sha256: behavior_state_sha256.clone(),
            seat_behaviors: seat_behaviors.clone(),
            episode: episode.clone(),
            configuration_sha256: configuration_sha256.clone(),
            decisions: Vec::new(),
            terminal: terminal.clone(),
            learner_sampler: learner_sampler.clone(),
            training_math: *training_math,
            input_contract: input_contract.clone(),
            opening_record: opening_record.clone(),
            search_played: search_played.clone(),
        };
        let mut out = MAGIC.to_vec();
        write_words(
            &mut out,
            &serde_json::to_vec(&header).map_err(err)?,
            u8::to_le_bytes,
        )?;
        out.extend_from_slice(&u32::try_from(decisions.len()).map_err(err)?.to_le_bytes());
        for decision in decisions {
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
                pass_offset_action,
            } = decision;
            out.extend_from_slice(&step.to_le_bytes());
            out.extend_from_slice(&physical_decision_id.to_le_bytes());
            out.extend_from_slice(&substep_index.to_le_bytes());
            out.extend_from_slice(&substep_count.to_le_bytes());
            out.push(*actor);
            out.extend_from_slice(&selected.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
            write_words(&mut out, logits, u32::to_le_bytes)?;
            tensor_fields!(write_tensor, &mut out, tensor);
            out.push(u8::from(sampler_identity.is_some()));
            if let Some(sampler) = sampler_identity {
                write_words(&mut out, sampler.as_bytes(), u8::to_le_bytes)?;
            }
            out.push(u8::from(pass_offset_action.is_some()));
            if let Some(action) = pass_offset_action {
                out.extend_from_slice(&action.to_le_bytes());
            }
            ensure(
                out.len() as u64 <= MAX_FILE_BYTES,
                "binary trajectory exceeds file size limit",
            )?;
        }
        Ok(out)
    }

    /// Decodes one complete, bounded frame. The consumer still validates
    /// schedule, behavior and retry bindings and replays the learner logits.
    pub fn decode_v1(bytes: &[u8]) -> Result<Self, String> {
        ensure(
            bytes.len() as u64 <= MAX_FILE_BYTES,
            "binary trajectory exceeds file size limit",
        )?;
        let mut input = Reader(
            bytes
                .strip_prefix(MAGIC)
                .ok_or("invalid binary trajectory version")?,
        );
        let header_len = input.word(u32::from_le_bytes)? as usize;
        let mut record: ExpandedTrajectoryV1 =
            serde_json::from_slice(input.take(header_len)?).map_err(err)?;
        ensure(
            record.decisions.is_empty(),
            "binary trajectory header has decisions",
        )?;
        let count = input.word(u32::from_le_bytes)?;
        for _ in 0..count {
            record.decisions.push(DecisionRecordV1 {
                step: input.word(u64::from_le_bytes)?,
                physical_decision_id: input.word(u64::from_le_bytes)?,
                substep_index: input.word(u32::from_le_bytes)?,
                substep_count: input.word(u32::from_le_bytes)?,
                actor: input.word(u8::from_le_bytes)?,
                selected: input.word(u32::from_le_bytes)?,
                value: input.word(u32::from_le_bytes)?,
                logits: input.words(u32::from_le_bytes)?,
                tensor: tensor_fields!(read_tensor, input, unused),
                sampler_identity: input.optional(|input| {
                    let len = input.word(u32::from_le_bytes)? as usize;
                    std::str::from_utf8(input.take(len)?)
                        .map(str::to_owned)
                        .map_err(err)
                })?,
                pass_offset_action: input.optional(|input| input.word(u32::from_le_bytes))?,
            });
        }
        ensure(input.0.is_empty(), "trailing bytes in binary trajectory")?;
        Ok(Self(record))
    }
}

fn write_words<T: Copy, const WIDTH: usize>(
    out: &mut Vec<u8>,
    words: &[T],
    encode: impl Fn(T) -> [u8; WIDTH],
) -> Result<(), String> {
    let count = u32::try_from(words.len()).map_err(err)?;
    let bytes = words
        .len()
        .checked_mul(WIDTH)
        .ok_or("binary trajectory size overflow")?;
    let end = out
        .len()
        .checked_add(4)
        .and_then(|len| len.checked_add(bytes))
        .ok_or("binary trajectory size overflow")?;
    ensure(
        end as u64 <= MAX_FILE_BYTES,
        "binary trajectory exceeds file size limit",
    )?;
    out.extend_from_slice(&count.to_le_bytes());
    for &word in words {
        out.extend_from_slice(&encode(word));
    }
    Ok(())
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, bytes: usize) -> Result<&'a [u8], String> {
        let (head, rest) = self
            .0
            .split_at_checked(bytes)
            .ok_or("truncated binary trajectory")?;
        self.0 = rest;
        Ok(head)
    }

    fn word<T, const WIDTH: usize>(
        &mut self,
        decode: impl Fn([u8; WIDTH]) -> T,
    ) -> Result<T, String> {
        Ok(decode(self.take(WIDTH)?.try_into().unwrap()))
    }

    fn words<T, const WIDTH: usize>(
        &mut self,
        decode: impl Fn([u8; WIDTH]) -> T,
    ) -> Result<Vec<T>, String> {
        let count = self.word(u32::from_le_bytes)? as usize;
        let bytes = count
            .checked_mul(WIDTH)
            .ok_or("binary trajectory size overflow")?;
        Ok(self
            .take(bytes)?
            .chunks_exact(WIDTH)
            .map(|word| decode(word.try_into().unwrap()))
            .collect())
    }

    fn optional<T>(
        &mut self,
        decode: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        match self.word(u8::from_le_bytes)? {
            0 => Ok(None),
            1 => decode(self).map(Some),
            _ => Err("invalid binary trajectory option tag".into()),
        }
    }
}
