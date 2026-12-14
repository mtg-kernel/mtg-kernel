#![cfg(test)]

//! Byte-stream relay for exercising pooled transport faults and late delivery.

use super::pooled_frames_v1::{
    encode_frame_v1, read_frame_v1, sha256_hex_v1, write_frame_v1, FrameErrorV1, FrameHeaderV1,
    FrameV1,
};
use std::io::{self, Read, Write};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

/// One action to apply to an incoming frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RelayFaultV1 {
    /// Forward the frame unchanged.
    Pass,
    /// Omit the frame.
    Drop,
    /// Wait for the supplied duration before forwarding.
    Delay(Duration),
    /// Hold the frame until after its successor, or until the stream ends.
    Reorder,
    /// Forward two copies of the frame.
    Duplicate,
    /// Write all but the last byte of the frame, then stop.
    Truncate,
    /// Flip a bit in a nonempty RECORD body and update its payload digest.
    MutateRedigest,
}

/// Supplies one fault per incoming frame, in read order.
pub(crate) trait RelayPlanV1: Send {
    /// Selects the fault for a zero-based frame index and its original header.
    fn fault_v1(&mut self, index: u64, header: &FrameHeaderV1) -> RelayFaultV1;
}

impl<F> RelayPlanV1 for F
where
    F: FnMut(u64, &FrameHeaderV1) -> RelayFaultV1 + Send,
{
    /// Delegates fault selection to the supplied closure.
    fn fault_v1(&mut self, index: u64, header: &FrameHeaderV1) -> RelayFaultV1 {
        self(index, header)
    }
}

/// Seeded selection of reordering, duplication and delay faults.
pub(crate) struct SeededPlanV1 {
    /// Current SplitMix64 state, initialized from the seed.
    state: u64,
    /// Inclusive maximum delay, in milliseconds.
    max_delay_ms: u64,
    /// Number of per-mille outcomes assigned to reordering.
    reorder_per_mille: u32,
    /// Number of remaining per-mille outcomes assigned to duplication.
    duplicate_per_mille: u32,
}

impl SeededPlanV1 {
    /// Creates a repeatable plan. Reordering takes priority if the rates overlap.
    pub(crate) fn new_v1(
        seed: u64,
        max_delay_ms: u64,
        reorder_per_mille: u32,
        duplicate_per_mille: u32,
    ) -> Self {
        Self {
            state: seed,
            max_delay_ms,
            reorder_per_mille,
            duplicate_per_mille,
        }
    }

    /// Advances SplitMix64 and returns the mixed 64-bit output.
    fn next_v1(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }
}

impl RelayPlanV1 for SeededPlanV1 {
    /// Chooses reorder or duplicate by rate, then a delay for other outcomes.
    fn fault_v1(&mut self, _index: u64, _header: &FrameHeaderV1) -> RelayFaultV1 {
        let draw = (self.next_v1() % 1_000) as u32;
        if draw < self.reorder_per_mille {
            return RelayFaultV1::Reorder;
        }
        if draw - self.reorder_per_mille < self.duplicate_per_mille {
            return RelayFaultV1::Duplicate;
        }

        let draw = self.next_v1();
        let delay_ms = self.max_delay_ms.checked_add(1).map_or(draw, |n| draw % n);
        if delay_ms == 0 {
            RelayFaultV1::Pass
        } else {
            RelayFaultV1::Delay(Duration::from_millis(delay_ms))
        }
    }
}

/// Terminal outcome of a relay that encountered no I/O or framing error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RelayEndV1 {
    /// The source closed between frames.
    SourceClosed,
    /// The relay deliberately ended after forwarding a partial frame.
    Truncated,
}

