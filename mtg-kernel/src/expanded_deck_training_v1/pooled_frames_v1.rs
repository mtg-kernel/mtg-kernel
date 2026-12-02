//! Byte-stream frames for the pooled transport (design v5 sections 6.1 and 6.2)
//! and its flow-control state (sections 8.1 and 8.2).
//!
//! Each frame starts with magic, a little-endian u32 JSON header length and a
//! little-endian u64 body length, followed by the header JSON and body bytes.

// The actor and the receiver (M1b) are its callers.
#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{btree_map::Entry, BTreeMap, VecDeque};
use std::fmt;
use std::io::{self, Read, Write};
use std::mem;

/// Magic bytes at the start of every frame.
pub(crate) const FRAME_MAGIC_V1: [u8; 4] = *b"E3F2";
/// Schema identifier used during transport negotiation.
pub(crate) const FRAME_SCHEMA_V1: &str = "mtg-kernel-pooled-frame/v1";
/// Maximum encoded JSON header length.
pub(crate) const MAX_HEADER_BYTES_V1: u32 = 64 * 1024;
/// Length of the magic and two wire lengths, in bytes.
const PREFIX_BYTES_V1: usize = 16;

/// Encoding of a record's body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum PayloadKindV1 {
    /// A sealed JSON record.
    SealedJson,
}

/// Identity and byte commitments supplied with RTS and RECORD frames.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecordIdentityV1 {
    /// Training lineage.
    pub(crate) lineage: String,
    /// Collection epoch.
    pub(crate) epoch: String,
    /// Batch containing the leased slot.
    pub(crate) batch: u64,
    /// Slot within the batch.
    pub(crate) slot: u64,
    /// Generation of the lease.
    pub(crate) generation: u64,
    /// Attempt within the generation.
    pub(crate) attempt: u32,
    /// SHA-256 of the behavior policy.
    pub(crate) behavior_sha256: String,
    /// Schema of the sealed payload.
    pub(crate) schema: String,
    /// SHA-256 of the payload bytes.
    pub(crate) payload_sha256: String,
    /// SHA-256 of the attempt ledger.
    pub(crate) ledger_sha256: String,
    /// Actor build identifier.
    pub(crate) actor_build: String,
    /// Encoding of the payload.
    pub(crate) payload_kind: PayloadKindV1,
    /// Payload length on the wire.
    pub(crate) wire_length: u64,
    /// Payload length after decoding.
    pub(crate) decoded_length: u64,
}

/// JSON header shared by both transport directions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "SCREAMING_SNAKE_CASE", deny_unknown_fields)]
pub(crate) enum FrameHeaderV1 {
    /// Learner negotiation parameters.
    #[serde(rename = "HELLO_L")]
    HelloL {
        /// Training lineage.
        lineage: String,
        /// Collection epoch.
        epoch: String,
        /// Transport schema.
        schema: String,
        /// Actor build accepted by the learner.
        accepted_build: String,
        /// Wire credit for this connection, in bytes: the receiver has reserved buffers for
        /// this many body bytes in flight (section 8.1).
        credit_bytes: u64,
        /// The session's decoded credit, in bytes, for in-credit bodies' decoded lengths.
        decoded_credit_bytes: u64,
        /// The actor's byte limit for results not yet written (M1b design §3).
        actor_limit_bytes: u64,
    },
    /// Behavior policy offered by the learner.
    Version {
        /// SHA-256 of the behavior policy.
        behavior_sha256: String,
        /// Checkpoint descriptor.
        checkpoint: Value,
    },
    /// Assignment of a slot to an actor.
    Lease {
        /// Batch containing the slot.
        batch: u64,
        /// Slot within the batch.
        slot: u64,
        /// Generation of the lease.
        generation: u64,
        /// Assigned work and its binding.
        binding: Value,
    },
    /// Permission to send a record body.
    Grant {
        /// Batch containing the granted slot.
        batch: u64,
        /// Slot within the batch.
        slot: u64,
        /// Generation covered by the grant.
        generation: u64,
        /// The RTS's id.
        transmission: u64,
    },
    /// Learner acknowledgment for a lease generation.
    Ack {
        /// Batch containing the acknowledged slot.
        batch: u64,
        /// Slot within the batch.
        slot: u64,
        /// Generation being acknowledged.
        generation: u64,
        /// The id answered.
        transmission: u64,
    },
    /// The learner freed this transmission's memory without committing it. A transmission's
    /// outcome, ACK or RELEASE, is decided once and returns its credit once. Only an identical
    /// second body on a durable slot is answered again, with the cached outcome and no credit
    /// (M1b design §2).
    Release {
        /// Batch containing the released slot.
        batch: u64,
        /// Slot within the batch.
        slot: u64,
        /// Generation being released.
        generation: u64,
        /// The id answered.
        transmission: u64,
    },
    /// Learner revocation of a lease generation.
    Revoke {
        /// Batch containing the revoked slot.
        batch: u64,
        /// Slot within the batch.
        slot: u64,
        /// Generation being revoked.
        generation: u64,
    },
    /// Learner request to prioritize a missing slot.
    Gap {
        /// Batch containing the missing slot.
        batch: u64,
        /// Slot within the batch.
        slot: u64,
    },
    /// Learner progress and buffered-record guidance.
    Watermark {
        /// Batch covered by the watermark.
        batch: u64,
        /// Last slot covered by the completed prefix.
        complete_through: u64,
        /// Whether buffered records covered by the watermark can be discarded.
        discard_buffered: bool,
    },
    /// Learner shutdown notice.
    Bye {},
    /// Actor negotiation parameters.
    #[serde(rename = "HELLO_A")]
    HelloA {
        /// Actor build identifier.
        build: String,
        /// Actor platform descriptor.
        platform: Value,
        /// Number of available actor workers.
        workers: u64,
        /// Actor admission descriptor.
        admission: Value,
    },
    /// Actor acknowledgment of the loaded behavior policy.
    #[serde(rename = "VERSION_ACK")]
    VersionAck {
        /// SHA-256 of the loaded behavior policy.
        behavior_sha256: String,
    },
    /// Actor request for permission to send a record body.
    Rts {
        /// Identity of the ready record.
        identity: RecordIdentityV1,
        /// The per-session id the actor assigns. A granted RECORD repeats its RTS's id.
        transmission: u64,
    },
    /// Actor delivery of a sealed record.
    Record {
        /// Identity of the record in the body.
        identity: RecordIdentityV1,
        /// Attempt ledger for the record.
        ledger: Vec<Value>,
        /// The per-session id the actor assigns. A granted RECORD repeats its RTS's id.
        transmission: u64,
    },
    /// Actor report of a failed lease.
    Fail {
        /// Collection epoch of the lease.
        epoch: String,
        /// Batch containing the slot.
        batch: u64,
        /// Slot within the batch.
        slot: u64,
        /// Generation of the failed lease.
        generation: u64,
        /// Attempt ledger for the failure.
        ledger: Vec<Value>,
        /// Reason the lease failed.
        reason: String,
    },
    /// Actor refusal of a lease.
    Refuse {
        /// Collection epoch of the lease.
        epoch: String,
        /// Batch containing the slot.
        batch: u64,
        /// Slot within the batch.
        slot: u64,
        /// Generation of the refused lease.
        generation: u64,
        /// Reason the actor declined the lease.
        reason: String,
    },
    /// Actor progress for a batch.
    Progress {
        /// Batch being reported.
        batch: u64,
        /// Number of slots currently in play.
        slots_in_play: u64,
    },
}

