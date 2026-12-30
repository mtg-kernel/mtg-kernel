//! Encoder-checked uniform selection (Cube M2: the T9 `bytes-v1` sample and
//! the T13 uniform arm; signed M3 draft 3, M3.1 Gate 1 item 6 and M3.3).
//!
//! The uniform chairs choose a legal action uniformly at random, but only
//! after the selected FlatV9 encoder and tensor checks have run for that very
//! decision. This is a mode of the trainer's own policy
//! (`FrozenPlayPolicyV1`), not a second engine: each decision is encoded,
//! tensorized and scored exactly as a learner decision of the same policy
//! (so a trajectory row keeps the same tensor, logits, value and
//! serialization), and only the draw differs.
//!
//! Draw: exactly one `next_u64` of the acting seat's continuing SplitMix64
//! stream, as for every collection sampler, through the unclamped softmax
//! sampler (`unclamped_softmax_sampler_v1`) over `n` zero logits. Every
//! weight is then exactly 1 and every prefix sum an exact integer, so the
//! selection is `floor(u * n)` with `u = (x >> 11) * 2**-53`.
//!
//! The check and the selection are paired: a successful check records the
//! decision's `(seat, width)`, the selection must consume exactly that
//! record, so an unchecked selection, a selection of another seat or width,
//! or a check that is never selected fails closed. Counts are kept by
//! physical seat ("chair") and start at zero with each game's sampling
//! streams.

use serde::{Deserialize, Serialize};

use crate::unclamped_softmax_sampler_v1::UnclampedSoftmaxScratchV1;

/// The selector identity a trajectory records as its learner sampler and
/// every row as its sampler identity.
pub const ENCODER_CHECKED_UNIFORM_SELECTOR_VERSION_V1: &str =
    "flat-v9-encoder-checked-uniform-u53-v1";

/// Checked and selected decisions of one game (or a sum of games), by chair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UniformSelectionCountsV1 {
    pub checked: [u64; 2],
    pub selected: [u64; 2],
}

impl UniformSelectionCountsV1 {
    /// Adds `other`, refusing overflow.
    pub fn checked_add_v1(&self, other: &Self) -> Result<Self, String> {
        let add = |a: [u64; 2], b: [u64; 2]| -> Result<[u64; 2], String> {
            Ok([
                a[0].checked_add(b[0]).ok_or("uniform count overflow")?,
                a[1].checked_add(b[1]).ok_or("uniform count overflow")?,
            ])
        };
        Ok(Self {
            checked: add(self.checked, other.checked)?,
            selected: add(self.selected, other.selected)?,
        })
    }

    /// Every selection was checked: `checked == selected` in both chairs.
    pub fn every_selection_checked_v1(&self) -> bool {
        self.checked == self.selected
    }

    /// The T13 receipt condition: `checked == selected > 0` in both chairs.
    pub fn covers_both_chairs_v1(&self) -> bool {
        self.every_selection_checked_v1() && self.selected.iter().all(|&count| count > 0)
    }

    /// `selected` equals the stored rows by acting seat: every recorded row
    /// is a selection of this game, and every selection was recorded.
    pub fn matches_rows_v1(&self, actors: impl IntoIterator<Item = u8>) -> Result<(), String> {
        let mut rows = [0u64; 2];
        for actor in actors {
            let slot = rows
                .get_mut(usize::from(actor))
                .ok_or("uniform row actor is not a seat")?;
            *slot = slot.checked_add(1).ok_or("uniform row count overflow")?;
        }
        ensure_v1(
            self.every_selection_checked_v1() && rows == self.selected,
            &format!(
                "uniform selections differ from the stored rows: checked {:?}, selected {:?}, rows {rows:?}",
                self.checked, self.selected
            ),
        )
    }
}

/// Per-policy selector state: the pending check and the game's counts.
#[derive(Clone, Debug, Default)]
pub(crate) struct EncoderCheckedUniformV1 {
    pending: Option<(u8, u32)>,
    counts: UniformSelectionCountsV1,
    zeros: Vec<f32>,
    scratch: UnclampedSoftmaxScratchV1,
}

