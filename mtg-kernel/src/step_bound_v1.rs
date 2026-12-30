//! Engine work bound (T17): a deterministic budget of internal engine steps
//! between two exposed decisions, including the preceding answer.
//!
//! Every consumer reaches its next decision through one driver: the harness
//! surfaces' `next_decision` (`surface_v2.rs`, `surface.rs`), which loop over
//! the engine's advance loop, or a direct call of
//! `engine::advance_until_decision`. The engine runs turn-based actions,
//! state-based actions, trigger placement and resolution until a player must
//! choose. A rules defect that repeats work without ever reaching a choice
//! would spin there forever, below every decision cap. The census runner, the
//! cube pod runner and trainer collection all reach the engine through these
//! drivers, so they all inherit the bound.
//!
//! **What counts.** One step is any of:
//!
//! - a pass of the advance loop (`engine::advance_without_linked_aura_v1`);
//! - an event committed to the history (`EventHistoryV1::push` and `insert`,
//!   the sink of every commit entry point);
//! - a pass of an inner loop that can repeat without returning to the advance
//!   loop ([`inner_pass`] or [`pass`]): the state-based-action sweep
//!   (`trigger::sba_fixed_point_with_protected_triggers`), trigger placement
//!   (`engine::drain_pending_triggers_or_decide`), effect-continuation frames
//!   (`effect::drive_resumable_in_departure_scope_v1`) and the Twinflame
//!   Tyrant combat menu (`twinflame_tyrant_v1::combat::drive`).
//!
//! Past [`STEP_BOUND_V1`] the engine records an ordinary halt,
//! `UnsupportedMechanic::StepBoundExceeded`, with the source of the item being
//! processed, and sessions report `engine_halted:StepBoundExceeded:source:N`.
//! The halt stands for the rest of the call: an error path that runs after an
//! inner loop stops and records another reason is overruled, and the driver
//! returns the bound halt.
//!
//! **Transient.** The budget lives in `EventHistoryV1`, whose equality, hash,
//! debug output and serialization read only the events, so no state bytes,
//! snapshot, state hash or golden change. A clone copies it, so a staged world
//! that replaces the live state carries the work it did. Deserialization
//! starts it empty. The driver clears it when it exposes a decision or
//! terminal. Answer application and the following automatic work share one
//! budget. Nothing here reads a clock or a thread in production.
//!
//! **Crossing signal.** Every charge returns the crossing as a typed value:
//! `EventHistoryV1::push`, `insert`, `try_extend` and `note_step_v1` return
//! [`ChargeV1`], and the pass helpers return the terminal or
//! [`BoundCrossedV1`]. `Result` is `#[must_use]`, so each charging site
//! either propagates the crossing with `?` to the boundary that owns the
//! world (a step, a driver call or a replay's staging), which settles it,
//! or names the one place it cannot ([`DeferCrossingV1::defer_crossing_v1`]:
//! a native routine that only returns `()`, whose enclosing boundary settles
//! the latched crossing). Past the bound the first crossing is latched: the
//! pass helpers take no further charge and return the terminal, and every
//! settlement returns the terminal it keeps (the bound halt with its first
//! source, an earlier halt, or a natural result), never "continue". On a
//! propagating path no menu, list, snapshot, clone, hash, replay, append or
//! game action runs between the crossing and its boundary. An in-driver
//! advance never returns an ordinary decision for a crossed interval.
//!
//! **Issued offers.** The driver keeps the exact decision it issues with
//! the world, with its issuer ([`IssuedOfferV1`]; transient like the
//! budget), including a decision a surface answers or reshapes itself.
//! `engine::step` settles an interval that already crossed before any work
//! and admits an answer only if that decision offers it, at every budget
//! level, before the answer's first charge. A world restored from bytes is a
//! legacy checkpoint without that evidence: its step first reissues the
//! decision through the metered driver (a crossing there settles with that
//! operation's source). A step with no issuance evidence at all (a world no
//! driver exposed, or whose decision an answer already consumed) is refused
//! without a charge.
//!
//! **Mandatory loops.** A mandatory loop that is real under the rules is a
//! draw (rule 104.4b). The surface's detector (#957) tracks consecutive
//! forced transitions across surface calls. An engine-legal alternative
//! resets the proof, even if the harness suppresses that option. A loop
//! that keeps doing work within one decision interval without a proved
//! draw can exhaust the T17 budget.

use crate::engine::{Decision, UnsupportedMechanic};
use crate::event_history_v1::{ProcessingSourceV1, StepBudgetV1};
use crate::ids::ObjectId;
use crate::state::GameState;

/// Largest number of internal steps one driver call may take before the
/// engine halts: 2^16 = 65,536.
///
/// **Basis.** Measured on the Vintage Cube census (byte-check-1 drafts 50 to
/// 99 and fence-trial-1 draft 706, 1,428 games, 1,443,534 driver calls, with
/// full histograms; maxima only for all 2,385 games played): the largest
/// count of one call was 66, p99.99 29, p99.9 15, p99 7, median 1. The long
/// legal games (a 16,384-decision Zirda and Basalt Monolith game with a
/// roughly 1,700-item stack) stay at or below 66, since each priority pass
/// returns a decision. 2^16 is about 1,000 times the observed maximum.
/// The inner-loop passes counted since that measurement add at most a few
/// steps per call (at most 3 SBA sweeps and 2 trigger collections per call
/// were measured).
///
/// **Mandatory-loop draws.** The forced-loop detector (#957) hashes nothing
/// for its first 1,024 consecutive forced transitions, then finds a loop
/// of period `p` within about `4p` more. The detector preserves its proof
/// across exposed pass-only windows. T17 meters each decision interval
/// separately.
pub const STEP_BOUND_V1: u64 = 1 << 16;

#[cfg(test)]
thread_local! {
    static BOUND_OVERRIDE_V1: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
}

/// Runs `f` with a lower bound on this thread (tests only).
#[cfg(test)]
pub(crate) fn with_bound_v1<T>(bound: u64, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<u64>);
    impl Drop for Restore {
        fn drop(&mut self) {
            BOUND_OVERRIDE_V1.with(|cell| cell.set(self.0));
        }
    }
    let _restore = Restore(BOUND_OVERRIDE_V1.with(|cell| cell.replace(Some(bound))));
    f()
}

#[inline]
fn bound() -> u64 {
    #[cfg(test)]
    if let Some(bound) = BOUND_OVERRIDE_V1.with(std::cell::Cell::get) {
        return bound;
    }
    STEP_BOUND_V1
}

/// A site where a test injects a loop that never reaches a decision.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InjectedLoopV1 {
    /// The advance loop restarts without doing anything, every pass: a step
    /// that re-triggers itself and never reaches priority.
    AdvancePass,
    /// The state-based-action sweep reports a change it did not make, every
    /// sweep: an inner fixed point that never commits and never returns to
    /// the advance loop.
    SbaFixedPoint,
}

#[cfg(test)]
thread_local! {
    static INJECTED_LOOP_V1: std::cell::Cell<Option<(InjectedLoopV1, u32)>> =
        const { std::cell::Cell::new(None) };
}

/// Runs `f` with a loop injected at `site` from turn `from_turn` on, on
/// this thread (tests only). The trigger reads only the game state, so a
/// restored game loops at the same point.
#[cfg(test)]
pub(crate) fn with_injected_loop_v1<T>(
    site: InjectedLoopV1,
    from_turn: u32,
    f: impl FnOnce() -> T,
) -> T {
    struct Restore(Option<(InjectedLoopV1, u32)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            INJECTED_LOOP_V1.with(|cell| cell.set(self.0));
        }
    }
    let _restore = Restore(INJECTED_LOOP_V1.with(|cell| cell.replace(Some((site, from_turn)))));
    f()
}

/// Whether a test loop is injected at `site` in this state (tests only).
#[cfg(test)]
pub(crate) fn injected_loop_v1(state: &GameState, site: InjectedLoopV1) -> bool {
    INJECTED_LOOP_V1
        .with(std::cell::Cell::get)
        .is_some_and(|(armed, from_turn)| {
            armed == site
                && state.turn >= from_turn
                && state.engine.halted.is_none()
                && !state.players.iter().any(|player| player.has_lost)
        })
}

#[cfg(test)]
thread_local! {
    static DRIVER_COUNTS_V1: std::cell::RefCell<Vec<u64>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The step count of every driver call returned on this thread since the
/// last take, in order (tests only).
#[cfg(test)]
pub(crate) fn take_driver_counts_v1() -> Vec<u64> {
    DRIVER_COUNTS_V1.with(|counts| std::mem::take(&mut *counts.borrow_mut()))
}

/// What a driver returns when its call exhausted the budget.
pub(crate) trait BoundHaltV1 {
    /// The issuer of the decisions this driver exposes.
    const ISSUER: IssuerV1;
    fn terminal_v1(decision: Decision) -> Self;
    /// The engine decision this result issues, which the next `step` answer
    /// is validated against (`None` for a surface-only reshaping, whose
    /// engine decision the surface's in-driver advance already recorded).
    fn issued_v1(&self) -> Option<&Decision>;
}

impl BoundHaltV1 for Decision {
    const ISSUER: IssuerV1 = IssuerV1::Engine;
    fn terminal_v1(decision: Decision) -> Self {
        decision
    }
    fn issued_v1(&self) -> Option<&Decision> {
        Some(self)
    }
}

impl BoundHaltV1 for crate::surface::SurfaceDecision {
    const ISSUER: IssuerV1 = IssuerV1::Surface;
    fn terminal_v1(decision: Decision) -> Self {
        Self::Decision(decision)
    }
    /// Never the surface's own result: a surface exposes the engine decision
    /// its in-driver advance recorded, or a reshaping of it (per-attacker
    /// blocks, single discard picks, optional-cost stages, a capped menu),
    /// and the engine answer it finally applies answers that engine decision.
    fn issued_v1(&self) -> Option<&Decision> {
        None
    }
}

/// Who issued the decision the next answer is validated against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IssuerV1 {
    /// The engine driver: `engine::advance_until_decision`, or the in-driver
    /// advance of an enclosing driver call.
    Engine,
    /// A harness surface's driver call exposed it. A decision the surface
    /// answers itself (a forced answer) or reshapes (its final engine answer
    /// applied by the surface) stays on record from the surface's in-driver
    /// advance.
    Surface,
    /// A restored legacy checkpoint's metered driver advance reissued it
    /// before any answer was accepted.
    Reissued,
    /// An validated replay of a saved checkpoint rebuilt it for a world
    /// that replaces the issued one (a sampled search world).
    #[cfg_attr(not(feature = "limited-fdn-fixtures"), allow(dead_code))]
    Replayed,
    /// A sampled search world's root, rebound in place without a fresh
    /// advance (a repeated advance can append enclosing-operation rows):
    /// the rebound revealed-discard menu of the sampled hand.
    #[cfg_attr(not(feature = "limited-fdn-fixtures"), allow(dead_code))]
    Sampled,
}

/// The exact decision the next answer must be a member of, its issuer, and
/// the world it was issued for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct IssuedOfferV1 {
    pub(crate) decision: Decision,
    /// Kept with the offer as its provenance; admission matches the decision.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) issuer: IssuerV1,
    /// The world binding: an offer whose world was since changed outside
    /// the engine (between issuing and answering) is not evidence for the
    /// world now answering, which then reissues like a restored checkpoint.
    pub(crate) world: IssuedWorldV1,
}

/// A fingerprint of the world an offer was issued for: zones, priority,
/// pools, life, pending engine work and each object's battlefield state.
/// The engine never changes the world between issuing a decision and
/// receiving its answer, so in play it always matches; a change made outside
/// the engine (a hand-edited or altered world) changes it. Transient like
/// the offer; a deterministic in-process hash, never persisted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct IssuedWorldV1(u64);

impl IssuedWorldV1 {
    pub(crate) fn of(state: &GameState) -> Self {
        use std::hash::{Hash, Hasher};
        #[cfg(test)]
        if work_exceeded_v1(state) {
            late_fingerprints_v1::note();
        }
        let mut hasher = std::hash::DefaultHasher::new();
        (
            state.turn,
            state.step,
            state.active_player,
            state.priority_player,
        )
            .hash(&mut hasher);
        (state.stack.len(), state.exile.len(), state.objects.len()).hash(&mut hasher);
        let engine = &state.engine;
        (
            engine.event_history.len(),
            engine.priority_passes,
            engine.pending_triggers.len(),
            engine.active_replacements.len(),
            engine.pending_cast.is_some(),
            engine.pending_activation.is_some(),
            engine.pending_effect.is_some(),
            engine.pending_discard.is_some(),
            engine.pending_land_play.is_some(),
            engine.halted.is_some(),
        )
            .hash(&mut hasher);
        for player in &state.players {
            (
                player.life,
                player.mana_pool,
                player.lands_played_this_turn,
                player.hand.len(),
                player.battlefield.len(),
                player.graveyard.len(),
                player.library.len(),
            )
                .hash(&mut hasher);
        }
        for (id, object) in state.objects.iter() {
            (
                id,
                object.zone,
                object.controller,
                object.tapped,
                object.summoning_sick,
                object.damage,
                object.attachments.len(),
            )
                .hash(&mut hasher);
        }
        Self(hasher.finish())
    }
}

/// World fingerprints taken while an interval had crossed (tests only): a
/// fingerprint visits every object, so none may follow a crossing.
#[cfg(test)]
pub(crate) mod late_fingerprints_v1 {
    use std::cell::Cell;

    thread_local! {
        static LATE: Cell<u64> = const { Cell::new(0) };
    }

    pub(super) fn note() {
        LATE.with(|late| late.set(late.get() + 1));
    }

    /// The count since the last take, and clears it.
    pub(crate) fn take() -> u64 {
        LATE.with(|late| late.replace(0))
    }
}

/// State writes made while an interval had crossed, by site (tests only): a
/// write a commit records belongs before the commit's crossing charge, so
/// none may follow a crossing.
#[cfg(test)]
pub(crate) mod late_writes_v1 {
    use std::cell::RefCell;

    thread_local! {
        static SITES: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    }

    /// Notes `site` when `state`'s interval already crossed.
    pub(crate) fn note_if_crossed(state: &crate::state::GameState, site: &'static str) {
        if super::work_exceeded_v1(state) {
            SITES.with(|sites| sites.borrow_mut().push(site));
        }
    }

    /// Notes `site` when a preview's meter already crossed: a read that
    /// must not follow the crossing of the preview it belongs to.
    pub(crate) fn note_if_meter_crossed(meter: &super::PreviewMeterV1, site: &'static str) {
        if meter.crossed() {
            SITES.with(|sites| sites.borrow_mut().push(site));
        }
    }

    /// The sites since the last take, and clears them.
    #[allow(dead_code)] // Its users are feature-gated sweeps.
    pub(crate) fn take() -> Vec<&'static str> {
        SITES.with(|sites| std::mem::take(&mut *sites.borrow_mut()))
    }
}

/// Size-dependent reads reached after the interval crossed (tests only).
#[cfg(test)]
pub(crate) mod late_reads_v1 {
    use std::cell::RefCell;

    thread_local! {
        static SITES: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    }

    pub(crate) fn note_if_crossed(state: &crate::state::GameState, site: &'static str) {
        if super::work_exceeded_v1(state) {
            SITES.with(|sites| sites.borrow_mut().push(site));
        }
    }

    /// Returns and clears the recorded sites.
    #[cfg(any(
        feature = "eternal-fixtures",
        all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        )
    ))]
    pub(crate) fn take() -> Vec<&'static str> {
        SITES.with(|sites| std::mem::take(&mut *sites.borrow_mut()))
    }
}

/// A world's issuance evidence. Transient exactly like the budget: kept in
/// `EventHistoryV1`, copied by a clone (an in-process snapshot keeps its
/// evidence), never serialized, hashed, compared or printed.
#[derive(Clone, Debug, Default)]
pub(crate) enum IssuanceV1 {
    /// Nothing on record: no driver exposed this world, or an answer
    /// consumed the decision it issued. A step is refused uncharged.
    #[default]
    Unissued,
    /// Restored from bytes, a legacy checkpoint without evidence: the next
    /// step reissues the decision through the metered driver first.
    Restored,
    /// The exact offer, with its issuer.
    Issued(std::sync::Arc<IssuedOfferV1>),
    /// The terminal a crossed interval returned (the bound halt with its
    /// first source, or the earlier halt or natural result that kept
    /// precedence), kept once by the driver that returned it, as it is: no
    /// world fingerprint or other work follows the crossing. A terminal
    /// admits no answer.
    Terminal(#[cfg_attr(not(test), allow(dead_code))] std::sync::Arc<Decision>),
}

impl IssuanceV1 {
    pub(crate) fn offer(&self) -> Option<&IssuedOfferV1> {
        match self {
            Self::Issued(offer) => Some(offer),
            Self::Unissued | Self::Restored | Self::Terminal(_) => None,
        }
    }
}

/// Keep `decision` as the exact offer of this world, issued by `issuer`.
#[inline]
pub(crate) fn record_issued_v1(state: &mut GameState, decision: Decision, issuer: IssuerV1) {
    let world = IssuedWorldV1::of(state);
    state
        .engine
        .event_history
        .set_issuance_v1(IssuanceV1::Issued(std::sync::Arc::new(IssuedOfferV1 {
            decision,
            issuer,
            world,
        })));
}

/// Records an overrun even when the last charged operation was a history
/// append and the caller is about to return without another loop pass.
pub(crate) fn record_overrun_v1(state: &mut GameState) -> Option<ObjectId> {
    record_overrun_at(state, None)
}

/// The work a replay or a discarded copy hands back to the world it ran for
/// (round 5, ruling 1): its steps and, when it crossed, the source its
/// crossing names, as data. Never the terminal fields of its own world or
/// meter (`halted`, `halt_before_overrun`, `halt_source`): only
/// [`settle_carried_work_v1`] decides the receiving world's terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CarriedWorkV1 {
    steps: u64,
    source: Option<ObjectId>,
}

