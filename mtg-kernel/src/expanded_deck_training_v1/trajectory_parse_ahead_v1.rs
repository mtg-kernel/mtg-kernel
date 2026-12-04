//! Exact parse-ahead of published trajectory files.
//!
//! A native run parses every trajectory file it publishes twice more in the
//! same process: collection validation reads it as a `serde_json::Value` (its
//! episode assignment and learner sampler) and the update reads it as an
//! `ExpandedTrajectoryV1`. Both used to start only after the slowest game of
//! the collection. Now a collection worker with no game left to play starts a
//! helper thread that parses the files already published while the last
//! games run.
//!
//! Each reader still reads and verifies its file exactly as before, then asks
//! for the result of parsing its bytes. A result is kept with the bytes it was
//! parsed from and is returned only to a reader whose bytes are equal, and
//! only successful parses are kept, so a reader receives exactly what its own
//! parse would return. On any miss it parses as before, errors included. A
//! reader whose bytes are being parsed waits for that parse instead of
//! repeating it; one whose bytes are still queued parses them itself.
//!
//! A collection worker that serialized the trajectory itself hands both
//! results over with the bytes instead (`offer_serialized_v1`), since parsing
//! those bytes returns the same values; nothing is left for helpers to parse.

use super::*;
use crate::cpu_placement_v1::{self, HelperReservationV1, OwnerV1, RegistrationV1, RoleV1};
use std::collections::{HashMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;

/// Published bytes held for parsing and comparison at once: one full update
/// batch. Older entries are dropped first; their readers parse as before.
const PARSE_AHEAD_RETAINED_BYTES_V1: usize = MAX_BATCH_BYTES as usize;

/// Helper threads alive at once, across collections.
const PARSE_AHEAD_HELPERS_V1: usize = 64;

/// The collection workers' stack size; a trajectory parse recurses through
/// the decision records.
const PARSE_AHEAD_STACK_BYTES_V1: usize = 8 * 1024 * 1024;

/// The fields collection validation reads from a trajectory document.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CollectionTrajectoryFieldsV1 {
    pub(crate) episode: Value,
    pub(crate) learner_sampler: Option<String>,
    pub(crate) training_math: Option<String>,
    /// The `input_contract` member as written (`no_state_digest_v1`).
    pub(crate) input_contract: Option<Value>,
}