impl EncoderCheckedUniformV1 {
    /// The same mode with no pending check and zero counts (a new game or a
    /// collection fork).
    pub(crate) fn fresh_like_v1(&self) -> Self {
        Self::default()
    }

    /// Records that `seat`'s decision of `width` legal actions passed the
    /// encoder and tensor checks. Refuses a second check before the first
    /// was selected.
    pub(crate) fn record_check_v1(&mut self, seat: u8, width: u32) -> Result<(), String> {
        ensure_v1(seat < 2 && width > 0, "invalid uniform check")?;
        ensure_v1(
            self.pending.is_none(),
            "a checked uniform decision was never selected",
        )?;
        let slot = &mut self.counts.checked[usize::from(seat)];
        *slot = slot.checked_add(1).ok_or("uniform count overflow")?;
        self.pending = Some((seat, width));
        Ok(())
    }

    /// Draws `seat`'s uniform action over `width` legal actions from the
    /// seat-stream output `draw`, consuming that decision's check.
    pub(crate) fn select_v1(&mut self, seat: u8, width: u32, draw: u64) -> Result<u32, String> {
        let pending = self.pending.take();
        ensure_v1(
            pending == Some((seat, width)),
            &format!("unchecked uniform selection: seat {seat} width {width}, check {pending:?}"),
        )?;
        let selected = uniform_index_v1(&mut self.scratch, &mut self.zeros, width as usize, draw)?;
        let slot = &mut self.counts.selected[usize::from(seat)];
        *slot = slot.checked_add(1).ok_or("uniform count overflow")?;
        u32::try_from(selected).map_err(|error| error.to_string())
    }

    /// The game's counts; refused while a check awaits its selection.
    pub(crate) fn counts_v1(&self) -> Result<UniformSelectionCountsV1, String> {
        ensure_v1(
            self.pending.is_none(),
            "a checked uniform decision is still unselected",
        )?;
        Ok(self.counts)
    }
}

/// The uniform index of a width-`width` menu for the seat-stream output
/// `draw`: the unclamped softmax sampler over `width` zero logits. Shared by
/// collection and trajectory replay.
pub(crate) fn uniform_index_v1(
    scratch: &mut UnclampedSoftmaxScratchV1,
    zeros: &mut Vec<f32>,
    width: usize,
    draw: u64,
) -> Result<usize, String> {
    zeros.clear();
    zeros.resize(width, 0.0);
    scratch
        .sample(zeros, draw)
        .map_err(|error| format!("uniform selection: {error}"))
}

