//! Private ownership for genuine combat captures and paid Drake activations.
//! Whole enclosing operations are replayed, including all prior family history.
use super::SourceCounterKindV1;
#[allow(unused_imports)] // Some deferring sites are feature-gated.
use crate::step_bound_v1::DeferCrossingV1 as _;
use crate::{
    card_def::{CostComponent, TargetSpec, CARD_DEFS},
    effect::{EffectOp, ExecCtx},
    engine::PendingActivation,
    event::{CommittedEvent, ProposedEvent},
    ids::{ObjectId, PlayerId, StackItemId},
    state::{AbilitySourceContractV4, GameState, StackItem, StackItemKind, StackStateV4, Zone},
    trigger::PendingTrigger,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    hash::{Hash, Hasher},
    sync::{Arc, Mutex, Weak},
};

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
use std::collections::BTreeMap;

mod world_serde_v1;
pub(crate) use world_serde_v1::serialize_history;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerV1 {
    pub issued: u64,
}
impl LedgerV1 {
    pub fn is_empty(&self) -> bool {
        self.issued == 0
    }
}
impl Hash for LedgerV1 {
    fn hash<H: Hasher>(&self, h: &mut H) {
        if self.issued != 0 {
            b"drake-custody/v1".hash(h);
            self.issued.hash(h);
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordV1 {
    pub index: u64,
    #[serde(serialize_with = "world_serde_v1::serialize_full_journal")]
    pub value: JournalV1,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RemovalV1 {
    Resolving,
    Countered,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
// Historical native records retain their original by-value source contracts.
#[allow(clippy::large_enum_variant)]
pub enum JournalV1 {
    CombatInput {
        world: Arc<GameState>,
        proposals: Vec<ProposedEvent>,
    },
    CombatFinished {
        input: u64,
    },
    Captured {
        input: u64,
        damage: u64,
        marker: u64,
        source: AbilitySourceContractV4,
        player: PlayerId,
        amount: i32,
    },
    Collected {
        capture: u64,
        pending: Box<PendingTrigger>,
    },
    Published {
        capture: u64,
        item: Box<StackItem>,
    },
    Debit {
        source: AbilitySourceContractV4,
        kind: SourceCounterKindV1,
        count: u16,
        before: i32,
        after: i32,
    },
    Paid {
        debit: u64,
        original: Arc<GameState>,
        pending: Box<PendingActivation>,
        item: Box<StackItem>,
    },
    Removed {
        publication: u64,
        item: Box<StackItem>,
        kind: RemovalV1,
        original: Arc<GameState>,
    },
    Completed {
        removed: u64,
        output: Arc<GameState>,
    },
    Enclosing {
        start: u64,
        original: Arc<GameState>,
        operation: crate::linked_aura_operation_v1::OperationV1,
        answers: Vec<crate::linked_aura_operation_v1::GeneralAnswerV36>,
        used_banner: bool,
        output: Arc<GameState>,
    },
}
thread_local! { static VERIFYING: Cell<bool> = const { Cell::new(false) }; }

// Process-local memoization of one pure enclosing replay predicate, never of
// validate(). This predicate memo retains keys only; the separate prefix cache
// below retains typed event data. Neither provides executable authority or can
// be restored or serialized by callers. Misses run the original predicate.
// Every validation looks up each enclosing row of the history in order, so the
// memo is least recently used: a key that each validation hits stays, and only
// keys a later validation stopped using are dropped. (A first-in first-out
// memo smaller than a game's rows missed a growing run of them each time.)
const REPLAY_MEMO_LIMIT: usize = 1 << 15;
type ReplayKey = [u8; 32];
#[derive(Default)]
struct ReplayMemo {
    used: HashMap<ReplayKey, u64>,
    clock: u64,
}
thread_local! {
    static REPLAY_MEMO: RefCell<ReplayMemo> = RefCell::new(ReplayMemo::default());
}

// Across requests, retain data only for a round-trip-eligible typed prefix.
// Exact typed equality is established before reusing SHA states or keys;
// immutable shared subtrees prove their entire prefix without rewalking it.
// Retained events may contain saved worlds, but provide no executable
// authority and never replace custody/world/replay validation.
// Limits bound event count and canonical JSON volume, not resident heap bytes:
// typed allocations, spare capacity, and SHA bookkeeping have different sizes.
// A retained row shares its saved worlds with the history (they are behind
// `Arc`), so its JSON volume is far larger than what it holds. Each enclosing
// row writes two whole worlds (about 170 KB of JSON per row by decision 1,400
// of a random game), and every row past the prefix is serialized and parsed
// again on each validation, so the budget holds about 12,000 such rows.
pub(super) const REPLAY_PREFIX_EVENTS: usize = 1 << 16;
pub(super) const REPLAY_PREFIX_CANONICAL_BYTES: usize = 1 << 31;
struct ReplayPrefixRow {
    cumulative_bytes: usize,
    after: Sha256,
}

/// Keys are generated in increasing event order. Persistent ordered storage
/// makes observation-frame clones and a growing prefix independent of the
/// number of earlier enclosing operations.
#[derive(Clone)]
struct ReplayKeys {
    entries: crate::event_history_v1::SharedSequence<(u64, ReplayKey), 0>,
}
impl Default for ReplayKeys {
    fn default() -> Self {
        Self {
            entries: crate::event_history_v1::SharedSequence::new(|_| 0),
        }
    }
}
impl ReplayKeys {
    fn get(&self, position: &u64) -> Option<&ReplayKey> {
        let at = self.entries.partition_point(|(index, _)| index < position);
        self.entries
            .get(at)
            .filter(|(index, _)| index == position)
            .map(|(_, key)| key)
    }
    fn insert(&mut self, position: u64, key: ReplayKey) {
        debug_assert!(self
            .entries
            .iter()
            .next_back()
            .is_none_or(|(last, _)| *last < position));
        self.entries.push((position, key));
    }
    fn prefix(&self, covered: usize) -> Self {
        let covered = u64::try_from(covered).expect("bounded replay prefix length");
        let count = self
            .entries
            .partition_point(|(position, _)| *position < covered);
        Self {
            entries: self.entries.prefix(count),
        }
    }
}
#[derive(Default)]
struct ReplayPrefix {
    rows: Vec<ReplayPrefixRow>,
    canonical_bytes: usize,
    history: Option<crate::event_history_v1::EventHistoryV1>,
    keys: ReplayKeys,
}
impl ReplayPrefix {
    fn truncate(&mut self, length: usize) {
        self.rows.truncate(length);
        self.canonical_bytes = self.rows.last().map_or(0, |row| row.cumulative_bytes);
        self.keys = self.keys.prefix(length);
    }
}
thread_local! {
    static REPLAY_PREFIX: RefCell<ReplayPrefix> = RefCell::new(ReplayPrefix::default());
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
thread_local! {
    static REPLAY_PREFIX_REUSED: Cell<usize> = const { Cell::new(0) };
}

// Only the pure history-to-key computation is reused, within one immutable
// observation borrow. Full custody validation and replay remain independent.
struct ObservationReplayKeys {
    history: *const crate::event_history_v1::EventHistoryV1,
    length: usize,
    keys: Option<ReplayKeys>,
    // The frame's own borrowed state, and whether `world` already succeeded
    // on it. The borrow keeps that whole state immutable for the frame, so a
    // repeated `world` check on the same address has the same outcome.
    state: *const GameState,
    world_checked: bool,
}
impl ObservationReplayKeys {
    fn matches(&self, history: &crate::event_history_v1::EventHistoryV1) -> bool {
        self.history == std::ptr::from_ref(history) && self.length == history.len()
    }
}
thread_local! {
    static OBSERVATION_REPLAY_KEYS: RefCell<Option<ObservationReplayKeys>> = const { RefCell::new(None) };
}
struct ObservationReplayKeysGuard(Option<ObservationReplayKeys>);
impl Drop for ObservationReplayKeysGuard {
    fn drop(&mut self) {
        OBSERVATION_REPLAY_KEYS.with(|frame| *frame.borrow_mut() = self.0.take());
    }
}
/// The shared borrow keeps this exact history value and all typed fields
/// immutable until the frame is removed, including on unwind. No pointer is
/// dereferenced, and neither the frame nor its contents escape this call.
pub(crate) fn with_observation_replay_keys<T>(
    state: &GameState,
    run: impl FnOnce(&GameState) -> T,
) -> T {
    let history = &state.engine.event_history;
    let previous = OBSERVATION_REPLAY_KEYS.with(|frame| {
        frame.replace(Some(ObservationReplayKeys {
            history: std::ptr::from_ref(history),
            length: history.len(),
            keys: None,
            state: std::ptr::from_ref(state),
            world_checked: false,
        }))
    });
    let _guard = ObservationReplayKeysGuard(previous);
    run(state)
}

/// Whether `world(state)` already succeeded on this frame's own borrowed state.
/// Any other state, a foreign frame, or unavailable thread storage misses.
fn world_checked_in_frame(state: &GameState) -> bool {
    OBSERVATION_REPLAY_KEYS
        .try_with(|frame| {
            frame.borrow().as_ref().is_some_and(|frame| {
                frame.world_checked
                    && std::ptr::eq(frame.state, state)
                    && frame.matches(&state.engine.event_history)
            })
        })
        .unwrap_or(false)
}
fn remember_world_checked_in_frame(state: &GameState) {
    let _ = OBSERVATION_REPLAY_KEYS.try_with(|frame| {
        if let Some(frame) = frame.borrow_mut().as_mut().filter(|frame| {
            std::ptr::eq(frame.state, state) && frame.matches(&state.engine.event_history)
        }) {
            frame.world_checked = true;
        }
    });
}

/// A complete read-only validation can reuse keys across its own checks even
/// when no observation request surrounds it. An existing foreign observation
/// retains its original unframed fallback; its keys and lifetime are untouched.
pub(crate) fn with_validation_replay_keys<T>(
    state: &GameState,
    run: impl FnOnce(&GameState) -> T,
) -> T {
    let has_frame = OBSERVATION_REPLAY_KEYS.with(|frame| {
        frame.borrow().as_ref().map(|frame| {
            // An exact match joins the existing immutable borrow. A foreign
            // match must still miss every original replay_keys cache lookup.
            frame.matches(&state.engine.event_history)
        })
    });
    match has_frame {
        None => with_observation_replay_keys(state, run),
        Some(true) | Some(false) => run(state),
    }
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
thread_local! {
    static REPLAY_KEY_FRAME_STATS: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn reset_replay_key_frame_stats_for_test() {
    REPLAY_KEY_FRAME_STATS.with(|stats| stats.set((0, 0)));
}
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn replay_key_frame_stats_for_test() -> (u64, u64) {
    REPLAY_KEY_FRAME_STATS.with(Cell::get)
}

/// Every byte of the actual history before the physical row, including the
/// operation's actual emitted segment, and the complete current enclosing row
/// are committed. Round-trip equality makes serde injective on eligible typed
/// inputs, including every nested serde-skipped runtime field. Ineligibility
/// affects performance only and must never become a validation rejection.
fn replay_keys(history: &crate::event_history_v1::EventHistoryV1) -> ReplayKeys {
    #[cfg(test)]
    let _timing = crate::rl_session::test_timing_v1::span(
        crate::rl_session::test_timing_v1::Phase::DrakeReplayKeys,
    );
    let cached = OBSERVATION_REPLAY_KEYS.with(|frame| {
        frame
            .borrow()
            .as_ref()
            .filter(|frame| frame.matches(history))
            .and_then(|frame| frame.keys.clone())
    });
    if let Some(keys) = cached {
        #[cfg(all(
            test,
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        REPLAY_KEY_FRAME_STATS.with(|stats| {
            let (builds, hits) = stats.get();
            stats.set((builds, hits.saturating_add(1)));
        });
        return keys;
    }
    #[cfg(all(
        test,
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    REPLAY_KEY_FRAME_STATS.with(|stats| {
        let (builds, hits) = stats.get();
        stats.set((builds.saturating_add(1), hits));
    });
    // Move the data out before any equality, serde, cloning, or other work.
    // A reentrant request sees an empty cache; panic merely loses acceleration.
    let mut retained = REPLAY_PREFIX.with(|cache| cache.take());
    let matching = retained
        .history
        .as_ref()
        .map_or(0, |previous| previous.common_prefix_len_v2(history))
        .min(retained.rows.len());
    // A shorter input or the first typed mismatch invalidates every later row.
    retained.truncate(matching);
    #[cfg(all(
        test,
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    REPLAY_PREFIX_REUSED.with(|reused| reused.set(matching));
    let mut keys = retained.keys.clone();
    let mut prefix = retained.rows.last().map_or_else(
        || {
            let mut prefix = Sha256::new();
            prefix.update(b"drake-enclosing-actual-history/v1");
            prefix
        },
        |row| row.after.clone(),
    );
    // Once the contiguous prefix reaches either budget, finish the original
    // computation without retaining any later event. A limit never omits keys.
    let mut retain_more = true;
    for (position, event) in history.iter().enumerate().skip(matching) {
        let Ok(position) = u64::try_from(position) else {
            break;
        };
        let Ok(bytes) = serde_json::to_vec(event) else {
            break;
        };
        let Ok(length) = u64::try_from(bytes.len()) else {
            break;
        };
        if !serde_json::from_slice::<CommittedEvent>(&bytes).is_ok_and(|typed| typed == *event) {
            break;
        }
        if journal(event).is_some_and(|row| matches!(row.value, JournalV1::Enclosing { .. })) {
            let mut key = Sha256::new();
            key.update(b"drake-enclosing-replay-predicate/v1");
            key.update(prefix.clone().finalize());
            key.update(position.to_le_bytes());
            key.update(length.to_le_bytes());
            key.update(&bytes);
            let key = key.finalize().into();
            keys.insert(position, key);
        }
        prefix.update(position.to_le_bytes());
        prefix.update(length.to_le_bytes());
        prefix.update(&bytes);
        if retain_more {
            let volume = retained.canonical_bytes.checked_add(bytes.len());
            if retained.rows.len() < REPLAY_PREFIX_EVENTS
                && volume.is_some_and(|volume| volume <= REPLAY_PREFIX_CANONICAL_BYTES)
            {
                retained.rows.push(ReplayPrefixRow {
                    cumulative_bytes: volume.expect("checked canonical volume"),
                    after: prefix.clone(),
                });
                retained.canonical_bytes = volume.expect("checked canonical volume");
            } else {
                retain_more = false;
            }
        }
    }
    retained.history = Some(history.prefix_v1(retained.rows.len()));
    retained.keys = keys.prefix(retained.rows.len());
    // Drop a reentrant request's replacement outside the TLS borrow as well.
    let replaced = REPLAY_PREFIX.with(|cache| cache.replace(retained));
    drop(replaced);
    OBSERVATION_REPLAY_KEYS.with(|frame| {
        if let Some(frame) = frame
            .borrow_mut()
            .as_mut()
            .filter(|frame| frame.matches(history))
        {
            frame.keys = Some(keys.clone());
        }
    });
    keys
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(super) fn original_replay_keys_for_test(
    history: &[CommittedEvent],
) -> BTreeMap<u64, ReplayKey> {
    let mut keys = BTreeMap::new();
    let mut prefix = Sha256::new();
    prefix.update(b"drake-enclosing-actual-history/v1");
    for (position, event) in history.iter().enumerate() {
        let Ok(position) = u64::try_from(position) else {
            break;
        };
        let Ok(bytes) = serde_json::to_vec(event) else {
            break;
        };
        let Ok(length) = u64::try_from(bytes.len()) else {
            break;
        };
        if !serde_json::from_slice::<CommittedEvent>(&bytes).is_ok_and(|typed| typed == *event) {
            break;
        }
        if journal(event).is_some_and(|row| matches!(row.value, JournalV1::Enclosing { .. })) {
            let mut key = Sha256::new();
            key.update(b"drake-enclosing-replay-predicate/v1");
            key.update(prefix.clone().finalize());
            key.update(position.to_le_bytes());
            key.update(length.to_le_bytes());
            key.update(&bytes);
            keys.insert(position, key.finalize().into());
        }
        prefix.update(position.to_le_bytes());
        prefix.update(length.to_le_bytes());
        prefix.update(&bytes);
    }
    keys
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(super) fn replay_prefix_probe_for_test(
    history: &[CommittedEvent],
) -> (BTreeMap<u64, ReplayKey>, usize, usize, usize) {
    let keys = replay_keys(&crate::event_history_v1::EventHistoryV1::from(
        history.to_vec(),
    ));
    let (events, bytes) = REPLAY_PREFIX.with(|cache| {
        let cache = cache.borrow();
        (cache.rows.len(), cache.canonical_bytes)
    });
    let reused = REPLAY_PREFIX_REUSED.with(Cell::get);
    (
        keys.entries.iter().copied().collect(),
        events,
        bytes,
        reused,
    )
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn clear_replay_prefix_for_test() {
    drop(REPLAY_PREFIX.with(|cache| cache.take()));
}

fn replay_cached(key: &ReplayKey) -> bool {
    // Release the borrow before any replay, including reentrant validation.
    REPLAY_MEMO.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.clock += 1;
        let now = cache.clock;
        cache.used.get_mut(key).map(|used| *used = now).is_some()
    })
}
fn remember_replay(key: ReplayKey) {
    REPLAY_MEMO.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.clock += 1;
        let now = cache.clock;
        cache.used.insert(key, now);
        if cache.used.len() > REPLAY_MEMO_LIMIT {
            // Keep the most recently used half; the uses are distinct.
            let mut uses = cache.used.values().copied().collect::<Vec<_>>();
            let (_, &mut oldest_kept, _) = uses.select_nth_unstable(REPLAY_MEMO_LIMIT / 2);
            cache.used.retain(|_, used| *used >= oldest_kept);
        }
    });
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ReplayMemoStats {
    pub executions: u64,
    pub hits: u64,
    pub ineligible: u64,
}
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
thread_local! {
    static REPLAY_MEMO_STATS: Cell<ReplayMemoStats> = const {
        Cell::new(ReplayMemoStats { executions: 0, hits: 0, ineligible: 0 })
    };
}
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn reset_replay_memo_for_test() {
    REPLAY_MEMO.with(|cache| *cache.borrow_mut() = ReplayMemo::default());
    REPLAY_MEMO_STATS.with(|stats| stats.set(ReplayMemoStats::default()));
}
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(super) fn replay_memo_stats_for_test() -> ReplayMemoStats {
    REPLAY_MEMO_STATS.with(Cell::get)
}
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn count_replay(hit: bool, eligible: bool) {
    REPLAY_MEMO_STATS.with(|stats| {
        let mut value = stats.get();
        if hit {
            value.hits = value.hits.saturating_add(1);
        } else {
            value.executions = value.executions.saturating_add(1);
            if !eligible {
                value.ineligible = value.ineligible.saturating_add(1);
            }
        }
        stats.set(value);
    });
}

struct VerifyGuard(bool);
impl Drop for VerifyGuard {
    fn drop(&mut self) {
        VERIFYING.with(|cell| cell.set(self.0));
    }
}
/// What metered validations did, on this thread (tests only): the history
/// positions of the enclosing rows they replayed, the nested-receipt scans
/// they ran, and where collection started.
#[cfg(test)]
pub(crate) mod metered_probes_v1 {
    use std::cell::RefCell;

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub(crate) struct ProbesV1 {
        pub(crate) replayed: Vec<u64>,
        /// Each executed replay attempt's charge, with its row's position.
        pub(crate) replay_charges: Vec<(u64, u64)>,
        pub(crate) nested_scans: u64,
        pub(crate) collection_starts: Vec<usize>,
        /// Restores and comparisons a replay ran after its interval crossed.
        pub(crate) late_replay_work: u64,
        /// Each metered replay's interval steps before and after it, and
        /// whether Time Stop's journal replay of a disposal ran it (round 21).
        pub(crate) replay_windows: Vec<(u64, u64, bool)>,
    }

    thread_local! {
        static PROBES: RefCell<ProbesV1> = RefCell::new(ProbesV1::default());
    }

    pub(super) fn note_replay(index: u64) {
        PROBES.with(|probes| probes.borrow_mut().replayed.push(index));
    }

    pub(super) fn note_nested_scan() {
        PROBES.with(|probes| probes.borrow_mut().nested_scans += 1);
    }

    pub(super) fn note_replay_charge(index: u64, charge: u64) {
        PROBES.with(|probes| probes.borrow_mut().replay_charges.push((index, charge)));
    }

    pub(super) fn note_replay_window(start: u64, end: u64) {
        let journal = crate::engine::time_stop_v1::journal_replay_active_v1();
        PROBES.with(|probes| {
            probes
                .borrow_mut()
                .replay_windows
                .push((start, end, journal))
        });
    }

    /// Notes a restore or comparison when `state`'s metered frame crossed.
    pub(super) fn note_if_late(state: &crate::state::GameState) {
        if crate::step_bound_v1::validation_frame_crossed_v1(state) {
            PROBES.with(|probes| probes.borrow_mut().late_replay_work += 1);
        }
    }

    pub(super) fn note_collection_start(start: usize) {
        PROBES.with(|probes| probes.borrow_mut().collection_starts.push(start));
    }

    /// What was noted since the last take, and clears it.
    #[allow(dead_code)] // Its users are feature-gated tests.
    pub(crate) fn take() -> ProbesV1 {
        PROBES.with(|probes| std::mem::take(&mut *probes.borrow_mut()))
    }
}

fn verification<T>(run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let old = VERIFYING.with(|cell| cell.replace(true));
    let _guard = VerifyGuard(old);
    run()
}
pub(crate) fn enclosing_replay_active_v1() -> bool {
    VERIFYING.with(Cell::get)
}

/// Runs `run` as an enclosing replay's own validations run (tests only).
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn while_verifying_for_test<T>(run: impl FnOnce() -> T) -> T {
    let old = VERIFYING.with(|cell| cell.replace(true));
    let _guard = VerifyGuard(old);
    run()
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn compare_owned_pending_replay_for_test(state: &GameState) {
    let pending = state
        .engine
        .linked_aura_operation_v1
        .pending_general_v36
        .as_ref()
        .unwrap();
    let restored = Cell::new(0);
    verification(|| {
        crate::linked_aura_operation_v1::as_recorded_in_frame(state, || {
            let factory = || {
                restored.set(restored.get() + 1);
                Ok((*pending.original).clone())
            };
            let borrowed = crate::linked_aura_operation_v1::replay_drake_enclosing_v1(
                &pending.original,
                &pending.operation,
                &pending.answers,
                true,
            )?;
            let owned = crate::linked_aura_operation_v1::replay_drake_enclosing_owned_v1(
                (*pending.original).clone(),
                &pending.operation,
                &pending.answers,
                true,
                &factory,
            )?;
            assert_eq!(borrowed, owned);
            assert_eq!(
                serde_json::to_vec(&borrowed).unwrap(),
                serde_json::to_vec(&owned).unwrap()
            );
            let retained = owned
                .engine
                .linked_aura_operation_v1
                .pending_general_v36
                .as_ref()
                .unwrap();
            assert_eq!(retained.original, pending.original);
            assert_eq!(
                serde_json::to_vec(&retained.original).unwrap(),
                serde_json::to_vec(&pending.original).unwrap()
            );
            Ok(())
        })
    })
    .unwrap();
    assert_eq!(
        restored.get(),
        1,
        "suspended replay must reconstruct its original exactly once"
    );
}

/// Exercise actual world compression and restoration at a suspended Banner
/// checkpoint. Arc ownership detects a new whole-history compatibility copy
/// without exposing or trusting cache internals in production validation.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn check_logical_world_prefix_for_test(state: &GameState) {
    // Cloning a persistent history deliberately does not carry its cold flat
    // cache, even if earlier fixture validation had materialized that cache.
    let state = state.clone();
    let history = &state.engine.event_history;
    let counts = || {
        history
            .iter()
            .filter_map(|event| match event {
                CommittedEvent::DrakeJournalV1 { record } => {
                    Some((record.index, Arc::strong_count(record)))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let before = counts();
    assert!(!before.is_empty());
    let saved = world(&state).unwrap();
    assert_eq!(
        counts(),
        before,
        "world must not clone the outer journal into a flat compatibility cache"
    );
    assert!(saved.engine.event_history.is_empty());
    let nested = &state
        .engine
        .linked_aura_operation_v1
        .pending_general_v36
        .as_ref()
        .unwrap()
        .original
        .engine
        .event_history;
    let compressed = &saved
        .engine
        .linked_aura_operation_v1
        .pending_general_v36
        .as_ref()
        .unwrap()
        .original
        .engine
        .event_history;
    let expected = nested
        .iter()
        .map(|event| match event {
            CommittedEvent::DrakeJournalV1 { record } => CommittedEvent::DrakeHistoryRefV1 {
                index: record.index,
            },
            other => other.clone(),
        })
        .collect::<Vec<_>>();
    assert_eq!(compressed, &expected);
    assert_eq!(
        serde_json::to_vec(compressed).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    let before_restore = counts();
    let restored = restore_world(&saved, history, history.len()).unwrap();
    assert_eq!(
        counts(),
        before_restore,
        "restoration must not clone the outer journal into a flat compatibility cache"
    );
    assert_eq!(restored, state);
    assert_eq!(
        serde_json::to_vec(&restored).unwrap(),
        serde_json::to_vec(&state).unwrap()
    );
    let first_ref = compressed
        .iter()
        .find_map(|event| match event {
            CommittedEvent::DrakeHistoryRefV1 { index } => Some(*index as usize),
            _ => None,
        })
        .expect("genuine checkpoint contains a nested Drake reference");
    check_checkpoint_serde_for_test(&state, first_ref);
    // A real, correctly indexed record exists in the enclosing history, but
    // lies outside the supplied original prefix. Its presence is not authority.
    assert_eq!(
        restore_world(&saved, history, first_ref).unwrap_err(),
        "Drake nested original prefix absent"
    );
    assert_eq!(
        restore_world(&saved, history, history.len() + 1).unwrap_err(),
        "Drake operation original prefix absent"
    );
    assert_eq!(counts(), before_restore);
    // A later suffix must neither enter the restored original nor prevent a
    // valid bounded restore. Exact bytes cover all other retained checkpoints.
    let mut extended = history.clone();
    extended
        .push(
            history
                .iter()
                .find(|e| journal(e).is_none())
                .unwrap()
                .clone(),
        )
        .defer_crossing_v1();
    let bounded = restore_world(&saved, &extended, history.len()).unwrap();
    assert_eq!(bounded, state);
    assert_eq!(
        serde_json::to_vec(&bounded).unwrap(),
        serde_json::to_vec(&state).unwrap()
    );
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn check_checkpoint_serde_for_test(state: &GameState, first: usize) {
    fn write_without_compaction(state: &GameState) -> Result<serde_json::Value, String> {
        let history = &state.engine.event_history;
        let mut value = history
            .omitted_v2(|| serde_json::to_value(state))
            .map_err(|err| err.to_string())?;
        strip_nested_receipts(&mut value, history)?;
        Ok(value)
    }

    fn inner_history(state: &mut GameState) -> &mut crate::event_history_v1::EventHistoryV1 {
        &mut state
            .engine
            .linked_aura_operation_v1
            .pending_general_v36
            .as_mut()
            .unwrap()
            .original
            .engine
            .event_history
    }

    fn inner_event(value: &serde_json::Value, at: usize) -> &serde_json::Value {
        &value
            .pointer("/engine/linked_aura_operation_v1/pending_general_v36/original/engine/event_history")
            .unwrap()[at]
    }

    // The real suspended Banner world shares the Drake prefix. The old writer
    // proves the full rows and the next writer actually skips their expansion.
    let expected = write_without_compaction(state).unwrap();
    let compacted = world_serde_v1::checkpoint_value(state).unwrap();
    assert!(inner_event(&compacted, first)
        .get("DrakeHistoryRefV1")
        .is_some());
    assert_eq!(
        serde_json::to_value(world(state).unwrap()).unwrap(),
        expected
    );

    let mut different = state.clone();
    let CommittedEvent::DrakeJournalV1 { record } = &mut inner_history(&mut different)[first]
    else {
        unreachable!();
    };
    *record = Arc::new((**record).clone());
    // A value-equal but separately allocated row is still checked in full.
    let compacted = world_serde_v1::checkpoint_value(&different).unwrap();
    assert!(inner_event(&compacted, first)
        .get("DrakeJournalV1")
        .is_some());
    assert_eq!(
        serde_json::to_value(world(&different).unwrap()).unwrap(),
        expected
    );

    let CommittedEvent::DrakeJournalV1 { record } = &mut inner_history(&mut different)[first]
    else {
        unreachable!();
    };
    Arc::make_mut(record).value = JournalV1::CombatFinished { input: u64::MAX };
    let error = world(&different).unwrap_err();
    assert_eq!(
        error,
        "Drake nested original differs from whole actual indexed record"
    );
    assert_eq!(error, write_without_compaction(&different).unwrap_err());

    let mut shifted = state.clone();
    assert!(first > 0);
    inner_history(&mut shifted).swap(first - 1, first);
    let error = world(&shifted).unwrap_err();
    assert_eq!(
        error,
        "Drake nested original record shifted from its bound input position"
    );
    assert_eq!(error, write_without_compaction(&shifted).unwrap_err());

    // A fresh full record is opaque even when its contents share certified
    // rows. Its saved world must serialize exactly as it does outside the scope.
    let mut unproved = state.clone();
    let index = unproved.engine.event_history.len();
    let row = CommittedEvent::DrakeJournalV1 {
        record: Arc::new(RecordV1 {
            index: index.try_into().unwrap(),
            value: JournalV1::CombatInput {
                world: Arc::new(state.clone()),
                proposals: Vec::new(),
            },
        }),
    };
    unproved
        .engine
        .event_history
        .push(row.clone())
        .defer_crossing_v1();
    let shared_history = unproved.engine.event_history.clone();
    *inner_history(&mut unproved) = shared_history;
    let compacted = world_serde_v1::checkpoint_value(&unproved).unwrap();
    assert_eq!(
        *inner_event(&compacted, index),
        serde_json::to_value(&row).unwrap()
    );
    let expected = write_without_compaction(&unproved).unwrap();
    assert_eq!(
        serde_json::to_value(world(&unproved).unwrap()).unwrap(),
        expected
    );

    // A full Drake row in the transient log still fails the positional check.
    unproved.engine.event_log.push(row);
    let error = world(&unproved).unwrap_err();
    assert_eq!(
        error,
        "Drake nested original record shifted from its bound input position"
    );
    assert_eq!(error, write_without_compaction(&unproved).unwrap_err());
}

/// Compare the actual owned replay with the retained borrowing path on all
/// enclosing records of a recorded game, independently of the replay cache.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(super) fn compare_owned_enclosing_replays_for_test(state: &GameState) -> usize {
    let mut compared = 0;
    for record in state.engine.event_history.iter().filter_map(journal) {
        let JournalV1::Enclosing {
            start,
            original,
            operation,
            answers,
            used_banner,
            ..
        } = &record.value
        else {
            continue;
        };
        verification(|| {
            crate::linked_aura_operation_v1::as_recorded_in_frame(state, || {
                let restore =
                    || restore_world(original, &state.engine.event_history, *start as usize);
                let input = restore()?;
                let borrowed = crate::linked_aura_operation_v1::replay_drake_enclosing_v1(
                    &input,
                    operation,
                    answers,
                    *used_banner,
                )?;
                let owned = crate::linked_aura_operation_v1::replay_drake_enclosing_owned_v1(
                    input,
                    operation,
                    answers,
                    *used_banner,
                    &restore,
                )?;
                if borrowed != owned
                    || serde_json::to_vec(&borrowed).map_err(|error| error.to_string())?
                        != serde_json::to_vec(&owned).map_err(|error| error.to_string())?
                {
                    return Err(format!(
                        "owned replay differs at Drake record {}",
                        record.index
                    ));
                }
                Ok(())
            })
        })
        .unwrap();
        compared += 1;
    }
    compared
}
pub(crate) fn journal(event: &CommittedEvent) -> Option<&RecordV1> {
    if let CommittedEvent::DrakeJournalV1 { record } = event {
        Some(record)
    } else {
        None
    }
}
fn at(state: &GameState, index: u64) -> Result<&RecordV1, String> {
    let row = usize::try_from(index)
        .ok()
        .and_then(|i| state.engine.event_history.get(i))
        .and_then(journal)
        .ok_or("Drake original record absent")?;
    if row.index != index {
        return Err("Drake original record moved".into());
    }
    Ok(row)
}
fn emit(state: &mut GameState, value: JournalV1) -> Result<u64, String> {
    emit_with(state, value, |_| {})
}

/// Appends one journal row as the last write of its commit: after every
/// refusal check, `record` writes the state the row records and the row is
/// counted, then the row is pushed. A row that is the crossing charge stays
/// appended and counted with the state it records, and nothing is written
/// after it: the operation stops (no later row, capture or replay work), and
/// the boundary settles the bound halt (over any refusal a caller records
/// after the crossing), live or in a replay (`step_bound_v1`).
/// The journal's issued count, written as part of a commit before its row.
/// Tests note the write if it follows a crossing, wherever it is made.
fn set_issued_v1(state: &mut GameState, next: u64) {
    #[cfg(test)]
    crate::step_bound_v1::late_writes_v1::note_if_crossed(state, "drake journal count");
    state.engine.drake_ledger_v1.issued = next;
}
fn emit_with(
    state: &mut GameState,
    value: JournalV1,
    record: impl FnOnce(&mut GameState),
) -> Result<u64, String> {
    // An interval that already crossed appends no further row; the
    // operation stops here (`step_bound_v1`).
    crate::step_bound_v1::crossed_native_v1(state)?;
    if !crate::linked_aura_operation_v1::locally_owned(state) {
        return Err("Drake record lacks actual enclosing operation owner".into());
    }
    let next = state
        .engine
        .drake_ledger_v1
        .issued
        .checked_add(1)
        .ok_or("Drake journal count overflow")?;
    let index =
        u64::try_from(state.engine.event_history.len()).map_err(|_| "Drake history overflow")?;
    record(state);
    set_issued_v1(state, next);
    state
        .engine
        .event_history
        .push(CommittedEvent::DrakeJournalV1 {
            record: Arc::new(RecordV1 { index, value }),
        })
        .map_err(|_crossed| crate::step_bound_v1::RECONSTRUCTION_CROSSED_V1.to_string())?;
    Ok(index)
}
// Caller and serde spans are diagnostic children of the existing inclusive
// spans. A release build evaluates only the original expression.
macro_rules! time_serde_phase {
    ($phase:ident, $expression:expr) => {{
        #[cfg(test)]
        let _timing = crate::rl_session::test_timing_v1::span(
            crate::rl_session::test_timing_v1::Phase::$phase,
        );
        $expression
    }};
}

/// Whether any serialized field other than `engine.event_history` (omitted) or
/// `objects` (shared) can hold a nested `GameState`, `EventHistoryV1`, or
/// `CommittedEvent`. Across `GameState`, only `engine.event_log`,
/// `engine.linked_aura_operation_v1`, and `engine.graveyard_order_v1` can.
fn has_nested_receipts(state: &GameState) -> bool {
    !state.engine.event_log.is_empty()
        || !state.engine.linked_aura_operation_v1.is_empty()
        || !state.engine.graveyard_order_v1.is_empty()
}

/// Resets every `#[serde(skip)]` field reachable from `GameState` when
/// `!has_nested_receipts(state)` so direct cloning matches a JSON round trip.
fn clear_serde_skipped_fields(w: &mut GameState) {
    w.leyline_sampled_history_v1 = None;
    w.observation_journal = Default::default();
    w.reveal_meaning_v3 = Default::default();
    w.sampled_history_v1 = Default::default();
    w.curator_sampled_hand_arrivals_v1 = Default::default();
    w.engine.inspiration_runtime_v1 = Default::default();
    w.engine.departure_cause_v1 = Default::default();
    w.engine.linked_aura_operation_v1 = Default::default();
    w.engine.graveyard_order_v1 = Default::default();
}

fn world_full(state: &GameState) -> Result<GameState, String> {
    // Written as if cleared, without cloning the state and its history.
    let history = &state.engine.event_history;
    let mut value = time_serde_phase!(
        DrakeWorldSerialize,
        state
            .objects
            .omitted_v1(|| world_serde_v1::checkpoint_value(state))
    )
    .map_err(|e| e.to_string())?;
    time_serde_phase!(DrakeWorldStrip, strip_nested_receipts(&mut value, history))?;
    let mut world: GameState =
        time_serde_phase!(DrakeWorldDeserialize, serde_json::from_value(value))
            .map_err(|e| e.to_string())?;
    world.objects = shared_arena(&state.objects)?;
    Ok(world)
}

#[cfg(test)]
fn world_full_untimed_for_test(state: &GameState) -> Result<GameState, String> {
    let history = &state.engine.event_history;
    let mut value = state
        .objects
        .omitted_v1(|| world_serde_v1::checkpoint_value(state))
        .map_err(|e| e.to_string())?;
    strip_nested_receipts(&mut value, history)?;
    let mut world: GameState = serde_json::from_value(value).map_err(|e| e.to_string())?;
    world.objects = shared_arena(&state.objects)?;
    Ok(world)
}

/// Strip only the outer history; replay reattaches its actual immutable prefix.
/// Pending logs, complete stack, hidden world and family checkpoints are retained.
fn world(state: &GameState) -> Result<GameState, String> {
    let direct = {
        #[cfg(test)]
        let _timing = crate::rl_session::test_timing_v1::span(
            crate::rl_session::test_timing_v1::Phase::DrakeWorld,
        );
        if has_nested_receipts(state) {
            return world_full(state);
        }
        let mut direct = state.clone();
        direct.engine.event_history = Default::default();
        clear_serde_skipped_fields(&mut direct);
        direct
    };
    #[cfg(test)]
    {
        let full = world_full_untimed_for_test(state)?;
        assert!(
            direct == full,
            "direct Drake world differed from JSON checkpoint round trip"
        );
    }
    Ok(direct)
}

/// Validates that any nested receipts in `state` match the enclosing history,
/// without building a full checkpoint world when no field can hold nested
/// receipts.
fn validate_nested_receipts(state: &GameState) -> Result<(), String> {
    let result = if has_nested_receipts(state) {
        world_full(state).map(|_| ())
    } else {
        Ok(())
    };
    #[cfg(test)]
    if !has_nested_receipts(state) {
        let full = world_full_untimed_for_test(state).map(|_| ());
        assert_eq!(
            result, full,
            "nested-receipt fast path differed from full world check"
        );
    }
    result
}
/// The object arena holds no history to strip or restore, and its JSON round
/// trip is the identity, so a world shares the arena's copy-on-write vector
/// instead of writing and reading it back. Test builds check the round trip on
/// every call.
fn shared_arena(
    objects: &crate::ids::Arena<crate::state::GameObject>,
) -> Result<crate::ids::Arena<crate::state::GameObject>, String> {
    #[cfg(test)]
    {
        let written = serde_json::to_value(objects).map_err(|e| e.to_string())?;
        let read: crate::ids::Arena<crate::state::GameObject> =
            serde_json::from_value(written).map_err(|e| e.to_string())?;
        assert!(read == *objects, "object arena JSON round trip changed it");
    }
    Ok(objects.clone())
}
// A sibling checkpoint retains its exact original history length and positions.
// Only existing Drake records in that original are represented by their actual
// immutable outer index. Every non-Drake field/event remains byte-equivalent.
fn strip_nested_receipts(
    value: &mut serde_json::Value,
    prefix: &crate::event_history_v1::EventHistoryV1,
) -> Result<(), String> {
    fn strip(
        value: &mut serde_json::Value,
        position: Option<usize>,
        prefix: &crate::event_history_v1::EventHistoryV1,
    ) -> Result<(), String> {
        if let Some(record) = value.get("DrakeJournalV1").and_then(|v| v.get("record")) {
            let index = record
                .get("index")
                .and_then(|i| i.as_u64())
                .ok_or("Drake nested original index absent")?;
            if position.and_then(|p| u64::try_from(p).ok()) != Some(index) {
                return Err(
                    "Drake nested original record shifted from its bound input position".into(),
                );
            }
            let actual = usize::try_from(index)
                .ok()
                .and_then(|at| prefix.get(at))
                .ok_or("Drake nested original lies outside actual enclosing prefix")?;
            let CommittedEvent::DrakeJournalV1 { record } = actual else {
                return Err(
                    "Drake nested original differs from whole actual indexed record".into(),
                );
            };
            if record.index != index
                || serde_json::to_value(actual).map_err(|e| e.to_string())? != *value
            {
                return Err(
                    "Drake nested original differs from whole actual indexed record".into(),
                );
            }
            world_serde_v1::remember_serializable(record);
            *value = serde_json::json!({ "DrakeHistoryRefV1": { "index": index } });
            return Ok(());
        }
        match value {
            serde_json::Value::Array(values) => {
                for child in values {
                    strip(child, None, prefix)?;
                }
            }
            serde_json::Value::Object(values) => {
                for (name, child) in values {
                    if name == "event_history" {
                        let events = child
                            .as_array_mut()
                            .ok_or("Drake nested history changed type")?;
                        for (at, event) in events.iter_mut().enumerate() {
                            strip(event, Some(at), prefix)?;
                        }
                    } else {
                        strip(child, None, prefix)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
    strip(value, None, prefix)
}
fn restore_nested_refs(
    value: &mut serde_json::Value,
    history: &crate::event_history_v1::EventHistoryV1,
    prefix_len: usize,
    position: Option<usize>,
) -> Result<(), String> {
    if let Some(index) = value
        .get("DrakeHistoryRefV1")
        .and_then(|v| v.get("index"))
        .and_then(|v| v.as_u64())
    {
        if position.and_then(|p| u64::try_from(p).ok()) != Some(index) {
            return Err(
                "Drake nested original reference shifted from its bound input position".into(),
            );
        }
        let actual = usize::try_from(index)
            .ok()
            .filter(|&i| i < prefix_len)
            .and_then(|i| history.get(i))
            .ok_or("Drake nested original prefix absent")?;
        if journal(actual).is_none_or(|r| r.index != index) {
            return Err("Drake nested original index shifted/ambiguous".into());
        }
        // Clone the actual original record. Never descend into its saved worlds,
        // which retain their own explicit input positions and replay boundary.
        *value = serde_json::to_value(actual).map_err(|e| e.to_string())?;
        return Ok(());
    }
    match value {
        serde_json::Value::Array(values) => {
            for child in values {
                restore_nested_refs(child, history, prefix_len, None)?;
            }
        }
        serde_json::Value::Object(values) => {
            for (name, child) in values {
                if name == "event_history" {
                    let events = child
                        .as_array_mut()
                        .ok_or("Drake nested history changed type")?;
                    for (at, event) in events.iter_mut().enumerate() {
                        restore_nested_refs(event, history, prefix_len, Some(at))?;
                    }
                } else {
                    restore_nested_refs(child, history, prefix_len, None)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn restore_world_full(
    saved: &GameState,
    history: &crate::event_history_v1::EventHistoryV1,
    start: usize,
) -> Result<GameState, String> {
    if start > history.len() {
        return Err("Drake operation original prefix absent".into());
    }
    let mut value = time_serde_phase!(
        DrakeRestoreSerialize,
        saved.objects.omitted_v1(|| serde_json::to_value(saved))
    )
    .map_err(|e| e.to_string())?;
    time_serde_phase!(
        DrakeRestoreHydrate,
        restore_nested_refs(&mut value, history, start, None)
    )?;
    let mut input: GameState =
        time_serde_phase!(DrakeRestoreDeserialize, serde_json::from_value(value))
            .map_err(|e| e.to_string())?;
    input.objects = shared_arena(&saved.objects)?;
    // The prefix keeps the actual history's chained prefixes, so the replay's
    // origin digest resumes at `start` instead of rehashing every event.
    input.engine.event_history = history.prefix_v1(start);
    crate::engine::rebuild_pending_decision_owners_v1(&mut input);
    Ok(input)
}

#[cfg(test)]
fn restore_world_full_untimed_for_test(
    saved: &GameState,
    history: &crate::event_history_v1::EventHistoryV1,
    start: usize,
) -> Result<GameState, String> {
    if start > history.len() {
        return Err("Drake operation original prefix absent".into());
    }
    let mut value = saved
        .objects
        .omitted_v1(|| serde_json::to_value(saved))
        .map_err(|e| e.to_string())?;
    restore_nested_refs(&mut value, history, start, None)?;
    let mut input: GameState = serde_json::from_value(value).map_err(|e| e.to_string())?;
    input.objects = shared_arena(&saved.objects)?;
    input.engine.event_history = history.prefix_v1(start);
    Ok(input)
}

/// `history` is the actual enclosing history; the input reattaches its first
/// `start` events.
fn restore_world(
    saved: &GameState,
    history: &crate::event_history_v1::EventHistoryV1,
    start: usize,
) -> Result<GameState, String> {
    let direct = {
        #[cfg(test)]
        let _timing = crate::rl_session::test_timing_v1::span(
            crate::rl_session::test_timing_v1::Phase::DrakeRestoreWorld,
        );
        // A slice lookup used to enforce this bound and also materialized the
        // entire actual history. Keep the bound explicit while borrowing only
        // referenced logical indices. In particular a valid later record cannot
        // repair a reference outside this operation's original prefix.
        if start > history.len() {
            return Err("Drake operation original prefix absent".into());
        }
        if has_nested_receipts(saved) || !saved.engine.event_history.is_empty() {
            return restore_world_full(saved, history, start);
        }
        let mut direct = saved.clone();
        clear_serde_skipped_fields(&mut direct);
        // The prefix keeps the actual history's chained prefixes, so the replay's
        // origin digest resumes at `start` instead of rehashing every event.
        direct.engine.event_history = history.prefix_v1(start);
        crate::engine::rebuild_pending_decision_owners_v1(&mut direct);
        direct
    };
    #[cfg(test)]
    {
        let full = restore_world_full_untimed_for_test(saved, history, start)?;
        assert!(
            direct == full,
            "direct Drake restore_world differed from JSON round trip"
        );
    }
    Ok(direct)
}
pub(crate) fn definition(id: u16) -> bool {
    cfg!(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    )) && CARD_DEFS.get(usize::from(id)).is_some_and(|d| {
        d.name == "Drake Hatcher"
            && d.is_executable()
            && d.activated_abilities.len() == 1
            && d.activated_abilities[0].cost
                == [CostComponent::RemoveSourceCountersV1 {
                    kind: SourceCounterKindV1::Incubation,
                    count: 3,
                }]
            && (d.activated_abilities[0].effect)() == EffectOp::DrakeCreateTokenFromPaidV1
    })
}
/// A fresh owner is selected from publicly active printing semantics only.
/// A concealed underlying definition cannot change ownership, refusal or Hash.
fn fresh_source(state: &GameState, id: ObjectId) -> bool {
    state.objects.try_get(id).is_some_and(|object| {
        matches!(object.zone, Zone::Battlefield | Zone::Stack)
            && object.v4.face_down_v1.is_none()
            && definition(object.card_def)
            && crate::continuous_characteristics_v1::printed_abilities_active(state, id)
    })
}
pub(crate) fn relevant(state: &GameState) -> bool {
    !state.engine.drake_ledger_v1.is_empty()
        || state
            .engine
            .event_history
            .of_kinds_v2(&[crate::event_history_v1::EventKindV1::DrakeJournalV1])
            .any(|(_, event)| journal(event).is_some())
        || state.stack.iter().any(tracked)
        || held(state).any(|pending| capture_of(&pending.effect).is_some())
        || state.objects.iter().any(|(id, _)| fresh_source(state, id))
}
fn capture_of(effect: &EffectOp) -> Option<u64> {
    if let EffectOp::DrakeIncubationFromCaptureV1 { capture } = effect {
        Some(*capture)
    } else {
        None
    }
}
fn tracked(item: &StackItem) -> bool {
    item.inline_effect
        .as_ref()
        .is_some_and(|op| capture_of(op).is_some() || *op == EffectOp::DrakeCreateTokenFromPaidV1)
}
fn source(state: &GameState, capture: u64) -> Result<(AbilitySourceContractV4, i32), String> {
    if let JournalV1::Captured { source, amount, .. } = &at(state, capture)?.value {
        Ok((*source, *amount))
    } else {
        Err("Drake root lacks original combat capture".into())
    }
}
fn pending(source: AbilitySourceContractV4, capture: u64) -> PendingTrigger {
    PendingTrigger {
        controller: source.controller,
        source: source.source,
        effect: EffectOp::DrakeIncubationFromCaptureV1 { capture },
        is_madness_offer: false,
        kicked: false,
        target_spec: TargetSpec::None,
        targets: vec![],
        target_contracts: vec![],
        placement_ordered: false,
        source_contract: Some(source),
        granted_by: None,
        optional_additional_cost_paid: None,
        paid_cost_refs: vec![],
    }
}
fn trigger_item(source: AbilitySourceContractV4, capture: u64, id: StackItemId) -> StackItem {
    StackItem {
        kind: StackItemKind::TriggeredAbility,
        source: source.source,
        controller: source.controller,
        targets: vec![],
        is_copy: false,
        inline_effect: Some(EffectOp::DrakeIncubationFromCaptureV1 { capture }),
        discarded: vec![],
        is_flashback: false,
        mode_chosen: 0,
        madness_offer: false,
        kicked: false,
        v4: StackStateV4 {
            stack_item_id: id,
            ability_source_contract: Some(source),
            ..Default::default()
        },
    }
}
fn activation_item(source: AbilitySourceContractV4, id: StackItemId) -> StackItem {
    StackItem {
        kind: StackItemKind::ActivatedAbility,
        source: source.source,
        controller: source.controller,
        targets: vec![],
        is_copy: false,
        inline_effect: Some(EffectOp::DrakeCreateTokenFromPaidV1),
        discarded: vec![],
        is_flashback: false,
        mode_chosen: 0,
        madness_offer: false,
        kicked: false,
        v4: StackStateV4 {
            stack_item_id: id,
            ability_source_contract: Some(source),
            activated_ability_index: Some(0),
            target_spec: Some(TargetSpec::None),
            ..Default::default()
        },
    }
}
pub(crate) fn begin_combat(
    state: &mut GameState,
    proposals: &[ProposedEvent],
) -> Result<(), String> {
    if !proposals
        .iter()
        .any(|p| matches!(p, ProposedEvent::Damage(d) if fresh_source(state, d.source)))
    {
        return Ok(());
    }
    if open_combat(state)?.is_some() {
        return Err("Drake combat input replayed before completion".into());
    }
    let original = Arc::new(time_serde_phase!(DrakeWorldCombat, world(state))?);
    emit(
        state,
        JournalV1::CombatInput {
            world: original,
            proposals: proposals.to_vec(),
        },
    )?;
    Ok(())
}
fn open_combat(state: &GameState) -> Result<Option<u64>, String> {
    let mut inputs = Vec::new();
    for event in &state.engine.event_history {
        if let Some(row) = journal(event) {
            match &row.value {
                JournalV1::CombatInput { .. } => inputs.push(row.index),
                JournalV1::CombatFinished { input } => {
                    let i = inputs
                        .iter()
                        .position(|v| *v == *input)
                        .ok_or("Drake combat completion lacks input")?;
                    inputs.remove(i);
                }
                _ => {}
            }
        }
    }
    if inputs.len() > 1 {
        return Err("Drake combat inputs overlap".into());
    }
    Ok(inputs.first().copied())
}
pub(crate) fn original_generation(state: &GameState, object: ObjectId) -> Option<u32> {
    let input = open_combat(state).ok().flatten()?;
    let JournalV1::CombatInput { world, .. } = &at(state, input).ok()?.value else {
        return None;
    };
    let live = world.objects.try_get(object)?;
    fresh_source(world, object).then_some(live.zone_change_count)
}
pub(crate) fn finish_combat(state: &mut GameState) -> Result<(), String> {
    let Some(input) = open_combat(state)? else {
        return Ok(());
    };
    let JournalV1::CombatInput {
        world: original, ..
    } = &at(state, input)?.value
    else {
        unreachable!()
    };
    let original = original.clone();
    let start = usize::try_from(input).map_err(|_| "Drake batch index overflow")? + 1;
    let damages = state
        .engine
        .event_history
        .range_v2(start..)
        .iter()
        .enumerate()
        .filter_map(|(offset, e)| {
            if let CommittedEvent::Damage {
                source,
                target: crate::state::Target::Player(player),
                amount,
            } = e
            {
                (*amount > 0).then_some(((start + offset) as u64, *source, *player, *amount))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    let markers = state
        .engine
        .event_history
        .range_v2(start..)
        .iter()
        .enumerate()
        .filter_map(|(offset, e)| {
            if let CommittedEvent::CombatDamageToPlayer {
                source,
                source_zone_change_count,
                player,
                amount,
            } = e
            {
                Some((
                    (start + offset) as u64,
                    *source,
                    *source_zone_change_count,
                    *player,
                    *amount,
                ))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    if damages.len() != markers.len() {
        return Err("Drake final damage/marker cardinality changed".into());
    }
    for ((damage, id, player, amount), (marker, marked, generation, hit, quantity)) in
        damages.into_iter().zip(markers)
    {
        if id != marked || player != hit || amount != quantity {
            return Err("Drake marker differs from final committed damage".into());
        }
        let Some(live) = original.objects.try_get(id) else {
            continue;
        };
        if !definition(live.card_def)
            || live.zone != Zone::Battlefield
            || !crate::continuous_characteristics_v1::printed_abilities_active(&original, id)
        {
            continue;
        }
        let source = AbilitySourceContractV4::capture(&original, id);
        if generation != source.zone_change_count {
            return Err("Drake combat rebound its original incarnation".into());
        }
        emit(
            state,
            JournalV1::Captured {
                input,
                damage,
                marker,
                source,
                player,
                amount,
            },
        )?;
    }
    emit(state, JournalV1::CombatFinished { input })?;
    Ok(())
}
pub(super) fn captures_for_collection(
    state: &GameState,
    events: &[CommittedEvent],
) -> Result<Vec<u64>, String> {
    let history = &state.engine.event_history;
    // This copy's own metered prefix was published by a complete validation
    // outside an operation, so every capture before its collection start
    // already has its collection (a covered edit restarts collection at
    // zero until the next publication). A prefix collection can only name an
    // earlier capture. Only the tail can supply new work. No other copy's
    // proof and no process memo is read.
    let covered = if prefix_memo_applies() {
        history.metered_prefix_v1().collection_from
    } else {
        0
    };
    // Preserve full-scan behavior if a malformed appended capture claims a
    // prefix index. Its suppressing collection may be outside the tail.
    let covered = if covered != 0
        && history
            .range_v2(covered..)
            .iter()
            .filter_map(journal)
            .any(|row| {
                row.index < covered as u64 && matches!(row.value, JournalV1::Captured { .. })
            }) {
        0
    } else {
        covered
    };
    #[cfg(test)]
    metered_probes_v1::note_collection_start(covered);
    let tail = history.range_v2(covered..);
    let mut ready = Vec::new();
    // One pass for the collected captures, not one per capture.
    let collected = tail
        .iter()
        .filter_map(|e| match journal(e).map(|r| &r.value) {
            Some(JournalV1::Collected { capture, .. }) => Some(*capture),
            _ => None,
        })
        .collect::<std::collections::BTreeSet<_>>();
    for e in tail {
        let Some(row) = journal(e) else { continue };
        if let JournalV1::Captured { marker, .. } = &row.value {
            if collected.contains(&row.index) {
                continue;
            }
            let committed = history.get(*marker as usize).ok_or("Drake marker erased")?;
            if events.contains(committed) {
                ready.push(row.index);
            }
        }
    }
    Ok(ready)
}

pub(crate) fn collect(
    state: &mut GameState,
    events: &[CommittedEvent],
) -> Result<Vec<PendingTrigger>, String> {
    let mut result = Vec::new();
    for capture in captures_for_collection(state, events)? {
        let (original, _) = source(state, capture)?;
        let p = pending(original, capture);
        emit(
            state,
            JournalV1::Collected {
                capture,
                pending: Box::new(p.clone()),
            },
        )?;
        result.push(p);
    }
    Ok(result)
}
pub(crate) fn publish(state: &mut GameState, item: &StackItem) -> Result<(), String> {
    let Some(capture) = item.inline_effect.as_ref().and_then(capture_of) else {
        return Ok(());
    };
    let (original, _) = source(state, capture)?;
    if *item != trigger_item(original, capture, item.v4.stack_item_id)
        || item.v4.stack_item_id == StackItemId::default()
    {
        return Err("Drake publication changed original trigger row".into());
    }
    let collected = state
        .engine
        .event_history
        .of_kinds_v2(&[crate::event_history_v1::EventKindV1::DrakeJournalV1])
        .filter(|(_, e)| {
            matches!(
                journal(e).map(|r| &r.value),
                Some(JournalV1::Collected { capture: c, .. }) if *c == capture
            )
        })
        .count();
    let published = state
        .engine
        .event_history
        .of_kinds_v2(&[crate::event_history_v1::EventKindV1::DrakeJournalV1])
        .any(|(_, e)| {
            matches!(
                journal(e).map(|r| &r.value),
                Some(JournalV1::Published { capture: c, .. }) if *c == capture
            )
        });
    if collected != 1 || published {
        return Err("Drake publication missing/replayed collection".into());
    }
    emit(
        state,
        JournalV1::Published {
            capture,
            item: Box::new(item.clone()),
        },
    )?;
    Ok(())
}
pub(crate) struct PaymentOwnerV1 {
    original: Box<GameState>,
    pending: PendingActivation,
    start: usize,
    source: AbilitySourceContractV4,
}
pub(crate) fn capture_payment(
    state: &GameState,
    p: &PendingActivation,
) -> Result<Option<PaymentOwnerV1>, String> {
    let Some(live) = state.objects.try_get(p.source) else {
        return Err("Drake payment source absent".into());
    };
    // This loan owns only the printed slot. Equipment and Cauldron donor
    // activations have independent exact producers and payment validators.
    if !definition(live.card_def) || p.ability_index != 0 || p.cauldron_grant.0.is_some() {
        return Ok(None);
    };
    if live.zone != Zone::Battlefield
        || live.controller != p.controller
        || live.zone_change_count != p.source_zone_change_count
        || !crate::continuous_characteristics_v1::printed_abilities_active(state, p.source)
        || live.counters.incubation < 3
        || p.target_spec != TargetSpec::None
        || !p.targets_chosen.is_empty()
        || !p.target_contracts.is_empty()
        || !p.object_cost_chosen.is_empty()
    {
        return Err("Drake payment changed exact printed source/cost/input".into());
    }
    Ok(Some(PaymentOwnerV1 {
        original: Box::new(time_serde_phase!(DrakeWorldPayment, world(state))?),
        pending: p.clone(),
        start: state.engine.event_history.len(),
        source: AbilitySourceContractV4::capture(state, p.source),
    }))
}
pub(crate) fn debit(
    state: &mut GameState,
    object: ObjectId,
    kind: SourceCounterKindV1,
    count: u16,
    before: i32,
    after: i32,
) -> Result<(), String> {
    if count == 0 || before < 0 || before.checked_sub(i32::from(count)) != Some(after) || after < 0
    {
        return Err("Drake typed counter cost arithmetic changed".into());
    }
    let source = AbilitySourceContractV4::capture(state, object);
    // The counter change and its debit row are one commit, the row last: a
    // row that is the crossing charge stands with the change it records.
    emit_with(
        state,
        JournalV1::Debit {
            source,
            kind,
            count,
            before,
            after,
        },
        |state| {
            #[cfg(test)]
            crate::step_bound_v1::late_writes_v1::note_if_crossed(state, "drake debit counter");
            match kind {
                SourceCounterKindV1::Incubation => {
                    state.objects.get_mut(object).counters.incubation = after;
                }
            }
        },
    )?;
    Ok(())
}
pub(crate) fn record_paid(
    state: &mut GameState,
    id: StackItemId,
    owner: Option<PaymentOwnerV1>,
) -> Result<(), String> {
    let item = state
        .stack
        .iter()
        .find(|r| r.v4.stack_item_id == id)
        .ok_or("Drake paid row absent")?
        .clone();
    let Some(owner) = owner else {
        return if item.inline_effect == Some(EffectOp::DrakeCreateTokenFromPaidV1) {
            Err("Drake activation lost private prepayment loan".into())
        } else {
            Ok(())
        };
    };
    if item != activation_item(owner.source, id) {
        return Err("Drake paid row changed controller/source/entire program".into());
    }
    let debits = state
        .engine
        .event_history
        .range_v2(owner.start..)
        .iter()
        .filter_map(journal)
        .filter(|r| matches!(r.value, JournalV1::Debit { .. }))
        .collect::<Vec<_>>();
    let [row] = debits.as_slice() else {
        return Err("Drake payment needs one exact debit".into());
    };
    let JournalV1::Debit {
        source,
        kind,
        count,
        before,
        after,
    } = &row.value
    else {
        unreachable!()
    };
    if *source != owner.source
        || *kind != SourceCounterKindV1::Incubation
        || *count != 3
        || *before
            != owner
                .original
                .objects
                .get(owner.source.source)
                .counters
                .incubation
        || before.checked_sub(3) != Some(*after)
        || state.objects.get(source.source).counters.incubation != *after
    {
        return Err("Drake publication lost original counter payment".into());
    }
    let debit = row.index;
    emit(
        state,
        JournalV1::Paid {
            debit,
            original: Arc::from(owner.original),
            pending: Box::new(owner.pending),
            item: Box::new(item),
        },
    )?;
    Ok(())
}
fn publication(state: &GameState, item: &StackItem) -> Result<u64, String> {
    let rows = state
        .engine
        .event_history
        .of_kinds_v2(&[crate::event_history_v1::EventKindV1::DrakeJournalV1])
        .filter_map(|(_, e)| journal(e))
        .filter(|r| {
            matches!(
                &r.value,
                JournalV1::Published { item: i, .. } | JournalV1::Paid { item: i, .. }
                    if i.v4.stack_item_id == item.v4.stack_item_id
            )
        })
        .collect::<Vec<_>>();
    let [row] = rows.as_slice() else {
        return Err("Drake row lost unique actual publication/payment".into());
    };
    match &row.value {
        JournalV1::Published { item: i, .. } | JournalV1::Paid { item: i, .. }
            if i.as_ref() == item =>
        {
            Ok(row.index)
        }
        _ => Err("Drake published row changed".into()),
    }
}
pub(crate) fn validate_item(state: &GameState, item: &StackItem) -> Result<(), String> {
    if !tracked(item) {
        return Ok(());
    }
    let p = publication(state, item)?;
    if state
        .engine
        .event_history
        .of_kinds_v2(&[crate::event_history_v1::EventKindV1::DrakeJournalV1])
        .any(|(_, e)| {
            matches!(
                journal(e).map(|r| &r.value),
                Some(JournalV1::Removed { publication, .. }) if *publication == p
            )
        })
    {
        return Err("Drake removed publication replayed".into());
    }
    Ok(())
}
pub(crate) struct OwnerV1 {
    publication: u64,
    item: StackItem,
    original: Box<GameState>,
    start: usize,
}
pub(crate) fn acquire(state: &GameState, item: &StackItem) -> Result<Option<OwnerV1>, String> {
    if !tracked(item) {
        return Ok(None);
    }
    validate_item(state, item)?;
    if state
        .stack
        .iter()
        .filter(|r| r.v4.stack_item_id == item.v4.stack_item_id)
        .collect::<Vec<_>>()
        .as_slice()
        != [item]
    {
        return Err("Drake removal lacks actual unique live row".into());
    }
    Ok(Some(OwnerV1 {
        publication: publication(state, item)?,
        item: item.clone(),
        original: Box::new(time_serde_phase!(DrakeWorldAcquireRemoval, world(state))?),
        start: state.engine.event_history.len(),
    }))
}
fn after_remove(
    original: &GameState,
    item: &StackItem,
    kind: RemovalV1,
) -> Result<GameState, String> {
    let mut output = original.clone();
    let positions = output
        .stack
        .iter()
        .enumerate()
        .filter_map(|(i, r)| (r.v4.stack_item_id == item.v4.stack_item_id).then_some(i))
        .collect::<Vec<_>>();
    let [position] = positions.as_slice() else {
        return Err("Drake original stack row lost/duplicated".into());
    };
    if output.stack[*position] != *item
        || (kind == RemovalV1::Resolving && *position + 1 != output.stack.len())
    {
        return Err("Drake removal changed whole original stack/top".into());
    }
    output.stack.remove(*position);
    if kind == RemovalV1::Resolving {
        output.engine.pending_kicked_source = None;
    }
    Ok(output)
}
fn removed(state: &mut GameState, owner: &OwnerV1, kind: RemovalV1) -> Result<u64, String> {
    validate_item(state, &owner.item)?;
    if state.engine.event_history.len() != owner.start
        || time_serde_phase!(DrakeWorldCheckRemoval, world(state))?
            != after_remove(&owner.original, &owner.item, kind)?
    {
        return Err("Drake removal changed its borrowed entire input world".into());
    }
    emit(
        state,
        JournalV1::Removed {
            publication: owner.publication,
            item: Box::new(owner.item.clone()),
            kind,
            original: Arc::new((*owner.original).clone()),
        },
    )
}
fn complete(state: &mut GameState, removed: u64) -> Result<(), String> {
    let output = Arc::new(time_serde_phase!(DrakeWorldCompletion, world(state))?);
    emit(state, JournalV1::Completed { removed, output })?;
    Ok(())
}
pub(crate) fn countered(state: &mut GameState, owner: Option<OwnerV1>) -> Result<(), String> {
    if let Some(owner) = owner {
        let at = removed(state, &owner, RemovalV1::Countered)?;
        complete(state, at)?;
    }
    Ok(())
}
pub(crate) fn resolve(state: &mut GameState, owner: OwnerV1, ctx: &ExecCtx) -> Result<(), String> {
    let mut expected = ExecCtx::no_targets(owner.item.source, owner.item.controller);
    expected.stack_item_id = Some(owner.item.v4.stack_item_id);
    expected.ability_source_contract = owner.item.v4.ability_source_contract;
    if *ctx != expected {
        return Err("Drake resolution changed original entire context".into());
    }
    let at = removed(state, &owner, RemovalV1::Resolving)?;
    match owner.item.inline_effect.as_ref() {
        Some(EffectOp::DrakeIncubationFromCaptureV1 { capture }) => {
            let (source, amount) = source(state, *capture)?;
            if Some(source) != ctx.ability_source_contract {
                return Err("Drake resolution rebound original damage source".into());
            }
            super::place(state, ctx, Some(amount))?;
        }
        Some(EffectOp::DrakeCreateTokenFromPaidV1) => {
            crate::effect::execute(
                &EffectOp::CreateToken {
                    token_def: crate::card_def::card_id_by_name("Drake Token")
                        .ok_or("Drake blueprint absent")?,
                    controller: crate::effect::PlayerRef::Controller,
                },
                ctx,
                state,
            );
        }
        _ => return Err("Drake resolution lost exact private root".into()),
    }
    if state.engine.halted.is_some() || state.engine.pending_effect.is_some() {
        return Err("Drake atomic operation halted/suspended".into());
    }
    complete(state, at)
}
/// Called by the original linked owner, after it restores all real checkpoints.
pub(crate) fn enclose(
    original: &GameState,
    operation: &crate::linked_aura_operation_v1::OperationV1,
    answers: &[crate::linked_aura_operation_v1::GeneralAnswerV36],
    used_banner: bool,
    output: &mut GameState,
) -> Result<(), String> {
    if VERIFYING.with(Cell::get) || (!relevant(original) && !relevant(output)) {
        return Ok(());
    }
    let start = u64::try_from(original.engine.event_history.len())
        .map_err(|_| "Drake operation prefix overflow")?;
    let index = output.engine.event_history.len() as u64;
    let count = output
        .engine
        .drake_ledger_v1
        .issued
        .checked_add(1)
        .ok_or("Drake operation count overflow")?;
    let record = RecordV1 {
        index,
        value: JournalV1::Enclosing {
            start,
            original: Arc::new(time_serde_phase!(DrakeWorldEncloseInput, world(original))?),
            operation: operation.clone(),
            answers: answers.to_vec(),
            used_banner,
            output: Arc::new(time_serde_phase!(DrakeWorldEncloseOutput, world(output))?),
        },
    };
    output
        .engine
        .event_history
        .push(CommittedEvent::DrakeJournalV1 {
            record: Arc::new(record),
        })
        .defer_crossing_v1();
    output.engine.drake_ledger_v1.issued = count;
    Ok(())
}
fn held(state: &GameState) -> impl Iterator<Item = &PendingTrigger> {
    state
        .engine
        .pending_triggers
        .iter()
        .chain(state.legend_pending_v1.iter().flatten())
        .chain(
            state
                .pending_legend_rule_v1
                .iter()
                .flat_map(|p| p.waiting_triggers()),
        )
        .chain(
            state
                .standard_v1
                .iter()
                .filter_map(|s| s.resolution_play.as_ref())
                .flat_map(|p| p.deferred_triggers.iter()),
        )
}
/// A row kind that names one earlier row by its index.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum RowReferenceV1 {
    Collected,
    Published,
    Paid,
    Removed,
    Completed,
}
const ROW_REFERENCE_KINDS_V1: usize = 5;
fn reference(value: &JournalV1) -> Option<(RowReferenceV1, u64)> {
    match value {
        JournalV1::Collected { capture, .. } => Some((RowReferenceV1::Collected, *capture)),
        JournalV1::Published { capture, .. } => Some((RowReferenceV1::Published, *capture)),
        JournalV1::Paid { debit, .. } => Some((RowReferenceV1::Paid, *debit)),
        JournalV1::Removed { publication, .. } => Some((RowReferenceV1::Removed, *publication)),
        JournalV1::Completed { removed, .. } => Some((RowReferenceV1::Completed, *removed)),
        _ => None,
    }
}

/// One journal row as the relation checks read it: its index and the row
/// indices it names, without its saved worlds. Positions are in the list of
/// every journal row of the history, which is in history order.
#[derive(Clone, Copy)]
struct RowV1 {
    index: u64,
    /// The row this one names, and that row's position if it is a journal row.
    reference: Option<(RowReferenceV1, u64, Option<usize>)>,
    /// An enclosing operation's start, and the position of the first row at
    /// or after it.
    enclosing: Option<(u64, usize)>,
    /// The stack item of a published or paid row.
    publication: Option<StackItemId>,
}
impl RowV1 {
    fn of(record: &RecordV1) -> Self {
        Self {
            index: record.index,
            reference: reference(&record.value).map(|(kind, target)| (kind, target, None)),
            enclosing: match record.value {
                JournalV1::Enclosing { start, .. } => Some((start, 0)),
                _ => None,
            },
            publication: match &record.value {
                JournalV1::Published { item, .. } | JournalV1::Paid { item, .. } => {
                    Some(item.v4.stack_item_id)
                }
                _ => None,
            },
        }
    }
}
fn partition_rows_at(
    prior: &crate::event_history_v1::SharedSequence<RowV1, 0>,
    pending: &[RowV1],
    key: u64,
) -> usize {
    let prior_len = prior.len();
    if prior_len == 0
        || prior
            .get(prior_len - 1)
            .is_some_and(|last| last.index < key)
    {
        prior_len + pending.partition_point(|r| r.index < key)
    } else {
        prior.partition_point(|r| r.index < key)
    }
}

/// Locates the targets of `pending` among `prior` followed by `pending`, then
/// appends `pending` onto `prior`.
fn locate_and_extend(
    rows: &mut crate::event_history_v1::SharedSequence<RowV1, 0>,
    pending: &mut [RowV1],
) {
    let prior_len = rows.len();
    let located = pending
        .iter()
        .map(|row| {
            let reference = row.reference.map(|(kind, target, _)| {
                let pos = partition_rows_at(rows, pending, target);
                let found = if pos < prior_len {
                    rows.get(pos)
                } else {
                    pending.get(pos - prior_len)
                };
                let position = found.filter(|r| r.index == target).map(|_| pos);
                (kind, target, position)
            });
            let enclosing = row
                .enclosing
                .map(|(start, _)| (start, partition_rows_at(rows, pending, start)));
            (reference, enclosing)
        })
        .collect::<Vec<_>>();
    for (row, (reference, enclosing)) in pending.iter_mut().zip(located) {
        row.reference = reference;
        row.enclosing = enclosing;
        rows.push(*row);
    }
}

/// Revisit checked non-enclosing rows and every unchecked row in journal order.
/// Without a checked prefix this is the full journal.
fn relation_positions(
    non_enclosing: Option<&[usize]>,
    unchecked: usize,
    len: usize,
) -> impl Iterator<Item = usize> + '_ {
    let start = if non_enclosing.is_some() {
        unchecked
    } else {
        0
    };
    non_enclosing
        .unwrap_or_default()
        .iter()
        .copied()
        .take_while(move |&position| position < start)
        .chain(start..len)
}

/// For each row subject to relation checks, how many rows name it by each
/// kind, the first of them, and how many enclosing operations cover it.
struct RelationsV1<'a> {
    non_enclosing: Option<&'a [usize]>,
    named: Vec<[(u32, u64); ROW_REFERENCE_KINDS_V1]>,
    covering: Vec<i64>,
}
impl<'a> RelationsV1<'a> {
    fn of(
        rows: &crate::event_history_v1::SharedSequence<RowV1, 0>,
        unchecked: usize,
        non_enclosing: Option<&'a [usize]>,
    ) -> Self {
        let len = non_enclosing.map_or(rows.len(), <[usize]>::len);
        let mut relations = Self {
            non_enclosing,
            named: vec![[(0, 0); ROW_REFERENCE_KINDS_V1]; len],
            covering: vec![0; len + 1],
        };
        if non_enclosing.is_some() {
            // The accepted public prefix covered each of its non-enclosing
            // rows exactly once. Old operations cannot cover new rows.
            // Unchecked operations can reach backward and overlap that cover.
            let boundary = relations.boundary(unchecked);
            relations.covering[0] += 1;
            relations.covering[boundary] -= 1;
        }
        let mut record_row = |position: usize, row: &RowV1| {
            if let Some((_, from)) = row.enclosing {
                let start = relations.boundary(from.min(position));
                let end = relations.boundary(position);
                relations.covering[start] += 1;
                relations.covering[end] -= 1;
            } else if let Some((kind, _, Some(target))) = row.reference {
                let Some(target) = relations.slot(target) else {
                    return;
                };
                let slot = &mut relations.named[target][kind as usize];
                if slot.0 == 0 {
                    slot.1 = row.index;
                }
                slot.0 += 1;
            }
        };
        if non_enclosing.is_some() {
            for position in relation_positions(non_enclosing, unchecked, rows.len()) {
                let row = rows.get(position).expect("relation position in bounds");
                record_row(position, row);
            }
        } else {
            for (position, row) in rows.iter().enumerate() {
                record_row(position, row);
            }
        }
        let mut coverage = 0;
        for change in &mut relations.covering {
            coverage += *change;
            *change = coverage;
        }
        relations
    }

    fn boundary(&self, position: usize) -> usize {
        self.non_enclosing
            .map_or(position, |rows| rows.partition_point(|&row| row < position))
    }

    fn slot(&self, position: usize) -> Option<usize> {
        self.non_enclosing
            .map_or(Some(position), |rows| rows.binary_search(&position).ok())
    }

    fn coverage(&self, position: usize) -> i64 {
        self.covering[self.boundary(position)]
    }

    /// How many rows name the row at `position` by `kind`, and the first.
    fn named(&self, position: Option<usize>, kind: RowReferenceV1) -> (u32, u64) {
        position
            .and_then(|position| self.slot(position))
            .map_or((0, 0), |slot| self.named[slot][kind as usize])
    }
}

/// What a complete validation established about the first `covered` events
/// of a history: every journal row among them passed the checks that read
/// only those events (each enclosing replay included), and no reference
/// escaped into them. Each non-enclosing row had exactly one enclosure.
/// A later validation checks that coverage against any new intervals and
/// reruns the other checks that read later rows or the rest of the state.
///
/// A longer prefix owns the events it added past the shorter one it extends,
/// and the shorter one holds the longer one only weakly. So every prefix a
/// prefix owns, through saved worlds in its added events, belongs to a history
/// nested strictly inside its own events, and covers at most that smaller
/// history: ownership always reaches strictly smaller structures and can
/// never return to a prefix, so a chain never outlives its histories.
struct CheckedPrefixV1 {
    covered: usize,
    rows: crate::event_history_v1::SharedSequence<RowV1, 0>,
    last_closed: Option<u64>,
    /// Positions in `rows` that need relation or live-state checks.
    non_enclosing: Arc<Vec<usize>>,
    /// The events past the prefix this one extends, when one was extended.
    added: Vec<CommittedEvent>,
    /// The latest longer prefix a validation of another copy of these
    /// events accepted. Copies that diverge overwrite it, which only costs
    /// the others their own checks.
    next: Mutex<Weak<CheckedPrefixV1>>,
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
thread_local! {
    static PREFIX_MEMO_OFF: Cell<bool> = const { Cell::new(false) };
    static LOCAL_ROW_CHECKS: Cell<u64> = const { Cell::new(0) };
    static RELATION_ROW_VISITS: Cell<usize> = const { Cell::new(0) };
}
/// Runs `run` with every validation checking every row, as it did before
/// the checked-prefix memo.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn without_prefix_memo_for_test<T>(run: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            PREFIX_MEMO_OFF.with(|off| off.set(self.0));
        }
    }
    let _restore = Restore(PREFIX_MEMO_OFF.with(|off| off.replace(true)));
    run()
}
/// Rows that got the checks reading their own prefix, on this thread.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn local_row_checks_for_test() -> u64 {
    LOCAL_ROW_CHECKS.with(Cell::get)
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(super) fn relation_row_visits_for_test() -> usize {
    RELATION_ROW_VISITS.with(Cell::get)
}

/// The memo applies to validations whose enclosing replays run as the memo's
/// own did: never while operations recorded before origin digest v2 replay.
fn prefix_memo_applies() -> bool {
    #[cfg(all(
        test,
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    if PREFIX_MEMO_OFF.with(Cell::get) {
        return false;
    }
    !crate::linked_aura_operation_v1::origin_v1_active()
}

/// The checked prefix already attached to these unchanged events.
fn own_checked_prefix(
    history: &crate::event_history_v1::EventHistoryV1,
) -> Option<Arc<CheckedPrefixV1>> {
    if !prefix_memo_applies() {
        return None;
    }
    let (covered, memo) = history.prefix_memo_v1()?;
    let memo = memo.downcast::<CheckedPrefixV1>().ok()?;
    (memo.covered == covered).then_some(memo)
}

/// The checked prefix of `history`, extended by any longer prefix another
/// copy accepted that `history` also starts with, and whether it was so
/// extended.
fn checked_prefix(
    history: &crate::event_history_v1::EventHistoryV1,
) -> Option<(Arc<CheckedPrefixV1>, bool)> {
    let mut memo = own_checked_prefix(history)?;
    let mut extended = false;
    loop {
        let longer = memo
            .next
            .lock()
            .ok()
            .and_then(|next| next.upgrade())
            .filter(|longer| {
                longer.covered == memo.covered + longer.added.len()
                    && history
                        .get_range_v2(memo.covered..longer.covered)
                        .is_some_and(|range| range.iter().eq(longer.added.iter()))
            });
        match longer {
            Some(longer) => {
                memo = longer;
                extended = true;
            }
            None => return Some((memo, extended)),
        }
    }
}

/// Validate originals and one-use custody before a public engine mutation.
/// Private current-operation tails are permitted only under the actual Runner.
pub(crate) fn validate(state: &GameState) -> Result<(), String> {
    #[cfg(all(
        test,
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    if COMPARE_V0.with(Cell::get) {
        return compare_with_v0(state);
    }
    validate_checked(state)
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
thread_local! {
    static COMPARE_V0: Cell<bool> = const { Cell::new(false) };
    static V0_COMPARISONS: RefCell<(u64, Vec<String>)> = const { RefCell::new((0, Vec::new())) };
}
/// Runs `run` with every validation also run as it was before the
/// checked-prefix memo ([`reference_v0::validate_v0`]), and returns how many
/// validations were compared and each one whose verdict differed.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn comparing_with_v0_for_test<T>(run: impl FnOnce() -> T) -> (T, u64, Vec<String>) {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            COMPARE_V0.with(|on| on.set(self.0));
        }
    }
    V0_COMPARISONS.with(|seen| *seen.borrow_mut() = (0, Vec::new()));
    let restore = Restore(COMPARE_V0.with(|on| on.replace(true)));
    let result = run();
    drop(restore);
    let (compared, differences) = V0_COMPARISONS.with(|seen| seen.take());
    (result, compared, differences)
}
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn compare_with_v0(state: &GameState) -> Result<(), String> {
    struct Resume;
    impl Drop for Resume {
        fn drop(&mut self) {
            COMPARE_V0.with(|on| on.set(true));
        }
    }
    // Not a fully independent oracle: the reference runs second and shares
    // the replay memo and key caches, and its nested validations (inside its
    // enclosing replays) run through `validate`, so the memo path, without
    // a comparison.
    let checked = validate_checked(state);
    // The reference's own nested validations are not compared again.
    COMPARE_V0.with(|on| on.set(false));
    let resume = Resume;
    let reference = reference_v0::validate_v0(state);
    drop(resume);
    V0_COMPARISONS.with(|seen| {
        let mut seen = seen.borrow_mut();
        seen.0 += 1;
        if checked != reference && seen.1.len() < 16 {
            seen.1.push(format!(
                "history {} rows {}: memo {checked:?}, reference {reference:?}",
                state.engine.event_history.len(),
                state.engine.drake_ledger_v1.issued
            ));
        }
    });
    checked
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[path = "custody_reference_v0.rs"]
mod reference_v0;

fn validate_checked(state: &GameState) -> Result<(), String> {
    let history = &state.engine.event_history;
    // A metered validation (`step_bound_v1::validation_metered_v1`) charges
    // each enclosing replay to its interval, so what it replays cannot
    // depend on what this process remembered: it reads neither the checked
    // prefix (nor any prefix another copy accepted) nor the replay memo. It
    // reads only this copy's own metered prefix: an enclosing row before it
    // passed its replay in a complete metered validation of this copy and is
    // not replayed again. Every other check runs on every row.
    let metered = crate::step_bound_v1::validation_metered_v1(state);
    let memo = if metered {
        None
    } else {
        checked_prefix(history)
    };
    let proved = if metered && prefix_memo_applies() {
        history.metered_prefix_v1().covered
    } else {
        0
    };
    let checked = memo.as_ref().map_or(0, |(memo, _)| memo.covered);
    // Shared persistent chunks with the memo until new rows append into the tail leaf.
    let mut rows = memo.as_ref().map_or_else(
        || crate::event_history_v1::SharedSequence::new(|_| 0),
        |(memo, _)| memo.rows.clone(),
    );
    let mut last_closed = memo.as_ref().and_then(|(memo, _)| memo.last_closed);
    let mut non_enclosing = memo
        .as_ref()
        .map_or_else(Arc::default, |(memo, _)| Arc::clone(&memo.non_enclosing));
    let unchecked = rows.len();
    let mut pending_rows = Vec::new();
    let mut push_journal = |position: usize, event: &CommittedEvent| -> Result<(), String> {
        if let CommittedEvent::DrakeJournalV1 { record } = event {
            // An identical appended row must not borrow the earlier record's
            // index and enclosing range. Authenticate its physical position
            // before normalization, relation checks, or enclosing replay.
            if u64::try_from(position).ok() != Some(record.index) {
                return Err("Drake record index differs from actual history position".to_string());
            }
            let row = RowV1::of(record);
            if row.enclosing.is_some() {
                last_closed = Some(row.index);
            } else {
                Arc::make_mut(&mut non_enclosing).push(unchecked + pending_rows.len());
            }
            pending_rows.push(row);
        }
        Ok(())
    };
    if checked == 0 {
        for (position, event) in
            history.of_kinds_v2(&[crate::event_history_v1::EventKindV1::DrakeJournalV1])
        {
            push_journal(position, event)?;
        }
    } else if history.has_any(&[crate::event_history_v1::EventKindV1::DrakeJournalV1]) {
        if let Some(tail) = history.get_range_v2(checked..) {
            for (offset, event) in tail.iter().enumerate() {
                push_journal(checked + offset, event)?;
            }
        }
    }
    if !pending_rows.is_empty() {
        locate_and_extend(&mut rows, &mut pending_rows);
    }
    if rows.len() as u64 != state.engine.drake_ledger_v1.issued {
        return Err("Drake original journal was erased/replayed".into());
    }
    // A metered validation always scans the nested receipts: whether the
    // scan runs depends only on this game's own state, never on the address
    // of an observation frame.
    if !rows.is_empty() && (metered || !world_checked_in_frame(state)) {
        // Compression must prove every discarded nested original equals the
        // whole actual indexed record before any caller can normalize it.
        // Only a success on the frame's own immutable state is remembered.
        #[cfg(test)]
        if metered {
            metered_probes_v1::note_nested_scan();
        }
        time_serde_phase!(DrakeWorldValidate, validate_nested_receipts(state))?;
        remember_world_checked_in_frame(state);
    }
    let ref_escaped = if checked == 0 {
        history
            .of_kinds_v2(&[crate::event_history_v1::EventKindV1::DrakeHistoryRefV1])
            .any(|(_, e)| matches!(e, CommittedEvent::DrakeHistoryRefV1 { .. }))
    } else {
        history.has_any(&[crate::event_history_v1::EventKindV1::DrakeHistoryRefV1])
            && history.get_range_v2(checked..).is_some_and(|tail| {
                tail.iter()
                    .any(|e| matches!(e, CommittedEvent::DrakeHistoryRefV1 { .. }))
            })
    };
    if ref_escaped {
        return Err("Drake nested original reference escaped into actual history".into());
    }
    if state
        .engine
        .event_log
        .iter()
        .any(|e| journal(e).is_some() || matches!(e, CommittedEvent::DrakeHistoryRefV1 { .. }))
    {
        return Err("Drake private authority entered trigger log".into());
    }
    let local = crate::linked_aura_operation_v1::locally_owned(state);
    let verifying = VERIFYING.with(Cell::get);
    // Only rows outside the checked prefix replay, and a validation with a
    // checked prefix replays them without the replay memo: keys are computed
    // (and the replay memo fed) only when nothing is checked yet.
    let keys = if verifying || checked > 0 || last_closed.is_none() || metered {
        ReplayKeys::default()
    } else {
        replay_keys(history)
    };
    let mut verified_keys = Vec::new();
    // A checked enclosing row has no live-state checks and names no other
    // row. Reuse its proved coverage while rechecking every private row.
    let sparse = memo
        .as_ref()
        .filter(|_| !history.is_editable_v2())
        .map(|_| non_enclosing.as_slice());
    let relations = RelationsV1::of(&rows, unchecked, sparse);
    for position in relation_positions(sparse, unchecked, rows.len()) {
        #[cfg(all(
            test,
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        RELATION_ROW_VISITS.with(|visits| visits.set(visits.get() + 1));
        let compact = *rows.get(position).expect("relation position in bounds");
        let Some(row) = history
            .get(compact.index as usize)
            .and_then(journal)
            .filter(|row| row.index == compact.index)
        else {
            return Err("Drake record index moved".into());
        };
        if !matches!(row.value, JournalV1::Enclosing { .. })
            && relations.coverage(position) != 1
            && !(local && last_closed.is_none_or(|last| row.index > last))
        {
            return Err("Drake record lost its unique original enclosing operation".into());
        }
        if position >= unchecked {
            check_row(
                state,
                row,
                &compact,
                verifying,
                proved,
                &keys,
                &mut verified_keys,
            )?;
        }
        relate_row(state, row, &compact, position, &relations, local)?;
        if let JournalV1::Published { item, .. } | JournalV1::Paid { item, .. } = &row.value {
            let removals = relations.named(Some(position), RowReferenceV1::Removed).0;
            let lives = state
                .stack
                .iter()
                .filter(|i| i.v4.stack_item_id == item.v4.stack_item_id)
                .collect::<Vec<_>>();
            let live_once =
                matches!((lives.as_slice(), removals), ([live], 0) if *live == item.as_ref());
            let disposed = crate::engine::time_stop_v1::disposed(state, item)?;
            if (disposed && (!lives.is_empty() || removals != 0))
                || removals > 1
                || !(local || live_once || lives.is_empty() && removals == 1 || disposed)
            {
                return Err("Drake issued stack row lost/duplicated/replayed".into());
            }
        }
    }
    for p in held(state) {
        if let Some(capture) = capture_of(&p.effect) {
            let (original, _) = source(state, capture)?;
            let mut exact = p.clone();
            exact.placement_ordered = false;
            if exact != pending(original, capture) {
                return Err("Drake held APNAP row changed".into());
            }
        }
    }
    for item in &state.stack {
        validate_listed_item(state, item, &rows, &relations)?;
    }
    // Even successful pure predicates are not remembered after a later error.
    for key in verified_keys {
        remember_replay(key);
    }
    // Only a validation that replayed every unchecked enclosing row, outside
    // any operation, leaves its rows for later validations. A complete,
    // uncrossed metered validation also publishes this copy's own metered
    // prefix through the current end; an unmetered one never writes it.
    if !verifying && !local && !rows.is_empty() && prefix_memo_applies() {
        if metered && !crate::step_bound_v1::validation_frame_crossed_v1(state) {
            history.publish_metered_prefix_v1();
        }
        let covered = history.len();
        match memo {
            // Nothing new; a prefix adopted from another copy is kept.
            Some((memo, extended)) if memo.covered == covered => {
                if extended {
                    history.set_prefix_memo_v1(covered, memo);
                }
            }
            memo => leave_prefix(
                history,
                memo.map(|(memo, _)| memo),
                rows,
                last_closed,
                non_enclosing,
            ),
        }
    }
    Ok(())
}

/// Leaves on `history` the prefix of all its events with `rows`, extending
/// `shorter` (a prefix of fewer of its events) when given.
fn leave_prefix(
    history: &crate::event_history_v1::EventHistoryV1,
    shorter: Option<Arc<CheckedPrefixV1>>,
    rows: crate::event_history_v1::SharedSequence<RowV1, 0>,
    last_closed: Option<u64>,
    non_enclosing: Arc<Vec<usize>>,
) {
    let covered = history.len();
    let shorter = shorter.filter(|shorter| shorter.covered < covered);
    let longer = Arc::new(CheckedPrefixV1 {
        covered,
        rows,
        last_closed,
        non_enclosing,
        added: shorter.as_ref().map_or_else(Vec::new, |shorter| {
            history.range_v2(shorter.covered..).to_vec()
        }),
        next: Mutex::new(Weak::new()),
    });
    if let Some(shorter) = shorter {
        if let Ok(mut next) = shorter.next.lock() {
            *next = Arc::downgrade(&longer);
        }
    }
    history.set_prefix_memo_v1(covered, longer);
}

/// Extends the checked prefix `history` carries to all its events, as a
/// validation of it would, without validating them. This is only for
/// drop-semantics tests; it leaves a prefix that no validation established.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn extend_prefix_for_test(history: &crate::event_history_v1::EventHistoryV1) {
    let (memo, _) = checked_prefix(history).expect("a checked prefix");
    leave_prefix(
        history,
        Some(Arc::clone(&memo)),
        memo.rows.clone(),
        memo.last_closed,
        Arc::clone(&memo.non_enclosing),
    );
}

/// The checks of one row that read only the history before the end of the
/// checked prefix it lies in: its own fields, its saved worlds, the rows and
/// events it names, and its enclosing replay. They run before the row's
/// relation checks, as the two always ran.
fn check_row(
    state: &GameState,
    row: &RecordV1,
    compact: &RowV1,
    verifying: bool,
    proved: usize,
    keys: &ReplayKeys,
    verified_keys: &mut Vec<ReplayKey>,
) -> Result<(), String> {
    #[cfg(all(
        test,
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    LOCAL_ROW_CHECKS.with(|checks| checks.set(checks.get() + 1));
    match &row.value {
        JournalV1::CombatInput { world, proposals } => {
            let genuine = proposals.iter().any(|p| matches!(p, ProposedEvent::Damage(d) if d.is_combat && fresh_source(world, d.source)));
            if !world.engine.event_history.is_empty() || !genuine {
                return Err("Drake pre-batch input changed".into());
            }
        }
        JournalV1::CombatFinished { input } => {
            if !matches!(at(state, *input)?.value, JournalV1::CombatInput { .. })
                || *input >= row.index
            {
                return Err("Drake batch finished without earlier original input".into());
            }
        }
        JournalV1::Captured {
            input,
            damage,
            marker,
            source: original,
            player,
            amount,
        } => {
            let JournalV1::CombatInput { world, .. } = &at(state, *input)?.value else {
                return Err("Drake capture input absent".into());
            };
            if *amount <= 0
                || original.zone != Zone::Battlefield
                || !definition(original.card_def)
                || world.objects.try_get(original.source).is_none()
                || AbilitySourceContractV4::capture(world, original.source) != *original
                || !crate::continuous_characteristics_v1::printed_abilities_active(
                    world,
                    original.source,
                )
                || !(*input < *damage && *damage < *marker && *marker < row.index)
            {
                return Err("Drake original combat source/controller/quantity changed".into());
            }
            let exact_damage = matches!(state.engine.event_history.get(*damage as usize), Some(CommittedEvent::Damage { source, target: crate::state::Target::Player(hit), amount: n }) if *source == original.source && hit == player && n == amount);
            let exact_marker = matches!(state.engine.event_history.get(*marker as usize), Some(CommittedEvent::CombatDamageToPlayer { source, source_zone_change_count, player: hit, amount: n }) if *source == original.source && *source_zone_change_count == original.zone_change_count && hit == player && n == amount);
            if !exact_damage || !exact_marker {
                return Err(
                    "Drake capture no longer matches actual final committed damage/marker".into(),
                );
            }
        }
        JournalV1::Collected {
            capture,
            pending: saved,
        } => {
            let (original, _) = source(state, *capture)?;
            if *capture >= row.index || saved.as_ref() != &pending(original, *capture) {
                return Err("Drake collected input changed".into());
            }
        }
        JournalV1::Published { capture, item } => {
            // Nothing here bounds `capture` by this row's index. A passing
            // validation still read only earlier rows: `relate_row` requires
            // the one collection of `capture` to precede this row, and the
            // collection's own check requires `capture` to precede it.
            let (original, _) = source(state, *capture)?;
            if **item != trigger_item(original, *capture, item.v4.stack_item_id)
                || item.v4.stack_item_id == StackItemId::default()
            {
                return Err("Drake publication no longer owns collected source".into());
            }
        }
        JournalV1::Debit {
            source,
            kind,
            count,
            before,
            after,
        } => {
            if *kind != SourceCounterKindV1::Incubation
                || *count == 0
                || *before < 0
                || before.checked_sub(i32::from(*count)) != Some(*after)
                || *after < 0
                || source.zone != Zone::Battlefield
            {
                return Err("Drake original typed debit changed".into());
            }
        }
        JournalV1::Paid {
            debit,
            original,
            pending: saved,
            item,
        } => {
            let JournalV1::Debit {
                source,
                kind,
                count,
                before,
                after,
            } = &at(state, *debit)?.value
            else {
                return Err("Drake payment debit absent".into());
            };
            if !original.engine.event_history.is_empty()
                || *debit >= row.index
                || *kind != SourceCounterKindV1::Incubation
                || *count != 3
                || !definition(source.card_def)
                || **item != activation_item(*source, item.v4.stack_item_id)
                || item.v4.stack_item_id == StackItemId::default()
                || saved.source != source.source
                || saved.controller != source.controller
                || saved.source_zone_change_count != source.zone_change_count
                || saved.ability_index != 0
                || saved.cauldron_grant.0.is_some()
                || saved.target_spec != TargetSpec::None
                || !saved.targets_chosen.is_empty()
                || !saved.target_contracts.is_empty()
                || !saved.object_cost_chosen.is_empty()
                || !crate::continuous_characteristics_v1::printed_abilities_active(
                    original,
                    source.source,
                )
                || original
                    .objects
                    .try_get(source.source)
                    .is_none_or(|o| o.counters.incubation != *before)
                || AbilitySourceContractV4::capture(original, source.source) != *source
                || before.checked_sub(3) != Some(*after)
            {
                return Err("Drake paid source/counter/input changed".into());
            }
        }
        JournalV1::Removed {
            publication,
            item,
            kind,
            original,
        } => {
            let published = at(state, *publication)?;
            match &published.value {
                JournalV1::Published { item: saved, .. } | JournalV1::Paid { item: saved, .. }
                    if saved == item => {}
                _ => return Err("Drake removal lost original publication".into()),
            }
            after_remove(original, item, *kind)?;
            if *publication >= row.index || !original.engine.event_history.is_empty() {
                return Err("Drake removal input moved/nested".into());
            }
        }
        JournalV1::Completed { removed, output } => {
            if *removed >= row.index
                || !matches!(at(state, *removed)?.value, JournalV1::Removed { .. })
                || !output.engine.event_history.is_empty()
            {
                return Err("Drake completion lost original removal/output".into());
            }
        }
        JournalV1::Enclosing {
            start,
            original,
            operation,
            answers,
            used_banner,
            output,
        } => {
            if *start > row.index
                || !original.engine.event_history.is_empty()
                || !output.engine.event_history.is_empty()
            {
                return Err("Drake whole operation input/output prefix changed".into());
            }
            if state
                .engine
                .event_history
                .get_range_v2(..*start as usize)
                .is_none()
            {
                return Err("Drake operation original prefix absent".into());
            }
            // The rows are every journal event in history order, so the
            // position of the first row at or after `start` counts the
            // prefix's journal events without scanning it.
            let before = compact.enclosing.map_or(0, |(_, from)| from);
            if original.engine.drake_ledger_v1.issued != before as u64 {
                return Err("Drake operation original ledger changed".into());
            }
            // A row before this copy's own metered prefix passed its replay in
            // a complete metered validation of this copy (`validate_checked`).
            if !verifying && row.index >= proved as u64 {
                // A metered validation (`step_bound_v1::validation_metered_v1`)
                // charges every replay to its interval, so what it replays
                // depends on nothing this process remembers: the replay memo
                // is not consulted (nor is the checked prefix).
                let metered = crate::step_bound_v1::validation_metered_v1(state);
                let key = keys.get(&row.index).filter(|_| !metered);
                let hit = key.is_some_and(replay_cached);
                #[cfg(test)]
                if metered {
                    metered_probes_v1::note_replay(row.index);
                }
                #[cfg(all(
                    test,
                    feature = "limited-fdn-fixtures",
                    not(feature = "standard-magezero-fixtures")
                ))]
                count_replay(hit, key.is_some());
                if !hit {
                    verification(|| {
                        crate::linked_aura_operation_v1::as_recorded_in_frame(state, || {
                            // Each version attempt gets its own owned input.
                            // A suspended replay may call the same factory to
                            // retain the original in its pending checkpoint.
                            let restore = || {
                                #[cfg(test)]
                                metered_probes_v1::note_if_late(state);
                                // A crossed frame restores nothing.
                                crate::step_bound_v1::frame_crossed_native_v1(state)?;
                                restore_world(
                                    original,
                                    &state.engine.event_history,
                                    *start as usize,
                                )
                            };
                            let input = restore()?;
                            // The replay starts from the interval's meter and
                            // reports to it on every outcome; a crossing ends
                            // the validation before any comparison.
                            let (rebuild, mut meter) =
                                crate::step_bound_v1::reconstruction_meter_v1(state)?;
                            #[cfg(test)]
                            let charged_before = meter.map_or(0, |meter| meter.steps);
                            let replayed = {
                                #[cfg(test)]
                                let _timing = crate::rl_session::test_timing_v1::span(
                                    crate::rl_session::test_timing_v1::Phase::DrakeActualEnclosingReplay,
                                );
                                crate::linked_aura_operation_v1::replay_drake_enclosing_metered_v1(
                                    input,
                                    operation,
                                    answers,
                                    *used_banner,
                                    &restore,
                                    meter.as_mut(),
                                )
                            };
                            #[cfg(test)]
                            if let Some(meter) = meter {
                                metered_probes_v1::note_replay_charge(
                                    row.index,
                                    meter.steps - charged_before,
                                );
                                metered_probes_v1::note_replay_window(charged_before, meter.steps);
                            }
                            let replay = match replayed {
                                Ok((replay, _decision)) => {
                                    if rebuild.metered() {
                                        rebuild.finish_meter(
                                            state,
                                            meter.unwrap_or_default(),
                                            Some(&replay),
                                        )?;
                                    } else {
                                        // Unmetered: a replay that crossed its
                                        // own budget is refused like any other.
                                        crate::step_bound_v1::crossed_native_v1(&replay)?;
                                    }
                                    replay
                                }
                                Err(stop) => {
                                    if rebuild.metered() {
                                        rebuild.finish_meter(
                                            state,
                                            meter.unwrap_or_default(),
                                            None,
                                        )?;
                                    }
                                    return Err(stop.into_refusal());
                                }
                            };
                            #[cfg(test)]
                            metered_probes_v1::note_if_late(state);
                            if replay.engine.event_history.get_range_v2(*start as usize..)
                                != state
                                    .engine
                                    .event_history
                                    .get_range_v2(*start as usize..row.index as usize)
                                || time_serde_phase!(DrakeWorldReplayOutput, world(&replay))?
                                    != **output
                            {
                                return Err("Drake complete enclosing original operation/history replay differs".into());
                            }
                            Ok(())
                        })
                    })?;
                    if let Some(key) = key {
                        verified_keys.push(*key);
                    }
                }
            }
        }
    }
    Ok(())
}

/// The checks of one row that read the rows naming it or the rest of the
/// state, which later rows and every operation can change.
fn relate_row(
    state: &GameState,
    row: &RecordV1,
    compact: &RowV1,
    position: usize,
    relations: &RelationsV1<'_>,
    local: bool,
) -> Result<(), String> {
    // The checks above proved every row this one names is a journal row.
    let named = compact.reference.and_then(|(_, _, target)| target);
    match &row.value {
        JournalV1::Captured { .. } => {
            let (collections, _) = relations.named(Some(position), RowReferenceV1::Collected);
            if collections > 1 || (!local && collections != 1) {
                return Err("Drake capture collection lost/duplicated".into());
            }
        }
        JournalV1::Collected { capture, .. } => {
            let (publications, _) = relations.named(named, RowReferenceV1::Published);
            let held_count = held(state)
                .filter(|p| capture_of(&p.effect) == Some(*capture))
                .count();
            if publications > 1
                || held_count > 1
                || (!local && publications as usize + held_count != 1)
            {
                return Err("Drake APNAP occurrence disappeared/replayed".into());
            }
        }
        JournalV1::Published { .. } => {
            let (collections, first) = relations.named(named, RowReferenceV1::Collected);
            if collections != 1 || first >= row.index {
                return Err("Drake publication no longer owns collected source".into());
            }
        }
        JournalV1::Debit { .. } => {
            if !local && relations.named(Some(position), RowReferenceV1::Paid).0 != 1 {
                return Err("Drake debit lost unique paid publication".into());
            }
        }
        JournalV1::Removed { .. } => {
            if !local && relations.named(Some(position), RowReferenceV1::Completed).0 != 1 {
                return Err("Drake removal lost unique completion".into());
            }
        }
        _ => {}
    }
    Ok(())
}

/// [`validate_item`] over the validation's own rows instead of a history scan.
fn validate_listed_item(
    state: &GameState,
    item: &StackItem,
    rows: &crate::event_history_v1::SharedSequence<RowV1, 0>,
    relations: &RelationsV1<'_>,
) -> Result<(), String> {
    if !tracked(item) {
        return Ok(());
    }
    let mut listed =
        relation_positions(relations.non_enclosing, rows.len(), rows.len()).filter(|&position| {
            rows.get(position)
                .is_some_and(|row| row.publication == Some(item.v4.stack_item_id))
        });
    let (Some(position), None) = (listed.next(), listed.next()) else {
        return Err("Drake row lost unique actual publication/payment".into());
    };
    let row_index = rows.get(position).expect("listed position in bounds").index;
    match state
        .engine
        .event_history
        .get(row_index as usize)
        .and_then(journal)
        .map(|row| &row.value)
    {
        Some(JournalV1::Published { item: i, .. } | JournalV1::Paid { item: i, .. })
            if i.as_ref() == item => {}
        _ => return Err("Drake published row changed".into()),
    }
    if relations.named(Some(position), RowReferenceV1::Removed).0 != 0 {
        return Err("Drake removed publication replayed".into());
    }
    Ok(())
}

impl Hash for JournalV1 {
    fn hash<H: Hasher>(&self, h: &mut H) {
        serde_json::to_vec(self)
            .expect("typed Drake journal serializes")
            .hash(h);
    }
}

#[cfg(test)]
mod replay_memo_tests {
    use super::*;

    #[test]
    fn a_key_every_validation_hits_outlives_twice_the_limit_of_newer_keys() {
        REPLAY_MEMO.with(|cache| *cache.borrow_mut() = ReplayMemo::default());
        let key = |n: usize| {
            let mut key = [0; 32];
            key[..8].copy_from_slice(&(n as u64).to_le_bytes());
            key
        };
        remember_replay(key(0));
        for n in 1..=2 * REPLAY_MEMO_LIMIT {
            assert!(replay_cached(&key(0)), "evicted after {n} keys");
            remember_replay(key(n));
        }
        assert!(!replay_cached(&key(1)));
        assert!(REPLAY_MEMO.with(|cache| cache.borrow().used.len()) <= REPLAY_MEMO_LIMIT);
    }
}
