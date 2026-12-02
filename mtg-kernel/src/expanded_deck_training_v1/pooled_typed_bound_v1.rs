//! The typed bound (E3 M1b design revision 14 §4.12, B2): a received record's typed parse is
//! sized before it allocates.
//!
//! One pass over a JSON trajectory record, with fixed-size state and no allocation, derives every
//! count and capacity serde's parse of it can allocate for. Their sum is the record's typed size:
//! an upper bound on the parse's live heap at any moment, whether the parse succeeds or fails
//! late. A record whose typed size exceeds F times its decoded length is refused before the parse.
//!
//! - **The decisions**, a record's bulk, are sized by type: the decisions vector and each
//!   decision's logits and tensor arrays, as serde builds them. A vector grown by doubling holds
//!   at most twice its elements (four at least), and the one reallocation in flight at any moment
//!   adds at most one vector's elements more.
//! - **Everything else** (the header members, and any decision member of another shape) is sized
//!   per token, with charges that cover the header types' largest sequence element, a box payload,
//!   a map visitor's nodes and an enum's buffered content (`header_types_fit_the_charges`).
//! - **serde_json's scratch** holds one escaped string, long number or ignored value's frames, and
//!   an error may quote one token: at most six times the longest token or the nesting depth.

use super::{err, DecisionRecordV1, ExpandedTrajectoryV1};
use std::mem::size_of;

/// serde's buffered value (`Content`), which untagged and internally tagged enums build first.
pub(super) const CONTENT_BYTES_V1: u64 = 32;
/// The largest element of any sequence in a record's header types.
pub(super) const HEADER_ELEMENT_BYTES_V1: u64 = 64;
/// Per element of a sequence outside the decisions' shapes: three elements' room (doubling growth
/// and one reallocation) for a buffered value and for its target.
pub(super) const GENERIC_ELEMENT_V1: u64 = 3 * (CONTENT_BYTES_V1 + HEADER_ELEMENT_BYTES_V1);
/// Per object there: a box payload, or a map visitor's first nodes.
pub(super) const GENERIC_OBJECT_V1: u64 = 2048;
/// Per object member there: a buffered (key, value) pair with growth, or an entry's share of a
/// map's nodes.
pub(super) const GENERIC_MEMBER_V1: u64 = 256;
/// Per string byte there: the value, and up to two copies a map visitor keeps of a key.
pub(super) const GENERIC_STRING_FACTOR_V1: u64 = 3;
/// Fixed: the zstd context that opens a sealed record (at most half of it, pinned by
/// `header_types_fit_the_charges`), and the parse's small allocations.
pub(super) const FIXED_BYTES_V1: u64 = 256 << 10;
/// serde_json's scratch per byte of the longest token or nesting: its growth room for an
/// escaped string, a long number or an ignored value's frames, and an error quoting a token
/// (escaped for display, up to three bytes per byte).
pub(super) const SCRATCH_FACTOR_V1: u64 = 6;
/// serde_json's recursion limit. A container this deep is refused by every typed path, so one can
/// only sit inside an ignored value, which allocates nothing but scratch.
const TYPED_DEPTH_V1: usize = 128;

/// u32 arrays of a decision's tensor (`TensorBitsV1`).
const TENSOR_U32_KEYS_V1: [&[u8]; 5] = [
    b"state",
    b"object_features",
    b"edge_features",
    b"action_features",
    b"action_ref_features",
];
/// i64 arrays of a decision's tensor (`TensorBitsV1`).
const TENSOR_I64_KEYS_V1: [&[u8]; 9] = [
    b"object_card_ids",
    b"object_groups",
    b"object_node_ids",
    b"edge_source_indices",
    b"edge_target_indices",
    b"action_ref_card_ids",
    b"action_ref_action_indices",
    b"action_ref_node_indices",
    b"pairing_node_indices",
];
/// The trajectory's members in declaration order: a record given as a sequence holds its
/// decisions at this position.
const DECISIONS_POSITION_V1: u64 = 9;