impl CollectionTrajectoryFieldsV1 {
    /// Validation's reads of a parsed document: a missing episode is `null`,
    /// a learner sampler or training math that is not a string counts as
    /// absent, and an input contract is read as written (an explicit `null`
    /// is not absent).
    pub(crate) fn of_document_v1(document: &Value) -> Self {
        let string = |field| {
            document
                .get(field)
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        Self {
            episode: document["episode"].clone(),
            learner_sampler: string("learner_sampler"),
            training_math: string("training_math"),
            input_contract: document.get("input_contract").cloned(),
        }
    }

    /// [`Self::of_document_v1`] of the bytes `serde_json::to_vec(trajectory)`
    /// writes, without parsing them: the episode holds only integers,
    /// strings, booleans and paths, so its value tree equals the parsed one,
    /// and the two strings are written exactly when present (training math
    /// as its identity, omitted for the default), as is the input contract,
    /// whose strings, integers and path form the same tree.
    fn of_trajectory_v1(trajectory: &ExpandedTrajectoryV1) -> Result<Self, String> {
        Ok(Self {
            episode: serde_json::to_value(&trajectory.episode).map_err(err)?,
            learner_sampler: trajectory.learner_sampler.clone(),
            training_math: trajectory.training_math.identity_v1().map(str::to_owned),
            input_contract: trajectory
                .input_contract
                .as_ref()
                .map(serde_json::to_value)
                .transpose()
                .map_err(err)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KindV1 {
    CollectionFields = 0,
    Trajectory = 1,
}

enum ParsedV1 {
    CollectionFields(CollectionTrajectoryFieldsV1),
    Trajectory(Box<ExpandedTrajectoryV1>),
}

/// A sealed file (`record_envelope_v1`) is parsed from its opened record
/// bytes, as its readers parse it.
fn parse_v1(kind: KindV1, bytes: &[u8]) -> Option<ParsedV1> {
    let bytes = record_envelope_v1::open_v1(bytes, MAX_FILE_BYTES).ok()?;
    let bytes = bytes.as_ref();
    match kind {
        KindV1::CollectionFields => serde_json::from_slice::<Value>(bytes).ok().map(|document| {
            ParsedV1::CollectionFields(CollectionTrajectoryFieldsV1::of_document_v1(&document))
        }),
        KindV1::Trajectory => serde_json::from_slice::<ExpandedTrajectoryV1>(bytes)
            .ok()
            .map(|trajectory| ParsedV1::Trajectory(Box::new(trajectory))),
    }
}

enum SlotV1 {
    Queued,
    Running,
    Ready(ParsedV1),
    Gone,
}

struct EntryV1 {
    bytes: Arc<Vec<u8>>,
    /// What the entry counts against the retained-bytes bound: its record
    /// length, which for a sealed file (`record_envelope_v1`) is the opened
    /// length, so held parses stay bounded as before.
    charge: usize,
    slots: [SlotV1; 2],
    /// Under CPU placement, the run that offered the bytes (None when
    /// unplaced). Only that run's helpers claim the entry's queued parses
    /// (L1 partition delta §3.2); a reader of the same bytes still takes the
    /// result, whichever run it belongs to.
    owner: Option<OwnerV1>,
}

#[derive(Default)]
struct StateV1 {
    /// Keyed by the bytes' SHA-256 (hex); a hit also compares the bytes.
    entries: HashMap<String, EntryV1>,
    /// Live keys in offer order, for dropping the oldest.
    order: VecDeque<String>,
    retained_bytes: usize,
    /// Validation reads first, so its parses run first.
    queues: [VecDeque<String>; 2],
    helpers: usize,
    #[cfg(test)]
    served: std::collections::BTreeSet<(String, u8)>,
}

impl StateV1 {
    fn remove_v1(&mut self, key: &str) {
        if let Some(entry) = self.entries.remove(key) {
            self.retained_bytes -= entry.charge;
            self.order.retain(|live| live != key);
        }
    }

    /// The next queued parse that `owner`'s run offered, marked running.
    /// Queued parses of other runs stay queued for their own helpers; keys
    /// whose parse is no longer queued are dropped from the queues.
    fn claim_v1(&mut self, owner: Option<OwnerV1>) -> Option<(String, KindV1, Arc<Vec<u8>>)> {
        for kind in [KindV1::CollectionFields, KindV1::Trajectory] {
            let queue = &mut self.queues[kind as usize];
            let mut index = 0;
            while index < queue.len() {
                match self.entries.get_mut(&queue[index]) {
                    Some(entry) if matches!(entry.slots[kind as usize], SlotV1::Queued) => {
                        if entry.owner != owner {
                            index += 1;
                            continue;
                        }
                        entry.slots[kind as usize] = SlotV1::Running;
                        let bytes = Arc::clone(&entry.bytes);
                        let key = queue.remove(index).expect("a queued key at its index");
                        return Some((key, kind, bytes));
                    }
                    _ => {
                        queue.remove(index);
                    }
                }
            }
        }
        None
    }

    /// Whether a parse that `owner`'s run offered is queued.
    fn has_queued_v1(&self, owner: Option<OwnerV1>) -> bool {
        [KindV1::CollectionFields, KindV1::Trajectory]
            .into_iter()
            .any(|kind| {
                self.queues[kind as usize].iter().any(|key| {
                    self.entries.get(key).is_some_and(|entry| {
                        entry.owner == owner && matches!(entry.slots[kind as usize], SlotV1::Queued)
                    })
                })
            })
    }

    /// Stores a finished parse if its entry still waits for it.
    fn finish_v1(
        &mut self,
        key: &str,
        kind: KindV1,
        bytes: &Arc<Vec<u8>>,
        parsed: Option<ParsedV1>,
    ) {
        if let Some(entry) = self
            .entries
            .get_mut(key)
            .filter(|entry| Arc::ptr_eq(&entry.bytes, bytes))
        {
            let slot = &mut entry.slots[kind as usize];
            if matches!(slot, SlotV1::Running) {
                *slot = parsed.map_or(SlotV1::Gone, SlotV1::Ready);
            }
        }
    }
}

struct ParseAheadV1 {
    state: Mutex<StateV1>,
    changed: Condvar,
}

fn shared_v1() -> &'static ParseAheadV1 {
    static SHARED: OnceLock<ParseAheadV1> = OnceLock::new();
    SHARED.get_or_init(|| ParseAheadV1 {
        state: Mutex::new(StateV1::default()),
        changed: Condvar::new(),
    })
}

fn lock_v1(shared: &ParseAheadV1) -> MutexGuard<'_, StateV1> {
    shared.state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Queues the bytes of a trajectory file just published under `sha256`.
pub(super) fn offer_v1(sha256: &str, bytes: impl Into<Arc<Vec<u8>>>) {
    insert_v1(sha256, bytes, [SlotV1::Queued, SlotV1::Queued]);
}

/// Whether a collection worker hands over the trajectory it serialized
/// instead of queueing its bytes for parsing: on unless
/// `MTG_KERNEL_PARSE_AHEAD_SEED=0`. Either way readers receive the same values.
fn seeding_enabled_v1() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("MTG_KERNEL_PARSE_AHEAD_SEED").map_or(true, |value| value != "0")
    })
}

/// `MTG_KERNEL_PARSE_AHEAD_SEED_CHECK=1` also parses every handed-over file
/// and fails the collection if either result differs from the handed-over one.
fn seed_check_enabled_v1() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("MTG_KERNEL_PARSE_AHEAD_SEED_CHECK").is_ok_and(|value| value == "1")
    })
}