impl CarriedWorkV1 {
    /// The steps of `meter`, the final meter of a replay or a discarded copy,
    /// and the crossing source it recorded, if any. Without a recorded source
    /// the receiving world's settlement names its own.
    pub(crate) fn recorded(meter: crate::event_history_v1::StepBudgetV1) -> Self {
        Self {
            steps: meter.steps,
            source: (meter.steps > bound())
                .then_some(meter.halt_source)
                .flatten(),
        }
    }

    /// Steps only: the receiving caller settles a crossing at its own source.
    pub(crate) fn steps(steps: u64) -> Self {
        Self {
            steps,
            source: None,
        }
    }

    /// A reconstruction replay's work: past the bound, the source its
    /// crossing names is the one it recorded, else the one its world (when it
    /// left one) names, `operation` first.
    fn reconstructed(
        meter: crate::event_history_v1::StepBudgetV1,
        replay: Option<&GameState>,
        operation: Option<ObjectId>,
    ) -> Self {
        Self {
            steps: meter.steps,
            source: (meter.steps > bound()).then(|| {
                meter
                    .halt_source
                    .or_else(|| halt_source(replay, meter, operation))
                    .unwrap_or(ObjectId(0))
            }),
        }
    }
}

/// The one settlement of a receiving meter after carried work (round 5,
/// ruling 2). `budget` meters `world`: its own budget, or the frame that
/// meters it. Only the work's steps are added. Past the bound, `world`'s
/// terminal is, in order:
/// 1. a bound halt it already recorded, whose first source stays: a crossed
///    interval takes no further write (a halt set after that crossing does
///    not replace it, `a_bound_halt_stands_over_a_later_halt_reason`);
/// 2. its own halt, read from `world` now (the work ran on a copy, so the
///    halt preceded it), kept as the halt before the crossing;
/// 3. its natural result (a loss by one or both players, or the 104.4b
///    draw);
/// 4. otherwise the crossing, with the work's source when it names one
///    (else the caller's settlement names its own).
///
/// No other site writes a receiving world's terminal fields from carried
/// work. Returns whether `budget` is past the bound.
pub(crate) fn settle_carried_work_v1(
    world: &GameState,
    budget: &mut crate::event_history_v1::StepBudgetV1,
    carried: CarriedWorkV1,
) -> bool {
    if budget_crossed_v1(*budget).is_err()
        || matches!(
            world.engine.halted,
            Some((UnsupportedMechanic::StepBoundExceeded, _))
        )
    {
        return true;
    }
    budget.steps = budget.steps.max(carried.steps);
    if budget.steps <= bound() {
        return false;
    }
    if let Some(halt) = world.engine.halted {
        budget.halt_before_overrun.get_or_insert(halt);
    } else if crate::engine::check_game_over(world).is_none() {
        if let Some(source) = carried.source {
            budget.halt_source = Some(source);
        }
    }
    true
}

/// [`settle_carried_work_v1`] on `state`'s own budget. Returns whether the
/// interval is past the bound; the caller's settlement records the terminal.
pub(crate) fn carry_work_v1(state: &mut GameState, carried: CarriedWorkV1) -> bool {
    let mut budget = state.engine.event_history.step_budget_v1();
    let crossed = settle_carried_work_v1(state, &mut budget, carried);
    state.engine.event_history.set_step_budget_v1(budget);
    crossed
}

/// Charge a replay's or a discarded copy's work even if its proposed game
/// changes are discarded: its steps and its recorded crossing source only
/// ([`carry_work_v1`]), then the crossing recorded on `state`.
pub(crate) fn carry_replay_budget_v1(
    state: &mut GameState,
    budget: crate::event_history_v1::StepBudgetV1,
) -> Option<ObjectId> {
    carry_work_v1(state, CarriedWorkV1::recorded(budget));
    record_overrun_v1(state)
}

/// A native transaction may discard the staged changes on refusal. Carry
/// its charged work either way, with terminal precedence checked on the
/// world where the work actually ran. The staged work ran marked as a
/// driver world when `state` is one ([`mark_driver_copy_v1`], #1093).
pub(crate) fn carry_staged_work_v1(state: &mut GameState, staged: &mut GameState) -> bool {
    let live_budget = state.engine.event_history.step_budget_v1();
    // A staged transaction may already have removed the resolving object
    // when its append crosses the bound. The live origin still names it.
    let overrun = if work_exceeded_v1(staged) {
        let source = halt_source(
            Some(staged),
            staged.engine.event_history.step_budget_v1(),
            None,
        )
        .or_else(|| halt_source(Some(state), live_budget, None));
        record_overrun_at(staged, source)
    } else {
        record_overrun_v1(staged)
    };
    let staged_budget = staged.engine.event_history.step_budget_v1();
    if overrun.is_none() && staged_budget.steps > bound() {
        // An earlier halt or natural result keeps the staged world as it
        // stood at the crossing: the copy is adopted whole.
        std::mem::swap(state, staged);
        return true;
    }
    // Only the work is transferred: its steps and its crossing's source
    // (round 5, ruling 1). The receiving world keeps its own meter
    // otherwise, scopes and terminal fields included.
    let crossed = carry_work_v1(
        state,
        CarriedWorkV1 {
            steps: staged_budget.steps,
            source: overrun,
        },
    );
    if crossed {
        record_overrun_v1(state);
    }
    crossed
}

/// Runs a native transaction on a staged copy of `state`: work whose
/// refusal must leave the world unchanged. Success adopts the staged world
/// as it stands, a crossing latched inside it included (the caller stops at
/// that latch). An early exit, a refusal or a crossing, discards the staged
/// changes but first carries the staged work back (round 21, A1):
/// [`carry_staged_work_v1`] keeps every charge it made and settles a
/// crossing on `state`. A refusal that follows a crossing returns the
/// crossing, which is then latched in `state`'s meter. The staged world is
/// a driver world when `state` is one (#1093).
pub(crate) fn staged_transaction_v1<T>(
    state: &mut GameState,
    work: impl FnOnce(&mut GameState) -> Result<T, StopV1>,
) -> Result<T, StopV1> {
    let mut staged = state.clone();
    match on_driver_copy_v1(state, &mut staged, work) {
        Ok(value) => {
            *state = staged;
            Ok(value)
        }
        Err(stop) => {
            if carry_staged_work_v1(state, &mut staged) {
                return Err(StopV1::Crossed(BoundCrossedV1(())));
            }
            debug_assert!(
                !matches!(stop, StopV1::Crossed(_)),
                "a staged crossing reached no meter: the transaction's world did not cross"
            );
            Err(stop)
        }
    }
}

/// Runs a proposed effect on its staged world. A nested preview may settle
/// the first crossing there while the caller holds the resolving item. The
/// staged world is a driver world when `live` is one (#1093).
pub(crate) fn try_staged_effect_v1(
    live: &mut GameState,
    staged: &mut GameState,
    source: ObjectId,
    run: impl FnOnce(&mut GameState) -> ChargeV1,
) -> ChargeV1 {
    staged
        .engine
        .event_history
        .set_staged_effect_source_v1(Some(source));
    let charge = on_driver_copy_v1(live, staged, run);
    if charge.is_err() {
        carry_staged_work_v1(live, staged);
    } else {
        let enclosing = live
            .engine
            .event_history
            .step_budget_v1()
            .staged_effect_source;
        staged
            .engine
            .event_history
            .set_staged_effect_source_v1(enclosing);
    }
    charge
}

/// A batch may run inside a quote or while its caller holds the resolving item.
pub(crate) fn batch_effect_source_v1(state: &GameState) -> Option<ObjectId> {
    let budget = state.engine.event_history.step_budget_v1();
    budget
        .staged_effect_source
        .or_else(|| crate::eternal_premodern_p3d_v1::resolving_source(state))
        .or(budget.resolving_source)
}

/// The terminal of an interval that crossed, settled on `state`: the bound
/// halt with its first source, or the earlier halt or natural result that
/// keeps precedence. `None` only when nothing crossed.
pub(crate) fn crossed_terminal_v1(state: &mut GameState) -> Option<Decision> {
    crossed_terminal_at_v1(state, None)
}

pub(crate) fn crossed_terminal_at_v1(
    state: &mut GameState,
    source: Option<ObjectId>,
) -> Option<Decision> {
    // Also the state-aware boundary that snapshots an earlier halt.
    if record_overrun_at(state, source).is_none() && !work_exceeded_v1(state) {
        return None;
    }
    Some(
        bound_terminal::<Decision>(state)
            .or_else(|| {
                state
                    .engine
                    .halted
                    .map(|(mechanic, source)| Decision::Halted { mechanic, source })
            })
            .unwrap_or(Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source: ObjectId(0),
            }),
    )
}

/// Set a mechanic halt in a path that may still do metered cleanup. Record
/// its precedence before a later append can cross the limit.
pub(crate) fn establish_halt_v1(
    state: &mut GameState,
    halt: (UnsupportedMechanic, ObjectId),
) -> (UnsupportedMechanic, ObjectId) {
    if let Some(source) = record_overrun_v1(state) {
        return (UnsupportedMechanic::StepBoundExceeded, source);
    }
    let mut budget = state.engine.event_history.step_budget_v1();
    if budget.steps <= bound() {
        budget.halt_before_overrun = Some(halt);
        state.engine.event_history.set_step_budget_v1(budget);
    } else if let Some(previous) = budget.halt_before_overrun {
        return previous;
    } else if crate::engine::check_game_over(state).is_some() {
        // The natural result that stands at the crossing keeps precedence:
        // no halt is set over it (round 5, ruling 3).
        return halt;
    }
    state.engine.halted = Some(halt);
    halt
}

fn record_overrun_at(state: &mut GameState, active_source: Option<ObjectId>) -> Option<ObjectId> {
    let budget = state.engine.event_history.step_budget_v1();
    let previous = budget.halt_source.or(match state.engine.halted {
        Some((UnsupportedMechanic::StepBoundExceeded, source)) => Some(source),
        _ => None,
    });
    let source = match previous {
        Some(source) => source,
        None if budget.steps > bound() => {
            if let Some(halt) = budget.halt_before_overrun {
                state.engine.halted = Some(halt);
                return None;
            }
            if crate::engine::check_game_over(state).is_some() {
                return None;
            }
            halt_source(Some(state), budget, active_source).unwrap_or(ObjectId(0))
        }
        None => {
            // At a state-aware boundary we can still observe a halt which
            // happened before any subsequent append crosses the limit.
            if let Some(halt) = state.engine.halted {
                let mut budget = budget;
                budget.halt_before_overrun.get_or_insert(halt);
                state.engine.event_history.set_step_budget_v1(budget);
            }
            return None;
        }
    };
    state.engine.event_history.record_step_bound_halt_v1(source);
    state.engine.halted = Some((UnsupportedMechanic::StepBoundExceeded, source));
    Some(source)
}

/// Runs `work` for an object whose ID can identify it in a bound halt.
pub(crate) fn with_processing_source_v1<T>(
    state: &mut GameState,
    source: ObjectId,
    work: impl FnOnce(&mut GameState) -> T,
) -> T {
    debug_assert_ne!(source, ObjectId(0));
    with_processing_scope_v1(state, ProcessingSourceV1::Known(source), work)
}

/// Runs `work` for a real object, including an object allocated at slot zero.
/// Whole checkpoints with no selected object run without this scope.
pub(crate) fn with_processing_object_v1<T>(
    state: &mut GameState,
    object: ObjectId,
    work: impl FnOnce(&mut GameState) -> T,
) -> T {
    if object == ObjectId(0) {
        with_processing_scope_v1(state, ProcessingSourceV1::Unknown, work)
    } else {
        with_processing_source_v1(state, object, work)
    }
}

fn with_processing_scope_v1<T>(
    state: &mut GameState,
    source: ProcessingSourceV1,
    work: impl FnOnce(&mut GameState) -> T,
) -> T {
    let mut budget = state.engine.event_history.step_budget_v1();
    let previous = budget.processing_source.replace(source);
    state.engine.event_history.set_step_budget_v1(budget);
    let result = work(state);
    let mut budget = state.engine.event_history.step_budget_v1();
    budget.processing_source = previous;
    state.engine.event_history.set_step_budget_v1(budget);
    result
}

/// Mark the item selected by a resolution or resume, even while its row is
/// held off the stack. Settle a deferred crossing before restoring the caller.
pub(crate) fn with_resolving_source_v1<T>(
    state: &mut GameState,
    source: ObjectId,
    work: impl FnOnce(&mut GameState) -> T,
) -> T {
    let mut budget = state.engine.event_history.step_budget_v1();
    // No resolution runs inside a processing scope: the scope would outrank
    // the mark, and the settlement below would name the scope's object.
    debug_assert!(
        budget.processing_source.is_none(),
        "a resolution or resume ran inside a processing scope"
    );
    let previous = budget.resolving_source.replace(source);
    state.engine.event_history.set_step_budget_v1(budget);
    let result = work(state);
    if let Err(crossed) = crossed_v1(state) {
        crossed.settle(state);
    }
    let mut budget = state.engine.event_history.step_budget_v1();
    budget.resolving_source = previous;
    state.engine.event_history.set_step_budget_v1(budget);
    result
}

/// Replays a saved resolution of `source` as it ran live: under its
/// resolution mark, outside any processing scope. A replayed world takes
/// its scopes from the validating frame's meter; a live resolution never
/// runs in a processing scope (see [`with_resolving_source_v1`]), so the
/// inherited scope is set aside for the replay and restored after it.
pub(crate) fn as_live_resolution_v1<T>(
    replay: &mut GameState,
    source: ObjectId,
    work: impl FnOnce(&mut GameState) -> T,
) -> T {
    let mut budget = replay.engine.event_history.step_budget_v1();
    let inherited = budget.processing_source.take();
    replay.engine.event_history.set_step_budget_v1(budget);
    let result = with_resolving_source_v1(replay, source, work);
    let mut budget = replay.engine.event_history.step_budget_v1();
    budget.processing_source = inherited;
    replay.engine.event_history.set_step_budget_v1(budget);
    result
}

/// The meter of a discarded preview: scratch copies of the live world that
/// the preview pays on. A carried meter starts at the live interval's steps
/// and adds each scratch copy's work to it, so the owner keeps the
/// preview's charges (R10: a discarded preview carries its charges back)
/// and the first crossing ends the preview: nothing after it may run. A
/// detached meter starts at zero and is never carried: the read-only,
/// uncharged checks before an answer's admission (round 9). A carried
/// meter's scratch copies are driver worlds while they run when the live
/// world it carries to is one (#1093); a detached meter's never are.
pub(crate) struct PreviewMeterV1 {
    steps: std::cell::Cell<u64>,
    driver: bool,
}

impl PreviewMeterV1 {
    pub(crate) fn carried(state: &GameState) -> Self {
        Self {
            steps: std::cell::Cell::new(state.engine.event_history.step_budget_v1().steps),
            driver: is_driver_world_v1(state),
        }
    }

    pub(crate) fn detached() -> Self {
        Self {
            steps: std::cell::Cell::new(0),
            driver: false,
        }
    }

    /// Runs `work` on `scratch` from this meter's steps and keeps the steps
    /// it spent. Only the steps are kept: the scratch copy's own crossing
    /// source (`halt_source`) and halt are discarded with it. A preview's
    /// crossing ends the preview, and its owner settles that crossing at its
    /// own source ([`Self::carry_to`], then the caller's `stop_crossed_at_v1`),
    /// as for every discarded preview (round 3, advisory).
    pub(crate) fn run<T>(
        &self,
        scratch: &mut GameState,
        work: impl FnOnce(&mut GameState) -> T,
    ) -> T {
        let mut budget = scratch.engine.event_history.step_budget_v1();
        budget.steps = self.steps.get();
        scratch.engine.event_history.set_step_budget_v1(budget);
        let mut scratch = DriverWorldV1::marked_if(self.driver, scratch);
        let result = work(&mut scratch);
        self.steps
            .set(scratch.engine.event_history.step_budget_v1().steps);
        result
    }

    /// The preview's work crossed the bound: it stops at once.
    pub(crate) fn crossed(&self) -> bool {
        self.steps.get() > bound()
    }

    /// Carries the preview's steps to the live world. True when they
    /// crossed: the caller settles at its own source and stops. An interval
    /// that already crossed takes no further write: the carry only reports
    /// the crossing (round 13, A-Da:A165).
    pub(crate) fn carry_to(&self, state: &mut GameState) -> bool {
        carry_work_v1(state, CarriedWorkV1::steps(self.steps.get()))
    }
}