impl FrameHeaderV1 {
    /// Returns the exact JSON tag for this header.
    pub(crate) fn kind_v1(&self) -> &'static str {
        match self {
            Self::HelloL { .. } => "HELLO_L",
            Self::Version { .. } => "VERSION",
            Self::Lease { .. } => "LEASE",
            Self::Grant { .. } => "GRANT",
            Self::Ack { .. } => "ACK",
            Self::Release { .. } => "RELEASE",
            Self::Revoke { .. } => "REVOKE",
            Self::Gap { .. } => "GAP",
            Self::Watermark { .. } => "WATERMARK",
            Self::Bye {} => "BYE",
            Self::HelloA { .. } => "HELLO_A",
            Self::VersionAck { .. } => "VERSION_ACK",
            Self::Rts { .. } => "RTS",
            Self::Record { .. } => "RECORD",
            Self::Fail { .. } => "FAIL",
            Self::Refuse { .. } => "REFUSE",
            Self::Progress { .. } => "PROGRESS",
        }
    }

    /// Returns whether this kind permits a body.
    pub(crate) fn has_body_v1(&self) -> bool {
        matches!(self, Self::Record { .. })
    }
}

/// A parsed header and its associated wire bytes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FrameV1 {
    /// Parsed JSON header.
    pub(crate) header: FrameHeaderV1,
    /// Body bytes, empty for control frames.
    pub(crate) body: Vec<u8>,
}

/// Failure while encoding, reading or writing a frame.
#[derive(Debug)]
pub(crate) enum FrameErrorV1 {
    /// End of stream after reading part of a frame. From [`read_frame_v1`] and
    /// [`read_frame_head_v1`] the counts are whole-frame counts, from the frame's first byte.
    /// From a direct [`read_frame_body_v1`] they are body-relative, from the body's first byte.
    Partial {
        /// Bytes read: of the whole frame, or of the body for a direct body read.
        received: u64,
        /// Expected length: of the whole frame (of the prefix while the lengths are unknown),
        /// or of the body for a direct body read.
        expected: u64,
    },
    /// The four bytes at the start of the frame did not match the magic.
    BadMagic([u8; 4]),
    /// The header length exceeded the framing limit.
    HeaderTooLarge(u32),
    /// The body length exceeded the reader's limit.
    BodyTooLarge {
        /// Declared body length.
        length: u64,
        /// Effective body limit.
        limit: u64,
    },
    /// Invalid JSON, header fields or body usage for the header's kind.
    BadHeader(String),
    /// The record identity and frame specify different body lengths.
    LengthMismatch {
        /// Wire length in the record identity.
        declared: u64,
        /// Body length in the frame.
        actual: u64,
    },
    /// Underlying I/O or buffer allocation failure.
    Io(io::Error),
}

impl fmt::Display for FrameErrorV1 {
    /// Formats a diagnostic for the framing failure.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Partial { received, expected } => {
                write!(f, "partial frame: received {received} of {expected} bytes")
            }
            Self::BadMagic(magic) => write!(f, "invalid frame magic: {magic:02x?}"),
            Self::HeaderTooLarge(length) => {
                write!(
                    f,
                    "header length {length} exceeds limit {MAX_HEADER_BYTES_V1}"
                )
            }
            Self::BodyTooLarge { length, limit } => {
                write!(f, "body length {length} exceeds limit {limit}")
            }
            Self::BadHeader(reason) => write!(f, "invalid frame header: {reason}"),
            Self::LengthMismatch { declared, actual } => {
                write!(
                    f,
                    "record declares {declared} wire bytes but the body has {actual}"
                )
            }
            Self::Io(error) => write!(f, "frame I/O: {error}"),
        }
    }
}