/// [`offer_v1`] for `bytes` that are exactly `serde_json::to_vec(&trajectory)`:
/// both results are stored ready instead of being parsed from the bytes.
/// Every trajectory field is an integer, string, boolean, path or raw binary32
/// bit pattern, so parsing the bytes returns `trajectory` itself. Readers
/// still compare their own bytes with these in full before taking a result.
pub(super) fn offer_serialized_v1(
    sha256: &str,
    bytes: impl Into<Arc<Vec<u8>>>,
    trajectory: ExpandedTrajectoryV1,
) -> Result<(), String> {
    let bytes: Arc<Vec<u8>> = bytes.into();
    if !seeding_enabled_v1() {
        offer_v1(sha256, bytes);
        return Ok(());
    }
    let fields = CollectionTrajectoryFieldsV1::of_trajectory_v1(&trajectory)?;
    if seed_check_enabled_v1() {
        let parsed_fields = match parse_v1(KindV1::CollectionFields, &bytes) {
            Some(ParsedV1::CollectionFields(parsed)) => Some(parsed),
            _ => None,
        };
        ensure(
            parsed_fields.as_ref() == Some(&fields),
            "parse-ahead seed check: collection fields differ from the parsed file",
        )?;
        let parsed_trajectory = match parse_v1(KindV1::Trajectory, &bytes) {
            Some(ParsedV1::Trajectory(parsed)) => Some(parsed),
            _ => None,
        };
        ensure(
            parsed_trajectory.as_deref() == Some(&trajectory),
            "parse-ahead seed check: trajectory differs from the parsed file",
        )?;
    }
    insert_v1(
        sha256,
        bytes,
        [
            SlotV1::Ready(ParsedV1::CollectionFields(fields)),
            SlotV1::Ready(ParsedV1::Trajectory(Box::new(trajectory))),
        ],
    );
    Ok(())
}

/// What an entry is charged: its record length, or the capacity of the
/// buffer it keeps alive when that is larger.
fn retained_charge_v1(record_length: usize, capacity: usize) -> usize {
    record_length.max(capacity)
}