/// Event appends may cross the budget between two metered loop passes.
#[inline]
pub(crate) fn work_exceeded_v1(state: &GameState) -> bool {
    let budget = state.engine.event_history.step_budget_v1();
    budget.steps > bound() || budget.halt_source.is_some()
}

/// Proof that a metered charge crossed the bound (or that an earlier charge
/// of this interval did). Only this module constructs it, and it is
/// `#[must_use]`: every charge ([`ChargeV1`] from a history append or
/// `note_step_v1`, [`crossed_v1`], [`inner_pass`], [`effect_frame`]) gives a
/// `Result` its site must handle. A path propagates it with `?` to the
/// boundary that owns the world, which consumes it with [`Self::settle`]
/// (or [`Self::settle_unstaged`] when no world was staged). Between the
/// crossing and that boundary the path does no further menu, list, snapshot,
/// clone, hash, replay, append or game action.
#[must_use = "a step-bound crossing must propagate to its settlement"]
#[derive(Debug, PartialEq, Eq)]
pub struct BoundCrossedV1(());

/// The result of one metered charge: `Err` once this charge or an earlier
/// one of the interval is past the bound.
pub type ChargeV1 = Result<(), BoundCrossedV1>;

/// The signal of a charge that brought the budget to `budget`.
#[inline]
pub(crate) fn charge_signal_v1(budget: crate::event_history_v1::StepBudgetV1) -> ChargeV1 {
    budget_crossed_v1(budget)
}

/// The explicit end of a crossing signal at a site that cannot return it.
pub(crate) trait DeferCrossingV1 {
    /// This charging site belongs to a native routine that returns `()`: the
    /// crossing stays latched in the meter (every later pass helper and
    /// settlement returns the terminal), and the routine's enclosing
    /// boundary settles it. Paths that must stop at the crossing propagate
    /// the signal with `?` instead.
    fn defer_crossing_v1(self);
}

impl DeferCrossingV1 for ChargeV1 {
    #[inline]
    #[cfg_attr(test, track_caller)]
    fn defer_crossing_v1(self) {
        #[cfg(test)]
        if self.is_err() {
            deferred_sites_v1::note(std::panic::Location::caller());
        }
        let _latched = self;
    }
}

/// The deferral sites that deferred an actual crossing on this thread
/// (tests only): a crossing sweep that passes through such a site shows that
/// no work followed the crossing there, so the sites a sweep reaches are the
/// demonstrated ones.
#[cfg(test)]
#[allow(dead_code)] // Its users are feature-gated sweeps.
pub(crate) mod deferred_sites_v1 {
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::panic::Location;

    thread_local! {
        static SITES: RefCell<BTreeSet<(&'static str, u32)>> = const { RefCell::new(BTreeSet::new()) };
    }

    pub(super) fn note(at: &'static Location<'static>) {
        SITES.with(|sites| {
            sites.borrow_mut().insert((at.file(), at.line()));
        });
    }

    /// The sites since the last take, as `file:line`, and clears them.
    pub(crate) fn take() -> Vec<String> {
        SITES.with(|sites| {
            std::mem::take(&mut *sites.borrow_mut())
                .into_iter()
                .map(|(file, line)| format!("{file}:{line}"))
                .collect()
        })
    }
}

impl BoundCrossedV1 {
    /// Pass a crossing through a native caller whose error type is `String`.
    pub(crate) fn into_native_v1(self) -> String {
        RECONSTRUCTION_CROSSED_V1.into()
    }

    /// Record the crossing on the world that carries the work: the bound
    /// halt, or the precedence an earlier halt or natural terminal keeps.
    pub(crate) fn settle(self, state: &mut GameState) -> Option<ObjectId> {
        record_overrun_v1(state)
    }

    /// As [`Self::settle`], with the source of the item being processed in a
    /// held continuation.
    pub(crate) fn settle_at(self, state: &mut GameState, source: ObjectId) -> Option<ObjectId> {
        record_overrun_at(state, Some(source))
    }

    /// Settle on a live world and return what the driver will return.
    pub(crate) fn settle_decision(self, state: &mut GameState) -> Decision {
        self.settle_decision_at(state, None)
    }

    pub(crate) fn settle_decision_at(
        self,
        state: &mut GameState,
        source: Option<ObjectId>,
    ) -> Decision {
        crossed_terminal_at_v1(state, source).unwrap_or(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: ObjectId(0),
        })
    }

    /// A linked replay hook returns to native engine code that only knows
    /// refusals. The hook does no further work and refuses; the native
    /// error path stops, and the enclosing replay settles the bound on the
    /// staged world before it reads anything the operation produced. The
    /// counter is past the bound with no earlier halt snapshot, so that
    /// settlement records the bound halt over the refusal's halt reason.
    pub(crate) fn defer_to_replay(self) -> String {
        LINKED_REPLAY_CROSSED_V1.into()
    }

    /// Settle a crossing detected before a replay staged `world`, on the
    /// replay's own meter `budget`: the crossing's source, as staging a copy
    /// of `world` would name it, recorded there as data for the receiving
    /// world's settlement ([`carry_replay_budget_v1`]). `world`'s own
    /// terminal does not decide it: the receiving world's does (round 5,
    /// ruling 1). Returns that source.
    pub(crate) fn settle_unstaged(
        self,
        world: &GameState,
        budget: &mut crate::event_history_v1::StepBudgetV1,
    ) -> Option<ObjectId> {
        let previous = budget.halt_source.or(match world.engine.halted {
            Some((UnsupportedMechanic::StepBoundExceeded, source)) => Some(source),
            _ => None,
        });
        let source = match previous {
            Some(source) => source,
            None if budget.steps > bound() => {
                halt_source(Some(world), *budget, None).unwrap_or(ObjectId(0))
            }
            None => return None,
        };
        budget.halt_source = Some(source);
        Some(source)
    }
}

/// A settlement-scoped path stopped: either its metered work crossed the
/// bound, or it refused. Plain refusals convert with `?` from `String` and
/// `&str`, crossings from [`BoundCrossedV1`].
#[must_use]
#[derive(Debug)]
pub(crate) enum StopV1 {
    Crossed(BoundCrossedV1),
    Refused(String),
}

impl StopV1 {
    /// For a consumer whose input carries no live interval (a saved origin
    /// or a sampled copy): a crossing there is a refusal like any other.
    pub(crate) fn into_refusal(self) -> String {
        match self {
            Self::Crossed(crossed) => crossed.defer_to_replay(),
            Self::Refused(refusal) => refusal,
        }
    }

    /// For a native routine that only returns `String` errors: the crossing,
    /// latched in the interval's meter, refuses with
    /// [`RECONSTRUCTION_CROSSED_V1`] (final: no caller retries it), and the
    /// enclosing boundary settles it; a refusal stays itself.
    pub(crate) fn into_native_v1(self) -> String {
        match self {
            Self::Crossed(crossed) => crossed.into_native_v1(),
            Self::Refused(refusal) => refusal,
        }
    }

    /// The crossing as an error to propagate with `?`; a plain refusal is
    /// left to the caller, which handles it after this returns `Ok`.
    pub(crate) fn into_crossing_v1(self) -> ChargeV1 {
        match self {
            Self::Crossed(crossed) => Err(crossed),
            Self::Refused(_) => Ok(()),
        }
    }
}

impl From<BoundCrossedV1> for StopV1 {
    fn from(crossed: BoundCrossedV1) -> Self {
        Self::Crossed(crossed)
    }
}

impl From<String> for StopV1 {
    fn from(refusal: String) -> Self {
        Self::Refused(refusal)
    }
}

impl From<&str> for StopV1 {
    fn from(refusal: &str) -> Self {
        Self::Refused(refusal.into())
    }
}

/// A refusal returned through a native routine that only knows `String`
/// errors: the crossing when this interval crossed (the refusal was the
/// latched crossing, or work after it), else the refusal itself.
pub(crate) fn classify_refusal_v1(state: &GameState, refusal: String) -> StopV1 {
    debug_assert_crossing_latched_v1(state, &refusal);
    match crossed_v1(state) {
        Err(crossed) => StopV1::Crossed(crossed),
        Ok(()) => StopV1::Refused(refusal),
    }
}

/// **Saved-state validation frames.** A validation reads a world through a
/// shared borrow. Some validations rebuild a saved operation on a world
/// restored from its saved input (a reconstruction: a Drake enclosing
/// operation, a Panda operation, a Time Stop journal operation). A restored
/// world starts with an empty budget, so that work used to run uncounted.
///
/// A metered entry ([`validate_metered_v1`]) opens a frame for the world it
/// validates: at the driver's and the step's validation boundaries and on
/// each engine path that validates a world it is changing. Each
/// reconstruction of that world starts from the frame's meter
/// ([`reconstruction_v1`]) and reports its meter back on every outcome
/// ([`ReconstructionV1::finish`]). A crossing inside one is settled there,
/// with the source of the item that reconstruction was processing (an
/// earlier halt or natural result keeps its precedence), and every later
/// reconstruction under the frame refuses at once. When the validation
/// returns, the frame's meter is the world's budget, and a crossing returns
/// [`StopV1::Crossed`] for the entry's boundary to settle.
///
/// A reconstruction of a world with no frame (a read-only consumer outside
/// a driver call, such as an observation or an export) runs on its own
/// budget, as before. Frames are keyed by the validated world's address: the
/// validation borrows the world, so it cannot move or change while its frame
/// is open, and the address is only compared, never read through. A
/// reconstruction that validates the world it is rebuilding (a Time Stop
/// disposal checks the Drake history it replays) opens its own frame where
/// it changes that world, so its work flows into the enclosing frame.
#[derive(Clone, Copy)]
struct ValidationFrameV1 {
    world: *const GameState,
    meter: crate::event_history_v1::StepBudgetV1,
}

thread_local! {
    static VALIDATION_FRAMES_V1: std::cell::RefCell<Vec<ValidationFrameV1>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The meter of the innermost validation frame open for `state`, if any
/// (round 24: the producing budget of a reconstruction under that frame).
pub(crate) fn frame_meter_v1(state: &GameState) -> Option<crate::event_history_v1::StepBudgetV1> {
    let world = std::ptr::from_ref(state);
    VALIDATION_FRAMES_V1.with(|frames| {
        frames
            .borrow()
            .iter()
            .rev()
            .find(|frame| std::ptr::eq(frame.world, world))
            .map(|frame| frame.meter)
    })
}

fn set_frame_meter_v1(state: &GameState, meter: crate::event_history_v1::StepBudgetV1) {
    let world = std::ptr::from_ref(state);
    VALIDATION_FRAMES_V1.with(|frames| {
        if let Some(frame) = frames
            .borrow_mut()
            .iter_mut()
            .rev()
            .find(|frame| std::ptr::eq(frame.world, world))
        {
            frame.meter = meter;
        }
    });
}

/// Whether a frame meters validations of `state`: its reconstructions are
/// charged to that interval, so they must run whatever any process-local
/// memo holds (the Drake memos are not consulted).
pub(crate) fn validation_metered_v1(state: &GameState) -> bool {
    frame_meter_v1(state).is_some()
}

/// Whether the frame that meters validations of `state` has crossed: a
/// validation that returns under a crossed frame publishes nothing.
pub(crate) fn validation_frame_crossed_v1(state: &GameState) -> bool {
    frame_meter_v1(state).is_some_and(|meter| budget_crossed_v1(meter).is_err())
}

/// Refuses with [`RECONSTRUCTION_CROSSED_V1`] when the frame that meters
/// `state` already crossed: a reconstruction checks it before it restores
/// its saved world, so no restore, replay or comparison follows a crossing.
pub(crate) fn frame_crossed_native_v1(state: &GameState) -> Result<(), String> {
    if validation_frame_crossed_v1(state) {
        Err(RECONSTRUCTION_CROSSED_V1.into())
    } else {
        Ok(())
    }
}

/// Runs `validate` on `state` with every reconstruction it runs charged to
/// `state`'s interval (see [`ValidationFrameV1`]). An interval that already
/// crossed runs nothing. The work counts on every outcome: a refusal keeps
/// its charges, and a crossing (here or in a reconstruction) returns
/// [`StopV1::Crossed`] with the meter on `state`, for the caller to settle.
pub(crate) fn validate_metered_v1<T>(
    state: &mut GameState,
    validate: impl FnOnce(&GameState) -> Result<T, String>,
) -> Result<T, StopV1> {
    crossed_v1(state)?;
    let mut meter = state.engine.event_history.step_budget_v1();
    let result = validate_with_meter_v1(state, &mut meter, validate);
    state.engine.event_history.set_step_budget_v1(meter);
    match result {
        Ok(value) => crossed_v1(state).map(|()| value).map_err(StopV1::Crossed),
        Err(refusal) => Err(classify_refusal_v1(state, refusal)),
    }
}

thread_local! {
    /// The driver worlds of this thread (#1093): the world each driver call
    /// in progress runs on (`drive` and `engine::step` push it), and each
    /// copy of a driver world that runs that world's work while it runs
    /// ([`mark_driver_copy_v1`]). Addresses are only compared, never read
    /// through.
    static DRIVER_WORLDS_V1: std::cell::RefCell<Vec<*const GameState>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// A world, marked as a driver world while this guard lives (or left
/// unmarked: [`Self::marked_if`]). The guard holds the world's exclusive
/// borrow and is the only access to it, through `Deref`/`DerefMut`, so a
/// marked world cannot move or be replaced while it is marked: its address
/// on the thread's list always names it (round 3, ruling 1). Dropping the
/// guard unmarks it; marks end in the reverse order of their start, and
/// each drop checks that it removes its own mark. A staged world is
/// adopted with [`Self::adopt_into`], which unmarks it first.
#[must_use = "the driver world is marked only while this guard lives"]
pub(crate) struct DriverWorldV1<'w> {
    world: &'w mut GameState,
    marked: Option<*const GameState>,
}

impl<'w> DriverWorldV1<'w> {
    /// `world`, marked as a driver world when `mark` holds.
    pub(crate) fn marked_if(mark: bool, world: &'w mut GameState) -> Self {
        let marked = mark.then(|| {
            let at = std::ptr::from_ref::<GameState>(world);
            DRIVER_WORLDS_V1.with(|worlds| worlds.borrow_mut().push(at));
            at
        });
        Self { world, marked }
    }

    /// Replaces `world` with this staged world (as `*world = staged`), after
    /// unmarking it. The staged binding keeps `world`'s former value, which
    /// its owner drops.
    pub(crate) fn adopt_into(mut self, world: &mut GameState) {
        self.unmark();
        std::mem::swap(world, self.world);
    }

    fn unmark(&mut self) {
        if let Some(at) = self.marked.take() {
            DRIVER_WORLDS_V1.with(|worlds| {
                let mut worlds = worlds.borrow_mut();
                debug_assert_eq!(
                    worlds.last().copied(),
                    Some(at),
                    "driver-world marks end in LIFO order"
                );
                // Its own mark, the topmost with its address, in every
                // build: a misordered drop cannot leave a stale address.
                if let Some(own) = worlds.iter().rposition(|&world| std::ptr::eq(world, at)) {
                    worlds.remove(own);
                }
            });
        }
    }
}

impl std::ops::Deref for DriverWorldV1<'_> {
    type Target = GameState;

    fn deref(&self) -> &GameState {
        self.world
    }
}

impl std::ops::DerefMut for DriverWorldV1<'_> {
    fn deref_mut(&mut self) -> &mut GameState {
        self.world
    }
}

impl Drop for DriverWorldV1<'_> {
    fn drop(&mut self) {
        self.unmark();
    }
}

/// Marks `state` as the world of the driver call now starting.
pub(crate) fn enter_driver_world_v1(state: &mut GameState) -> DriverWorldV1<'_> {
    DriverWorldV1::marked_if(true, state)
}

/// Whether `state` is a driver world: one whose step budget is its driver
/// interval's own budget and stays with that interval (#1093).
pub(crate) fn is_driver_world_v1(state: &GameState) -> bool {
    let world = std::ptr::from_ref::<GameState>(state);
    DRIVER_WORLDS_V1.with(|worlds| {
        worlds
            .borrow()
            .iter()
            .any(|&driver| std::ptr::eq(driver, world))
    })
}

/// Marks `copy` as a driver world while the guard lives, when `world` is
/// one (#1093). `copy` is a copy of `world` (or a world built from it) that
/// runs `world`'s interval work and whose budget is carried back to `world`:
/// adopted with the copy, or carried when the copy is discarded
/// ([`carry_staged_work_v1`], [`carry_replay_budget_v1`],
/// [`PreviewMeterV1::carry_to`] or a direct budget hand-back). A world is a
/// driver world exactly when its budget is the interval's own and is carried
/// back, so every such copy is marked: by its carrying helper
/// ([`staged_transaction_v1`], [`try_staged_effect_v1`],
/// [`PreviewMeterV1::run`], [`on_driver_copy_v1`]) or, where the copy is
/// built and carried by its own site, by this guard taken where the copy is
/// made. The guard borrows the copy for as long as it is marked, and every
/// access goes through it, so the copy cannot move while marked; it is
/// adopted with [`DriverWorldV1::adopt_into`]. A copy of any other world,
/// and a copy whose budget is not carried back (a read-only preview on a
/// detached meter, a reconstruction or validation replay, whose budget goes
/// to its validation frame), stays unmarked: its validations are #1170's.
pub(crate) fn mark_driver_copy_v1<'w>(
    world: &GameState,
    copy: &'w mut GameState,
) -> DriverWorldV1<'w> {
    DriverWorldV1::marked_if(is_driver_world_v1(world), copy)
}

