//! Rules 104.4b and 731.4: a game that enters a loop of mandatory actions no
//! player can break is a draw (issue #957).
//!
//! The policy surface (`HarnessSurfaceV2`) watches consecutive engine
//! positions where the only legal response is a pass or an empty combat
//! declaration. It carries the watch across surfaced pass-only windows in
//! every priority mode. A real option resets the watch even when the
//! surface would suppress that option.
//!
//! The game state must repeat, except for three records that change on every
//! repetition without changing the game. Surface bookkeeping controls how a
//! forced response is delivered and does not affect its engine successor.
//!
//! - the priority-round counter;
//! - stack-item incarnation ids, which are compared by age relative to the
//!   allocator (`StackItemIdAgeHashV1`), with the allocator itself left out;
//! - the event history: the events committed during the watched calls are
//!   kept as the set of distinct events (by age-relative hash). A loop adds
//!   the same events again; a new kind of event, or any event that differs,
//!   is a change. Events committed before watching began are common to every
//!   compared position. This assumes no rule acts on how many times an
//!   identical event has already repeated: per-turn trigger uses are state
//!   and are compared, and counting text such as "the Nth card you draw"
//!   moves a library, so its positions differ.
//!
//! Everything else is compared as it is: life totals, counters, objects and
//! their zone-change counts, tokens, the stack's contents, pending triggers,
//! turn-scoped trigger uses, randomness. A sequence that changes any of them
//! between repetitions, such as a mandatory life drain that ends the game, is
//! never adjudicated. Positions are compared by two independent 64-bit
//! hashes of that canonical form.
//!
//! The census watchdog, the session caps
//! (`max_physical_decisions`, `max_policy_steps`, the optional
//! `max_stack_objects`) and any deterministic step bound are unchanged: a
//! loop whose stack grows still meets the stack cap, since its positions
//! differ.
//!
//! **Cost.** Nothing is hashed for the first
//! [`UNCHECKED_FORCED_TRANSITIONS_V1`] consecutive forced positions, which
//! ordinary games never reach, so their play, bytes and timing are unchanged.
//! After that, Brent's cycle search hashes one position per transition and
//! finds a loop of period `p` within a few multiples of `p` more transitions.
//!
//! **The draw.** The surface records [`MandatoryLoopDrawV1`] on the state
//! (`GameState::mandatory_loop_draw_v1`) and returns
//! `Decision::GameOver { winner: None }`. The engine reports that terminal
//! for the state from then on, so every session reports a natural draw.

use crate::event::CommittedEvent;
use crate::event_history_v1::EventHistoryV1;
use crate::ids::StackItemIdAgeHashV1;
use crate::state::GameState;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

/// Consecutive forced positions before hashing begins.
/// A performance gate only: no game ends here, and a loop is still found,
/// just after this many transitions.
pub const UNCHECKED_FORCED_TRANSITIONS_V1: u32 = 1024;

/// The terminal record of a mandatory-loop draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MandatoryLoopDrawV1 {
    /// Forced transitions in one repetition of the loop.
    pub period: u32,
}

/// Two independent 64-bit lanes: FNV-1a and SipHash-1-3 with fixed keys.
/// In-process only; never written to an artifact.
struct TwoLaneHasherV1 {
    fnv: u64,
    sip: std::hash::DefaultHasher,
}

impl TwoLaneHasherV1 {
    fn new() -> Self {
        Self {
            fnv: 0xcbf2_9ce4_8422_2325,
            sip: std::hash::DefaultHasher::new(),
        }
    }

    fn finish_pair(&self) -> (u64, u64) {
        (self.fnv, self.sip.finish())
    }
}

impl Hasher for TwoLaneHasherV1 {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.fnv ^= u64::from(byte);
            self.fnv = self.fnv.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.sip.write(bytes);
    }

    fn finish(&self) -> u64 {
        self.fnv
    }
}