fn insert_v1(sha256: &str, bytes: impl Into<Arc<Vec<u8>>>, slots: [SlotV1; 2]) {
    let bytes: Arc<Vec<u8>> = bytes.into();
    // A plain file is charged its length, as before; a sealed one its record
    // length, and one whose header is unreadable is never held. The entry
    // shares the publisher's buffer and keeps its whole allocation alive, so
    // the insertion never charges it less than that allocation's capacity (a
    // plain record's buffer can carry spare capacity from its serializer).
    let Ok(charge) = record_envelope_v1::record_length_v1(&bytes, MAX_FILE_BYTES) else {
        return;
    };
    // The offering thread's run, under CPU placement.
    let owner = cpu_placement_v1::owner_v1();
    let shared = shared_v1();
    if insert_locked_v1(
        &mut lock_v1(shared),
        sha256,
        bytes,
        charge as usize,
        slots,
        owner,
    ) {
        // A reader waiting on a dropped entry parses its bytes itself.
        shared.changed.notify_all();
    }
}

/// Inserts an entry for a record of `record_length` bytes, offered under
/// `owner`'s run, into the locked store, charged what it keeps alive
/// (`retained_charge_v1`), dropping the oldest entries to make room. False
/// when it is not held (too large, or already there).
fn insert_locked_v1(
    state: &mut StateV1,
    sha256: &str,
    bytes: Arc<Vec<u8>>,
    record_length: usize,
    slots: [SlotV1; 2],
    owner: Option<OwnerV1>,
) -> bool {
    let charge = retained_charge_v1(record_length, bytes.capacity());
    if charge > PARSE_AHEAD_RETAINED_BYTES_V1 || state.entries.contains_key(sha256) {
        return false;
    }
    while state.retained_bytes + charge > PARSE_AHEAD_RETAINED_BYTES_V1 {
        let Some(oldest) = state.order.pop_front() else {
            break;
        };
        if let Some(entry) = state.entries.remove(&oldest) {
            state.retained_bytes -= entry.charge;
        }
    }
    state.retained_bytes += charge;
    state.order.push_back(sha256.to_owned());
    for (queue, slot) in state.queues.iter_mut().zip(&slots) {
        if matches!(slot, SlotV1::Queued) {
            queue.push_back(sha256.to_owned());
        }
    }
    state.entries.insert(
        sha256.to_owned(),
        EntryV1 {
            bytes,
            charge,
            slots,
            owner,
        },
    );
    true
}

/// Starts a helper thread for the queued parses, unless none are queued or
/// enough helpers run. A collection worker with no game left calls this, so
/// helpers take the cores the collection leaves idle.
///
/// Under CPU placement (L1 partition delta §3.2) the helper takes the
/// starting collector's role, batch and run, reserved before the spawn, so
/// that the run's detach waits for it. If the spawn fails, the dropped
/// closure releases that reservation at once. The helper claims only parses
/// its own run offered, and starts only if one is queued.
pub(super) fn start_helper_v1() {
    let shared = shared_v1();
    {
        let mut state = lock_v1(shared);
        if !state.has_queued_v1(cpu_placement_v1::owner_v1())
            || state.helpers >= PARSE_AHEAD_HELPERS_V1
        {
            return;
        }
        state.helpers += 1;
    }
    let reservation = cpu_placement_v1::child_v1(RoleV1::Collection)
        .map(cpu_placement_v1::ChildV1::reserve_helper_v1);
    #[cfg(test)]
    let spawned = if helper_spawn_fails_for_test_v1(reservation.as_ref()) {
        drop(reservation);
        Err(std::io::Error::other(
            "planned parse-ahead helper spawn failure",
        ))
    } else {
        thread::Builder::new()
            .name("trajectory-parse-ahead".into())
            .stack_size(PARSE_AHEAD_STACK_BYTES_V1)
            .spawn(move || helper_v1(shared, reservation))
    };
    #[cfg(not(test))]
    let spawned = thread::Builder::new()
        .name("trajectory-parse-ahead".into())
        .stack_size(PARSE_AHEAD_STACK_BYTES_V1)
        .spawn(move || helper_v1(shared, reservation));
    if spawned.is_err() {
        lock_v1(shared).helpers -= 1;
    }
}