/// What one scan found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct TypedScanV1 {
    /// The record's typed size: the bound on its parse's live heap.
    pub(super) typed_bytes: u64,
    /// The decisions' share of it (vectors and the sampler identities), for the tests.
    pub(super) decisions_bytes: u64,
    /// The longest string or number token, in bytes.
    pub(super) longest_token: u64,
    /// The deepest nesting.
    pub(super) depth: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShapeV1 {
    /// The trajectory itself.
    Root,
    /// The decisions sequence (`Vec<DecisionRecordV1>`).
    Decisions,
    /// One decision object.
    Decision,
    /// A decision's tensor object.
    Tensor,
    /// A sequence of numbers whose vector element is this many bytes.
    Numbers(u64),
    /// A decision's sampler identity (`Option<String>`).
    Text,
    /// A decision's number (a container or string here fails the parse at once).
    Scalar,
    /// Anything else, sized per token.
    Generic,
}

#[derive(Clone, Copy, Debug)]
struct FrameV1 {
    shape: ShapeV1,
    array: bool,
    /// Elements (arrays) or members (objects) so far.
    count: u64,
    /// Objects: whether the next string is a key.
    expect_key: bool,
    /// Objects: the shape of the current member's value, from its key.
    member: ShapeV1,
}

const EMPTY_FRAME_V1: FrameV1 = FrameV1 {
    shape: ShapeV1::Generic,
    array: false,
    count: 0,
    expect_key: false,
    member: ShapeV1::Generic,
};

/// A vector of `count` elements of `element` bytes built by doubling: its capacity is at most
/// twice its elements, four at least. Returns that and its one-reallocation term.
fn vector_bytes_v1(count: u64, element: u64) -> (u64, u64) {
    if count == 0 {
        return (0, 0);
    }
    let room = count.max(4).saturating_mul(element);
    (room.saturating_mul(2), room)
}

fn member_shape_v1(object: ShapeV1, key: &[u8]) -> ShapeV1 {
    match object {
        ShapeV1::Root if key == b"decisions" => ShapeV1::Decisions,
        ShapeV1::Decision => match key {
            b"logits" => ShapeV1::Numbers(size_of::<u32>() as u64),
            b"tensor" => ShapeV1::Tensor,
            b"sampler_identity" => ShapeV1::Text,
            _ => ShapeV1::Scalar,
        },
        ShapeV1::Tensor if TENSOR_U32_KEYS_V1.contains(&key) => {
            ShapeV1::Numbers(size_of::<u32>() as u64)
        }
        ShapeV1::Tensor if TENSOR_I64_KEYS_V1.contains(&key) => {
            ShapeV1::Numbers(size_of::<i64>() as u64)
        }
        ShapeV1::Tensor => ShapeV1::Scalar,
        _ => ShapeV1::Generic,
    }
}

/// A container's shape, from the shape its value has and its kind.
fn container_shape_v1(value: ShapeV1, array: bool) -> ShapeV1 {
    match (value, array) {
        (ShapeV1::Root, _) => ShapeV1::Root,
        (ShapeV1::Decisions, true) => ShapeV1::Decisions,
        (ShapeV1::Decision, false) => ShapeV1::Decision,
        (ShapeV1::Tensor, false) => ShapeV1::Tensor,
        (ShapeV1::Numbers(element), true) => ShapeV1::Numbers(element),
        _ => ShapeV1::Generic,
    }
}

struct ScanV1 {
    stack: [FrameV1; TYPED_DEPTH_V1],
    /// Open containers, the ones past the typed depth included.
    depth: usize,
    total: u64,
    decisions: u64,
    transient: u64,
    longest: u64,
    deepest: u64,
}

impl ScanV1 {
    /// The frame holding the next value, if it is within the typed depth.
    fn parent_v1(&mut self) -> Option<&mut FrameV1> {
        match self.depth {
            0 => None,
            depth if depth <= TYPED_DEPTH_V1 => Some(&mut self.stack[depth - 1]),
            _ => None,
        }
    }

    /// A value starts: counts it in its container and returns its shape, or `None` past the
    /// typed depth, where nothing is allocated.
    fn value_v1(&mut self) -> Option<ShapeV1> {
        if self.depth == 0 {
            return Some(ShapeV1::Root);
        }
        let frame = self.parent_v1()?;
        if frame.array {
            let position = frame.count;
            frame.count += 1;
            Some(match frame.shape {
                ShapeV1::Root if position == DECISIONS_POSITION_V1 => ShapeV1::Decisions,
                ShapeV1::Decisions => ShapeV1::Decision,
                ShapeV1::Numbers(_) => ShapeV1::Scalar,
                _ => ShapeV1::Generic,
            })
        } else {
            Some(frame.member)
        }
    }