/// Runs `work` on `copy`, a copy of `world` whose budget is carried back to
/// `world`, marked as [`mark_driver_copy_v1`] marks it.
pub(crate) fn on_driver_copy_v1<T>(
    world: &GameState,
    copy: &mut GameState,
    work: impl FnOnce(&mut GameState) -> T,
) -> T {
    let mut copy = mark_driver_copy_v1(world, copy);
    work(&mut copy)
}

/// [`validate_metered_v1`] when `state` is a driver world: the validation of
/// a world the driver call itself changes (#1093). On any other world (a
/// reconstruction or validation replay, a read-only preview) `validate` runs
/// as the plain check it was before, its refusal unchanged: those worlds'
/// own validations are #1170's.
pub(crate) fn validate_metered_on_driver_world_v1<T>(
    state: &mut GameState,
    validate: impl FnOnce(&GameState) -> Result<T, String>,
) -> Result<T, StopV1> {
    if is_driver_world_v1(state) {
        validate_metered_v1(state, validate)
    } else {
        validate(state).map_err(StopV1::Refused)
    }
}

/// [`validate_metered_v1`] for a world that is not itself the interval's
/// owner (a saved original a replay validates before staging it): the
/// frame starts from `meter` and its reconstructions report to `meter`.
/// Returns the validation's own result; the caller reads the crossing from
/// `meter` (a crossing refuses with [`RECONSTRUCTION_CROSSED_V1`]).
pub(crate) fn validate_with_meter_v1<T>(
    world: &GameState,
    meter: &mut crate::event_history_v1::StepBudgetV1,
    validate: impl FnOnce(&GameState) -> Result<T, String>,
) -> Result<T, String> {
    #[cfg(test)]
    if FRAMES_OFF_V1.with(std::cell::Cell::get) {
        return validate(world);
    }
    if budget_crossed_v1(*meter).is_err() {
        return Err(RECONSTRUCTION_CROSSED_V1.into());
    }
    struct Close;
    impl Drop for Close {
        fn drop(&mut self) {
            VALIDATION_FRAMES_V1.with(|frames| {
                frames.borrow_mut().pop();
            });
        }
    }
    VALIDATION_FRAMES_V1.with(|frames| {
        frames.borrow_mut().push(ValidationFrameV1 {
            world: std::ptr::from_ref(world),
            meter: *meter,
        });
    });
    let close = Close;
    let result = validate(world);
    if let Some(frame) = VALIDATION_FRAMES_V1.with(|frames| frames.borrow().last().copied()) {
        *meter = frame.meter;
    }
    drop(close);
    result
}

#[cfg(test)]
thread_local! {
    static FRAMES_OFF_V1: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with no validation frame opened on this thread (tests only):
/// reconstructions run on their own budgets and the Drake memos are
/// consulted, as before validations were metered. For cost comparisons.
#[cfg(test)]
#[allow(dead_code)] // Its user is a feature-gated measurement.
pub(crate) fn without_validation_frames_v1<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            FRAMES_OFF_V1.with(|off| off.set(self.0));
        }
    }
    let _restore = Restore(FRAMES_OFF_V1.with(|off| off.replace(true)));
    f()
}

/// The refusal a validation returns when a reconstruction crossed: final
/// (no caller retries it under another digest or order), and its metered
/// entry turns it into the crossing.
pub(crate) const RECONSTRUCTION_CROSSED_V1: &str =
    crate::linked_aura_operation_v1::VALIDATION_EXHAUSTED_V1;

/// A reconstruction of a validated world's saved input, metered when a
/// frame meters that world.
#[must_use = "a reconstruction reports its work on every outcome"]
pub(crate) struct ReconstructionV1 {
    metered: bool,
}

/// Starts a reconstruction of `state`'s saved input on `replay`, a world
/// restored from it: with a frame for `state`, `replay` starts from the
/// frame's meter. Refuses at once (nothing runs) when that interval already
/// crossed.
#[cfg_attr(test, track_caller)]
pub(crate) fn reconstruction_v1(
    state: &GameState,
    replay: &mut GameState,
) -> Result<ReconstructionV1, String> {
    let Some(meter) = frame_meter_v1(state) else {
        #[cfg(test)]
        unmetered_reconstructions_v1::note(std::panic::Location::caller());
        return Ok(ReconstructionV1 { metered: false });
    };
    if budget_crossed_v1(meter).is_err() {
        return Err(RECONSTRUCTION_CROSSED_V1.into());
    }
    replay.engine.event_history.set_step_budget_v1(meter);
    Ok(ReconstructionV1 { metered: true })
}

/// [`reconstruction_v1`] for a replay that takes its meter separately: the
/// meter it starts from (`None` when unmetered).
#[cfg_attr(test, track_caller)]
pub(crate) fn reconstruction_meter_v1(
    state: &GameState,
) -> Result<
    (
        ReconstructionV1,
        Option<crate::event_history_v1::StepBudgetV1>,
    ),
    String,
> {
    let Some(meter) = frame_meter_v1(state) else {
        #[cfg(test)]
        unmetered_reconstructions_v1::note(std::panic::Location::caller());
        return Ok((ReconstructionV1 { metered: false }, None));
    };
    if budget_crossed_v1(meter).is_err() {
        return Err(RECONSTRUCTION_CROSSED_V1.into());
    }
    Ok((ReconstructionV1 { metered: true }, Some(meter)))
}

impl ReconstructionV1 {
    /// Whether this reconstruction is charged to a frame.
    pub(crate) fn metered(&self) -> bool {
        self.metered
    }

    /// Reports `replay`'s work to the frame of `state`, on every outcome.
    /// Refuses with [`RECONSTRUCTION_CROSSED_V1`] when the interval crossed,
    /// before the caller compares or reads anything the replay produced.
    pub(crate) fn finish(self, state: &GameState, replay: &GameState) -> Result<(), String> {
        self.finish_meter(
            state,
            replay.engine.event_history.step_budget_v1(),
            Some(replay),
        )
    }

    /// [`Self::finish`] for a replay of a saved operation of `source` (a
    /// resolving ability or spell): a crossing inside it settles with that
    /// source, which the restored world may no longer show on its stack.
    pub(crate) fn finish_for(
        self,
        state: &GameState,
        replay: &GameState,
        source: ObjectId,
    ) -> Result<(), String> {
        self.settle_into_frame(
            state,
            replay.engine.event_history.step_budget_v1(),
            Some(source),
            Some(replay),
        )
    }

    /// [`Self::finish`] with the meter the replay reported, and the world it
    /// left (absent when the replay refused and dropped it).
    pub(crate) fn finish_meter(
        self,
        state: &GameState,
        meter: crate::event_history_v1::StepBudgetV1,
        replay: Option<&GameState>,
    ) -> Result<(), String> {
        self.settle_into_frame(state, meter, None, replay)
    }

    fn settle_into_frame(
        self,
        state: &GameState,
        meter: crate::event_history_v1::StepBudgetV1,
        operation_source: Option<ObjectId>,
        replay: Option<&GameState>,
    ) -> Result<(), String> {
        if !self.metered {
            return Ok(());
        }
        // The replay hands back its steps and its crossing's source only: the
        // one it recorded, else the saved operation's source, else the item
        // its world was processing. The frame's world settles its own
        // terminal (round 5, rulings 1 and 2).
        let Some(mut frame) = frame_meter_v1(state) else {
            return Ok(());
        };
        let carried = CarriedWorkV1::reconstructed(meter, replay, operation_source);
        let crossed = settle_carried_work_v1(state, &mut frame, carried);
        set_frame_meter_v1(state, frame);
        if crossed {
            Err(RECONSTRUCTION_CROSSED_V1.into())
        } else {
            Ok(())
        }
    }
}

/// Reconstructions that ran on their own budget inside a driver or step call
/// (tests only): the call site of each, so a sweep names any validation path
/// a metered entry does not cover yet.
#[cfg(test)]
pub(crate) mod unmetered_reconstructions_v1 {
    use std::cell::{Cell, RefCell};
    use std::panic::Location;

    thread_local! {
        static METERED_CALLS: Cell<u32> = const { Cell::new(0) };
        static UNMETERED: RefCell<Vec<&'static Location<'static>>> =
            const { RefCell::new(Vec::new()) };
    }

    /// Marks a driver or step call for its duration (dropped on return).
    pub(crate) struct CallV1(());

    impl Drop for CallV1 {
        fn drop(&mut self) {
            METERED_CALLS.with(|calls| calls.set(calls.get() - 1));
        }
    }

    pub(crate) fn enter() -> CallV1 {
        METERED_CALLS.with(|calls| calls.set(calls.get() + 1));
        CallV1(())
    }

    pub(super) fn note(at: &'static Location<'static>) {
        if METERED_CALLS.with(Cell::get) > 0 {
            // Discovery mode (#1093): with MTG_T17_UNMETERED_PANIC set, an
            // unmetered reconstruction inside a driver call panics at once,
            // so a run with backtraces names its whole path. Tests that play
            // outside validation frames on purpose are exempt.
            if std::env::var_os("MTG_T17_UNMETERED_PANIC").is_some()
                && !super::FRAMES_OFF_V1.with(Cell::get)
            {
                panic!(
                    "unmetered reconstruction inside a driver call at {}:{}",
                    at.file(),
                    at.line()
                );
            }
            UNMETERED.with(|unmetered| unmetered.borrow_mut().push(at));
        }
    }

    /// The call sites since the last take, as `file:line`, and clears them.
    #[allow(dead_code)] // Its users are feature-gated fixtures.
    pub(crate) fn take() -> Vec<String> {
        UNMETERED.with(|unmetered| {
            std::mem::take(&mut *unmetered.borrow_mut())
                .into_iter()
                .map(|at| format!("{}:{}", at.file(), at.line()))
                .collect()
        })
    }
}

/// Err once any charge of this interval crossed the bound. Called directly
/// after work this path cannot meter itself (a native routine it invokes).
#[inline]
pub(crate) fn crossed_v1(state: &GameState) -> Result<(), BoundCrossedV1> {
    if work_exceeded_v1(state) {
        Err(BoundCrossedV1(()))
    } else {
        Ok(())
    }
}

/// An answer's entry: an interval an earlier charge already carried past
/// the bound admits no answer. Settles it and refuses before any clone,
/// validation, menu or dispatch (`engine::step` and both surfaces' `apply`).
pub(crate) fn refuse_crossed_entry_v1(state: &mut GameState) -> Result<(), String> {
    if let Err(crossed) = crossed_v1(state) {
        crossed.settle(state);
        return Err(INTERVAL_CROSSED_V1.into());
    }
    Ok(())
}

/// The refusal a linked replay hook returns when the bound crossed inside it
/// ([`BoundCrossedV1::defer_to_replay`]).
pub(crate) const LINKED_REPLAY_CROSSED_V1: &str =
    "the decision driver's work bound was crossed inside a linked replay";

/// The refusal of an entry whose interval already crossed: after
/// [`refuse_crossed_entry_v1`] settles the crossing, or from
/// [`refuse_crossed_unsettled_v1`], which leaves it latched.
pub(crate) const INTERVAL_CROSSED_V1: &str =
    "the decision driver's interval already crossed its work bound";

/// Round 23: an entry on an interval that already crossed refuses before any
/// work (a replay, projection, clone, scan or continuation), without
/// settling the crossing. The latch stays in the meter, and the caller (a
/// resolution boundary that settles at its resolving item) or the next
/// driver call settles it with the source it knows. Read-only entries (an
/// observation, or a view that validates a pending checkpoint) use it too.
pub(crate) fn refuse_crossed_unsettled_v1(state: &GameState) -> Result<(), String> {
    crossed_v1(state).map_err(|_crossed| INTERVAL_CROSSED_V1.into())
}

/// Whether `refusal` is one of the reserved strings that stand for this
/// interval's crossing: [`RECONSTRUCTION_CROSSED_V1`],
/// [`LINKED_REPLAY_CROSSED_V1`] and [`INTERVAL_CROSSED_V1`]. A boundary that
/// receives one finds the crossing latched in its world's meter. (A driver
/// that already halted refuses with its own terminal string, which belongs
/// to no interval.)
pub(crate) fn is_crossing_refusal_v1(refusal: &str) -> bool {
    refusal == RECONSTRUCTION_CROSSED_V1
        || refusal == LINKED_REPLAY_CROSSED_V1
        || refusal == INTERVAL_CROSSED_V1
}

/// A crossing passed on as a `String` (a reserved crossing string,
/// [`is_crossing_refusal_v1`]) is latched in the meter of the world its
/// boundary checks; that boundary reclassifies it from the meter (round 21:
/// the lead's structural guard). A staged or cloned world that dropped its
/// crossing, or a reconstruction that crossed without a frame, fails here in
/// debug builds instead of passing on as a plain refusal.
#[inline]
pub(crate) fn debug_assert_crossing_latched_v1(state: &GameState, refusal: &str) {
    // Round 23: every reserved crossing string, not only the reconstruction's
    // (a linked replay's crossing reaches Metamorph's payment boundary).
    debug_assert!(
        !is_crossing_refusal_v1(refusal) || work_exceeded_v1(state),
        "a crossing refusal reached a boundary whose world's meter holds no crossing"
    );
}

/// Round 24: the structural guard against the budget that produced a
/// refusal (a metered replay's budget or a validation frame's meter),
/// checked before any settlement, carry or fallback consumes it. A reserved
/// crossing string from a metered budget that holds no crossing fails here in
/// debug builds. An unmetered attempt (`None`) is not checked: its replay ran
/// on its own budget, which went with the replay, and a crossing of that
/// budget refuses with the reserved string as an ordinary refusal (the
/// crossed arm of the linked validation replay's rebuild, Drake's unmetered
/// branch).
#[inline]
pub(crate) fn debug_assert_crossing_latched_in_budget_v1(
    budget: Option<crate::event_history_v1::StepBudgetV1>,
    refusal: &str,
) {
    debug_assert!(
        !is_crossing_refusal_v1(refusal)
            || budget.is_none_or(|budget| budget_crossed_v1(budget).is_err()),
        "a crossing refusal came from a metered budget that holds no crossing"
    );
}

/// Round 23: the one classifier for a native failure, called first by every
/// consumer of a `String` error that may be the interval's crossing, before
/// any meter check, `is_err` branch, conversion to [`StopV1::Refused`],
/// fallback, `expect` or halt write. A reserved crossing string
/// ([`is_crossing_refusal_v1`]) must arrive latched in `world`'s meter (the
/// structural guard) and comes back typed; any other refusal is not a
/// crossing. A typed crossing is only ever returned with its latch.
#[must_use]
#[inline]
pub(crate) fn crossing_from_error_v1(refusal: &str, world: &GameState) -> Option<BoundCrossedV1> {
    if !is_crossing_refusal_v1(refusal) {
        return None;
    }
    debug_assert_crossing_latched_v1(world, refusal);
    crossed_v1(world).err()
}

/// `Result::is_err` at a consumer that then decides from the meter whether a
/// native failure was the interval's crossing (round 22: the structural
/// guard at every such consumer). A crossing string must arrive latched in
/// `state`'s meter ([`debug_assert_crossing_latched_v1`]). The result comes
/// first, so a call that borrows the world mutably can produce it in place.
#[inline]
pub(crate) fn is_err_latched_v1<T>(result: Result<T, String>, state: &GameState) -> bool {
    match result {
        Ok(_) => false,
        Err(refusal) => {
            debug_assert_crossing_latched_v1(state, &refusal);
            true
        }
    }
}

/// [`crossed_v1`] for a native routine that only returns `String` errors:
/// the crossing refuses with [`RECONSTRUCTION_CROSSED_V1`], latched in the
/// meter for the enclosing boundary to settle.
#[inline]
pub(crate) fn crossed_native_v1(state: &GameState) -> Result<(), String> {
    crossed_v1(state).map_err(|_crossed| RECONSTRUCTION_CROSSED_V1.into())
}

/// Err when a budget (of a world not yet staged) already crossed.
#[inline]
pub(crate) fn budget_crossed_v1(
    budget: crate::event_history_v1::StepBudgetV1,
) -> Result<(), BoundCrossedV1> {
    if budget.steps > bound() || budget.halt_source.is_some() {
        Err(BoundCrossedV1(()))
    } else {
        Ok(())
    }
}

/// One metered history append: its charge, and the crossing signal if this
/// or an earlier charge is past the bound.
#[inline]
pub(crate) fn append_v1(
    state: &mut GameState,
    event: crate::event::CommittedEvent,
) -> Result<(), BoundCrossedV1> {
    state.engine.event_history.push(event)
}