/// A helper's exit, on return and on unwind: it deregisters from CPU
/// placement, then gives back its place among the store's helpers, and
/// releases its placement reservation as its very last act.
struct HelperExitV1 {
    shared: &'static ParseAheadV1,
    registration: RegistrationV1,
    reservation: Option<HelperReservationV1>,
}

impl Drop for HelperExitV1 {
    fn drop(&mut self) {
        self.registration.deregister_v1();
        lock_v1(self.shared).helpers -= 1;
        #[cfg(test)]
        if let Some(reservation) = self.reservation.as_ref() {
            *STORE_RELEASES_FOR_TEST_V1
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(reservation.controller_address_v1())
                .or_default() += 1;
        }
        self.shared.changed.notify_all();
        if let Some(reservation) = self.reservation.as_mut() {
            reservation.release_v1();
        }
    }
}

/// Releases a claimed parse even if the helper unwinds, so no reader waits
/// on it forever.
struct ClaimV1 {
    shared: &'static ParseAheadV1,
    key: String,
    kind: KindV1,
    bytes: Arc<Vec<u8>>,
}

impl Drop for ClaimV1 {
    fn drop(&mut self) {
        let mut state = lock_v1(self.shared);
        state.finish_v1(&self.key, self.kind, &self.bytes, None);
        self.shared.changed.notify_all();
    }
}

fn helper_v1(shared: &'static ParseAheadV1, reservation: Option<HelperReservationV1>) {
    let owner = reservation.as_ref().map(HelperReservationV1::owner_v1);
    let child = reservation.as_ref().map(HelperReservationV1::child_v1);
    // The exit guard exists before the helper registers, so a registration
    // that unwinds still gives back the helper's place among the store's
    // helpers, and then its reservation.
    let mut exit = HelperExitV1 {
        shared,
        registration: RegistrationV1::inert_v1(),
        reservation,
    };
    #[cfg(test)]
    hold_helper_for_test_v1(exit.reservation.as_ref());
    // First statement: register. A helper the generation check refuses
    // registered nothing and leaves the store's queue untouched.
    exit.registration = cpu_placement_v1::register_v1(child);
    if exit.registration.refused_v1() {
        return;
    }
    #[cfg(test)]
    if take_planned_v1(exit.reservation.as_ref(), |plan| {
        &mut plan.panics_after_registering
    }) {
        panic!("planned parse-ahead helper panic");
    }
    // Claim only this run's work. Take the queue lock before the placement
    // lock, which spans the generation check and the slot's transition to
    // Running. Detach releases the placement lock before draining helpers.
    loop {
        #[cfg(test)]
        cpu_placement_v1::worker_hook_for_test_v1(cpu_placement_v1::HookPointV1::BeforeParseClaim);
        let claimed = {
            let mut state = lock_v1(shared);
            exit.registration
                .claim_if_current_v1(|| state.claim_v1(owner))
        };
        let Some((key, kind, bytes)) = claimed else {
            break;
        };
        #[cfg(test)]
        record_claim_for_test_v1(&key, kind);
        let claim = ClaimV1 {
            shared,
            key,
            kind,
            bytes,
        };
        let parsed = catch_unwind(AssertUnwindSafe(|| parse_v1(claim.kind, &claim.bytes)))
            .ok()
            .flatten();
        let mut state = lock_v1(shared);
        state.finish_v1(&claim.key, claim.kind, &claim.bytes, parsed);
        drop(state);
        drop(claim);
    }
}

#[cfg(test)]
static HELPER_TEST_PLAN_V1: Mutex<HelperTestPlanV1> = Mutex::new(HelperTestPlanV1 {
    controller: 0,
    hold: None,
    fail_spawns: 0,
    panics_after_registering: 0,
});

/// Test plans for the parse-ahead helpers that one placement controller's
/// runs start (CPU placement tests): a gate each new helper waits at before
/// its first statement, spawns that fail, and helpers that panic once
/// registered. Other helpers ignore the plan.
#[cfg(test)]
pub(crate) struct HelperTestPlanV1 {
    /// The controller the plan applies to (its address), or 0 for none.
    pub(crate) controller: usize,
    pub(crate) hold: Option<Arc<(Mutex<bool>, Condvar)>>,
    pub(crate) fail_spawns: usize,
    pub(crate) panics_after_registering: usize,
}