    fn charge_v1(&mut self, bytes: u64, decisions: bool) {
        self.total = self.total.saturating_add(bytes);
        if decisions {
            self.decisions = self.decisions.saturating_add(bytes);
        }
    }

    fn open_v1(&mut self, array: bool) {
        let value = self.value_v1();
        self.depth += 1;
        self.deepest = self.deepest.max(self.depth as u64);
        // Past the typed depth no frame is kept: nothing there is allocated.
        if let (Some(value), true) = (value, self.depth <= TYPED_DEPTH_V1) {
            self.stack[self.depth - 1] = FrameV1 {
                shape: container_shape_v1(value, array),
                array,
                count: 0,
                expect_key: !array,
                member: ShapeV1::Generic,
            };
        }
    }

    fn close_v1(&mut self) {
        if self.depth == 0 {
            return;
        }
        if self.depth <= TYPED_DEPTH_V1 {
            let frame = self.stack[self.depth - 1];
            match (frame.shape, frame.array) {
                (ShapeV1::Decisions, true) => {
                    let (bytes, transient) =
                        vector_bytes_v1(frame.count, size_of::<DecisionRecordV1>() as u64);
                    self.charge_v1(bytes, true);
                    self.transient = self.transient.max(transient);
                }
                (ShapeV1::Numbers(element), true) => {
                    let (bytes, transient) = vector_bytes_v1(frame.count, element);
                    self.charge_v1(bytes, true);
                    self.transient = self.transient.max(transient);
                }
                (ShapeV1::Generic, true) => {
                    self.charge_v1(frame.count.saturating_mul(GENERIC_ELEMENT_V1), false)
                }
                (ShapeV1::Generic, false) => self.charge_v1(
                    GENERIC_OBJECT_V1.saturating_add(frame.count.saturating_mul(GENERIC_MEMBER_V1)),
                    false,
                ),
                // The trajectory, a decision and a tensor are structs: their fields are inline.
                _ => {}
            }
        }
        self.depth -= 1;
    }

    fn string_v1(&mut self, raw: &[u8]) {
        let length = raw.len() as u64;
        self.longest = self.longest.max(length);
        let key = match self.parent_v1() {
            Some(frame) if !frame.array && frame.expect_key => {
                frame.expect_key = false;
                frame.count += 1;
                frame.member = member_shape_v1(frame.shape, raw);
                Some(frame.shape)
            }
            _ => None,
        };
        match key {
            // A struct's member name is matched in place; another key is an owned string.
            Some(ShapeV1::Generic) => {
                self.charge_v1(length.saturating_mul(GENERIC_STRING_FACTOR_V1), false)
            }
            Some(_) => {}
            None => match self.value_v1() {
                Some(ShapeV1::Text) => self.charge_v1(length, true),
                Some(ShapeV1::Generic | ShapeV1::Root) => {
                    self.charge_v1(length.saturating_mul(GENERIC_STRING_FACTOR_V1), false)
                }
                // A string where a number or a container belongs fails the parse at once.
                _ => {}
            },
        }
    }

    fn scalar_v1(&mut self, length: u64) {
        self.longest = self.longest.max(length);
        let _ = self.value_v1();
    }

    fn comma_v1(&mut self) {
        if let Some(frame) = self.parent_v1() {
            if !frame.array {
                frame.expect_key = true;
            }
        }
    }
}