/// The distinct events committed since watching began.
#[derive(Clone)]
struct EventTrackV1 {
    /// The history as last scanned: later histories must extend it.
    scanned: EventHistoryV1,
    distinct: HashSet<(u64, u64)>,
}

impl EventTrackV1 {
    fn new(history: &EventHistoryV1) -> Self {
        Self {
            scanned: history.clone(),
            distinct: HashSet::new(),
        }
    }

    /// Adds the events committed since the last scan. False when the history
    /// no longer extends the scanned one (it was cut or rewritten).
    fn scan(&mut self, history: &EventHistoryV1, stack_item_base: u64) -> bool {
        let scanned = self.scanned.len();
        if history.len() < scanned || history.common_prefix_len_v2(&self.scanned) != scanned {
            return false;
        }
        if history.len() > scanned {
            let _ages = StackItemIdAgeHashV1::begin(stack_item_base);
            for event in &history.range_v2(scanned..) {
                self.distinct.insert(event_hash(event));
            }
        }
        self.scanned = history.clone();
        true
    }
}

fn event_hash(event: &CommittedEvent) -> (u64, u64) {
    let mut hasher = TwoLaneHasherV1::new();
    event.hash(&mut hasher);
    hasher.finish_pair()
}

/// Watches consecutive positions with forced responses (module doc).
#[derive(Clone, Default)]
pub(crate) struct ForcedLoopDetectorV1 {
    observed: u32,
    events: Option<EventTrackV1>,
    saved: Option<(u64, u64)>,
    power: u32,
    since_saved: u32,
}

impl ForcedLoopDetectorV1 {
    /// Called once at each position with a forced response.
    /// Returns the draw when this position repeats an earlier one.
    pub(crate) fn observe(&mut self, state: &mut GameState) -> Option<MandatoryLoopDrawV1> {
        self.observed = self.observed.saturating_add(1);
        if self.observed <= UNCHECKED_FORCED_TRANSITIONS_V1 {
            return None;
        }
        let stack_item_base = state.engine.next_stack_item_id;
        let tracked = match self.events.as_mut() {
            Some(track) => track.scan(&state.engine.event_history, stack_item_base),
            None => false,
        };
        if !tracked {
            // First watched position, or the history was rewritten: start the
            // search again from here.
            self.events = Some(EventTrackV1::new(&state.engine.event_history));
            self.saved = None;
        }
        let distinct_events = self.events.as_ref().map_or(0, |track| track.distinct.len());
        let position = position_hash(state, distinct_events);
        match self.saved {
            None => {
                self.saved = Some(position);
                self.power = 1;
                self.since_saved = 0;
                None
            }
            Some(saved) => {
                self.since_saved += 1;
                if saved == position {
                    return Some(MandatoryLoopDrawV1 {
                        period: self.since_saved,
                    });
                }
                if self.since_saved == self.power {
                    self.saved = Some(position);
                    self.power = self.power.saturating_mul(2);
                    self.since_saved = 0;
                }
                None
            }
        }
    }
}

/// The canonical position (module doc), hashed in two lanes. The state is
/// restored exactly before returning.
fn position_hash(state: &mut GameState, distinct_events: usize) -> (u64, u64) {
    let round = state.engine.priority_round;
    let stack_item_base = state.engine.next_stack_item_id;
    let history = std::mem::take(&mut state.engine.event_history);
    state.engine.priority_round = 0;
    state.engine.next_stack_item_id = 0;
    let mut hasher = TwoLaneHasherV1::new();
    {
        let _ages = StackItemIdAgeHashV1::begin(stack_item_base);
        state.hash(&mut hasher);
    }
    distinct_events.hash(&mut hasher);
    state.engine.event_history = history;
    state.engine.priority_round = round;
    state.engine.next_stack_item_id = stack_item_base;
    hasher.finish_pair()
}

#[cfg(test)]
mod tests;