impl std::error::Error for FrameErrorV1 {
    /// Returns the underlying I/O failure when available.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

/// Checks that a declared or supplied body length is valid for a header.
fn validate_body_v1(header: &FrameHeaderV1, actual: u64) -> Result<(), FrameErrorV1> {
    if !header.has_body_v1() && actual != 0 {
        return Err(FrameErrorV1::BadHeader(format!(
            "{} does not permit a body",
            header.kind_v1()
        )));
    }
    if let FrameHeaderV1::Record { identity, .. } = header {
        let declared = identity.wire_length;
        if declared != actual {
            return Err(FrameErrorV1::LengthMismatch { declared, actual });
        }
    }
    Ok(())
}

/// Encodes a validated header and body as one contiguous wire frame.
pub(crate) fn encode_frame_v1(
    header: &FrameHeaderV1,
    body: &[u8],
) -> Result<Vec<u8>, FrameErrorV1> {
    let body_length = body.len() as u64;
    validate_body_v1(header, body_length)?;
    let json =
        serde_json::to_vec(header).map_err(|err| FrameErrorV1::BadHeader(err.to_string()))?;
    let header_length = u32::try_from(json.len()).unwrap_or(u32::MAX);
    if header_length > MAX_HEADER_BYTES_V1 {
        return Err(FrameErrorV1::HeaderTooLarge(header_length));
    }

    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(PREFIX_BYTES_V1 + json.len() + body.len())
        .map_err(|err| FrameErrorV1::Io(io::Error::other(err)))?;
    bytes.extend_from_slice(&FRAME_MAGIC_V1);
    bytes.extend_from_slice(&header_length.to_le_bytes());
    bytes.extend_from_slice(&body_length.to_le_bytes());
    bytes.extend_from_slice(&json);
    bytes.extend_from_slice(body);
    Ok(bytes)
}

/// Writes an encoded frame in one `write_all` call, leaving flushing to the caller.
pub(crate) fn write_frame_v1(
    writer: &mut impl Write,
    header: &FrameHeaderV1,
    body: &[u8],
) -> Result<(), FrameErrorV1> {
    writer
        .write_all(&encode_frame_v1(header, body)?)
        .map_err(FrameErrorV1::Io)
}

/// Fills a section, returning the number of bytes read when it fills or reaches EOF.
fn read_part_v1(reader: &mut impl Read, buffer: &mut [u8]) -> Result<usize, FrameErrorV1> {
    let mut read = 0;
    while read < buffer.len() {
        match reader.read(&mut buffer[read..]) {
            Ok(0) => break,
            Ok(count) => read += count,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(FrameErrorV1::Io(err)),
        }
    }
    Ok(read)
}

/// A frame's prefix and header, read with its body still on the stream (M1b design revision 2
/// §2): the caller binds the body to a reservation before [`read_frame_body_v1`] allocates it.
/// That read consumes the head, so each head is used once.
pub(crate) struct FrameHeadV1 {
    /// Parsed JSON header.
    header: FrameHeaderV1,
    /// The body's declared length, already checked against the header's kind and the limit.
    body_length: u64,
    /// The prefix's and header's bytes on the wire.
    head_length: u64,
}

impl FrameHeadV1 {
    /// The parsed JSON header.
    pub(crate) fn header_v1(&self) -> &FrameHeaderV1 {
        &self.header
    }

    /// The body's declared length, already checked against the header's kind and the limit.
    pub(crate) fn body_length_v1(&self) -> u64 {
        self.body_length
    }
}

/// Reads one frame's prefix and header, returning `None` only for EOF before any prefix bytes.
/// The body's length is checked against `body_limit` and the header before anything is
/// allocated for it.
pub(crate) fn read_frame_head_v1(
    reader: &mut impl Read,
    body_limit: u64,
) -> Result<Option<FrameHeadV1>, FrameErrorV1> {
    let mut prefix = [0; PREFIX_BYTES_V1];
    let received = read_part_v1(reader, &mut prefix)?;
    if received == 0 {
        return Ok(None);
    }
    if received < PREFIX_BYTES_V1 {
        return Err(FrameErrorV1::Partial {
            received: received as u64,
            expected: PREFIX_BYTES_V1 as u64,
        });
    }

    let [m0, m1, m2, m3, h0, h1, h2, h3, b0, b1, b2, b3, b4, b5, b6, b7] = prefix;
    let magic = [m0, m1, m2, m3];
    if magic != FRAME_MAGIC_V1 {
        return Err(FrameErrorV1::BadMagic(magic));
    }
    let header_length = u32::from_le_bytes([h0, h1, h2, h3]);
    if header_length > MAX_HEADER_BYTES_V1 {
        return Err(FrameErrorV1::HeaderTooLarge(header_length));
    }
    let body_length = u64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7]);
    let limit = body_limit.min(isize::MAX as u64);
    if body_length > limit {
        return Err(FrameErrorV1::BodyTooLarge {
            length: body_length,
            limit,
        });
    }

    let header_end = PREFIX_BYTES_V1 as u64 + u64::from(header_length);
    let expected = header_end + body_length;
    let mut header_bytes = vec![0; header_length as usize];
    let received = read_part_v1(reader, &mut header_bytes)?;
    if received < header_bytes.len() {
        return Err(FrameErrorV1::Partial {
            received: PREFIX_BYTES_V1 as u64 + received as u64,
            expected,
        });
    }
    let header = serde_json::from_slice(&header_bytes)
        .map_err(|err| FrameErrorV1::BadHeader(err.to_string()))?;
    validate_body_v1(&header, body_length)?;
    Ok(Some(FrameHeadV1 {
        header,
        body_length,
        head_length: header_end,
    }))
}

/// Reads `length` body bytes. A short read is a partial frame with body-relative counts.
fn read_body_v1(reader: &mut impl Read, length: u64) -> Result<Vec<u8>, FrameErrorV1> {
    let mut body = Vec::new();
    body.try_reserve_exact(length as usize)
        .map_err(|err| FrameErrorV1::Io(io::Error::other(err)))?;
    body.resize(length as usize, 0);
    let received = read_part_v1(reader, &mut body)?;
    if received < body.len() {
        return Err(FrameErrorV1::Partial {
            received: received as u64,
            expected: length,
        });
    }
    Ok(body)
}