/// Scans a JSON trajectory record (B2). It never fails: on bytes that are not JSON, serde fails
/// at the first byte that breaks the grammar, and the scan has sized everything before it.
pub(super) fn scan_json_v1(bytes: &[u8]) -> TypedScanV1 {
    let mut scan = ScanV1 {
        stack: [EMPTY_FRAME_V1; TYPED_DEPTH_V1],
        depth: 0,
        total: 0,
        decisions: 0,
        transient: 0,
        longest: 0,
        deepest: 0,
    };
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b' ' | b'\t' | b'\n' | b'\r' | b':' => at += 1,
            b',' => {
                scan.comma_v1();
                at += 1;
            }
            b'{' => {
                scan.open_v1(false);
                at += 1;
            }
            b'[' => {
                scan.open_v1(true);
                at += 1;
            }
            b'}' | b']' => {
                scan.close_v1();
                at += 1;
            }
            b'"' => {
                let start = at + 1;
                let mut end = start;
                while end < bytes.len() {
                    match bytes[end] {
                        b'\\' => end += 2,
                        b'"' => break,
                        _ => end += 1,
                    }
                }
                let end = end.min(bytes.len());
                scan.string_v1(&bytes[start..end]);
                at = end + 1;
            }
            _ => {
                let start = at;
                while at < bytes.len()
                    && !matches!(
                        bytes[at],
                        b' ' | b'\t'
                            | b'\n'
                            | b'\r'
                            | b','
                            | b':'
                            | b'{'
                            | b'}'
                            | b'['
                            | b']'
                            | b'"'
                    )
                {
                    at += 1;
                }
                scan.scalar_v1((at - start) as u64);
            }
        }
    }
    // A truncated record: its open containers hold what the parse built before it failed.
    while scan.depth > 0 {
        scan.close_v1();
    }
    let scratch = SCRATCH_FACTOR_V1 * (scan.longest.max(scan.deepest) + 64);
    TypedScanV1 {
        typed_bytes: scan
            .total
            .saturating_add(scan.transient)
            .saturating_add(scratch)
            .saturating_add(FIXED_BYTES_V1),
        decisions_bytes: scan.decisions,
        longest_token: scan.longest,
        depth: scan.deepest,
    }
}

/// A record's typed size and its bound: for a sealed record, its opened bytes (its decoded
/// length) come first, then the scan of them.
pub(super) fn typed_size_v1(record: &[u8], sealed: bool) -> u64 {
    let opened = if sealed { record.len() as u64 } else { 0 };
    scan_json_v1(record).typed_bytes.saturating_add(opened)
}