/// Relays frames, recording the original of each one before applying its fault.
///
/// A run of reordered frames is delivered in reverse order after its successor.
/// At EOF, any such run is delivered in reverse order before returning.
pub(crate) fn relay_v1(
    from: &mut impl Read,
    to: &mut impl Write,
    plan: &mut dyn RelayPlanV1,
    recorded: &Mutex<Vec<FrameV1>>,
    body_limit: u64,
) -> Result<RelayEndV1, FrameErrorV1> {
    let mut index = 0;
    let mut held = Vec::new();
    while let Some(mut frame) = read_frame_v1(from, body_limit)? {
        recorded
            .lock()
            .map_err(|_| FrameErrorV1::Io(io::Error::other("recorded frames lock is poisoned")))?
            .push(frame.clone());
        let fault = plan.fault_v1(index, &frame.header);
        index += 1;

        match fault {
            RelayFaultV1::Pass => deliver_v1(to, &frame)?,
            RelayFaultV1::Drop => (),
            RelayFaultV1::Delay(duration) => {
                thread::sleep(duration);
                deliver_v1(to, &frame)?;
            }
            RelayFaultV1::Reorder => {
                held.push(frame);
                continue;
            }
            RelayFaultV1::Duplicate => {
                deliver_v1(to, &frame)?;
                deliver_v1(to, &frame)?;
            }
            RelayFaultV1::Truncate => {
                let bytes = encode_frame_v1(&frame.header, &frame.body)?;
                to.write_all(&bytes[..bytes.len() - 1])
                    .map_err(FrameErrorV1::Io)?;
                to.flush().map_err(FrameErrorV1::Io)?;
                return Ok(RelayEndV1::Truncated);
            }
            RelayFaultV1::MutateRedigest => {
                if let (FrameHeaderV1::Record { identity, .. }, Some(byte)) =
                    (&mut frame.header, frame.body.first_mut())
                {
                    *byte ^= 1;
                    identity.payload_sha256 = sha256_hex_v1(&frame.body);
                }
                deliver_v1(to, &frame)?;
            }
        }

        while let Some(frame) = held.pop() {
            deliver_v1(to, &frame)?;
        }
    }

    while let Some(frame) = held.pop() {
        deliver_v1(to, &frame)?;
    }
    Ok(RelayEndV1::SourceClosed)
}

/// Forwards one frame, including a recorded copy supplied for late delivery.
pub(crate) fn deliver_v1(to: &mut impl Write, frame: &FrameV1) -> Result<(), FrameErrorV1> {
    write_frame_v1(to, &frame.header, &frame.body)?;
    to.flush().map_err(FrameErrorV1::Io)
}

/// In-memory relay fault tests.
mod tests {
    use super::super::pooled_frames_v1::{
        encode_frame_v1, payload_digest_matches_v1, read_frame_v1, sha256_hex_v1, FrameErrorV1,
        FrameHeaderV1, FrameV1, PayloadKindV1, RecordIdentityV1,
    };
    use super::{deliver_v1, relay_v1, RelayEndV1, RelayFaultV1, RelayPlanV1, SeededPlanV1};
    use std::io::Cursor;
    use std::sync::Mutex;

    /// Body limit for the small in-memory fixtures.
    const BODY_LIMIT_V1: u64 = 64;

    /// Creates a sequence containing both control frames and record data.
    fn sample_v1() -> [FrameV1; 3] {
        let body = br#"{"game":1}"#.to_vec();
        let identity = RecordIdentityV1 {
            lineage: "lineage".into(),
            epoch: "epoch".into(),
            batch: 1,
            slot: 2,
            generation: 3,
            attempt: 0,
            behavior_sha256: "policy".into(),
            schema: "sealed-record/v1".into(),
            payload_sha256: sha256_hex_v1(&body),
            ledger_sha256: "ledger".into(),
            actor_build: "actor".into(),
            payload_kind: PayloadKindV1::SealedJson,
            wire_length: body.len() as u64,
            decoded_length: body.len() as u64,
        };
        [
            FrameV1 {
                header: FrameHeaderV1::Gap { batch: 1, slot: 2 },
                body: Vec::new(),
            },
            FrameV1 {
                header: FrameHeaderV1::Record {
                    identity,
                    ledger: Vec::new(),
                    transmission: 0,
                },
                body,
            },
            FrameV1 {
                header: FrameHeaderV1::Bye {},
                body: Vec::new(),
            },
        ]
    }

    /// Runs the relay with an indexed fault list and captures both outputs.
    fn run_v1(frames: &[FrameV1], faults: &[RelayFaultV1]) -> (RelayEndV1, Vec<u8>, Vec<FrameV1>) {
        let mut from = Vec::new();
        for frame in frames {
            deliver_v1(&mut from, frame).unwrap();
        }
        let mut to = Vec::new();
        let recorded = Mutex::new(Vec::new());
        let mut plan = |index: u64, _header: &FrameHeaderV1| {
            faults
                .get(index as usize)
                .copied()
                .unwrap_or(RelayFaultV1::Pass)
        };
        let end = relay_v1(
            &mut Cursor::new(from),
            &mut to,
            &mut plan,
            &recorded,
            BODY_LIMIT_V1,
        )
        .unwrap();
        (end, to, recorded.into_inner().unwrap())
    }

    /// Decodes a complete relay output.
    fn read_all_v1(bytes: Vec<u8>) -> Vec<FrameV1> {
        let mut cursor = Cursor::new(bytes);
        let mut frames = Vec::new();
        while let Some(frame) = read_frame_v1(&mut cursor, BODY_LIMIT_V1).unwrap() {
            frames.push(frame);
        }
        frames
    }