fn ensure_v1(condition: bool, message: &str) -> Result<(), String> {
    if condition {
        Ok(())
    } else {
        Err(message.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::SplitMix64;
    use crate::unclamped_softmax_sampler_v1::unclamped_softmax_unit_v1;

    /// The selection is exactly `floor(u * n)` on the u53 grid, and equals
    /// the unclamped sampler over zero logits.
    #[test]
    fn uniform_index_is_floor_u_times_width() {
        let mut stream = SplitMix64::seed(0x0009_0013);
        let mut scratch = UnclampedSoftmaxScratchV1::default();
        let mut zeros = Vec::new();
        let mut counts = [0u64; 7];
        for _ in 0..20_000 {
            let draw = stream.next_u64();
            for width in 1..=7usize {
                let index = uniform_index_v1(&mut scratch, &mut zeros, width, draw).unwrap();
                let expected = (unclamped_softmax_unit_v1(draw) * width as f64).floor() as usize;
                assert_eq!(index, expected);
                let reference = UnclampedSoftmaxScratchV1::default()
                    .sample(&vec![0.0; width], draw)
                    .unwrap();
                assert_eq!(index, reference);
                if width == 7 {
                    counts[index] += 1;
                }
            }
        }
        // Every index of a width-7 menu is drawn near 1/7 of the time.
        for count in counts {
            assert!((2_600..=3_100).contains(&count), "{counts:?}");
        }
        // The grid's ends: u = 0 selects 0, the largest u selects n - 1.
        for width in [1usize, 2, 3, 1000, 65_536] {
            assert_eq!(
                uniform_index_v1(&mut scratch, &mut zeros, width, 0).unwrap(),
                0
            );
            assert_eq!(
                uniform_index_v1(&mut scratch, &mut zeros, width, u64::MAX).unwrap(),
                width - 1
            );
        }
        assert!(uniform_index_v1(&mut scratch, &mut zeros, 0, 1).is_err());
        assert!(uniform_index_v1(&mut scratch, &mut zeros, 65_537, 1).is_err());
    }

    /// Check and selection pair up per decision; anything else fails closed
    /// and changes no selection count.
    #[test]
    fn every_selection_consumes_its_own_check() {
        let mut selector = EncoderCheckedUniformV1::default();
        // An unchecked selection is refused.
        let error = selector.select_v1(0, 3, 7).unwrap_err();
        assert!(error.contains("unchecked uniform selection"), "{error}");
        assert_eq!(selector.counts_v1().unwrap(), Default::default());
        // A forced row (width 1) is checked and selected like any other.
        selector.record_check_v1(0, 1).unwrap();
        assert!(selector.counts_v1().is_err(), "pending check");
        assert_eq!(selector.select_v1(0, 1, u64::MAX).unwrap(), 0);
        selector.record_check_v1(1, 4).unwrap();
        // A second check before the selection is refused.
        assert!(selector.record_check_v1(1, 4).is_err());
        assert_eq!(selector.select_v1(1, 4, u64::MAX).unwrap(), 3);
        // A selection of another seat or width than the check is refused,
        // and consumes the check.
        selector.record_check_v1(0, 5).unwrap();
        assert!(selector.select_v1(1, 5, 0).is_err());
        assert!(selector.select_v1(0, 5, 0).is_err());
        selector.record_check_v1(0, 5).unwrap();
        assert!(selector.select_v1(0, 4, 0).is_err());
        let counts = selector.counts_v1().unwrap();
        assert_eq!(
            counts,
            UniformSelectionCountsV1 {
                checked: [3, 1],
                selected: [1, 1],
            }
        );
        assert!(!counts.every_selection_checked_v1());
        assert!(counts.matches_rows_v1([0, 1]).is_err());
        // Invalid checks.
        assert!(selector.record_check_v1(2, 1).is_err());
        assert!(selector.record_check_v1(0, 0).is_err());
        // A fresh game starts empty.
        assert_eq!(
            selector.fresh_like_v1().counts_v1().unwrap(),
            Default::default()
        );
    }

    #[test]
    fn counts_sum_and_cover_both_chairs() {
        let one = UniformSelectionCountsV1 {
            checked: [2, 0],
            selected: [2, 0],
        };
        assert!(one.every_selection_checked_v1());
        assert!(!one.covers_both_chairs_v1());
        one.matches_rows_v1([0, 0]).unwrap();
        assert!(one.matches_rows_v1([0, 1]).is_err());
        assert!(one.matches_rows_v1([0, 0, 0]).is_err());
        assert!(one.matches_rows_v1([0, 2]).is_err());
        let two = one
            .checked_add_v1(&UniformSelectionCountsV1 {
                checked: [0, 3],
                selected: [0, 3],
            })
            .unwrap();
        assert_eq!(two.selected, [2, 3]);
        assert!(two.covers_both_chairs_v1());
        let full = UniformSelectionCountsV1 {
            checked: [u64::MAX, 0],
            selected: [u64::MAX, 0],
        };
        assert!(full.checked_add_v1(&one).is_err());
        let value = serde_json::to_value(two).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"checked": [2, 3], "selected": [2, 3]})
        );
        let mut extra = value;
        extra["unchecked"] = serde_json::json!(0);
        assert!(serde_json::from_value::<UniformSelectionCountsV1>(extra).is_err());
    }
}