/// Outcome mutations must stop once an earlier charge crossed the bound.
/// The driver then settles against the terminal flags as they stood at the
/// crossing, including when the charge came from a history append.
pub(crate) fn allow_natural_terminal_v1(state: &mut GameState) -> bool {
    if work_exceeded_v1(state)
        || matches!(
            state.engine.halted,
            Some((UnsupportedMechanic::StepBoundExceeded, _))
        )
    {
        record_overrun_v1(state);
        return false;
    }
    true
}

/// An answer might stop inside an automatic routine after consuming its menu.
pub(crate) fn answer_reached_terminal_v1(state: &mut GameState) -> bool {
    // Every crossed terminal: the bound halt, an earlier halt or the natural
    // result (round 5, ruling 3).
    bound_terminal::<Decision>(state).is_some()
}

fn finish(state: &mut GameState) {
    let _budget = state.engine.event_history.take_step_budget_v1();
    #[cfg(test)]
    DRIVER_COUNTS_V1.with(|counts| counts.borrow_mut().push(_budget.steps));
}

/// Preserve work carried from the previous action until this call exposes
/// its next decision. A natural result already established at the bound
/// takes precedence over an administrative stop. The decision the call
/// exposes stays on record as the exact offer of the next answer; a surface
/// that exposes a reshaping of an engine decision keeps the engine decision
/// its in-driver advance recorded, since the surface applies that answer.
/// A crossed interval's terminal is kept once, as it is
/// ([`IssuanceV1::Terminal`]): no world fingerprint or other recording
/// follows the crossing, and the in-driver advance records nothing for it.
#[inline]
pub(crate) fn drive<T: BoundHaltV1>(
    state: &mut GameState,
    run: impl FnOnce(&mut GameState) -> T,
) -> T {
    #[cfg(test)]
    let _call = unmetered_reconstructions_v1::enter();
    let mut world = enter_driver_world_v1(state);
    let state = &mut *world;
    let mut terminal = bound_terminal::<Decision>(state);
    let mut ran = None;
    if terminal.is_none() {
        ran = Some(run(state));
        terminal = bound_terminal::<Decision>(state);
    }
    let result = match (terminal, ran) {
        (Some(terminal), _) => {
            state
                .engine
                .event_history
                .set_issuance_v1(IssuanceV1::Terminal(std::sync::Arc::new(terminal.clone())));
            T::terminal_v1(terminal)
        }
        (None, Some(decision)) => {
            match decision.issued_v1() {
                Some(issued) => record_issued_v1(state, issued.clone(), T::ISSUER),
                // The engine decision the surface's in-driver advance
                // recorded stays on record, now kept by the surface that
                // exposed it.
                None => {
                    if let IssuanceV1::Issued(offer) = state.engine.event_history.issuance_v1() {
                        let mut offer = IssuedOfferV1::clone(offer);
                        offer.issuer = T::ISSUER;
                        state
                            .engine
                            .event_history
                            .set_issuance_v1(IssuanceV1::Issued(std::sync::Arc::new(offer)));
                    }
                }
            }
            decision
        }
        (None, None) => unreachable!("an uncrossed call runs"),
    };
    finish(state);
    result
}

fn bound_terminal<T: BoundHaltV1>(state: &mut GameState) -> Option<T> {
    if let Some(source) = record_overrun_v1(state) {
        return Some(T::terminal_v1(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source,
        }));
    }
    if work_exceeded_v1(state) {
        if let Some((mechanic, source)) = state
            .engine
            .event_history
            .step_budget_v1()
            .halt_before_overrun
        {
            return Some(T::terminal_v1(Decision::Halted { mechanic, source }));
        }
        return crate::engine::check_game_over(state).map(T::terminal_v1);
    }
    None
}

/// Snapshot an established halt at the actual crossing. If the counter is
/// already above the limit, an earlier history append crossed it, so a
/// different halt currently on the state cannot claim that boundary.
#[inline]
fn charge_pass(state: &mut GameState) -> u64 {
    // Latched: an interval that already crossed takes no further pass
    // charge; the caller only reads the terminal.
    if work_exceeded_v1(state) {
        return state
            .engine
            .event_history
            .step_budget_v1()
            .steps
            .max(bound() + 1);
    }
    // This pass's own crossing is read back as the step count below.
    let _crossed = state.engine.event_history.note_step_v1().is_err();
    let steps = state.engine.event_history.step_budget_v1().steps;
    if steps == bound() + 1 {
        if let Some(halt) = state.engine.halted {
            let mut budget = state.engine.event_history.step_budget_v1();
            budget.halt_before_overrun.get_or_insert(halt);
            state.engine.event_history.set_step_budget_v1(budget);
        }
    }
    steps
}

/// Counts one step and reports whether the budget is exhausted. The first
/// step past the bound records the halt, unless the state already halted for
/// another reason; once the bound halt is recorded, every later check
/// restores it.
#[inline]
fn exhausted(state: &mut GameState, active_source: Option<ObjectId>) -> bool {
    let steps = charge_pass(state);
    if steps <= bound() {
        return false;
    }
    record_overrun_at(state, active_source);
    true
}

/// Counts one pass of the advance loop (or of trigger placement). Past the
/// bound, returns the state's halt, which is the bound halt unless the state
/// had already halted for another reason.
#[inline]
pub(crate) fn pass(state: &mut GameState) -> Option<Decision> {
    if charge_pass(state) <= bound() {
        return None;
    }
    if let Some(terminal) = bound_terminal(state) {
        return Some(terminal);
    }
    let (mechanic, source) = state.engine.halted?;
    Some(Decision::Halted { mechanic, source })
}

/// Counts one pass of an inner loop that does not return to the advance loop
/// on its own. `Err` past the bound, with the halt recorded: the caller
/// stops its loop and propagates the crossing (or, where its routine only
/// returns `()`, stops and leaves it to the advance loop's next pass).
#[inline]
pub(crate) fn inner_pass(state: &mut GameState) -> ChargeV1 {
    if exhausted(state, None) {
        Err(BoundCrossedV1(()))
    } else {
        Ok(())
    }
}

/// The resumable interpreter temporarily holds its continuation outside
/// state: a crossing records the continuation's own source.
#[inline]
pub(crate) fn effect_frame(state: &mut GameState, source: ObjectId) -> ChargeV1 {
    if exhausted(state, Some(source)) {
        Err(BoundCrossedV1(()))
    } else {
        Ok(())
    }
}

/// Use the work's explicit source or the context of the operation that ran.
/// The meter may belong to a replay that has no staged world yet.
fn halt_source(
    world: Option<&GameState>,
    budget: StepBudgetV1,
    explicit_source: Option<ObjectId>,
) -> Option<ObjectId> {
    explicit_source
        .or(budget.processing_source.map(|source| match source {
            ProcessingSourceV1::Known(object) => object,
            ProcessingSourceV1::Unknown => ObjectId(0),
        }))
        // The decision being asked is the most specific processing object.
        .or_else(|| world.and_then(crate::engine::pending_decision_owner_v1))
        .or(budget.staged_effect_source)
        .or_else(|| {
            world?
                .engine
                .pending_effect
                .as_ref()
                .map(|pending| pending.ctx.source)
        })
        // A cast the driver is still finishing is the operation it resumes:
        // its own validation, payment and publication passes name the spell.
        .or_else(|| {
            world?
                .engine
                .pending_cast
                .as_ref()
                .map(|pending| pending.spell)
        })
        .or(budget.resolving_source)
}

/// Steps taken so far in the current driver call (zero at a boundary).
pub fn steps_since_decision_v1(state: &GameState) -> u64 {
    state.engine.event_history.step_budget_v1().steps
}

/// Opt-in policy picks for one issued ordering decision, with a single engine answer.
pub mod native_trigger_order_v1;

#[cfg(all(test, feature = "eternal-fixtures"))]
pub(crate) mod receipt_tests_v1 {
    use super::*;
    use crate::event::CommittedEvent;
    use crate::event_history_v1::StepBudgetV1;

    use crate::state::Zone;

    thread_local! {
        static WATCHED_MOVE: std::cell::Cell<Option<(ObjectId, Zone, Zone)>> = const { std::cell::Cell::new(None) };
        pub(crate) static MOVE_CHARGE: std::cell::Cell<Option<(u64, bool)>> = const { std::cell::Cell::new(None) };
    }

    pub(crate) fn watch_move(object: ObjectId, from: Zone, to: Zone) {
        WATCHED_MOVE.set(Some((object, from, to)));
        MOVE_CHARGE.set(None);
    }

    #[must_use = "keep the guard alive until the move charge has been read"]
    pub(crate) struct MoveWatchV1 {
        watched: Option<(ObjectId, Zone, Zone)>,
        charge: Option<(u64, bool)>,
        _thread_bound: std::marker::PhantomData<*const ()>,
    }

    impl Drop for MoveWatchV1 {
        fn drop(&mut self) {
            WATCHED_MOVE.set(self.watched);
            MOVE_CHARGE.set(self.charge);
        }
    }

    pub(crate) fn scoped_watch_move(object: ObjectId, from: Zone, to: Zone) -> MoveWatchV1 {
        let restore = MoveWatchV1 {
            watched: WATCHED_MOVE.get(),
            charge: MOVE_CHARGE.get(),
            _thread_bound: std::marker::PhantomData,
        };
        watch_move(object, from, to);
        restore
    }

    pub(crate) fn observe_move(
        history: &crate::event_history_v1::EventHistoryV1,
        charge: &ChargeV1,
    ) {
        let Some(watched) = WATCHED_MOVE.get() else {
            return;
        };
        if matches!(history.last(), Some(CommittedEvent::ZoneChange { object, from, to, .. })
            if (*object, *from, *to) == watched)
        {
            MOVE_CHARGE.set(Some((history.step_budget_v1().steps, charge.is_err())));
            WATCHED_MOVE.set(None);
        }
    }

    pub(crate) fn start_at(state: &mut GameState, steps: u64) {
        state.engine.event_history.set_step_budget_v1(StepBudgetV1 {
            steps,
            ..StepBudgetV1::default()
        });
    }

    /// Find a new receipt in a small fixture, then run with that receipt
    /// as step 65,536 and 65,537. The next charge, if any, can cross in the
    /// first case. In the second case the crossing receipt must be last.
    pub(crate) fn around_receipt<T>(
        origin: &GameState,
        run: impl Fn(&mut GameState) -> T,
        receipt: impl Fn(&CommittedEvent) -> bool,
    ) -> ((GameState, T), (GameState, T)) {
        let history_start = origin.engine.event_history.len();
        let find = |state: &GameState| {
            state
                .engine
                .event_history
                .range_v2(history_start..state.engine.event_history.len())
                .iter()
                .position(&receipt)
                .map(|at| history_start + at)
        };
        let mut pilot = origin.clone();
        start_at(&mut pilot, 0);
        run(&mut pilot);
        let expected = find(&pilot).unwrap_or_else(|| {
            panic!(
                "fixture commits the selected receipt; the pilot committed {:?}",
                pilot
                    .engine
                    .event_history
                    .range_v2(history_start..pilot.engine.event_history.len())
            )
        });
        let cost = steps_since_decision_v1(&pilot);
        assert!((1..=128).contains(&cost), "fixture cost: {cost}");

        for remaining in 0..cost {
            let mut crossed = origin.clone();
            start_at(&mut crossed, STEP_BOUND_V1 - remaining);
            let stopped = run(&mut crossed);
            if find(&crossed) != Some(expected) {
                continue;
            }
            assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
            assert_eq!(crossed.engine.event_history.len(), expected + 1);
            // Every receipt up to the crossing one is the pilot's.
            let prior = |state: &GameState| {
                state
                    .engine
                    .event_history
                    .range_v2(history_start..expected + 1)
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
            };
            assert_eq!(prior(&crossed), prior(&pilot));
            let mut below = origin.clone();
            start_at(&mut below, STEP_BOUND_V1 - remaining - 1);
            let continued = run(&mut below);
            assert_eq!(find(&below), Some(expected));
            assert_eq!(prior(&below), prior(&pilot));
            return ((below, continued), (crossed, stopped));
        }
        panic!("the selected receipt was not reached at the boundary");
    }
}

/// Where charges past a crossing come from (tests only): the call site of
/// the crossing charge and of every later charge on this thread, so a sweep
/// that finds work after a crossing names the code that did it.
#[cfg(test)]
pub(crate) mod late_charges_v1 {
    use std::cell::RefCell;
    use std::panic::Location;

    type SiteV1 = &'static Location<'static>;

    /// A charge site with the callers of the commit entry points it runs
    /// under (outermost, innermost).
    #[derive(Clone, Copy)]
    struct ChargeSiteV1 {
        at: SiteV1,
        outer: Option<SiteV1>,
        inner: Option<SiteV1>,
    }

    /// The crossing charge's site, then each later charge's (crossing, late).
    type LateChargesV1 = (Option<ChargeSiteV1>, Vec<(ChargeSiteV1, ChargeSiteV1)>);