/// Reads the body that [`read_frame_head_v1`] announced, consuming its head. A short read is a
/// partial frame with body-relative counts: `received` counts the body bytes read, and
/// `expected` is the body's length.
pub(crate) fn read_frame_body_v1(
    reader: &mut impl Read,
    head: FrameHeadV1,
) -> Result<Vec<u8>, FrameErrorV1> {
    read_body_v1(reader, head.body_length)
}

/// Reads one frame, returning `None` only for EOF before any prefix bytes.
pub(crate) fn read_frame_v1(
    reader: &mut impl Read,
    body_limit: u64,
) -> Result<Option<FrameV1>, FrameErrorV1> {
    let Some(head) = read_frame_head_v1(reader, body_limit)? else {
        return Ok(None);
    };
    let FrameHeadV1 {
        header,
        body_length,
        head_length,
    } = head;
    let body = read_body_v1(reader, body_length).map_err(|error| match error {
        // A short body is reported against the whole frame, as before the split.
        FrameErrorV1::Partial { received, .. } => FrameErrorV1::Partial {
            received: head_length + received,
            expected: head_length + body_length,
        },
        other => other,
    })?;
    Ok(Some(FrameV1 { header, body }))
}

/// Returns whether the body matches the identity's lowercase SHA-256 digest.
pub(crate) fn payload_digest_matches_v1(identity: &RecordIdentityV1, body: &[u8]) -> bool {
    sha256_hex_v1(body) == identity.payload_sha256
}