#[cfg(test)]
pub(crate) fn helper_test_plan_v1() -> MutexGuard<'static, HelperTestPlanV1> {
    HELPER_TEST_PLAN_V1
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Whether the plan applies to a helper with this reservation.
#[cfg(test)]
fn planned_for_v1(plan: &HelperTestPlanV1, reservation: Option<&HelperReservationV1>) -> bool {
    reservation.is_some_and(|reservation| {
        plan.controller != 0 && reservation.controller_address_v1() == plan.controller
    })
}

/// Takes one planned event from a counter of the plan, for a helper the
/// plan applies to.
#[cfg(test)]
fn take_planned_v1(
    reservation: Option<&HelperReservationV1>,
    counter: impl FnOnce(&mut HelperTestPlanV1) -> &mut usize,
) -> bool {
    let mut plan = helper_test_plan_v1();
    if !planned_for_v1(&plan, reservation) {
        return false;
    }
    let count = counter(&mut plan);
    let planned = *count > 0;
    *count = count.saturating_sub(1);
    planned
}

#[cfg(test)]
fn helper_spawn_fails_for_test_v1(reservation: Option<&HelperReservationV1>) -> bool {
    take_planned_v1(reservation, |plan| &mut plan.fail_spawns)
}

#[cfg(test)]
fn hold_helper_for_test_v1(reservation: Option<&HelperReservationV1>) {
    let gate = {
        let plan = helper_test_plan_v1();
        planned_for_v1(&plan, reservation)
            .then(|| plan.hold.clone())
            .flatten()
    };
    if let Some(gate) = gate {
        let (open, opened) = &*gate;
        let mut open = open.lock().unwrap_or_else(PoisonError::into_inner);
        while !*open {
            open = opened.wait(open).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Queues `bytes` under `sha256` and starts a helper from the calling
/// thread, as an idle collection worker does.
#[cfg(test)]
pub(crate) fn offer_and_start_for_test_v1(sha256: &str, bytes: Vec<u8>) {
    offer_v1(sha256, bytes);
    start_helper_v1();
}

/// Queues `bytes` under `sha256` from the calling thread, as a collection
/// worker that publishes a trajectory does, without starting a helper.
#[cfg(test)]
pub(crate) fn offer_for_test_v1(sha256: &str, bytes: Vec<u8>) {
    offer_v1(sha256, bytes);
}

/// The prefix of the keys whose claims the CPU placement tests record.
#[cfg(test)]
pub(crate) const RECORDED_CLAIM_PREFIX_V1: &str = "cpu-placement-";

/// Claims of recorded keys: the key, the kind (0 for collection fields, 1
/// for the trajectory), and the claiming helper's controller (its address)
/// and run generation, None for an unplaced helper.
#[cfg(test)]
type ClaimRecordV1 = (String, u8, Option<usize>, Option<u64>);

#[cfg(test)]
static CLAIMS_FOR_TEST_V1: Mutex<Vec<ClaimRecordV1>> = Mutex::new(Vec::new());

#[cfg(test)]
fn record_claim_for_test_v1(key: &str, kind: KindV1) {
    use crate::cpu_placement_v1::test_support_v1::{current_controller_address_v1, current_v1};
    if key.starts_with(RECORDED_CLAIM_PREFIX_V1) {
        CLAIMS_FOR_TEST_V1
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((
                key.to_owned(),
                kind as u8,
                current_controller_address_v1(),
                current_v1().map(|(generation, _, _)| generation),
            ));
    }
}

/// Every recorded claim of `key`: its kind, and the claiming helper's
/// controller address and run generation (None for an unplaced helper).
#[cfg(test)]
pub(crate) fn claims_for_test_v1(key: &str) -> Vec<(u8, Option<usize>, Option<u64>)> {
    CLAIMS_FOR_TEST_V1
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|(claimed, ..)| claimed == key)
        .map(|(_, kind, controller, generation)| (*kind, *controller, *generation))
        .collect()
}

/// Helpers of one placement controller's runs (by its address) that gave
/// back their place among the store's helpers.
#[cfg(test)]
static STORE_RELEASES_FOR_TEST_V1: Mutex<std::collections::BTreeMap<usize, usize>> =
    Mutex::new(std::collections::BTreeMap::new());

/// How many helpers of the controller at `controller` gave back their place
/// among the store's helpers.
#[cfg(test)]
pub(crate) fn store_releases_for_test_v1(controller: usize) -> usize {
    STORE_RELEASES_FOR_TEST_V1
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&controller)
        .copied()
        .unwrap_or(0)
}

/// The parse of exactly `bytes`, if it was parsed ahead; waits while it is
/// being parsed. A queued parse is withdrawn and left to the caller.
fn take_v1(sha256: &str, bytes: &[u8], kind: KindV1) -> Option<ParsedV1> {
    let shared = shared_v1();
    let stored = Arc::clone(&lock_v1(shared).entries.get(sha256)?.bytes);
    // The very allocation the entry holds (a resident read of the bytes the
    // publisher shared) is equal without comparing it.
    let same_allocation = stored.as_ptr() == bytes.as_ptr() && stored.len() == bytes.len();
    if !same_allocation && stored.as_slice() != bytes {
        return None;
    }
    let mut state = lock_v1(shared);
    loop {
        let entry = state
            .entries
            .get_mut(sha256)
            .filter(|entry| Arc::ptr_eq(&entry.bytes, &stored))?;
        let slot = &mut entry.slots[kind as usize];
        if matches!(slot, SlotV1::Running) {
            state = shared
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            continue;
        }
        let parsed = match std::mem::replace(slot, SlotV1::Gone) {
            SlotV1::Ready(parsed) => Some(parsed),
            _ => None,
        };
        if entry.slots.iter().all(|slot| matches!(slot, SlotV1::Gone)) {
            state.remove_v1(sha256);
        }
        #[cfg(test)]
        if parsed.is_some() {
            state.served.insert((sha256.to_owned(), kind as u8));
        }
        return parsed;
    }
}

/// Collection validation's fields for exactly `bytes` (pinned as `sha256`),
/// if they were parsed ahead.
pub(crate) fn take_collection_fields_v1(
    sha256: &str,
    bytes: &[u8],
) -> Option<CollectionTrajectoryFieldsV1> {
    match take_v1(sha256, bytes, KindV1::CollectionFields)? {
        ParsedV1::CollectionFields(fields) => Some(fields),
        ParsedV1::Trajectory(_) => None,
    }
}

/// The update's trajectory for exactly `bytes` (pinned as `sha256`), if it was
/// parsed ahead.
pub(super) fn take_trajectory_v1(sha256: &str, bytes: &[u8]) -> Option<ExpandedTrajectoryV1> {
    match take_v1(sha256, bytes, KindV1::Trajectory)? {
        ParsedV1::Trajectory(trajectory) => Some(*trajectory),
        ParsedV1::CollectionFields(_) => None,
    }
}

/// Waits until no parse of `sha256` is queued or running, starting helpers
/// as needed.
#[cfg(test)]
pub(super) fn wait_until_parsed_for_test_v1(sha256: &str) {
    let started = std::time::Instant::now();
    loop {
        let pending = lock_v1(shared_v1())
            .entries
            .get(sha256)
            .is_some_and(|entry| {
                entry
                    .slots
                    .iter()
                    .any(|slot| matches!(slot, SlotV1::Queued | SlotV1::Running))
            });
        if !pending {
            return;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(120),
            "parse-ahead stalled"
        );
        start_helper_v1();
        thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Whether a reader received a parse-ahead result for `sha256`: collection
/// fields, then the trajectory.
#[cfg(test)]
pub(super) fn served_for_test_v1(sha256: &str) -> [bool; 2] {
    let state = lock_v1(shared_v1());
    [KindV1::CollectionFields, KindV1::Trajectory]
        .map(|kind| state.served.contains(&(sha256.to_owned(), kind as u8)))
}

#[cfg(test)]
mod tests;