    thread_local! {
        static LATE_V1: RefCell<LateChargesV1> = const { RefCell::new((None, Vec::new())) };
        static CONTEXT_V1: RefCell<Vec<SiteV1>> = const { RefCell::new(Vec::new()) };
        // Crossing charges since the last `take_crossings`, in any world.
        static CROSSINGS_V1: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    /// The caller of a commit entry point while it runs (dropped on return).
    pub(crate) struct ContextV1(());

    impl Drop for ContextV1 {
        fn drop(&mut self) {
            CONTEXT_V1.with(|context| {
                context.borrow_mut().pop();
            });
        }
    }

    pub(crate) fn enter(site: SiteV1) -> ContextV1 {
        CONTEXT_V1.with(|context| context.borrow_mut().push(site));
        ContextV1(())
    }

    fn site(at: SiteV1) -> ChargeSiteV1 {
        CONTEXT_V1.with(|context| {
            let context = context.borrow();
            ChargeSiteV1 {
                at,
                outer: context.first().copied(),
                inner: context.last().copied(),
            }
        })
    }

    pub(crate) fn note(steps: u64, at: SiteV1) {
        let bound = super::bound();
        if steps == bound.saturating_add(1) {
            CROSSINGS_V1.with(|crossings| crossings.set(crossings.get() + 1));
            let crossing = site(at);
            LATE_V1.with(|late| late.borrow_mut().0 = Some(crossing));
        } else if steps > bound.saturating_add(1) {
            let late_site = site(at);
            LATE_V1.with(|late| {
                let mut late = late.borrow_mut();
                let crossing = late.0.unwrap_or(late_site);
                late.1.push((crossing, late_site));
            });
        }
    }

    fn show(site: Option<SiteV1>) -> String {
        site.map_or_else(|| "-".to_string(), |s| format!("{}:{}", s.file(), s.line()))
    }

    /// The call site of this thread's latest crossing charge (`file:line`),
    /// without clearing it; `take` clears it.
    #[allow(dead_code)] // Its users are feature-gated sweeps.
    pub(crate) fn crossing_site() -> Option<String> {
        LATE_V1.with(|late| late.borrow().0.map(|crossing| show(Some(crossing.at))))
    }

    /// How many crossing charges this thread made since the last call, and
    /// clears the count. A staged clone's charges count too, so a run that
    /// keeps its crossing crosses once. A crossing lost with a dropped
    /// staged world lets the program run on and cross again on the live
    /// world, with the same halt, source and count.
    #[allow(dead_code)] // Its users are feature-gated witnesses.
    pub(crate) fn take_crossings() -> u64 {
        CROSSINGS_V1.with(|crossings| crossings.replace(0))
    }

    /// The charges past a crossing since the last take, as `crossing site
    /// [commit caller] -> late site [outermost | innermost commit caller]`,
    /// and clears them.
    pub(crate) fn take() -> Vec<String> {
        LATE_V1.with(|late| {
            let mut late = late.borrow_mut();
            late.0 = None;
            std::mem::take(&mut late.1)
                .into_iter()
                .map(|(crossing, at)| {
                    format!(
                        "{} [{}] -> {} [{} | {}]",
                        show(Some(crossing.at)),
                        show(crossing.outer),
                        show(Some(at.at)),
                        show(at.outer),
                        show(at.inner)
                    )
                })
                .collect()
        })
    }

    /// How often each first late site occurs, most frequent first.
    pub(crate) fn histogram<'a>(firsts: impl Iterator<Item = &'a [String]>) -> String {
        let mut counts = std::collections::BTreeMap::<&str, usize>::new();
        for sites in firsts {
            if let Some(first) = sites.first() {
                *counts.entry(first.as_str()).or_default() += 1;
            }
        }
        let mut counts = counts.into_iter().collect::<Vec<_>>();
        counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        counts
            .into_iter()
            .map(|(site, count)| format!("{count:6} {site}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The crossing sweep (tests only): every charge of every driver interval
/// of a played game is made the crossing in turn, and the interval must end
/// at exactly that charge (after a crossing only appends still charge, so a
/// longer interval appended after its crossing).
#[cfg(test)]
#[allow(dead_code)] // Its users are feature-gated fixtures.
pub(crate) mod sweep_v1 {
    use super::*;
    use crate::engine::{self, Action};

    /// An interval that ran on after its crossing (read through `Debug`).
    #[derive(Debug)]
    #[allow(dead_code)]
    pub(crate) struct LateWorkV1 {
        pub(crate) interval: usize,
        pub(crate) crossing_charge: u64,
        pub(crate) ended_at: u64,
        pub(crate) appended_after: Vec<String>,
        pub(crate) sites: Vec<String>,
        /// World fingerprints taken after the crossing (none may be).
        pub(crate) late_fingerprints: u64,
        /// State writes made after the crossing, by site (none may be).
        pub(crate) late_writes: Vec<&'static str>,
        /// The terminal, when it is not the bound halt (empty otherwise).
        pub(crate) terminal: String,
    }

    /// One crossing of a sweep: where it was and the source its bound halt
    /// names (`None` when the terminal is not the bound halt).
    #[derive(Debug, Clone, PartialEq, Eq)]
    #[allow(dead_code)]
    pub(crate) struct CrossingV1 {
        pub(crate) interval: usize,
        pub(crate) charge: u64,
        pub(crate) source: Option<crate::ids::ObjectId>,
        /// The crossing charge's call site (`file:line`).
        pub(crate) site: Option<String>,
    }

    fn pick(seed: u64, interval: usize, count: usize) -> usize {
        let mixed = (seed ^ (interval as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15))
            .wrapping_mul(0xbf58_476d_1ce4_e5b9)
            .rotate_left(31);
        usize::try_from(mixed % count.max(1) as u64).unwrap()
    }

    /// A deterministic seeded answer among the decision's offered answers
    /// (only answers its exact menu admits), or `None` to stop.
    pub(crate) fn answer(
        state: &GameState,
        decision: &Decision,
        seed: u64,
        interval: usize,
    ) -> Option<Action> {
        let mut answers: Vec<Action> = Vec::new();
        match decision {
            Decision::CastSpellOrPass {
                land_drops,
                castable_spells,
                activatable_abilities,
                ..
            } => {
                answers.push(Action::Pass);
                answers.extend(land_drops.iter().map(|&id| Action::PlayLand(id)));
                answers.extend(castable_spells.iter().map(|&id| Action::CastSpell(id)));
                answers.extend(
                    activatable_abilities
                        .iter()
                        .map(|&(id, index)| Action::ActivateAbility(id, index)),
                );
            }
            Decision::ChooseTargets {
                legal_targets,
                can_finish,
                ..
            } => {
                answers.extend(legal_targets.iter().map(|&t| Action::ChooseTarget(t)));
                if *can_finish {
                    answers.push(Action::FinishEffectSelection);
                }
            }
            Decision::ChooseEffectTargets {
                legal_targets,
                can_finish,
                ..
            } => {
                answers.extend(legal_targets.iter().map(|&t| Action::ChooseEffectTarget(t)));
                if *can_finish {
                    answers.push(Action::FinishEffectSelection);
                }
            }
            Decision::ChooseEffectOption { option_count, .. } => {
                answers.extend((0..*option_count).take(8).map(Action::ChooseEffectOption));
            }
            Decision::ChooseCostTargets { candidates, .. } => {
                answers.extend(candidates.iter().map(|&id| Action::ChooseCostTarget(id)));
            }
            Decision::ChooseCastMode { options, .. } => {
                answers.extend(options.iter().map(|&mode| Action::ChooseCastMode(mode)));
            }
            Decision::ChooseKicker { .. } => {
                answers.extend([Action::ChooseKicker(false), Action::ChooseKicker(true)]);
            }
            Decision::ChooseSpellMode { legal_modes, .. } => {
                answers.extend(
                    legal_modes
                        .iter()
                        .map(|&mode| Action::ChooseSpellMode(mode)),
                );
            }
            Decision::ChooseTriggerMode { legal_modes, .. } => {
                answers.extend(
                    legal_modes
                        .iter()
                        .map(|&mode| Action::ChooseTriggerMode(mode)),
                );
            }
            Decision::ChooseEffectBoolean { .. } => {
                answers.extend([
                    Action::ChooseEffectBoolean(false),
                    Action::ChooseEffectBoolean(true),
                ]);
            }
            Decision::ChooseOptionalCost { .. } => answers.push(Action::ChooseOptionalCost(
                crate::engine::OptionalCostChoice::Decline,
            )),
            Decision::ChooseSpellCopyPayment { .. } => {
                answers.push(Action::ChooseSpellCopyPayment(false))
            }
            Decision::ChooseSpellCopyRetarget { .. } => {
                answers.push(Action::ChooseSpellCopyRetarget(false))
            }
            Decision::ChooseMadnessCast { .. } => answers.push(Action::ChooseMadnessCast(false)),
            Decision::Discard { count, choices, .. } => answers.push(Action::Discard(
                choices.iter().copied().take(*count as usize).collect(),
            )),
            Decision::DeclareAttackers { eligible, .. } => {
                answers.push(Action::DeclareAttackers(Vec::new()));
                if engine::validate_declare_attackers(state, eligible).is_ok() {
                    answers.push(Action::DeclareAttackers(eligible.clone()));
                }
            }
            Decision::DeclareBlockers { .. } => answers.push(Action::DeclareBlockers(Vec::new())),
            Decision::OrderTriggers { pending, .. } => {
                answers.push(Action::OrderTriggers((0..pending.len()).collect()));
                answers.push(Action::OrderTriggers((0..pending.len()).rev().collect()));
            }
            Decision::ChooseCombatDamageRange { .. } => {
                answers.push(Action::ChooseCombatDamageRange { upper_half: false })
            }
            Decision::ChooseLegendPermanent { candidates, .. } => {
                answers.extend(
                    candidates
                        .iter()
                        .map(|&id| Action::ChooseLegendPermanent(id)),
                );
            }
            Decision::ChooseLondonMulligan { .. } => {
                answers.push(Action::ChooseLondonMulligan { mulligan: false })
            }
            Decision::ChooseLondonBottom { candidates, .. } => {
                answers.extend(candidates.iter().map(|&id| Action::ChooseLondonBottom(id)));
            }
            Decision::ChooseAttackTarget { candidates, .. } => {
                answers.extend(candidates.iter().map(|&t| Action::ChooseAttackTarget(t)));
            }
            Decision::ChooseEntryColorV36 { .. } => {
                answers.extend((0..5).map(Action::ChooseEffectOption));
            }
            Decision::ChooseEntryCreatureTypeV1 { types, .. } => {
                answers.extend(
                    types
                        .iter()
                        .take(4)
                        .map(|t| Action::ChooseEffectOption(t.choice_index())),
                );
            }
            Decision::ChooseMeddlingMageNameV1 { options, .. } => {
                answers.extend(
                    (0..options.len().min(4)).map(|index| Action::ChooseEffectOption(index as u16)),
                );
            }
            _ => return None,
        }
        answers.retain(|answer| engine::decision_offers_v1(state, decision, answer));
        if answers.is_empty() {
            return None;
        }
        Some(answers.swap_remove(pick(seed, interval, answers.len())))
    }

    /// Plays `decisions` driver intervals from `world` with the seeded
    /// answers and sweeps each one. Returns the intervals swept and every
    /// one that ran on after its crossing.
    pub(crate) fn sweep(world: GameState, decisions: usize, seed: u64) -> (u64, Vec<LateWorkV1>) {
        sweep_scripted(world, &[], decisions, seed)
    }

    /// [`sweep`], answering the first decisions with `script` (each answer
    /// used only when the decision offers it, else the seeded answer).
    pub(crate) fn sweep_scripted(
        world: GameState,
        script: &[Action],
        decisions: usize,
        seed: u64,
    ) -> (u64, Vec<LateWorkV1>) {
        let (swept, late, _) = sweep_scripted_crossings(world, script, decisions, seed);
        (swept, late)
    }

    /// [`sweep_scripted`], also returning every crossing with the source of
    /// its bound halt.
    pub(crate) fn sweep_scripted_crossings(
        world: GameState,
        script: &[Action],
        decisions: usize,
        seed: u64,
    ) -> (u64, Vec<LateWorkV1>, Vec<CrossingV1>) {
        let mut world = world;
        let mut late = Vec::new();
        let mut crossings = Vec::new();
        let mut swept = 0;
        let mut decision = engine::advance_until_decision(&mut world);
        for interval in 0..decisions {
            let scripted = script
                .get(interval)
                .filter(|action| engine::decision_offers_v1(&world, &decision, action))
                .cloned();
            let Some(action) = scripted.or_else(|| answer(&world, &decision, seed, interval))
            else {
                break;
            };
            let before = world.clone();
            take_driver_counts_v1();
            if engine::step(&mut world, action.clone()).is_err() {
                break;
            }
            decision = engine::advance_until_decision(&mut world);
            let cost = take_driver_counts_v1().into_iter().sum::<u64>();
            for k in 1..=cost {
                let mut branch = before.clone();
                let before_len = branch.engine.event_history.len();
                with_bound_v1(k - 1, || {
                    take_driver_counts_v1();
                    late_charges_v1::take();
                    late_fingerprints_v1::take();
                    late_writes_v1::take();
                    let _ = engine::step(&mut branch, action.clone());
                    let terminal = engine::advance_until_decision(&mut branch);
                    let ended_at = take_driver_counts_v1().into_iter().sum::<u64>();
                    let site = late_charges_v1::crossing_site();
                    let sites = late_charges_v1::take();
                    let late_fingerprints = late_fingerprints_v1::take();
                    let late_writes = late_writes_v1::take();
                    swept += 1;
                    // The crossing's terminal is the bound halt, naming its
                    // source.
                    let source = match &terminal {
                        engine::Decision::Halted {
                            mechanic: engine::UnsupportedMechanic::StepBoundExceeded,
                            source,
                        } => Some(*source),
                        _ => None,
                    };
                    crossings.push(CrossingV1 {
                        interval,
                        charge: k,
                        source,
                        site,
                    });
                    if ended_at != k
                        || late_fingerprints != 0
                        || !late_writes.is_empty()
                        || source.is_none()
                    {
                        let history = &branch.engine.event_history;
                        let extra = usize::try_from(ended_at.saturating_sub(k)).unwrap();
                        let from = history.len().saturating_sub(extra).max(before_len);
                        late.push(LateWorkV1 {
                            interval,
                            crossing_charge: k,
                            ended_at,
                            appended_after: history
                                .iter()
                                .skip(from)
                                .map(|event| format!("{:?}", event.kind_v1()))
                                .collect(),
                            sites,
                            late_fingerprints,
                            late_writes,
                            terminal: if source.is_none() {
                                format!("{terminal:?}")
                            } else {
                                String::new()
                            },
                        });
                    }
                });
            }
            if matches!(
                decision,
                Decision::GameOver { .. } | Decision::Halted { .. }
            ) {
                break;
            }
        }
        // The deferral sites this sweep made defer a crossing (shown with
        // `--nocapture`): the sweep's verdict covers each of them.
        println!(
            "deferred_sites_v1 {}",
            super::deferred_sites_v1::take().join(" ")
        );
        (swept, late, crossings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{self, Action};
    use crate::rl_session::RlEpisodeSessionV1;

    fn opening_state() -> GameState {
        RlEpisodeSessionV1::reset(1, 7, 4096).game_state().clone()
    }

    /// #1093: a world is a driver world exactly when its budget is its
    /// driver interval's own and is carried back. Every carrying helper marks
    /// the copy it runs while the world it carries to is a driver world, and
    /// only then: a staged transaction, a staged effect, a carried preview
    /// and a site's own copy ([`mark_driver_copy_v1`]); a detached preview,
    /// a plain clone and any copy outside a driver call stay unmarked.
    #[test]
    fn driver_world_marks_follow_the_carried_budget() {
        // (inside a driver call, the copy each carrier runs is a driver world)
        let carriers = |state: &mut GameState| {
            let mut marked = Vec::new();
            staged_transaction_v1(state, |staged| {
                marked.push(("staged transaction", is_driver_world_v1(staged)));
                Ok(())
            })
            .unwrap();
            let mut staged = state.clone();
            try_staged_effect_v1(state, &mut staged, ObjectId(1), |staged| {
                marked.push(("staged effect", is_driver_world_v1(staged)));
                Ok(())
            })
            .unwrap();
            let mut scratch = state.clone();
            marked.push((
                "carried preview",
                PreviewMeterV1::carried(state).run(&mut scratch, |w| is_driver_world_v1(w)),
            ));
            let mut copy = state.clone();
            marked.push((
                "site copy",
                on_driver_copy_v1(state, &mut copy, |w| is_driver_world_v1(w)),
            ));
            let guard = mark_driver_copy_v1(state, &mut copy);
            marked.push(("site guard", is_driver_world_v1(&guard)));
            drop(guard);
            marked.push(("site copy after its guard", is_driver_world_v1(&copy)));
            marked.push((
                "detached preview",
                PreviewMeterV1::detached().run(&mut scratch, |w| is_driver_world_v1(w)),
            ));
            marked.push(("plain clone", is_driver_world_v1(&state.clone())));
            marked.push(("the world itself", is_driver_world_v1(state)));
            marked
        };
        let mut state = opening_state();
        let outside = carriers(&mut state);
        assert!(outside.iter().all(|&(_, marked)| !marked), "{outside:?}");
        let inside = {
            let mut driver = enter_driver_world_v1(&mut state);
            carriers(&mut driver)
        };
        let expected = [
            ("staged transaction", true),
            ("staged effect", true),
            ("carried preview", true),
            ("site copy", true),
            ("site guard", true),
            ("site copy after its guard", false),
            ("detached preview", false),
            ("plain clone", false),
            ("the world itself", true),
        ];
        assert_eq!(inside, expected);
        assert!(!is_driver_world_v1(&state), "every mark ends with its call");
    }

    /// The receiving world's terminal kinds of the round-5 test matrix.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum KindV1 {
        /// A halt the world established before the crossing (at a
        /// state-aware boundary: `establish_halt_v1`).
        Halt,
        /// A halt set on the world without a boundary since: what a carry
        /// finds on the world it settles into.
        HaltOnWorld,
        Loss,
        BothLost,
        Draw,
        EarlierBound,
    }

    const MATRIX_HALT: (UnsupportedMechanic, ObjectId) =
        (UnsupportedMechanic::InvalidEffectContinuation, ObjectId(7));
    const MATRIX_OTHER: (UnsupportedMechanic, ObjectId) =
        (UnsupportedMechanic::InvalidEffectContinuation, ObjectId(9));
    const MATRIX_FIRST: ObjectId = ObjectId(5);
    const MATRIX_SPELL: ObjectId = ObjectId(11);

    /// A world with no terminal and an empty meter, built at the signed
    /// bound whatever bound the caller runs under (its opening plays the
    /// engine to the first decision).
    fn matrix_world() -> GameState {
        let mut state = with_bound_v1(STEP_BOUND_V1, opening_state);
        state.engine.event_history.take_step_budget_v1();
        assert_eq!(state.engine.halted, None);
        state
    }

    fn matrix_cross(state: &mut GameState) {
        while state.engine.event_history.note_step_v1().is_ok() {}
    }

    /// Gives `state` the terminal `kind`, under the bound of the caller.
    fn matrix_prepare(state: &mut GameState, kind: KindV1) {
        match kind {
            KindV1::Halt => {
                establish_halt_v1(state, MATRIX_HALT);
            }
            KindV1::HaltOnWorld => state.engine.halted = Some(MATRIX_HALT),
            KindV1::Loss => state.players[0].has_lost = true,
            KindV1::BothLost => {
                state.players[0].has_lost = true;
                state.players[1].has_lost = true;
            }
            KindV1::Draw => {
                state.mandatory_loop_draw_v1 =
                    Some(crate::mandatory_loop_v1::MandatoryLoopDrawV1 { period: 2 })
            }
            KindV1::EarlierBound => {
                matrix_cross(state);
                assert_eq!(
                    record_overrun_at(state, Some(MATRIX_FIRST)),
                    Some(MATRIX_FIRST)
                );
            }
        }
    }

    /// The terminal `kind` keeps, and the halt the world then holds.
    fn matrix_expected(kind: KindV1) -> (Decision, Option<(UnsupportedMechanic, ObjectId)>) {
        let over = |winner| (Decision::GameOver { winner }, None);
        match kind {
            KindV1::Halt | KindV1::HaltOnWorld => (
                Decision::Halted {
                    mechanic: MATRIX_HALT.0,
                    source: MATRIX_HALT.1,
                },
                Some(MATRIX_HALT),
            ),
            KindV1::Loss => over(Some(crate::ids::PlayerId::P1)),
            KindV1::BothLost | KindV1::Draw => over(None),
            KindV1::EarlierBound => (
                Decision::Halted {
                    mechanic: UnsupportedMechanic::StepBoundExceeded,
                    source: MATRIX_FIRST,
                },
                Some((UnsupportedMechanic::StepBoundExceeded, MATRIX_FIRST)),
            ),
        }
    }

    /// #1093 round 5, ruling 5: the terminal table as a test matrix. Every
    /// settle site, against every terminal the receiving world can hold (a
    /// halt it established, one player lost, both lost, the 104.4b draw, an
    /// earlier bound halt; and, at the sites that carry work from a copy, a
    /// halt simply standing on the world), keeps that terminal after a
    /// crossing, and the world holds no other halt. Sites: the driver's entry
    /// (`drive`), a state-aware boundary (`record_overrun_at`, then
    /// `bound_terminal` through `crossed_terminal_v1`), a validation frame
    /// (`settle_into_frame`), a replay's carried budget
    /// (`carry_replay_budget_v1`), a discarded copy (`carry_staged_work_v1`),
    /// a carried preview (`PreviewMeterV1::carry_to`), an unstaged replay's
    /// crossing (`settle_unstaged`), `establish_halt_v1` and
    /// `answer_reached_terminal_v1`.
    #[test]
    fn the_terminal_matrix_every_settle_site_keeps_the_receiving_worlds_terminal() {
        type SiteV1 = (&'static str, bool, fn(&mut GameState) -> Decision);
        let sites: [SiteV1; 10] = [
            ("driver entry", false, |state| {
                drive(state, |state| {
                    matrix_cross(state);
                    pass(state).expect("the crossed pass returns a terminal")
                })
            }),
            ("state-aware boundary", false, |state| {
                record_overrun_v1(state);
                matrix_cross(state);
                crossed_terminal_v1(state).expect("crossed")
            }),
            ("validation frame", true, |state| {
                let validated = validate_metered_v1(state, |world| {
                    let mut replay = matrix_world();
                    let rebuild = reconstruction_v1(world, &mut replay)?;
                    matrix_cross(&mut replay);
                    rebuild.finish(world, &replay)
                });
                match validated {
                    Err(StopV1::Crossed(crossed)) => crossed.settle_decision(state),
                    other => panic!("the frame crossed: {other:?}"),
                }
            }),
            (
                "carried replay budget, its own source recorded",
                true,
                |state| {
                    let mut replay = matrix_world();
                    matrix_cross(&mut replay);
                    record_overrun_at(&mut replay, Some(ObjectId(13)));
                    carry_replay_budget_v1(state, replay.engine.event_history.step_budget_v1());
                    crossed_terminal_v1(state).expect("crossed")
                },
            ),
            ("carried replay budget, no source", true, |state| {
                let mut replay = matrix_world();
                matrix_cross(&mut replay);
                carry_replay_budget_v1(state, replay.engine.event_history.step_budget_v1());
                crossed_terminal_v1(state).expect("crossed")
            }),
            ("discarded copy", true, |state| {
                let mut staged = state.clone();
                matrix_cross(&mut staged);
                assert!(carry_staged_work_v1(state, &mut staged));
                crossed_terminal_v1(state).expect("crossed")
            }),
            ("carried preview", true, |state| {
                let meter = PreviewMeterV1::carried(state);
                let mut scratch = state.clone();
                meter.run(&mut scratch, matrix_cross);
                assert!(meter.carry_to(state));
                crossed_terminal_at_v1(state, Some(MATRIX_SPELL)).expect("crossed")
            }),
            ("unstaged replay", true, |state| {
                let mut budget = state.engine.event_history.step_budget_v1();
                budget.steps = budget.steps.max(bound() + 1);
                BoundCrossedV1(()).settle_unstaged(&matrix_world(), &mut budget);
                carry_replay_budget_v1(state, budget);
                crossed_terminal_v1(state).expect("crossed")
            }),
            ("establish_halt_v1 after the crossing", false, |state| {
                matrix_cross(state);
                establish_halt_v1(state, MATRIX_OTHER);
                crossed_terminal_v1(state).expect("crossed")
            }),
            ("answer_reached_terminal_v1", false, |state| {
                matrix_cross(state);
                assert!(
                    answer_reached_terminal_v1(state),
                    "the answer reached a terminal"
                );
                crossed_terminal_v1(state).expect("crossed")
            }),
        ];
        let kinds = [
            KindV1::Halt,
            KindV1::HaltOnWorld,
            KindV1::Loss,
            KindV1::BothLost,
            KindV1::Draw,
            KindV1::EarlierBound,
        ];
        for (site, carries, settle) in sites {
            for kind in kinds {
                // A halt standing on the world without a boundary is a
                // carry's case: inside the world's own interval such a halt
                // cannot be told from one set after the crossing, which does
                // not replace the bound halt.
                if kind == KindV1::HaltOnWorld && !carries {
                    continue;
                }
                let (expected, halted) = matrix_expected(kind);
                let mut state = matrix_world();
                let terminal = with_bound_v1(2, || {
                    matrix_prepare(&mut state, kind);
                    settle(&mut state)
                });
                assert_eq!(terminal, expected, "{site} x {kind:?}");
                assert_eq!(
                    state.engine.halted, halted,
                    "{site} x {kind:?}: the world's halt"
                );
            }
        }
    }

    /// The replay-side cases of the round-5 matrix: what a replay's or a
    /// discarded copy's own world holds must not reach the world it settles
    /// into.
    #[derive(Clone, Copy, Debug)]
    enum ReplaySideV1 {
        /// Its world halted at its entry (recorded at its own boundary).
        HaltedAtEntry,
        /// It establishes a halt before it crosses.
        EstablishesHalt,
        /// Its world has a natural result.
        NaturalResult,
        /// It crossed and recorded no source.
        NoSource,
    }

    /// #1093 round 5, ruling 1: a replay or a discarded copy hands back its
    /// steps and its crossing's source only. On a receiving world with no
    /// terminal of its own, a crossing in a validation frame, a carried
    /// replay budget, a carried preview or an unstaged replay settles as the
    /// receiving world's bound halt, whatever the replay's own world held.
    /// (A discarded copy whose own halt or natural result stood at its
    /// crossing is adopted whole, by design: `carry_staged_work_v1`; its
    /// carry is the no-source case.)
    #[test]
    fn a_replay_or_discarded_copy_hands_back_steps_only() {
        fn side(replay: &mut GameState, case: ReplaySideV1) {
            match case {
                ReplaySideV1::HaltedAtEntry => {
                    replay.engine.halted = Some(MATRIX_HALT);
                    record_overrun_v1(replay);
                    matrix_cross(replay);
                }
                ReplaySideV1::EstablishesHalt => {
                    establish_halt_v1(replay, MATRIX_HALT);
                    matrix_cross(replay);
                }
                ReplaySideV1::NaturalResult => {
                    replay.players[0].has_lost = true;
                    matrix_cross(replay);
                    record_overrun_v1(replay);
                }
                ReplaySideV1::NoSource => matrix_cross(replay),
            }
        }
        type CarryV1 = (&'static str, fn(&mut GameState, ReplaySideV1));
        let carries: [CarryV1; 4] = [
            ("validation frame", |state, case| {
                let validated = validate_metered_v1(state, |world| {
                    let mut replay = matrix_world();
                    let rebuild = reconstruction_v1(world, &mut replay)?;
                    side(&mut replay, case);
                    rebuild.finish(world, &replay)
                });
                match validated {
                    Err(StopV1::Crossed(crossed)) => {
                        crossed.settle_decision(state);
                    }
                    other => panic!("the frame crossed: {other:?}"),
                }
            }),
            ("carried replay budget", |state, case| {
                let mut replay = matrix_world();
                replay
                    .engine
                    .event_history
                    .set_step_budget_v1(state.engine.event_history.step_budget_v1());
                side(&mut replay, case);
                carry_replay_budget_v1(state, replay.engine.event_history.step_budget_v1());
            }),
            ("carried preview", |state, case| {
                let meter = PreviewMeterV1::carried(state);
                let mut scratch = state.clone();
                meter.run(&mut scratch, |scratch| side(scratch, case));
                assert!(meter.carry_to(state));
                crossed_terminal_at_v1(state, Some(MATRIX_SPELL));
            }),
            ("unstaged replay", |state, case| {
                let mut original = matrix_world();
                original
                    .engine
                    .event_history
                    .set_step_budget_v1(state.engine.event_history.step_budget_v1());
                side(&mut original, case);
                let mut budget = original.engine.event_history.step_budget_v1();
                budget.halt_source = None;
                BoundCrossedV1(()).settle_unstaged(&original, &mut budget);
                carry_replay_budget_v1(state, budget);
            }),
        ];
        let cases = [
            ReplaySideV1::HaltedAtEntry,
            ReplaySideV1::EstablishesHalt,
            ReplaySideV1::NaturalResult,
            ReplaySideV1::NoSource,
        ];
        for (carry, settle) in carries {
            for case in cases {
                let mut state = matrix_world();
                let terminal = with_bound_v1(2, || {
                    settle(&mut state, case);
                    crossed_terminal_v1(&mut state)
                });
                assert!(
                    matches!(
                        terminal,
                        Some(Decision::Halted {
                            mechanic: UnsupportedMechanic::StepBoundExceeded,
                            ..
                        })
                    ),
                    "{carry} x {case:?}: {terminal:?}"
                );
                assert!(
                    matches!(
                        state.engine.halted,
                        Some((UnsupportedMechanic::StepBoundExceeded, _))
                    ),
                    "{carry} x {case:?}: the world's halt {:?}",
                    state.engine.halted
                );
                assert!(
                    engine::check_game_over(&state).is_none(),
                    "{carry} x {case:?}"
                );
            }
        }
        // The discarded copy's carry: it crossed with no source of its own.
        let mut state = matrix_world();
        let terminal = with_bound_v1(2, || {
            let mut staged = state.clone();
            side(&mut staged, ReplaySideV1::NoSource);
            assert!(carry_staged_work_v1(&mut state, &mut staged));
            crossed_terminal_v1(&mut state)
        });
        assert!(matches!(
            terminal,
            Some(Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                ..
            })
        ));
    }

    /// A preview carried to an interval that already crossed writes nothing:
    /// the live meter keeps its crossing count, and the caller stops.
    #[test]
    fn a_carry_to_a_crossed_interval_writes_nothing() {
        let at = |steps: u64| {
            let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
            state
                .engine
                .event_history
                .set_step_budget_v1(crate::event_history_v1::StepBudgetV1 {
                    steps,
                    ..crate::event_history_v1::StepBudgetV1::default()
                });
            state
        };
        let mut crossed = at(STEP_BOUND_V1 + 1);
        let meter = PreviewMeterV1::carried(&crossed);
        // The preview's own count runs past the live one.
        meter.steps.set(STEP_BOUND_V1 + 9);
        assert!(meter.carry_to(&mut crossed));
        let budget = crossed.engine.event_history.step_budget_v1();
        assert_eq!(budget.steps, STEP_BOUND_V1 + 1);
        assert_eq!(budget.halt_source, None);

        // Below the bound the carry raises the live count to the preview's.
        let mut live = at(10);
        let meter = PreviewMeterV1::carried(&live);
        meter.steps.set(STEP_BOUND_V1 + 1);
        assert!(meter.carry_to(&mut live));
        assert_eq!(
            live.engine.event_history.step_budget_v1().steps,
            STEP_BOUND_V1 + 1
        );
        // An exact fit carries and reports no crossing.
        let mut fit = at(10);
        let meter = PreviewMeterV1::carried(&fit);
        meter.steps.set(STEP_BOUND_V1);
        assert!(!meter.carry_to(&mut fit));
        assert_eq!(
            fit.engine.event_history.step_budget_v1().steps,
            STEP_BOUND_V1
        );
    }

    /// Answers every engine decision with its first legal choice (pass when
    /// priority is offered) until `limit` decisions or a terminal, returning
    /// the terminal decision if one was reached.
    fn play_engine(state: &mut GameState, limit: usize) -> Option<Decision> {
        for _ in 0..limit {
            let decision = engine::advance_until_decision(state);
            assert_eq!(steps_since_decision_v1(state), 0, "zero at the boundary");
            let action = match &decision {
                Decision::GameOver { .. } | Decision::Halted { .. } => return Some(decision),
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
                _ => return None,
            };
            if engine::step(state, action).is_err() {
                return None;
            }
        }
        None
    }

    #[test]
    fn transient_budget_changes_no_bytes_hash_or_equality() {
        let mut state = opening_state();
        let bytes = serde_json::to_vec(&state).unwrap();
        let hash = state.state_hash();
        let before = state.clone();
        for _ in 0..5 {
            state
                .engine
                .event_history
                .note_step_v1()
                .defer_crossing_v1();
        }
        assert_eq!(steps_since_decision_v1(&state), 5);
        assert_eq!(serde_json::to_vec(&state).unwrap(), bytes);
        assert_eq!(state.state_hash(), hash);
        assert_eq!(state, before);
        // A clone carries the work; deserialization starts at zero.
        assert_eq!(steps_since_decision_v1(&state.clone()), 5);
        let restored: GameState = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(steps_since_decision_v1(&restored), 0);
    }

    #[test]
    fn every_driver_call_counts_and_returns_to_zero() {
        let mut state = opening_state();
        take_driver_counts_v1();
        play_engine(&mut state, 40);
        let counts = take_driver_counts_v1();
        assert!(!counts.is_empty());
        assert!(counts.iter().all(|&count| count >= 1), "{counts:?}");
        assert!(counts.iter().all(|&count| count <= STEP_BOUND_V1));
        assert!(state.engine.halted.is_none());
    }

    #[test]
    fn a_bound_halt_stands_over_a_later_halt_reason() {
        let mut state = opening_state();
        let other = UnsupportedMechanic::InvalidEffectContinuation;
        let decision = with_bound_v1(3, || {
            drive(&mut state, |state| {
                // An inner loop passes the bound and stops; an error path
                // then records another reason and returns it.
                while inner_pass(state).is_ok() {}
                assert_eq!(
                    state.engine.halted.map(|(mechanic, _)| mechanic),
                    Some(UnsupportedMechanic::StepBoundExceeded)
                );
                state.engine.halted = Some((other, ObjectId(0)));
                // The next pass of the advance loop restores the bound halt.
                assert!(matches!(
                    pass(state),
                    Some(Decision::Halted {
                        mechanic: UnsupportedMechanic::StepBoundExceeded,
                        ..
                    })
                ));
                state.engine.halted = Some((other, ObjectId(0)));
                Decision::Halted {
                    mechanic: other,
                    source: ObjectId(0),
                }
            })
        });
        let Decision::Halted { mechanic, source } = decision else {
            panic!("expected a halt, got {decision:?}");
        };
        assert_eq!(mechanic, UnsupportedMechanic::StepBoundExceeded);
        assert_eq!(state.engine.halted, Some((mechanic, source)));
        assert_eq!(steps_since_decision_v1(&state), 0);
        // A halt recorded before the bound is kept.
        let mut earlier = opening_state();
        let decision = with_bound_v1(3, || {
            drive(&mut earlier, |state| {
                state.engine.halted = Some((other, ObjectId(0)));
                while inner_pass(state).is_ok() {}
                Decision::Halted {
                    mechanic: other,
                    source: ObjectId(0),
                }
            })
        });
        assert_eq!(
            decision,
            Decision::Halted {
                mechanic: other,
                source: ObjectId(0)
            }
        );
        assert_eq!(earlier.engine.halted, Some((other, ObjectId(0))));
    }

    #[test]
    fn answer_and_final_history_event_share_one_budget() {
        let mut state = opening_state();
        state.engine.event_history.take_step_budget_v1();
        let completed = with_bound_v1(3, || {
            state
                .engine
                .event_history
                .note_step_v1()
                .defer_crossing_v1();
            drive(&mut state, |state| {
                for _ in 0..2 {
                    state
                        .engine
                        .event_history
                        .push(crate::event::CommittedEvent::LifeGain {
                            player: crate::ids::PlayerId::P0,
                            amount: 1,
                        })
                        .defer_crossing_v1();
                }
                Decision::GameOver { winner: None }
            })
        });
        assert!(matches!(completed, Decision::GameOver { .. }));
        assert_eq!(steps_since_decision_v1(&state), 0);
        let stopped = with_bound_v1(3, || {
            for _ in 0..2 {
                state
                    .engine
                    .event_history
                    .note_step_v1()
                    .defer_crossing_v1();
            }
            drive(&mut state, |state| {
                for _ in 0..2 {
                    state
                        .engine
                        .event_history
                        .push(crate::event::CommittedEvent::LifeGain {
                            player: crate::ids::PlayerId::P0,
                            amount: 1,
                        })
                        .defer_crossing_v1();
                }
                Decision::GameOver { winner: None }
            })
        });
        assert!(matches!(
            stopped,
            Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                ..
            }
        ));
    }

    /// A saved-state validation's reconstruction is work of the validated
    /// world's interval: it starts from the frame's meter, reports back on
    /// every outcome. A crossing outside resolution ignores unrelated stack
    /// items, and every later reconstruction under the frame refuses at once.
    #[test]
    fn a_reconstruction_charges_its_frame_and_ignores_an_unrelated_item() {
        use crate::state::{StackItem, StackItemKind};
        let mut live = opening_state();
        live.engine.event_history.take_step_budget_v1();
        for _ in 0..3 {
            live.engine.event_history.note_step_v1().defer_crossing_v1();
        }
        let mut saved = opening_state();
        saved.stack.push(StackItem {
            kind: StackItemKind::TriggeredAbility,
            source: ObjectId(41),
            controller: crate::ids::PlayerId::P0,
            targets: Vec::new(),
            is_copy: false,
            inline_effect: None,
            discarded: Vec::new(),
            is_flashback: false,
            mode_chosen: 0,
            madness_offer: false,
            kicked: false,
            v4: crate::state::StackStateV4::default(),
        });
        let run = |live: &mut GameState, charges: u64| {
            validate_metered_v1(live, |world| {
                let mut replay = saved.clone();
                let rebuild = reconstruction_v1(world, &mut replay)?;
                assert!(rebuild.metered());
                assert_eq!(steps_since_decision_v1(&replay), 3, "starts from the frame");
                for _ in 0..charges {
                    if replay.engine.event_history.note_step_v1().is_err() {
                        break;
                    }
                }
                rebuild.finish(world, &replay)?;
                // A second reconstruction after a crossing refuses at once.
                let mut again = saved.clone();
                let second = reconstruction_v1(world, &mut again)?;
                second.finish(world, &again)
            })
        };
        // Below the bound: both reconstructions' work is on the live meter.
        let mut below = live.clone();
        assert!(with_bound_v1(10, || run(&mut below, 4)).is_ok());
        assert_eq!(steps_since_decision_v1(&below), 7);
        // The first replay crosses before processing a stack item.
        let mut crossed = live.clone();
        let result = with_bound_v1(5, || run(&mut crossed, 4));
        assert!(matches!(result, Err(StopV1::Crossed(_))), "{result:?}");
        assert_eq!(steps_since_decision_v1(&crossed), 6);
        let decision = with_bound_v1(5, || {
            drive(&mut crossed, |_| Decision::GameOver { winner: None })
        });
        assert_eq!(
            decision,
            Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source: ObjectId(0),
            }
        );
        // Without a frame a reconstruction keeps its own budget.
        let mut unframed = saved.clone();
        let rebuild = reconstruction_v1(&live, &mut unframed).unwrap();
        assert!(!rebuild.metered());
        assert_eq!(steps_since_decision_v1(&unframed), 0);
        rebuild.finish(&live, &unframed).unwrap();
        assert_eq!(steps_since_decision_v1(&live), 3);
    }

    /// T17: when a crossing keeps an established natural result (the halt
    /// field stays empty), the driver returns that terminal at once: no
    /// battlefield scan for an unsupported donor follows the crossing. With
    /// both libraries empty the first draw loses the game, and under the
    /// historical rules the engine runs on after that state-based loss; every
    /// charge of every interval of the game is made the crossing in turn.
    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn a_crossing_that_keeps_a_natural_result_scans_no_donor_after_it() {
        let mut world = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
        // `None`: the game's first advance; else the answer to the decision.
        let mut answer: Option<Action> = None;
        let mut late = Vec::new();
        let mut swept = 0u64;
        let mut ended = false;
        for _ in 0..64 {
            let start = world.clone();
            let run = |world: &mut GameState| {
                if let Some(action) = &answer {
                    let _ = engine::step(world, action.clone());
                }
                engine::advance_until_decision(world)
            };
            take_driver_counts_v1();
            let decision = run(&mut world);
            let cost = take_driver_counts_v1().into_iter().sum::<u64>();
            for bound in 0..cost {
                let mut branch = start.clone();
                crate::full_text_v1::late_donor_scans_v1::take();
                let result = with_bound_v1(bound, || run(&mut branch));
                let scans = crate::full_text_v1::late_donor_scans_v1::take();
                swept += 1;
                if scans != 0 {
                    late.push((bound, scans, result));
                }
            }
            if matches!(decision, Decision::GameOver { .. }) {
                ended = true;
                break;
            }
            answer = Some(match decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
                other => panic!("unexpected decision {other:?}"),
            });
        }
        assert!(ended, "a draw from an empty library ends the game");
        assert!(swept > 10, "{swept}");
        assert!(
            late.is_empty(),
            "(bound, late donor scans, result): {late:?}"
        );
    }

    /// T17: a crossed interval's terminal is kept once, as it is. After the
    /// crossing neither the in-driver advance nor the driver fingerprints the
    /// world, on the engine driver and through the V2 surface: every charge
    /// of an answered interval is made the crossing in turn.
    #[test]
    fn a_crossed_interval_keeps_its_terminal_once_without_a_world_fingerprint() {
        use crate::surface::SurfaceDecision;
        use crate::surface_v2::HarnessSurfaceV2;
        let mut state = opening_state();
        // An interval with real work: pass priority until a pass costs more
        // than a few charges (the turn moves on through its steps).
        let mut answered = None;
        for _ in 0..40 {
            let decision = engine::advance_until_decision(&mut state);
            let action = match decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
                other => panic!("unexpected decision {other:?}"),
            };
            let mut probe = state.clone();
            take_driver_counts_v1();
            engine::step(&mut probe, action.clone()).unwrap();
            engine::advance_until_decision(&mut probe);
            let cost = take_driver_counts_v1().into_iter().sum::<u64>();
            if cost >= 4 {
                answered = Some((action, cost));
                break;
            }
            engine::step(&mut state, action).unwrap();
        }
        let (action, cost) = answered.expect("an interval with at least four charges");
        let mut swept = 0;
        for k in 1..=cost {
            // The engine driver.
            let mut branch = state.clone();
            late_fingerprints_v1::take();
            let decision = with_bound_v1(k - 1, || {
                let _ = engine::step(&mut branch, action.clone());
                engine::advance_until_decision(&mut branch)
            });
            assert!(
                matches!(
                    decision,
                    Decision::Halted { .. } | Decision::GameOver { .. }
                ),
                "charge {k}: {decision:?}"
            );
            assert_eq!(late_fingerprints_v1::take(), 0, "engine driver, charge {k}");
            assert!(
                matches!(
                    branch.engine.event_history.issuance_v1(),
                    IssuanceV1::Terminal(kept) if **kept == decision
                ),
                "charge {k}"
            );
            // The V2 surface's driver call.
            let mut branch = state.clone();
            let mut surface = HarnessSurfaceV2::new();
            late_fingerprints_v1::take();
            let decision = with_bound_v1(k - 1, || {
                let _ = engine::step(&mut branch, action.clone());
                surface.next_decision(&mut branch)
            });
            let SurfaceDecision::Decision(decision) = decision else {
                panic!("charge {k}: a surface reshaping of a crossed interval");
            };
            assert_eq!(late_fingerprints_v1::take(), 0, "V2 surface, charge {k}");
            assert!(
                matches!(
                    branch.engine.event_history.issuance_v1(),
                    IssuanceV1::Terminal(kept) if **kept == decision
                ),
                "charge {k}"
            );
            swept += 1;
        }
        assert!(swept >= 4, "{swept}");
    }

    #[test]
    fn continuation_frames_keep_their_own_source() {
        let mut state = opening_state();
        state.engine.event_history.take_step_budget_v1();
        let source = ObjectId(17);
        let stopped = with_bound_v1(0, || {
            drive(&mut state, |state| {
                assert!(effect_frame(state, source).is_err());
                Decision::GameOver { winner: None }
            })
        });
        assert!(matches!(stopped, Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: actual,
        } if actual == source));
    }

    #[test]
    fn staged_terminal_keeps_its_source_and_meter_at_the_crossing() {
        use crate::event::CommittedEvent;
        use crate::event_history_v1::StepBudgetV1;
        use crate::ids::PlayerId;

        for earlier_halt in [true, false] {
            let mut live = opening_state();
            let enclosing = live.players[0].library[0];
            let held = live.players[1].library[0];
            assert_ne!(enclosing, held);
            live.engine.event_history.set_step_budget_v1(StepBudgetV1 {
                steps: STEP_BOUND_V1,
                staged_effect_source: Some(enclosing),
                ..Default::default()
            });
            let mut staged = live.clone();
            let halt = (UnsupportedMechanic::InvalidEffectContinuation, enclosing);
            let charge = try_staged_effect_v1(&mut live, &mut staged, held, |quote| {
                if earlier_halt {
                    establish_halt_v1(quote, halt);
                } else {
                    quote.players[0].has_lost = true;
                }
                quote
                    .engine
                    .event_history
                    .push(CommittedEvent::UpkeepBegan {
                        player: PlayerId::P0,
                    })
            });
            assert!(charge.is_err());
            let budget = StepBudgetV1 {
                steps: STEP_BOUND_V1 + 1,
                staged_effect_source: Some(held),
                halt_before_overrun: earlier_halt.then_some(halt),
                ..Default::default()
            };
            assert_eq!(live.engine.event_history.step_budget_v1(), budget);
            assert!(matches!(
                live.engine.event_history.last(),
                Some(CommittedEvent::UpkeepBegan {
                    player: PlayerId::P0
                })
            ));
            let terminal = if earlier_halt {
                Decision::Halted {
                    mechanic: halt.0,
                    source: halt.1,
                }
            } else {
                Decision::GameOver {
                    winner: Some(PlayerId::P1),
                }
            };
            assert_eq!(crossed_terminal_v1(&mut live), Some(terminal));
            assert_eq!(live.engine.event_history.step_budget_v1(), budget);
        }
    }

    #[test]
    fn the_bound_preserves_an_established_natural_terminal() {
        let mut state = opening_state();
        state.engine.event_history.take_step_budget_v1();
        let finished = with_bound_v1(1, || {
            drive(&mut state, |state| {
                state
                    .engine
                    .event_history
                    .note_step_v1()
                    .defer_crossing_v1();
                state.players[0].has_lost = true;
                pass(state).expect("the natural terminal is established")
            })
        });
        assert_eq!(
            finished,
            Decision::GameOver {
                winner: Some(crate::ids::PlayerId::P1)
            }
        );
        assert!(state.engine.halted.is_none());
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn a_draw_instruction_cannot_win_after_a_history_append_crosses_the_bound() {
        use crate::ids::PlayerId;
        use crate::policy_observation_v6::tests::put;
        use crate::state::{Step, Zone};

        let player = PlayerId::P0;
        let mut initial = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
        initial.step = Step::Main1;
        initial.engine.event_history.take_step_budget_v1();
        put(
            &mut initial,
            player,
            "Jace, Wielder of Mysteries",
            Zone::Battlefield,
        );
        put(&mut initial, player, "Island", Zone::Library);

        let mut control = initial.clone();
        assert!(!crate::event::draw_instruction(&mut control, player, 2));
        assert_eq!(
            engine::check_game_over(&control),
            Some(Decision::GameOver {
                winner: Some(player)
            })
        );

        let mut single_draw = initial.clone();
        assert!(crate::event::draw_instruction(&mut single_draw, player, 1));
        let first_draw_cost = steps_since_decision_v1(&single_draw);
        assert!((1..STEP_BOUND_V1).contains(&first_draw_cost));

        for _ in 0..(STEP_BOUND_V1 + 1 - first_draw_cost) {
            initial
                .engine
                .event_history
                .note_step_v1()
                .defer_crossing_v1();
        }
        take_driver_counts_v1();
        let decision = drive(&mut initial, |state| {
            assert!(!crate::event::draw_instruction(state, player, 2));
            assert!(state.players[player.index()].library.is_empty());
            assert!(!state.players[player.opponent().index()].has_lost);
            // A separate replacement callback reached after this boundary
            // cannot write a natural result over the first overrun either.
            crate::eternal_cards_v1::e3::replace_empty_library_draw(state, player);
            assert_eq!(engine::check_game_over(state), None);
            Decision::GameOver {
                winner: Some(player),
            }
        });
        assert_eq!(
            decision,
            Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source: ObjectId(0),
            }
        );
        assert_eq!(take_driver_counts_v1(), [65_537]);
        assert_eq!(engine::advance_until_decision(&mut initial), decision);
    }

    /// Deterministic receipt for the signed production bound. Run on each
    /// build of a matched pair with this test name and `--nocapture`.
    #[test]
    fn step_bound_production_edge_fixture_v1() {
        use crate::ids::PlayerId;

        assert_eq!(bound(), 65_536);
        let mut control = opening_state();
        let mut allowed = control.clone();
        take_driver_counts_v1();
        let expected = engine::advance_until_decision(&mut control);
        assert!(!matches!(
            expected,
            Decision::GameOver { .. } | Decision::Halted { .. }
        ));
        let ordinary = take_driver_counts_v1();
        assert_eq!(ordinary.len(), 1);
        assert!((1..STEP_BOUND_V1).contains(&ordinary[0]));

        // Answer-side work carries into the ordinary engine driver. Its last
        // step lands exactly at the bound and still exposes the same decision.
        for _ in 0..STEP_BOUND_V1 - ordinary[0] {
            allowed
                .engine
                .event_history
                .note_step_v1()
                .defer_crossing_v1();
        }
        assert_eq!(engine::advance_until_decision(&mut allowed), expected);
        assert_eq!(allowed, control);
        let allowed_steps = take_driver_counts_v1();
        assert_eq!(allowed_steps, [65_536]);

        let source = ObjectId(17);
        let mut over = allowed.clone();
        for _ in 0..STEP_BOUND_V1 {
            assert!(effect_frame(&mut over, source).is_ok());
        }
        let mut terminal = over.clone();
        let halted = drive(&mut over, |state| {
            assert!(effect_frame(state, source).is_err());
            expected
        });
        assert_eq!(
            halted,
            Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source,
            }
        );
        assert_eq!(
            over.engine.halted,
            Some((UnsupportedMechanic::StepBoundExceeded, source))
        );
        let halt_steps = take_driver_counts_v1();
        assert_eq!(halt_steps, [65_537]);

        // At the same edge a natural outcome is already established before
        // the next charged pass. The administrative halt cannot replace it.
        terminal.players[0].has_lost = true;
        let finished = drive(&mut terminal, |state| {
            pass(state).expect("natural terminal")
        });
        assert_eq!(
            finished,
            Decision::GameOver {
                winner: Some(PlayerId::P1)
            }
        );
        assert_eq!(terminal.engine.halted, None);
        let terminal_steps = take_driver_counts_v1();
        assert_eq!(terminal_steps, [65_537]);
        assert!([&allowed, &over, &terminal]
            .into_iter()
            .all(|state| steps_since_decision_v1(state) == 0));

        println!(
            "T17_BOUNDARY_FIXTURE {}",
            serde_json::json!({
                "allowed": {"steps": allowed_steps[0], "outcome": "decision"},
                "crossed": {"steps": halt_steps[0], "outcome": "StepBoundExceeded", "source": source.0},
                "established_terminal": {"steps": terminal_steps[0], "outcome": "natural", "winner_seat": PlayerId::P1.0},
            })
        );
    }