/// Computes the lowercase hexadecimal SHA-256 of the supplied bytes.
pub(crate) fn sha256_hex_v1(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Send priority, from highest to lowest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum SendClassV1 {
    /// Connection and lease control.
    Control,
    /// Frames for a slot named by GAP.
    Gap,
    /// Ordinary record bodies.
    Body,
    /// Ordinary ready-to-send notices.
    Rts,
}

/// An encoded frame waiting to be sent.
pub(crate) struct QueuedFrameV1 {
    /// Current send priority.
    pub(crate) class: SendClassV1,
    /// Batch and slot associated with the frame, when applicable.
    pub(crate) slot: Option<(u64, u64)>,
    /// Encoded frame bytes.
    pub(crate) bytes: Vec<u8>,
}

/// Actor send queue with strict priority and FIFO ordering within each class.
pub(crate) struct SendQueueV1 {
    /// Queues from highest to lowest priority.
    queues: [VecDeque<QueuedFrameV1>; 4],
    /// Whether all classes share queue zero for the FIFO control.
    fifo: bool,
}

impl SendQueueV1 {
    /// Creates an empty priority queue.
    pub(crate) fn new_v1() -> Self {
        Self {
            queues: Default::default(),
            fifo: false,
        }
    }

    /// Creates a single FIFO queue with promotion disabled for fault tests.
    pub(crate) fn fifo_for_test_v1() -> Self {
        Self {
            fifo: true,
            ..Self::new_v1()
        }
    }

    /// Appends an encoded frame to its send queue.
    pub(crate) fn push_v1(&mut self, class: SendClassV1, slot: Option<(u64, u64)>, bytes: Vec<u8>) {
        let index = if self.fifo { 0 } else { class as usize };
        self.queues[index].push_back(QueuedFrameV1 { class, slot, bytes });
    }

    /// Removes the next frame in send order.
    pub(crate) fn pop_v1(&mut self) -> Option<QueuedFrameV1> {
        self.queues.iter_mut().find_map(VecDeque::pop_front)
    }

    /// Moves matching Body and RTS frames to the end of Gap in dequeue order.
    pub(crate) fn promote_v1(&mut self, slot: (u64, u64)) -> usize {
        if self.fifo {
            return 0;
        }

        let (higher, lower) = self.queues.split_at_mut(SendClassV1::Body as usize);
        let gap = &mut higher[SendClassV1::Gap as usize];
        let original_len = gap.len();
        for queue in lower {
            queue.retain_mut(|frame| {
                if frame.slot == Some(slot) {
                    gap.push_back(QueuedFrameV1 {
                        class: SendClassV1::Gap,
                        slot: frame.slot,
                        bytes: mem::take(&mut frame.bytes),
                    });
                    false
                } else {
                    true
                }
            });
        }
        gap.len() - original_len
    }

    /// Returns the number of queued frames.
    pub(crate) fn len_v1(&self) -> usize {
        self.queues.iter().map(VecDeque::len).sum()
    }

    /// Returns whether there are any frames waiting to be sent.
    pub(crate) fn is_empty_v1(&self) -> bool {
        self.queues.iter().all(VecDeque::is_empty)
    }
}

/// Actor's wire credit for one connection.
pub(crate) struct WireCreditV1 {
    /// Bytes still available for unsolicited bodies.
    remaining: u64,
    /// Outstanding reservations indexed by batch, slot and generation.
    held: BTreeMap<(u64, u64, u64), u64>,
}

impl WireCreditV1 {
    /// Creates a credit tracker with the supplied byte limit.
    pub(crate) fn new_v1(limit: u64) -> Self {
        Self {
            remaining: limit,
            held: BTreeMap::new(),
        }
    }

    /// Reserves bytes for a new lease key when enough credit remains.
    pub(crate) fn try_reserve_v1(&mut self, key: (u64, u64, u64), bytes: u64) -> bool {
        if bytes > self.remaining {
            return false;
        }
        if let Entry::Vacant(entry) = self.held.entry(key) {
            entry.insert(bytes);
            self.remaining -= bytes;
            true
        } else {
            false
        }
    }

    /// Returns a lease's credit on ACK or REVOKE and reports the bytes released.
    pub(crate) fn release_v1(&mut self, key: (u64, u64, u64)) -> u64 {
        let released = self.held.remove(&key).unwrap_or(0);
        self.remaining += released;
        released
    }

    /// Returns bytes available to reserve.
    pub(crate) fn remaining_v1(&self) -> u64 {
        self.remaining
    }
}

/// Receiver's shared decoded-byte budget and one-record GAP reserve.
pub(crate) struct DecodedBudgetV1 {
    /// Ordinary byte limit shared by all connections.
    limit: u64,
    /// Ordinary bytes currently reserved.
    used: u64,
    /// Capacity set aside for the GAP slot.
    gap_reserve: u64,
    /// Whether one record holds the dedicated reserve.
    gap_in_use: bool,
}

impl DecodedBudgetV1 {
    /// Creates separate ordinary and GAP capacities.
    pub(crate) fn new_v1(limit: u64, gap_reserve: u64) -> Self {
        Self {
            limit,
            used: 0,
            gap_reserve,
            gap_in_use: false,
        }
    }

    /// Creates an ordinary budget with the GAP reserve disabled for fault tests.
    pub(crate) fn without_gap_reserve_for_test_v1(limit: u64) -> Self {
        Self::new_v1(limit, 0)
    }

    /// Reserves bytes from the ordinary budget.
    pub(crate) fn try_reserve_v1(&mut self, bytes: u64) -> bool {
        if bytes > self.available_v1() {
            return false;
        }
        self.used += bytes;
        true
    }

    /// Releases ordinary bytes, saturating at zero bytes in use.
    pub(crate) fn release_v1(&mut self, bytes: u64) {
        self.used = self.used.saturating_sub(bytes);
    }

    /// Reserves the dedicated GAP capacity for a single eligible record.
    pub(crate) fn try_reserve_gap_v1(&mut self, bytes: u64) -> bool {
        if self.gap_reserve == 0 || bytes > self.gap_reserve || self.gap_in_use {
            return false;
        }
        self.gap_in_use = true;
        true
    }

    /// Releases the dedicated GAP capacity.
    pub(crate) fn release_gap_v1(&mut self) {
        self.gap_in_use = false;
    }

    /// Returns the available ordinary capacity in bytes.
    pub(crate) fn available_v1(&self) -> u64 {
        self.limit - self.used
    }
}

/// Unit tests for framing and pure flow control.
#[cfg(test)]
mod tests {
    use super::{
        encode_frame_v1, payload_digest_matches_v1, read_frame_body_v1, read_frame_head_v1,
        read_frame_v1, sha256_hex_v1, write_frame_v1, DecodedBudgetV1, FrameErrorV1, FrameHeaderV1,
        FrameV1, PayloadKindV1, RecordIdentityV1, SendClassV1, SendQueueV1, WireCreditV1,
        FRAME_MAGIC_V1, FRAME_SCHEMA_V1, MAX_HEADER_BYTES_V1, PREFIX_BYTES_V1,
    };
    use serde_json::{json, Value};
    use std::io::{Cursor, Read};

    /// Builds an identity for the supplied sample body.
    fn identity_v1(body: &[u8]) -> RecordIdentityV1 {
        RecordIdentityV1 {
            lineage: "lineage".into(),
            epoch: "epoch".into(),
            batch: 1,
            slot: 2,
            generation: 3,
            attempt: 4,
            behavior_sha256: "policy".into(),
            schema: "sealed-record/v1".into(),
            payload_sha256: sha256_hex_v1(body),
            ledger_sha256: "ledger".into(),
            actor_build: "actor".into(),
            payload_kind: PayloadKindV1::SealedJson,
            wire_length: body.len() as u64,
            decoded_length: body.len() as u64,
        }
    }

    /// Builds a RECORD header for a sample body.
    fn record_v1(body: &[u8]) -> FrameHeaderV1 {
        FrameHeaderV1::Record {
            identity: identity_v1(body),
            ledger: vec![json!({"attempt": 4})],
            transmission: 5,
        }
    }

    /// Writes lengths directly to exercise decoder rejection paths.
    fn prefix_v1(header_length: u32, body_length: u64) -> Vec<u8> {
        let mut bytes = FRAME_MAGIC_V1.to_vec();
        bytes.extend_from_slice(&header_length.to_le_bytes());
        bytes.extend_from_slice(&body_length.to_le_bytes());
        bytes
    }

    /// Checks all tags on the wire and RECORD with an empty and a nonempty body.
    #[test]
    fn round_trip_and_kind_tags_v1() {
        let body = b"{}";
        let cases = [
            (
                "HELLO_L",
                FrameHeaderV1::HelloL {
                    lineage: "lineage".into(),
                    epoch: "epoch".into(),
                    schema: FRAME_SCHEMA_V1.into(),
                    accepted_build: "actor".into(),
                    credit_bytes: 1 << 20,
                    decoded_credit_bytes: 1 << 22,
                    actor_limit_bytes: 1 << 24,
                },
            ),
            (
                "VERSION",
                FrameHeaderV1::Version {
                    behavior_sha256: "policy".into(),
                    checkpoint: json!({"step": 42}),
                },
            ),
            (
                "LEASE",
                FrameHeaderV1::Lease {
                    batch: 1,
                    slot: 2,
                    generation: 3,
                    binding: json!({"seed": 42}),
                },
            ),
            (
                "GRANT",
                FrameHeaderV1::Grant {
                    batch: 1,
                    slot: 2,
                    generation: 3,
                    transmission: 4,
                },
            ),
            (
                "ACK",
                FrameHeaderV1::Ack {
                    batch: 1,
                    slot: 2,
                    generation: 3,
                    transmission: 4,
                },
            ),
            (
                "RELEASE",
                FrameHeaderV1::Release {
                    batch: 1,
                    slot: 2,
                    generation: 3,
                    transmission: 4,
                },
            ),
            (
                "REVOKE",
                FrameHeaderV1::Revoke {
                    batch: 1,
                    slot: 2,
                    generation: 3,
                },
            ),
            ("GAP", FrameHeaderV1::Gap { batch: 1, slot: 2 }),
            (
                "WATERMARK",
                FrameHeaderV1::Watermark {
                    batch: 1,
                    complete_through: 2,
                    discard_buffered: true,
                },
            ),
            ("BYE", FrameHeaderV1::Bye {}),
            (
                "HELLO_A",
                FrameHeaderV1::HelloA {
                    build: "actor".into(),
                    platform: json!("platform"),
                    workers: 4,
                    admission: json!({"active": true}),
                },
            ),
            (
                "VERSION_ACK",
                FrameHeaderV1::VersionAck {
                    behavior_sha256: "policy".into(),
                },
            ),
            (
                "RTS",
                FrameHeaderV1::Rts {
                    identity: identity_v1(body),
                    transmission: 4,
                },
            ),
            ("RECORD", record_v1(body)),
            ("RECORD", record_v1(b"")),
            (
                "FAIL",
                FrameHeaderV1::Fail {
                    epoch: "epoch".into(),
                    batch: 1,
                    slot: 2,
                    generation: 3,
                    ledger: vec![json!("attempt")],
                    reason: "failed".into(),
                },
            ),
            (
                "REFUSE",
                FrameHeaderV1::Refuse {
                    epoch: "epoch".into(),
                    batch: 1,
                    slot: 2,
                    generation: 3,
                    reason: "busy".into(),
                },
            ),
            (
                "PROGRESS",
                FrameHeaderV1::Progress {
                    batch: 1,
                    slots_in_play: 2,
                },
            ),
        ];

        for (tag, header) in cases {
            let expected_body = match &header {
                FrameHeaderV1::Record { identity, .. } if identity.wire_length != 0 => {
                    body.to_vec()
                }
                _ => Vec::new(),
            };
            assert_eq!(header.kind_v1(), tag);
            assert_eq!(header.has_body_v1(), tag == "RECORD");
            let mut bytes = Vec::new();
            write_frame_v1(&mut bytes, &header, &expected_body).unwrap();
            let header_end = bytes.len() - expected_body.len();
            let json: Value = serde_json::from_slice(&bytes[PREFIX_BYTES_V1..header_end]).unwrap();
            assert_eq!(json["kind"], tag);
            assert_eq!(
                read_frame_v1(&mut Cursor::new(bytes), body.len() as u64).unwrap(),
                Some(FrameV1 {
                    header,
                    body: expected_body,
                }),
            );
        }
    }

    /// Pins the wire header of each variant the transmission id and the actor's limit changed:
    /// the tag first, then every field in declaration order, spelled as declared.
    #[test]
    fn header_bytes_v1() {
        let identity = RecordIdentityV1 {
            lineage: "l".into(),
            epoch: "e".into(),
            batch: 1,
            slot: 2,
            generation: 3,
            attempt: 0,
            behavior_sha256: "h".into(),
            schema: "s".into(),
            payload_sha256: "p".into(),
            ledger_sha256: "g".into(),
            actor_build: "b".into(),
            payload_kind: PayloadKindV1::SealedJson,
            wire_length: 2,
            decoded_length: 9,
        };
        let identity_json = concat!(
            r#"{"lineage":"l","epoch":"e","batch":1,"slot":2,"generation":3,"attempt":0,"#,
            r#""behavior_sha256":"h","schema":"s","payload_sha256":"p","ledger_sha256":"g","#,
            r#""actor_build":"b","payload_kind":"sealed-json","wire_length":2,"#,
            r#""decoded_length":9}"#
        );
        let answered = r#""batch":1,"slot":2,"generation":3,"transmission":4}"#;
        let cases = [
            (
                FrameHeaderV1::HelloL {
                    lineage: "l".into(),
                    epoch: "e".into(),
                    schema: "s".into(),
                    accepted_build: "b".into(),
                    credit_bytes: 1,
                    decoded_credit_bytes: 2,
                    actor_limit_bytes: 3,
                },
                &b""[..],
                concat!(
                    r#"{"kind":"HELLO_L","lineage":"l","epoch":"e","schema":"s","#,
                    r#""accepted_build":"b","credit_bytes":1,"decoded_credit_bytes":2,"#,
                    r#""actor_limit_bytes":3}"#
                )
                .to_string(),
            ),
            (
                FrameHeaderV1::Rts {
                    identity: identity.clone(),
                    transmission: 7,
                },
                &b""[..],
                [
                    r#"{"kind":"RTS","identity":"#,
                    identity_json,
                    r#","transmission":7}"#,
                ]
                .concat(),
            ),
            (
                FrameHeaderV1::Record {
                    identity,
                    ledger: vec![json!(1)],
                    transmission: 8,
                },
                &b"{}"[..],
                [
                    r#"{"kind":"RECORD","identity":"#,
                    identity_json,
                    r#","ledger":[1],"transmission":8}"#,
                ]
                .concat(),
            ),
            (
                FrameHeaderV1::Grant {
                    batch: 1,
                    slot: 2,
                    generation: 3,
                    transmission: 4,
                },
                &b""[..],
                [r#"{"kind":"GRANT","#, answered].concat(),
            ),
            (
                FrameHeaderV1::Ack {
                    batch: 1,
                    slot: 2,
                    generation: 3,
                    transmission: 4,
                },
                &b""[..],
                [r#"{"kind":"ACK","#, answered].concat(),
            ),
            (
                FrameHeaderV1::Release {
                    batch: 1,
                    slot: 2,
                    generation: 3,
                    transmission: 4,
                },
                &b""[..],
                [r#"{"kind":"RELEASE","#, answered].concat(),
            ),
        ];
        for (header, body, expected) in cases {
            let bytes = encode_frame_v1(&header, body).unwrap();
            let length = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
            assert_eq!(length, expected.len(), "{expected}");
            let end = PREFIX_BYTES_V1 + length;
            assert_eq!(
                &bytes[PREFIX_BYTES_V1..end],
                expected.as_bytes(),
                "{expected}"
            );
            assert_eq!(&bytes[end..], body, "{expected}");
        }
    }

    /// A reader that returns at most `chunk` bytes per call, over a cursor whose position the
    /// tests inspect.
    struct SplitReaderV1 {
        /// The bytes, and the position read so far.
        inner: Cursor<Vec<u8>>,
        /// The most bytes one call returns.
        chunk: usize,
    }

    impl Read for SplitReaderV1 {
        /// Reads at most `chunk` bytes from the cursor.
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let limit = buffer.len().min(self.chunk);
            self.inner.read(&mut buffer[..limit])
        }
    }

    /// Reading a head leaves the stream exactly at the header's end, whatever the reader's
    /// split points: the body read then starts at the body's first byte, and the next frame
    /// follows it.
    #[test]
    fn head_read_stops_at_the_header_end_v1() {
        let body = b"{}";
        let header = record_v1(body);
        let mut bytes = encode_frame_v1(&header, body).unwrap();
        let header_end = (bytes.len() - body.len()) as u64;
        write_frame_v1(&mut bytes, &FrameHeaderV1::Bye {}, b"").unwrap();
        for chunk in [1, 3, PREFIX_BYTES_V1, 4096] {
            let mut reader = SplitReaderV1 {
                inner: Cursor::new(bytes.clone()),
                chunk,
            };
            let head = read_frame_head_v1(&mut reader, 2).unwrap().unwrap();
            assert_eq!(reader.inner.position(), header_end, "chunk {chunk}");
            assert_eq!(head.header_v1(), &header);
            assert_eq!(head.body_length_v1(), 2);
            assert_eq!(read_frame_body_v1(&mut reader, head).unwrap(), body);
            assert_eq!(reader.inner.position(), header_end + 2, "chunk {chunk}");
            let next = read_frame_v1(&mut reader, 0)
                .unwrap()
                .map(|frame| frame.header);
            assert_eq!(next, Some(FrameHeaderV1::Bye {}));
        }
    }

    /// For the same cut body, a direct body read reports body-relative counts, and
    /// `read_frame_v1` reports whole-frame counts.
    #[test]
    fn body_partial_counts_v1() {
        let body = b"{}";
        let bytes = encode_frame_v1(&record_v1(body), body).unwrap();
        let cut = &bytes[..bytes.len() - 1];
        let mut reader = Cursor::new(cut);
        let head = read_frame_head_v1(&mut reader, 2).unwrap().unwrap();
        assert!(matches!(
            read_frame_body_v1(&mut reader, head),
            Err(FrameErrorV1::Partial {
                received: 1,
                expected: 2,
            })
        ));
        assert!(matches!(
            read_frame_v1(&mut Cursor::new(cut), 2),
            Err(FrameErrorV1::Partial { received, expected })
                if received == cut.len() as u64 && expected == bytes.len() as u64
        ));
    }

    /// Accepts EOF on an empty stream.
    #[test]
    fn clean_end_v1() {
        assert_eq!(read_frame_v1(&mut Cursor::new(b""), 0).unwrap(), None);
    }

    /// Counts the bytes received and expected at each short-read boundary.
    #[test]
    fn partial_sections_v1() {
        let body = b"{}";
        let bytes = encode_frame_v1(&record_v1(body), body).unwrap();
        for (cut, expected) in [
            (PREFIX_BYTES_V1 - 1, PREFIX_BYTES_V1),
            (PREFIX_BYTES_V1 + 1, bytes.len()),
            (bytes.len() - 1, bytes.len()),
        ] {
            let result = read_frame_v1(&mut Cursor::new(&bytes[..cut]), 2);
            assert!(matches!(
                result,
                Err(FrameErrorV1::Partial {
                    received,
                    expected: total,
                }) if received == cut as u64 && total == expected as u64
            ));
        }
    }

    /// Rejects incorrect magic before considering the lengths.
    #[test]
    fn bad_magic_v1() {
        let mut bytes = prefix_v1(u32::MAX, u64::MAX);
        bytes[..4].copy_from_slice(b"E3F1");
        assert!(matches!(
            read_frame_v1(&mut Cursor::new(bytes), 0),
            Err(FrameErrorV1::BadMagic(magic)) if magic == *b"E3F1"
        ));
    }

    /// Rejects oversized headers during both encoding and reading.
    #[test]
    fn oversized_header_v1() {
        let header = FrameHeaderV1::VersionAck {
            behavior_sha256: "x".repeat(MAX_HEADER_BYTES_V1 as usize),
        };
        assert!(matches!(
            encode_frame_v1(&header, b""),
            Err(FrameErrorV1::HeaderTooLarge(length)) if length > MAX_HEADER_BYTES_V1
        ));
        let length = MAX_HEADER_BYTES_V1 + 1;
        assert!(matches!(
            read_frame_v1(&mut Cursor::new(prefix_v1(length, u64::MAX)), 0),
            Err(FrameErrorV1::HeaderTooLarge(declared)) if declared == length
        ));
    }

    /// Rejects oversized bodies on the prefix alone.
    #[test]
    fn oversized_body_v1() {
        assert!(matches!(
            read_frame_v1(&mut Cursor::new(prefix_v1(12, 10)), 9),
            Err(FrameErrorV1::BodyTooLarge {
                length: 10,
                limit: 9,
            })
        ));
    }

    /// Refuses a body on a control header before reading any body bytes.
    #[test]
    fn control_body_v1() {
        let header = FrameHeaderV1::Bye {};
        assert!(matches!(
            encode_frame_v1(&header, b"x"),
            Err(FrameErrorV1::BadHeader(_))
        ));
        let header_bytes = serde_json::to_vec(&header).unwrap();
        let mut bytes = prefix_v1(header_bytes.len() as u32, 1);
        bytes.extend_from_slice(&header_bytes);
        assert!(matches!(
            read_frame_v1(&mut Cursor::new(bytes), 1),
            Err(FrameErrorV1::BadHeader(_))
        ));
    }

    /// Requires the record identity to agree with the framed body length.
    #[test]
    fn record_length_mismatch_v1() {
        let header = record_v1(b"{}");
        assert!(matches!(
            encode_frame_v1(&header, b"x"),
            Err(FrameErrorV1::LengthMismatch {
                declared: 2,
                actual: 1,
            })
        ));
        let header_bytes = serde_json::to_vec(&header).unwrap();
        let mut bytes = prefix_v1(header_bytes.len() as u32, 1);
        bytes.extend_from_slice(&header_bytes);
        assert!(matches!(
            read_frame_v1(&mut Cursor::new(bytes), 1),
            Err(FrameErrorV1::LengthMismatch {
                declared: 2,
                actual: 1,
            })
        ));
    }

    /// Rejects unexpected fields in headers and nested identities.
    #[test]
    fn unknown_fields_v1() {
        let mut identity = serde_json::to_value(identity_v1(b"{}")).unwrap();
        identity["extra"] = json!(0);
        for header in [
            json!({"kind": "BYE", "extra": 0}),
            json!({"kind": "GAP", "batch": 1, "slot": 2, "extra": 0}),
            json!({"kind": "RTS", "identity": identity, "transmission": 0}),
        ] {
            let header_bytes = serde_json::to_vec(&header).unwrap();
            let mut bytes = prefix_v1(header_bytes.len() as u32, 0);
            bytes.extend_from_slice(&header_bytes);
            assert!(matches!(
                read_frame_v1(&mut Cursor::new(bytes), 0),
                Err(FrameErrorV1::BadHeader(_))
            ));
        }
    }

    /// Compares payload bytes to the known lowercase SHA-256 representation.
    #[test]
    fn payload_digest_v1() {
        let identity = identity_v1(b"abc");
        assert_eq!(
            identity.payload_sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(payload_digest_matches_v1(&identity, b"abc"));
        assert!(!payload_digest_matches_v1(&identity, b"abd"));
    }

    /// Checks priority, FIFO within classes and promotion of only the named slot.
    #[test]
    fn priority_and_promotion_v1() {
        use SendClassV1::{Body, Control, Gap, Rts};

        let mut queue = SendQueueV1::new_v1();
        let target = Some((1, 2));
        let other = Some((1, 3));
        for (class, slot, byte) in [
            (Rts, target, 1),
            (Body, other, 2),
            (Body, target, 3),
            (Control, target, 4),
            (Gap, target, 5),
            (Body, target, 6),
            (Rts, other, 7),
            (Control, None, 8),
        ] {
            queue.push_v1(class, slot, vec![byte]);
        }
        assert_eq!(queue.promote_v1((1, 2)), 3);
        assert_eq!(queue.promote_v1((1, 2)), 0);
        assert_eq!(queue.len_v1(), 8);
        for (class, slot, byte) in [
            (Control, target, 4),
            (Control, None, 8),
            (Gap, target, 5),
            (Gap, target, 3),
            (Gap, target, 6),
            (Gap, target, 1),
            (Body, other, 2),
            (Rts, other, 7),
        ] {
            let frame = queue.pop_v1().unwrap();
            assert_eq!(
                (frame.class, frame.slot, frame.bytes),
                (class, slot, vec![byte])
            );
        }
        assert!(queue.is_empty_v1());
        assert!(queue.pop_v1().is_none());
    }

    /// Checks that the FIFO control preserves arrival order and class labels.
    #[test]
    fn fifo_mode_v1() {
        use SendClassV1::{Body, Control, Rts};

        let mut queue = SendQueueV1::fifo_for_test_v1();
        for (class, byte) in [(Rts, 1), (Body, 2), (Control, 3)] {
            queue.push_v1(class, Some((1, 2)), vec![byte]);
        }
        assert_eq!(queue.promote_v1((1, 2)), 0);
        for (class, byte) in [(Rts, 1), (Body, 2), (Control, 3)] {
            let frame = queue.pop_v1().unwrap();
            assert_eq!((frame.class, frame.bytes), (class, vec![byte]));
        }
        assert!(queue.is_empty_v1());
    }

    /// Reserves and restores wire credit once per lease generation.
    #[test]
    fn wire_credit_v1() {
        let mut credit = WireCreditV1::new_v1(10);
        let key = (1, 2, 3);
        let other = (1, 2, 4);
        assert!(credit.try_reserve_v1(key, 6));
        assert!(!credit.try_reserve_v1(key, 2));
        assert!(!credit.try_reserve_v1(other, 5));
        assert!(credit.try_reserve_v1(other, 4));
        assert_eq!(credit.remaining_v1(), 0);
        assert_eq!(credit.release_v1(key), 6);
        assert_eq!(credit.release_v1(key), 0);
        assert_eq!(credit.release_v1(other), 4);
        assert_eq!(credit.remaining_v1(), 10);
    }

    /// Keeps the dedicated GAP reserve independent of ordinary reservations.
    #[test]
    fn decoded_budget_v1() {
        let mut budget = DecodedBudgetV1::new_v1(10, 6);
        assert!(!budget.try_reserve_gap_v1(7));
        assert!(budget.try_reserve_v1(10));
        assert!(!budget.try_reserve_v1(1));
        assert!(budget.try_reserve_gap_v1(3));
        assert!(!budget.try_reserve_gap_v1(3));
        assert_eq!(budget.available_v1(), 0);
        budget.release_v1(11);
        assert_eq!(budget.available_v1(), 10);
        assert!(!budget.try_reserve_gap_v1(1));
        budget.release_gap_v1();
        assert!(budget.try_reserve_gap_v1(6));
        assert_eq!(budget.available_v1(), 10);

        let mut without_gap = DecodedBudgetV1::without_gap_reserve_for_test_v1(10);
        assert!(!without_gap.try_reserve_gap_v1(0));
        assert!(!without_gap.try_reserve_gap_v1(1));
        assert!(without_gap.try_reserve_v1(10));
    }
}