/// The typed parse of a record's canonical bytes within its typed bound (B2): a sealed record is
/// opened (its declared decoded length, at most `cap`), its JSON is scanned, and it is parsed
/// only if its typed size is at most `factor` times its decoded length. The pooled backend
/// decodes the batch's format, which in M1 is JSON.
pub(super) fn decode_within_bound_v1(
    canonical: &[u8],
    decoded_length: u64,
    cap: u64,
    factor: u64,
) -> Result<ExpandedTrajectoryV1, String> {
    let sealed = super::record_envelope_v1::is_sealed_v1(canonical);
    let record = super::record_envelope_v1::open_v1(canonical, cap)?;
    super::ensure(
        !super::trajectory_container_v1::is_container_v1(&record),
        "the pooled backend decodes JSON records only",
    )?;
    super::ensure(
        record.len() as u64 == decoded_length,
        "the decoded length differs from the record's",
    )?;
    let typed = typed_size_v1(&record, sealed);
    let limit = factor.saturating_mul(decoded_length);
    if typed > limit {
        return Err(format!(
            "a record above its typed bound: typed size {typed} bytes, more than {factor} times \
             its decoded length of {decoded_length} bytes"
        ));
    }
    serde_json::from_slice(&record).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::super::tests::replay_fixture;
    use super::super::{SearchPlayedRowV1, TensorBitsV1};
    use super::*;
    use crate::sideboard_play_policy_v1::FrozenPlayPolicyV1;
    use serde_json::Value;

    /// The heap a parsed trajectory's decisions hold: every vector's capacity and every sampler
    /// identity's.
    fn decisions_heap_v1(trajectory: &ExpandedTrajectoryV1) -> u64 {
        fn vector<T>(values: &Vec<T>) -> u64 {
            (values.capacity() * size_of::<T>()) as u64
        }
        let mut bytes = vector(&trajectory.decisions);
        for decision in &trajectory.decisions {
            let tensor = &decision.tensor;
            bytes += vector(&decision.logits)
                + vector(&tensor.state)
                + vector(&tensor.object_features)
                + vector(&tensor.object_card_ids)
                + vector(&tensor.object_groups)
                + vector(&tensor.object_node_ids)
                + vector(&tensor.edge_features)
                + vector(&tensor.edge_source_indices)
                + vector(&tensor.edge_target_indices)
                + vector(&tensor.action_features)
                + vector(&tensor.action_ref_features)
                + vector(&tensor.action_ref_card_ids)
                + vector(&tensor.action_ref_action_indices)
                + vector(&tensor.action_ref_node_indices)
                + vector(&tensor.pairing_node_indices);
            if let Some(identity) = &decision.sampler_identity {
                bytes += identity.capacity() as u64;
            }
        }
        bytes
    }

    fn fixture_v1() -> ExpandedTrajectoryV1 {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let (mut trajectory, _, _) = replay_fixture(&mut policy, None, 0, &[0, 1, 0, 1]);
        trajectory.decisions[0].tensor.pairing_node_indices = vec![0, 1, 2, 3];
        trajectory.decisions[0].sampler_identity = Some("wide-categorical-v1".into());
        trajectory
    }

    fn keys_v1(value: &Value) -> Vec<String> {
        value.as_object().unwrap().keys().cloned().collect()
    }

    /// The decisions' shapes name every member the types have, so none is sized as a header
    /// member, and the scan's element sizes are the types' own.
    #[test]
    fn the_decision_shapes_match_the_types() {
        let trajectory = fixture_v1();
        let value = serde_json::to_value(&trajectory).unwrap();
        let decision = &value["decisions"][0];
        let mut decision_keys = keys_v1(decision);
        decision_keys.sort();
        let mut known: Vec<String> = [
            "step",
            "physical_decision_id",
            "substep_index",
            "substep_count",
            "actor",
            "selected",
            "logits",
            "value",
            "tensor",
            "sampler_identity",
        ]
        .map(String::from)
        .to_vec();
        known.sort();
        assert_eq!(decision_keys, known);
        let mut tensor_keys = keys_v1(&decision["tensor"]);
        tensor_keys.sort();
        let mut shaped: Vec<String> = TENSOR_U32_KEYS_V1
            .iter()
            .chain(TENSOR_I64_KEYS_V1.iter())
            .map(|key| String::from_utf8(key.to_vec()).unwrap())
            .collect();
        shaped.sort();
        assert_eq!(tensor_keys, shaped);
        let tensor = &trajectory.decisions[0].tensor;
        let _: [&Vec<u32>; 5] = [
            &tensor.state,
            &tensor.object_features,
            &tensor.edge_features,
            &tensor.action_features,
            &tensor.action_ref_features,
        ];
        let _: [&Vec<i64>; 9] = [
            &tensor.object_card_ids,
            &tensor.object_groups,
            &tensor.object_node_ids,
            &tensor.edge_source_indices,
            &tensor.edge_target_indices,
            &tensor.action_ref_card_ids,
            &tensor.action_ref_action_indices,
            &tensor.action_ref_node_indices,
            &tensor.pairing_node_indices,
        ];
        let _ = TensorBitsV1::empty_v1();
    }

    /// The header types' sizes fit the per-token charges (design revision 14 §4.12's table):
    /// every sequence element, every box payload, the origin visitor's four maps' first nodes and
    /// serde's buffered value.
    #[test]
    fn header_types_fit_the_charges() {
        for (name, bytes) in [
            ("String", size_of::<String>()),
            ("u16", size_of::<u16>()),
            ("u32", size_of::<u32>()),
            ("SearchPlayedRowV1", size_of::<SearchPlayedRowV1>()),
            ("PinnedFileV1", size_of::<super::super::PinnedFileV1>()),
        ] {
            assert!(
                bytes as u64 <= HEADER_ELEMENT_BYTES_V1,
                "{name} ({bytes} bytes) exceeds the header element charge"
            );
        }
        for (name, bytes) in [
            (
                "SLearnerSourceV1",
                size_of::<super::super::s_learner_v1::SLearnerSourceV1>(),
            ),
            (
                "WLearnerSourceV1",
                size_of::<super::super::w_learner_v1::WLearnerSourceV1>(),
            ),
        ] {
            assert!(
                bytes as u64 <= GENERIC_OBJECT_V1 / 4,
                "{name} ({bytes} bytes) exceeds a box's share of the object charge"
            );
        }
        // A B-tree leaf holds eleven entries: PlayPolicyOriginV1's visitor keeps three maps and
        // a set of strings, whose first leaves are allocated together.
        let leaf = |entry: usize| (11 * entry + 16) as u64;
        let origin_maps = leaf(2 * size_of::<String>())
            + leaf(size_of::<String>() + size_of::<u64>())
            + leaf(size_of::<String>() + size_of::<usize>())
            + leaf(size_of::<String>());
        assert!(origin_maps <= GENERIC_OBJECT_V1, "{origin_maps}");
        // serde's buffered value (serde 1.0.228, `Content`), mirrored: its largest payloads
        // are a string and a vector.
        #[allow(dead_code)]
        enum ContentMirrorV1<'a> {
            Bool(bool),
            U64(u64),
            I64(i64),
            F64(f64),
            Char(char),
            String(String),
            Str(&'a str),
            ByteBuf(Vec<u8>),
            Bytes(&'a [u8]),
            None,
            Some(Box<ContentMirrorV1<'a>>),
            Unit,
            Newtype(Box<ContentMirrorV1<'a>>),
            Seq(Vec<ContentMirrorV1<'a>>),
            Map(Vec<(ContentMirrorV1<'a>, ContentMirrorV1<'a>)>),
        }
        assert!(size_of::<ContentMirrorV1<'static>>() as u64 <= CONTENT_BYTES_V1);
        // The zstd context a sealed record is opened with, before and after a decompression.
        let mut context = zstd::zstd_safe::DCtx::create();
        let fresh = context.sizeof() as u64;
        let frame = zstd::bulk::compress(&[7u8; 1 << 16], 1).unwrap();
        let mut opened = vec![0u8; 1 << 16];
        context.decompress(&mut opened[..], &frame).unwrap();
        let used = context.sizeof() as u64;
        assert!(
            fresh.max(used) <= FIXED_BYTES_V1 / 2,
            "the zstd context ({fresh} then {used} bytes) exceeds half the fixed charge"
        );
        // A buffered (key, value) pair, with its vector's growth room.
        const _: () = assert!(3 * 2 * CONTENT_BYTES_V1 <= GENERIC_MEMBER_V1);
    }

    /// A real record's decisions heap is within the scan's decisions share, and the whole parse
    /// is within the typed size, for the record as written and given as a sequence.
    #[test]
    fn a_real_record_is_within_its_scan() {
        let trajectory = fixture_v1();
        let json = serde_json::to_vec(&trajectory).unwrap();
        let scan = scan_json_v1(&json);
        let parsed: ExpandedTrajectoryV1 = serde_json::from_slice(&json).unwrap();
        let heap = decisions_heap_v1(&parsed);
        assert!(heap > 0);
        assert!(
            scan.decisions_bytes >= heap,
            "decisions share {} below their heap {heap}",
            scan.decisions_bytes
        );
        assert!(scan.typed_bytes >= scan.decisions_bytes + FIXED_BYTES_V1);
        eprintln!(
            "fixture record: {} bytes, typed size {} ({:.2}x), decisions heap {heap}",
            json.len(),
            scan.typed_bytes,
            scan.typed_bytes as f64 / json.len() as f64
        );
        // The members as a sequence, in declaration order through the decisions and the
        // terminal (the rest take their defaults): serde accepts it, and the decisions are still
        // sized as decisions, at their position.
        let t = &trajectory;
        let positional = serde_json::to_vec(&(
            &t.schema,
            &t.feature_contract_digest,
            &t.feature_encoding_digest,
            &t.card_db_hash,
            &t.source_import,
            &t.behavior_state_sha256,
            &t.seat_behaviors,
            &t.episode,
            &t.configuration_sha256,
            &t.decisions,
            &t.terminal,
        ))
        .unwrap();
        let reparsed: ExpandedTrajectoryV1 = serde_json::from_slice(&positional).unwrap();
        assert_eq!(reparsed.decisions, trajectory.decisions);
        let positional_scan = scan_json_v1(&positional);
        assert!(positional_scan.decisions_bytes >= decisions_heap_v1(&reparsed));
    }

    /// A truncated record is charged for what its parse built before it failed, and nesting
    /// past the typed depth is scanned in constant memory, with its depth kept for the scratch.
    #[test]
    fn truncated_and_deep_records_are_sized() {
        let json = serde_json::to_vec(&fixture_v1()).unwrap();
        let whole = scan_json_v1(&json);
        let cut = scan_json_v1(&json[..json.len() * 3 / 4]);
        assert!(cut.decisions_bytes > 0);
        assert!(cut.typed_bytes <= whole.typed_bytes + whole.typed_bytes / 4);
        let deep = format!(
            "{{\"schema\":{}{}}}",
            "[".repeat(10_000),
            "]".repeat(10_000)
        );
        let scan = scan_json_v1(deep.as_bytes());
        assert_eq!(scan.depth, 10_001);
        assert!(scan.typed_bytes >= SCRATCH_FACTOR_V1 * 10_001);
    }

    /// F's survey (revision 14 §4.12): archived records streamed in M1-0's member format
    /// (`E3M1<TAB>name<TAB>length<LF>` then the bytes) from `E3_TYPED_CORPUS`, each sealed
    /// record's typed size against its decoded length, and its parsed decisions' heap against the
    /// scan's share of them. One line per record goes to `E3_TYPED_OUT`, then a summary.
    #[test]
    #[ignore = "root-owned survey: archived records streamed from custody"]
    fn e3_typed_bound_survey_v1() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::sync::{mpsc, Arc, Mutex};
        let corpus = std::env::var("E3_TYPED_CORPUS").expect("E3_TYPED_CORPUS");
        let out_path = std::env::var("E3_TYPED_OUT").expect("E3_TYPED_OUT");
        let workers: usize = std::env::var("E3_TYPED_WORKERS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(3);
        let started = std::time::Instant::now();
        let (sender, receiver) = mpsc::sync_channel::<(String, Vec<u8>)>(workers * 2);
        let receiver = Arc::new(Mutex::new(receiver));
        let reader = std::thread::spawn(move || {
            let mut input = BufReader::with_capacity(1 << 20, std::fs::File::open(corpus).unwrap());
            let mut line = Vec::new();
            let mut members = 0u64;
            loop {
                line.clear();
                if input.read_until(b'\n', &mut line).unwrap() == 0 {
                    break;
                }
                let text = std::str::from_utf8(&line).unwrap().trim_end().to_string();
                let mut parts = text.split('\t');
                assert_eq!(parts.next(), Some("E3M1"), "member header: {text}");
                let name = parts.next().unwrap().to_string();
                let length: usize = parts.next().unwrap().parse().unwrap();
                let mut bytes = vec![0u8; length];
                input.read_exact(&mut bytes).unwrap();
                members += 1;
                // Trajectories only: the stream also carries each batch's collection.json.
                let base = name.rsplit('/').next().unwrap_or_default();
                if !(base.starts_with("episode-") && base.ends_with(".json")) {
                    continue;
                }
                if sender.send((name, bytes)).is_err() {
                    panic!("every survey worker has stopped");
                }
            }
            members
        });
        let lines = Arc::new(Mutex::new(Vec::<Value>::new()));
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                let receiver = Arc::clone(&receiver);
                let lines = Arc::clone(&lines);
                std::thread::spawn(move || loop {
                    let next = receiver.lock().unwrap().recv();
                    let Ok((name, bytes)) = next else {
                        return;
                    };
                    let sha256 = super::super::pooled_frames_v1::sha256_hex_v1(&bytes);
                    let sealed = super::super::record_envelope_v1::is_sealed_v1(&bytes);
                    let record =
                        super::super::record_envelope_v1::open_v1(&bytes, 1 << 31).unwrap();
                    let decoded = record.len() as u64;
                    let scan = scan_json_v1(&record);
                    let typed = typed_size_v1(&record, sealed);
                    let parsed: ExpandedTrajectoryV1 = serde_json::from_slice(&record).unwrap();
                    let heap = decisions_heap_v1(&parsed);
                    lines.lock().unwrap().push(serde_json::json!({
                        "name": name, "sha256": sha256, "sealed": sealed, "decoded": decoded,
                        "typed": typed, "ratio": typed as f64 / decoded as f64,
                        "decisions_share": scan.decisions_bytes, "decisions_heap": heap,
                        "longest_token": scan.longest_token, "depth": scan.depth,
                    }));
                })
            })
            .collect();
        // Only the workers hold the receiver now: if they all stop, the reader's send fails.
        drop(receiver);
        let members = reader.join().unwrap();
        for handle in handles {
            handle.join().unwrap();
        }
        let mut lines = Arc::try_unwrap(lines).unwrap().into_inner().unwrap();
        lines.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        let mut out = std::io::BufWriter::new(std::fs::File::create(&out_path).unwrap());
        for line in &lines {
            writeln!(out, "{line}").unwrap();
        }
        out.flush().unwrap();
        let mut distinct = std::collections::BTreeMap::new();
        for line in &lines {
            distinct.insert(line["sha256"].as_str().unwrap().to_string(), line.clone());
        }
        let records: Vec<&Value> = distinct.values().collect();
        let under: Vec<&&Value> = records
            .iter()
            .filter(|r| r["decisions_heap"].as_u64() > r["decisions_share"].as_u64())
            .collect();
        let mut by_ratio = records.clone();
        by_ratio.sort_by(|a, b| {
            b["ratio"]
                .as_f64()
                .partial_cmp(&a["ratio"].as_f64())
                .unwrap()
        });
        let mut by_size = records.clone();
        by_size.sort_by_key(|r| std::cmp::Reverse(r["decoded"].as_u64()));
        let ratios: Vec<f64> = by_ratio
            .iter()
            .map(|r| r["ratio"].as_f64().unwrap())
            .collect();
        let quantile = |q: f64| ratios[((ratios.len() as f64 - 1.0) * (1.0 - q)) as usize];
        let summary = serde_json::json!({
            "members": members, "distinct": records.len(),
            "decisions_heap_above_share": under.len(),
            "ratio_max": ratios.first(), "ratio_p999": quantile(0.999),
            "ratio_p99": quantile(0.99), "ratio_p50": quantile(0.5), "ratio_min": ratios.last(),
            "highest_ratios": by_ratio.iter().take(5).map(|r| serde_json::json!({
                "name": r["name"], "decoded": r["decoded"], "ratio": r["ratio"]})).collect::<Vec<_>>(),
            "largest_records": by_size.iter().take(5).map(|r| serde_json::json!({
                "name": r["name"], "decoded": r["decoded"], "ratio": r["ratio"]})).collect::<Vec<_>>(),
            "wall_s": started.elapsed().as_secs_f64(), "workers": workers,
        });
        println!("{}", serde_json::to_string_pretty(&summary).unwrap());
        assert!(
            under.is_empty(),
            "the scan's decisions share is below their heap"
        );
    }

    /// A sealed record's opened bytes count, and a record above F times its decoded length is
    /// refused before its parse; at or under it, it parses as before.
    #[test]
    fn the_bound_refuses_before_the_parse() {
        use super::super::record_envelope_v1::RecordEnvelopeV1;
        let trajectory = fixture_v1();
        let json = serde_json::to_vec(&trajectory).unwrap();
        let decoded = json.len() as u64;
        let sealed = RecordEnvelopeV1::Zstd1.seal_owned_v1(json.clone()).unwrap();
        let plain_size = typed_size_v1(&json, false);
        assert_eq!(typed_size_v1(&json, true), plain_size + decoded);
        let factor = (plain_size + decoded).div_ceil(decoded);
        let parsed = decode_within_bound_v1(&sealed, decoded, 1 << 30, factor).unwrap();
        assert_eq!(parsed, trajectory);
        let parsed = decode_within_bound_v1(&json, decoded, 1 << 30, factor).unwrap();
        assert_eq!(parsed, trajectory);
        let error = decode_within_bound_v1(&sealed, decoded, 1 << 30, factor - 1).unwrap_err();
        assert!(error.contains("above its typed bound"), "{error}");
        // Zeros in an index array: two bytes each in JSON, eight in the vector, sixteen with
        // its growth room.
        let mut inflated = trajectory.clone();
        inflated.decisions[0].tensor.object_card_ids = vec![0; 1_000_000];
        let bytes = serde_json::to_vec(&inflated).unwrap();
        let size = typed_size_v1(&bytes, false);
        assert!(
            size > 8 * bytes.len() as u64,
            "{size} for {} bytes",
            bytes.len()
        );
    }
}