    #[test]
    fn a_driver_call_past_the_bound_records_an_ordinary_halt() {
        let mut ordinary = opening_state();
        take_driver_counts_v1();
        let natural = play_engine(&mut ordinary, 400);
        let counts = take_driver_counts_v1();
        let largest = *counts.iter().max().unwrap();
        assert!(largest >= 4, "{counts:?}");
        // Under a lower bound the run is unchanged up to a call whose
        // ordinary count exceeds the bound, and halts inside that call.
        let bound = largest / 2;
        let mut bounded = opening_state();
        take_driver_counts_v1();
        let halt = with_bound_v1(bound, || play_engine(&mut bounded, 400));
        let Some(Decision::Halted { mechanic, source }) = halt else {
            panic!("expected a step-bound halt, got {halt:?} (natural run {natural:?})");
        };
        assert_eq!(mechanic, UnsupportedMechanic::StepBoundExceeded);
        assert_eq!(bounded.engine.halted, Some((mechanic, source)));
        let bounded_counts = take_driver_counts_v1();
        let at = bounded_counts.len() - 1;
        assert_eq!(bounded_counts[..at], counts[..at]);
        assert!(counts[at] > bound && bounded_counts[at] > bound);
        assert!(bounded_counts[at] <= counts[at]);
        // The halt is final: the next call returns it without more work.
        assert_eq!(
            engine::advance_until_decision(&mut bounded),
            Decision::Halted { mechanic, source }
        );
    }