    /// Preserves a mixed stream through clean EOF.
    #[test]
    fn pass_through_v1() {
        let frames = sample_v1();
        let (end, bytes, recorded) = run_v1(&frames, &[]);
        assert_eq!(end, RelayEndV1::SourceClosed);
        assert_eq!(read_all_v1(bytes), frames.to_vec());
        assert_eq!(recorded, frames.to_vec());
    }

    /// Removes one selected frame and still records a copy for late delivery.
    #[test]
    fn drop_and_deliver_v1() {
        let frames = sample_v1();
        let (end, mut bytes, recorded) = run_v1(&frames, &[RelayFaultV1::Pass, RelayFaultV1::Drop]);
        assert_eq!(end, RelayEndV1::SourceClosed);
        assert_eq!(
            read_all_v1(bytes.clone()),
            [frames[0].clone(), frames[2].clone()]
        );
        assert_eq!(recorded, frames.to_vec());
        deliver_v1(&mut bytes, &recorded[1]).unwrap();
        assert_eq!(
            read_all_v1(bytes),
            [frames[0].clone(), frames[2].clone(), frames[1].clone()]
        );
    }

    /// Forwards two copies of the selected frame and records one original.
    #[test]
    fn duplicate_v1() {
        let frames = sample_v1();
        let (_, bytes, recorded) = run_v1(&frames, &[RelayFaultV1::Duplicate]);
        let mut expected = frames.to_vec();
        expected.insert(0, frames[0].clone());
        assert_eq!(read_all_v1(bytes), expected);
        assert_eq!(recorded, frames.to_vec());
    }

    /// Swaps adjacent frames and forwards a final held frame at EOF.
    #[test]
    fn reorder_v1() {
        let frames = sample_v1();
        let (_, bytes, _) = run_v1(
            &frames,
            &[
                RelayFaultV1::Reorder,
                RelayFaultV1::Pass,
                RelayFaultV1::Reorder,
            ],
        );
        assert_eq!(
            read_all_v1(bytes),
            [frames[1].clone(), frames[0].clone(), frames[2].clone()]
        );
    }

    /// Reports a partial frame downstream with or without a body.
    #[test]
    fn truncate_v1() {
        let frames = sample_v1();
        for index in [0, 1] {
            let frame = &frames[index];
            let expected = encode_frame_v1(&frame.header, &frame.body).unwrap().len() as u64;
            let (end, bytes, recorded) = run_v1(&frames[index..], &[RelayFaultV1::Truncate]);
            assert_eq!(end, RelayEndV1::Truncated);
            assert_eq!(recorded.as_slice(), std::slice::from_ref(frame));
            assert!(matches!(
                read_frame_v1(&mut Cursor::new(bytes), BODY_LIMIT_V1),
                Err(FrameErrorV1::Partial { received, expected: total })
                    if received == expected - 1 && total == expected
            ));
        }
    }

    /// Updates the digest of the changed body while preserving the recorded copy.
    #[test]
    fn mutate_redigest_v1() {
        let frames = sample_v1();
        let (_, bytes, recorded) = run_v1(&frames, &[RelayFaultV1::MutateRedigest; 3]);
        let mut delivered = read_all_v1(bytes);
        assert_eq!(delivered.len(), frames.len());
        assert_eq!(delivered[0], frames[0]);
        assert_eq!(delivered[2], frames[2]);
        assert_eq!(recorded, frames.to_vec());
        assert_ne!(delivered[1].body, frames[1].body);

        let changed = &mut delivered[1];
        let FrameHeaderV1::Record { identity, .. } = &mut changed.header else {
            panic!("expected a RECORD header");
        };
        assert!(payload_digest_matches_v1(identity, &changed.body));
        identity.payload_sha256 = sha256_hex_v1(&frames[1].body);
        assert_eq!(changed.header, frames[1].header);
    }

    /// Reproduces the same fault sequence for an identical seed and rates.
    #[test]
    fn seeded_plan_v1() {
        let mut a = SeededPlanV1::new_v1(42, 10, 250, 250);
        let mut b = SeededPlanV1::new_v1(42, 10, 250, 250);
        let header = FrameHeaderV1::Bye {};
        let mut faults = Vec::new();
        for index in 0..64 {
            let fault = a.fault_v1(index, &header);
            assert_eq!(fault, b.fault_v1(index, &header));
            faults.push(fault);
        }
        assert!(faults.contains(&RelayFaultV1::Reorder));
        assert!(faults.contains(&RelayFaultV1::Duplicate));
        assert!(faults
            .iter()
            .any(|fault| matches!(fault, RelayFaultV1::Delay(_))));
    }
}