    /// Round 23: the structural guard recognizes every reserved crossing
    /// string, not only the reconstruction's (a linked replay's crossing
    /// reaches Metamorph's payment boundary). On a world whose meter holds
    /// no crossing each one trips the guard; on a latched world none does,
    /// and an ordinary refusal never does. The guard is a debug assertion:
    /// a release build compiles it out.
    #[test]
    fn the_crossing_guard_recognizes_every_reserved_crossing_string() {
        let clear = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
        let mut latched = clear.clone();
        let mut budget = latched.engine.event_history.step_budget_v1();
        budget.steps = STEP_BOUND_V1 + 1;
        latched.engine.event_history.set_step_budget_v1(budget);
        assert!(work_exceeded_v1(&latched) && !work_exceeded_v1(&clear));
        assert_eq!(
            BoundCrossedV1(()).defer_to_replay(),
            LINKED_REPLAY_CROSSED_V1
        );
        for refusal in [
            RECONSTRUCTION_CROSSED_V1,
            LINKED_REPLAY_CROSSED_V1,
            INTERVAL_CROSSED_V1,
        ] {
            assert!(is_crossing_refusal_v1(refusal), "{refusal}");
            debug_assert_crossing_latched_v1(&latched, refusal);
            let tripped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                debug_assert_crossing_latched_v1(&clear, refusal)
            }))
            .is_err();
            assert_eq!(tripped, cfg!(debug_assertions), "{refusal}");
        }
        assert!(!is_crossing_refusal_v1(
            "the decision driver already halted at its work bound"
        ));
        debug_assert_crossing_latched_v1(&clear, "an ordinary refusal");
    }
}
