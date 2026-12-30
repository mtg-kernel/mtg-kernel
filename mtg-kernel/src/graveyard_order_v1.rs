//! Native owner ordering for actual simultaneous graveyard arrivals.
//!
//! An engine operation owns the unresolved batch. Its private working copy
//! can continue speculatively after suspension, but only the checkpoint just
//! at the order boundary becomes visible. Answers replay the original
//! operation and order its actual arrivals before trigger collection resumes.

use crate::effect::EffectObjectBinding;
use crate::engine::{Action, Decision, UnsupportedMechanic};
use crate::event::{CommittedEvent, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::state::{GameState, ObjectLinkV4, Target, Zone};
#[allow(unused_imports)] // Some deferring sites are feature-gated.
use crate::step_bound_v1::DeferCrossingV1 as _;
use crate::step_bound_v1::StopV1;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BatchV1 {
    Effect,
    StateBasedDeaths,
    SacrificeCost,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChoiceV1 {
    batch: BatchV1,
    history_len: usize,
    owner: PlayerId,
    arrivals: [Vec<ArrivalCardV1>; 2],
    chosen: Vec<ArrivalCardV1>,
    remaining: Vec<ArrivalCardV1>,
}

impl ChoiceV1 {
    fn decision(&self) -> Decision {
        let original = &self.arrivals[self.owner.index()];
        let count = original.len() as u16;
        Decision::ChooseEffectTargets {
            player: self.owner,
            source: original[0].binding.object,
            selected_count: self.chosen.len() as u16,
            min_targets: count,
            max_targets: count,
            can_finish: false,
            legal_targets: self
                .remaining
                .iter()
                .map(|card| Target::Object(card.binding.object))
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ArrivalCardV1 {
    binding: EffectObjectBinding,
    printing: u16,
    controller: PlayerId,
}

impl ArrivalCardV1 {
    fn public_ref(self, owner: PlayerId) -> crate::rl::CardStableRefV1 {
        crate::rl::CardStableRefV1 {
            arena_id: self.binding.object.0,
            card_db_id: self.printing,
            owner: owner.into(),
            controller: self.controller.into(),
            zone: Zone::Graveyard,
            zone_change_count: self.binding.expected_zone_change_count,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerV1 {
    choice: ChoiceV1,
    card: ArrivalCardV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum OperationV1 {
    Advance,
    Step(Action),
    EffectBatch(Vec<ProposedEvent>),
    StateBasedActions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingV1 {
    /// The world the operation started from. For an effect batch committed
    /// inside a resolution, its transient scope (the step budget's staged
    /// source and the departure scope) holds the source of that resolution,
    /// which a crossing in the batch's replay names. That scope is evidence
    /// like the issued offer: a clone copies it, and it is never serialized,
    /// hashed or compared, so these bytes and hashes are main's. A world
    /// restored from bytes is a legacy checkpoint without it (R8): its
    /// replay names the source its own world shows.
    original: Box<GameState>,
    operation: OperationV1,
    answers: Vec<AnswerV1>,
    choice: ChoiceV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RunnerV1 {
    answers: Vec<AnswerV1>,
    consumed: usize,
    checkpoint: Option<(Box<GameState>, ChoiceV1)>,
    text_scenes: Vec<TextSceneV1>,
    quoting: bool,
    invalid: bool,
}

#[derive(Debug, Clone, Default, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StateV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<Box<PendingV1>>,
    #[serde(skip)]
    runner: Option<Box<RunnerV1>>,
}

impl PartialEq for StateV1 {
    fn eq(&self, other: &Self) -> bool {
        self.pending == other.pending
    }
}

impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.pending.is_none()
    }
}

pub(crate) fn clear_runner_for_entry_checkpoint(state: &mut GameState) {
    state.engine.graveyard_order_v1.runner = None;
}

pub(crate) fn copy_runner_for_entry_replay(from: &GameState, to: &mut GameState) {
    to.engine.graveyard_order_v1.runner = from.engine.graveyard_order_v1.runner.clone();
}

pub(crate) fn begin_dry_run_runner(state: &mut GameState) -> bool {
    if enabled(state) && state.engine.graveyard_order_v1.runner.is_none() {
        state.engine.graveyard_order_v1.runner = Some(Box::new(RunnerV1 {
            answers: Vec::new(),
            consumed: 0,
            checkpoint: None,
            text_scenes: Vec::new(),
            quoting: false,
            invalid: false,
        }));
        true
    } else {
        false
    }
}

pub(crate) fn finish_dry_run_runner(state: &mut GameState) -> Result<(), String> {
    let runner = state
        .engine
        .graveyard_order_v1
        .runner
        .take()
        .ok_or("graveyard order dry-run lost its native runner")?;
    if runner.checkpoint.is_some() || runner.invalid {
        return Err("graveyard order dry-run unexpectedly suspended".into());
    }
    Ok(())
}

impl Hash for StateV1 {
    fn hash<H: Hasher>(&self, state: &mut H) {
        if let Some(pending) = &self.pending {
            b"native-graveyard-order/v1".hash(state);
            serde_json::to_vec(pending)
                .expect("typed graveyard order checkpoint serializes")
                .hash(state);
        }
    }
}

pub(crate) fn enabled(state: &GameState) -> bool {
    let rules = state.engine.runtime_rules;
    cfg!(feature = "eternal-fixtures")
        && rules.order_graveyard_batches_v1
        && !rules.auto_unobservable_graveyard_order
}

pub(crate) fn owns_operation(state: &GameState) -> bool {
    (state.engine.runtime_rules.order_graveyard_batches_v1
        || !state.engine.graveyard_order_v1.is_empty())
        && state.engine.graveyard_order_v1.runner.is_none()
}

pub(crate) fn pending_original(state: &GameState) -> Option<&GameState> {
    state
        .engine
        .graveyard_order_v1
        .pending
        .as_ref()
        .map(|pending| pending.original.as_ref())
}

pub(crate) fn paused(state: &GameState) -> bool {
    state
        .engine
        .graveyard_order_v1
        .runner
        .as_ref()
        .is_some_and(|runner| runner.checkpoint.is_some())
}

pub(crate) fn has_saved_choice_v1(state: &GameState) -> bool {
    state.engine.graveyard_order_v1.pending.is_some()
}

pub(crate) fn paused_decision(state: &GameState) -> Option<Decision> {
    state
        .engine
        .graveyard_order_v1
        .runner
        .as_ref()?
        .checkpoint
        .as_ref()
        .map(|(_, choice)| choice.decision())
}

/// Replays `operation` from `original` on the interval's `meter`, which
/// seeds the staged world and receives its work on every outcome, a refusal
/// after work ran included.
/// `driver`: the replay runs a driver world's own operation or answer, its
/// world adopted by that driver world or its budget carried back to it
/// (#1093); a validation replay's is not.
fn replay(
    original: &GameState,
    operation: &OperationV1,
    answers: &[AnswerV1],
    meter: &mut crate::event_history_v1::StepBudgetV1,
    driver: bool,
) -> Result<(GameState, Option<Decision>), StopV1> {
    let budget = *meter;
    // An enclosing append may already be past the bound (a sacrifice logged
    // before its batch, a direct sweep inside another operation). Stop before
    // any check, copy or stage; the caller settles on the world it owns.
    crate::step_bound_v1::budget_crossed_v1(budget)?;
    if !enabled(original)
        || !original.engine.graveyard_order_v1.is_empty()
        || original.engine.graveyard_order_v1.runner.is_some()
    {
        return Err("graveyard order lost its original session and operation".into());
    }
    if crate::linked_aura_operation_v1::has_pending(original)
        && !matches!(operation, OperationV1::Advance | OperationV1::Step(_))
    {
        return Err("graveyard order cannot replay an unresolved linked entry operation".into());
    }
    #[cfg(all(test, feature = "eternal-fixtures"))]
    STAGES_V1.with(|count| {
        let (stages, crossed) = count.get();
        let past = crate::step_bound_v1::budget_crossed_v1(budget).is_err();
        count.set((stages + 1, crossed + u64::from(past)));
    });
    let mut staged = original.clone();
    // The retained origin is serialized without runtime bookkeeping. Seed the
    // replay from the live decision, including after an ordinary restore.
    staged.engine.event_history.set_step_budget_v1(budget);
    // A replayed world records only what its own driver issues.
    staged
        .engine
        .event_history
        .set_issuance_v1(crate::step_bound_v1::IssuanceV1::Unissued);
    staged.engine.graveyard_order_v1.runner = Some(Box::new(RunnerV1 {
        answers: answers.to_vec(),
        consumed: 0,
        checkpoint: None,
        text_scenes: Vec::new(),
        quoting: false,
        invalid: false,
    }));
    // Only an effect batch's replay runs outside the resolution that holds
    // its source; the retained original's transient scope names it (none
    // after a restore from bytes). A driver's operation replays the
    // resolution itself.
    let held_source = match operation {
        OperationV1::EffectBatch(_) => crate::step_bound_v1::batch_effect_source_v1(original),
        _ => None,
    };
    // A driver's own operation runs on the staged world as on the driver
    // world it replaces (#1093).
    let result: Result<_, StopV1> = {
        let mut staged = crate::step_bound_v1::DriverWorldV1::marked_if(driver, &mut staged);
        match operation {
            // The staged world continues the driver call's step budget
            // (`step_bound_v1`): it replaces the live state with the work done.
            OperationV1::Advance => Ok(Some(crate::engine::advance_until_decision_in_driver_v1(
                &mut staged,
            ))),
            // A confirmed answer was admitted against its issued decision when
            // it was given; its replay applies it without a second admission.
            OperationV1::Step(action) => {
                crate::engine::step_admitted_v1(&mut staged, action.clone())
                    .map(|()| None)
                    .map_err(StopV1::from)
            }
            OperationV1::EffectBatch(events) => {
                crate::event::try_propose_and_commit_batch(&mut staged, events.clone())
                    .map(|()| None)
                    .map_err(StopV1::from)
            }
            OperationV1::StateBasedActions => {
                crate::trigger::sba_fixed_point(&mut staged);
                Ok(None)
            }
        }
    };
    // The terminal world keeps the runner as it stood at the crossing.
    if let Some(terminal) = crate::step_bound_v1::crossed_terminal_at_v1(&mut staged, held_source) {
        *meter = staged.engine.event_history.step_budget_v1();
        return Ok((staged, Some(terminal)));
    }
    // From here every outcome reports the staged work.
    *meter = staged.engine.event_history.step_budget_v1();
    let runner = staged
        .engine
        .graveyard_order_v1
        .runner
        .take()
        .ok_or("graveyard order lost its private operation owner")?;
    if runner.consumed != answers.len() {
        return Err("graveyard order replay did not consume every exact answer".into());
    }
    if let Some((mut snapshot, choice)) = runner.checkpoint {
        // The checkpoint was taken inside the batch. Publish the scope after normal unwinding.
        snapshot.engine.departure_cause_v1 = std::mem::take(&mut staged.engine.departure_cause_v1);
        snapshot
            .engine
            .event_history
            .set_step_budget_v1(staged.engine.event_history.step_budget_v1());
        let decision = choice.decision();
        snapshot.engine.graveyard_order_v1.pending = Some(Box::new(PendingV1 {
            original: Box::new(original.clone()),
            operation: operation.clone(),
            answers: answers.to_vec(),
            choice,
        }));
        return Ok((*snapshot, Some(decision)));
    }
    if runner.invalid {
        return Err("native graveyard order could not authenticate its batch".into());
    }
    result.map(|decision| (staged, decision))
}

#[cfg(all(test, feature = "eternal-fixtures"))]
thread_local! {
    static STAGES_V1: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// Graveyard-order replays that copied a world since the last call, and of
/// those, copies of a world whose interval was already past the bound
/// (tests only).
#[cfg(all(test, feature = "eternal-fixtures"))]
pub(crate) fn take_stages_v1() -> (u64, u64) {
    STAGES_V1.with(|count| count.replace((0, 0)))
}

/// Validates the pending checkpoint by its replay on `meter`, which
/// receives the replay's work on every outcome. A crossing ends the
/// validation with no comparison, whatever terminal it keeps; a refusal
/// still carries the work done.
fn validate_pending_replay(
    state: &GameState,
    pending: &PendingV1,
    meter: &mut crate::event_history_v1::StepBudgetV1,
) -> Result<(), String> {
    let (rebuilt, _) = match replay(
        &pending.original,
        &pending.operation,
        &pending.answers,
        meter,
        false,
    ) {
        Ok(replayed) => replayed,
        // Crossed before staging: the budget a staged copy would settle.
        Err(StopV1::Crossed(crossed)) => {
            crossed.settle_unstaged(&pending.original, meter);
            return Ok(());
        }
        Err(StopV1::Refused(refusal)) => return Err(refusal),
    };
    *meter = rebuilt.engine.event_history.step_budget_v1();
    if crate::step_bound_v1::budget_crossed_v1(*meter).is_err() {
        return Ok(());
    }
    if rebuilt != *state {
        return Err("graveyard order checkpoint differs from its native replay".into());
    }
    Ok(())
}

/// What the replay of an open question's operation shows (#1837).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuestionCheckV1 {
    /// It ends in exactly this game.
    Genuine,
    /// It is refused or ends in another game.
    Different,
    /// It reached the step limit, or the interval had crossed it before. Nothing
    /// was compared, so this never says that the question is genuine.
    StepLimit,
}

/// Replays the open question's operation for a check that only reads, on a
/// budget of its own. `validate_pending_replay` also returns `Ok` when it
/// crosses the bound, so the budget is asked first.
pub(crate) fn check_question_v1(state: &GameState) -> QuestionCheckV1 {
    if crate::step_bound_v1::crossed_v1(state).is_err() {
        return QuestionCheckV1::StepLimit;
    }
    let Some(pending) = state.engine.graveyard_order_v1.pending.as_ref() else {
        return QuestionCheckV1::Different;
    };
    let mut meter = Default::default();
    let validation = validate_pending_replay(state, pending, &mut meter);
    if crate::step_bound_v1::budget_crossed_v1(meter).is_err() {
        QuestionCheckV1::StepLimit
    } else if validation.is_ok() {
        QuestionCheckV1::Genuine
    } else {
        QuestionCheckV1::Different
    }
}

fn carry_replay_budget(
    state: &mut GameState,
    budget: crate::event_history_v1::StepBudgetV1,
) -> Option<Decision> {
    crate::step_bound_v1::carry_replay_budget_v1(state, budget).map(|source| Decision::Halted {
        mechanic: UnsupportedMechanic::StepBoundExceeded,
        source,
    })
}

pub(crate) struct PublicBoundaryV1 {
    pub(crate) choice: Option<crate::premodern_ordered_public_v1::OrderChoiceV1>,
    pub(crate) unplaced: [Vec<ObjectLinkV4>; 2],
}

/// The whole pending operation is authenticated before reading its projection.
/// Quote-stage identities are carried from the actual post-replacement
/// arrival and disclosed only to its owner at the ordering prompt.
pub(crate) fn public_boundary(
    state: &GameState,
    viewer: PlayerId,
) -> Result<Option<PublicBoundaryV1>, String> {
    // Round 23 (audit finding 1): an interval that already crossed refuses
    // before any replay or projection (the public observations and a repeat
    // `choose_order` all start here).
    crate::step_bound_v1::refuse_crossed_unsettled_v1(state)?;
    if !enabled(state) {
        return Err("Premodern ordered observation requires its native reset profile".into());
    }
    let Some(pending) = state.engine.graveyard_order_v1.pending.as_ref() else {
        return Ok(None);
    };
    let mut budget = Default::default();
    validate_pending_replay(state, pending, &mut budget)?;
    if crate::step_bound_v1::budget_crossed_v1(budget).is_err() {
        return Err("graveyard order checkpoint validation exceeded its budget".into());
    }
    let choice = &pending.choice;
    let unplaced = choice.arrivals.each_ref().map(|arrivals| {
        if arrivals.len() < 2 {
            return Vec::new();
        }
        arrivals
            .iter()
            .map(|card| ObjectLinkV4 {
                object: card.binding.object,
                zone_change_count: card.binding.expected_zone_change_count,
            })
            .collect()
    });
    let view =
        (choice.owner == viewer).then(|| crate::premodern_ordered_public_v1::OrderChoiceV1 {
            batch: choice.batch,
            chosen_bottom_first: choice
                .chosen
                .iter()
                .map(|card| card.public_ref(viewer))
                .collect(),
            native_candidates: choice
                .remaining
                .iter()
                .map(|card| card.public_ref(viewer))
                .collect(),
        });
    Ok(Some(PublicBoundaryV1 {
        choice: view,
        unplaced,
    }))
}

pub(crate) fn advance(state: &mut GameState) -> Decision {
    let result = if let Some(pending) = state.engine.graveyard_order_v1.pending.as_ref() {
        let mut meter = state.engine.event_history.step_budget_v1();
        let validation = validate_pending_replay(state, pending, &mut meter);
        // Round 24: a refusal is checked against the replay meter that produced
        // it, before the carry settles that meter.
        if let Err(refusal) = &validation {
            crate::step_bound_v1::debug_assert_crossing_latched_in_budget_v1(Some(meter), refusal);
        }
        // The validation's work counts on every outcome.
        match carry_replay_budget(state, meter) {
            Some(halt) => Ok(halt),
            None => validation.map(|()| {
                state
                    .engine
                    .graveyard_order_v1
                    .pending
                    .as_ref()
                    .expect("successful validation retains the graveyard order")
                    .choice
                    .decision()
            }),
        }
    } else {
        let mut meter = state.engine.event_history.step_budget_v1();
        let driver = crate::step_bound_v1::is_driver_world_v1(state);
        match replay(state, &OperationV1::Advance, &[], &mut meter, driver) {
            Ok((next, decision)) => {
                *state = next;
                Ok(decision.expect("native advance returns a decision"))
            }
            Err(StopV1::Crossed(crossed)) => Ok(crossed.settle_decision(state)),
            Err(StopV1::Refused(refusal)) => {
                // Round 24: checked against the replay meter before the carry.
                crate::step_bound_v1::debug_assert_crossing_latched_in_budget_v1(
                    Some(meter),
                    &refusal,
                );
                match carry_replay_budget(state, meter) {
                    Some(halt) => Ok(halt),
                    None => Err(refusal),
                }
            }
        }
    };
    result.unwrap_or_else(|_| {
        let (mechanic, source) = halt(state);
        Decision::Halted { mechanic, source }
    })
}

pub(crate) fn step(state: &mut GameState, action: Action) -> Result<(), String> {
    let (next, _) = if let Some(pending) = state.engine.graveyard_order_v1.pending.as_ref() {
        let Action::ChooseEffectTarget(Target::Object(object)) = action else {
            return Err("only an exact graveyard ordering choice is available".into());
        };
        let card = *pending
            .choice
            .remaining
            .iter()
            .find(|card| card.binding.object == object)
            .ok_or("graveyard order choice is not in the native batch")?;
        let mut meter = state.engine.event_history.step_budget_v1();
        let validation = validate_pending_replay(state, pending, &mut meter);
        // Round 24: a refusal is checked against the replay meter that produced
        // it, before the carry settles that meter.
        if let Err(refusal) = &validation {
            crate::step_bound_v1::debug_assert_crossing_latched_in_budget_v1(Some(meter), refusal);
        }
        // An issued answer's validation counts on every outcome: a
        // crossing settles here, a refusal keeps its charge.
        if carry_replay_budget(state, meter).is_some()
            || crate::step_bound_v1::budget_crossed_v1(meter).is_err()
        {
            return Ok(());
        }
        validation?;
        let pending = state
            .engine
            .graveyard_order_v1
            .pending
            .as_ref()
            .expect("validated graveyard order");
        let mut answers = pending.answers.clone();
        answers.push(AnswerV1 {
            choice: pending.choice.clone(),
            card,
        });
        let driver = crate::step_bound_v1::is_driver_world_v1(state);
        match replay(
            &pending.original,
            &pending.operation,
            &answers,
            &mut meter,
            driver,
        ) {
            Ok(replayed) => replayed,
            // Only when validation kept an earlier terminal's precedence.
            Err(StopV1::Crossed(crossed)) => {
                crossed.settle(state);
                return Ok(());
            }
            Err(StopV1::Refused(refusal)) => {
                // Round 24: checked against the replay meter before the carry.
                crate::step_bound_v1::debug_assert_crossing_latched_in_budget_v1(
                    Some(meter),
                    &refusal,
                );
                carry_replay_budget(state, meter);
                return Err(refusal);
            }
        }
    } else {
        let mut meter = state.engine.event_history.step_budget_v1();
        let driver = crate::step_bound_v1::is_driver_world_v1(state);
        match replay(state, &OperationV1::Step(action), &[], &mut meter, driver) {
            Ok(replayed) => replayed,
            Err(StopV1::Crossed(crossed)) => {
                crossed.settle(state);
                return Ok(());
            }
            Err(StopV1::Refused(refusal)) => {
                // Round 24: checked against the replay meter before the carry.
                crate::step_bound_v1::debug_assert_crossing_latched_in_budget_v1(
                    Some(meter),
                    &refusal,
                );
                carry_replay_budget(state, meter);
                return Err(refusal);
            }
        }
    };
    *state = next;
    Ok(())
}

pub(crate) fn halt(state: &mut GameState) -> (UnsupportedMechanic, ObjectId) {
    let reason = (UnsupportedMechanic::InvalidEffectContinuation, ObjectId(0));
    if let Some(runner) = state.engine.graveyard_order_v1.runner.as_mut() {
        runner.invalid = true;
    }
    state.engine.halted = Some(reason);
    reason
}

fn direct(state: &mut GameState, operation: OperationV1) {
    if !state.engine.graveyard_order_v1.is_empty() {
        return;
    }
    let mut meter = state.engine.event_history.step_budget_v1();
    let driver = crate::step_bound_v1::is_driver_world_v1(state);
    match replay(state, &operation, &[], &mut meter, driver) {
        Ok((next, _)) => *state = next,
        // Crossed before staging: settle on this world, copy nothing.
        Err(StopV1::Crossed(crossed)) => {
            crossed.settle(state);
        }
        Err(StopV1::Refused(refusal)) => {
            // Round 24: checked against the replay meter before the carry.
            crate::step_bound_v1::debug_assert_crossing_latched_in_budget_v1(Some(meter), &refusal);
            // The discarded operation's work still counts.
            if carry_replay_budget(state, meter).is_none() {
                halt(state);
            }
        }
    }
}

pub(crate) fn effect_batch(state: &mut GameState, events: Vec<ProposedEvent>) {
    direct(state, OperationV1::EffectBatch(events));
}

pub(crate) fn state_based_actions(state: &mut GameState) {
    direct(state, OperationV1::StateBasedActions);
}

fn pick(state: &mut GameState, choice: ChoiceV1) -> Result<Option<ArrivalCardV1>, String> {
    let runner = state
        .engine
        .graveyard_order_v1
        .runner
        .as_ref()
        .ok_or("graveyard order batch has no native engine operation owner")?;
    if runner.checkpoint.is_some() {
        return Ok(None);
    }
    if let Some(answer) = runner.answers.get(runner.consumed) {
        if answer.choice != choice || !choice.remaining.contains(&answer.card) {
            return Err("graveyard order answer changed its actual owner or batch".into());
        }
        let card = answer.card;
        state
            .engine
            .graveyard_order_v1
            .runner
            .as_mut()
            .unwrap()
            .consumed += 1;
        return Ok(Some(card));
    }
    // A crossed interval copies no world: the batch suspends without a
    // checkpoint and the replay settles the crossing before reading one.
    if crate::step_bound_v1::crossed_v1(state).is_err() {
        return Ok(None);
    }
    // The original deck and the replay tail are private. Legacy projections
    // refuse this mode before opening any of its exact choice operands.
    let mut snapshot = state.clone();
    snapshot.engine.graveyard_order_v1 = StateV1::default();
    crate::linked_aura_operation_v1::clear_runtime_for_graveyard_checkpoint(&mut snapshot);
    state
        .engine
        .graveyard_order_v1
        .runner
        .as_mut()
        .unwrap()
        .checkpoint = Some((Box::new(snapshot), choice));
    Ok(None)
}

pub(crate) type TextTopV1 = (ObjectLinkV4, u16);

#[derive(Debug, Clone, PartialEq, Eq)]
struct TextSceneV1 {
    before: [Option<TextTopV1>; 2],
    entering: Option<EntryTextV1>,
    deferred_triggers: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EntryTextV1 {
    final_top: [Option<TextTopV1>; 2],
    arrivals: Vec<ObjectLinkV4>,
}

pub(crate) fn batch_text_top(
    state: &GameState,
    host: ObjectLinkV4,
    owner: PlayerId,
) -> Option<Option<TextTopV1>> {
    let scene = state
        .engine
        .graveyard_order_v1
        .runner
        .as_ref()?
        .text_scenes
        .last()?;
    Some(match &scene.entering {
        Some(entry) if entry.arrivals.contains(&host) => entry.final_top[owner.index()],
        _ => scene.before[owner.index()],
    })
}

/// When a donor itself is arriving later in this batch, a trigger can bind
/// that donor's real public incarnation only after the last move.
pub(crate) fn quoting_entry_scene(state: &GameState) -> bool {
    state
        .engine
        .graveyard_order_v1
        .runner
        .as_ref()
        .is_some_and(|runner| runner.quoting)
}

pub(crate) fn defer_donated_entry(
    state: &mut GameState,
    marker: CommittedEvent,
) -> Result<bool, String> {
    let Some(scene) = state
        .engine
        .graveyard_order_v1
        .runner
        .as_mut()
        .and_then(|runner| runner.text_scenes.last_mut())
        .filter(|scene| scene.entering.is_some())
    else {
        return Ok(false);
    };
    let index = u64::try_from(state.engine.event_history.len())
        .map_err(|_| "ordered entry history index exceeds u64")?;
    scene.deferred_triggers.push(index);
    state.engine.event_history.push(marker).defer_crossing_v1();
    Ok(true)
}

/// Defers a Shapeshifter entry's donor check to the end of the ordered entry
/// scene, where trigger suppression is judged with every simultaneous entrant
/// and departure applied. Writes no history.
pub(crate) fn defer_entry_check(state: &mut GameState, check: u64) -> bool {
    let Some(scene) = state
        .engine
        .graveyard_order_v1
        .runner
        .as_mut()
        .and_then(|runner| runner.text_scenes.last_mut())
        .filter(|scene| scene.entering.is_some())
    else {
        return false;
    };
    scene.deferred_triggers.push(check);
    true
}

type ArrivalsV1 = [Vec<(usize, ArrivalCardV1)>; 2];

#[cfg(all(test, feature = "eternal-fixtures"))]
thread_local! {
    static ORDER_CONSTRUCTIONS_V1: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Ordering menus a batch began to construct since the last call (tests only).
#[cfg(all(test, feature = "eternal-fixtures"))]
fn take_order_constructions_v1() -> u64 {
    ORDER_CONSTRUCTIONS_V1.with(|count| count.replace(0))
}

pub(crate) struct OrderedEntrySceneV1 {
    original: ArrivalsV1,
    ordered: ArrivalsV1,
    text: EntryTextV1,
}

fn leaves_graveyard(state: &GameState, event: &ProposedEvent) -> bool {
    matches!(event, ProposedEvent::ZoneChange(change)
        if change.to_zone != Zone::Graveyard && state.objects.try_get(change.object)
            .is_some_and(|live| live.zone == Zone::Graveyard))
}

pub(crate) fn needs_ordered_entry_scene(state: &GameState, events: &[ProposedEvent]) -> bool {
    enabled(state)
        && !quoting_entry_scene(state)
        && events.iter().any(|event| {
            matches!(event, ProposedEvent::ZoneChange(change)
                if change.to_zone == Zone::Graveyard)
                || leaves_graveyard(state, event)
        })
        && events.iter().any(|event| {
            matches!(event,
            ProposedEvent::ZoneChange(change) if change.to_zone == Zone::Battlefield)
                || matches!(event, ProposedEvent::CreateToken(_))
        })
        && (state
            .players
            .iter()
            .flat_map(|player| player.battlefield.iter().copied())
            .any(|id| {
                crate::full_text_v1::owns_definition(
                    &crate::card_def::CARD_DEFS[usize::from(state.objects.get(id).card_def)],
                )
            })
            || events.iter().any(|event| match event {
                ProposedEvent::ZoneChange(change) if change.to_zone == Zone::Battlefield => {
                    crate::full_text_v1::owns_definition(
                        &crate::card_def::CARD_DEFS
                            [usize::from(state.objects.get(change.object).card_def)],
                    )
                }
                ProposedEvent::CreateToken(token) => crate::full_text_v1::owns_definition(
                    &crate::card_def::CARD_DEFS[usize::from(token.token_def)],
                ),
                _ => false,
            }))
}

pub(crate) fn quote_scene(state: &GameState) -> Result<GameState, String> {
    let mut quote = state.clone();
    quote
        .engine
        .graveyard_order_v1
        .runner
        .as_mut()
        .ok_or("graveyard entry quote lost its native operation")?
        .quoting = true;
    Ok(quote)
}

/// One lexical native batch. Observe its actual committed zone changes
/// because destination-only replacements can still run during materialization.
pub(crate) struct PreparedBatchV1 {
    batch: BatchV1,
    history_start: usize,
    possible_arrivals: Vec<EffectObjectBinding>,
}

impl PreparedBatchV1 {
    pub(crate) fn capture(
        state: &GameState,
        events: &[ProposedEvent],
        batch: BatchV1,
    ) -> Result<Option<Self>, String> {
        if !enabled(state) {
            return Ok(None);
        }
        let mut possible_arrivals = Vec::new();
        for event in events {
            let ProposedEvent::ZoneChange(change) = event else {
                continue;
            };
            if change.to_zone != Zone::Graveyard {
                continue;
            }
            let live = state
                .objects
                .try_get(change.object)
                .ok_or("graveyard batch member does not exist")?;
            if live.zone == Zone::Graveyard || !live.is_physical_card() {
                continue;
            }
            let binding = EffectObjectBinding {
                object: change.object,
                expected_zone: live.zone,
                expected_zone_change_count: live.zone_change_count,
            };
            if possible_arrivals.contains(&binding) {
                return Err("graveyard order batch repeats a physical card".into());
            }
            possible_arrivals.push(binding);
        }
        // A departure-only batch can expose a different donor to a
        // simultaneous entrant without creating an order choice.
        if possible_arrivals.is_empty()
            && !(events.iter().any(|event| leaves_graveyard(state, event))
                && needs_ordered_entry_scene(state, events))
        {
            return Ok(None);
        }
        Ok(Some(Self {
            batch,
            history_start: state.engine.event_history.len(),
            possible_arrivals,
        }))
    }

    pub(crate) fn begin(
        &self,
        state: &mut GameState,
        ordered_scene: Option<&OrderedEntrySceneV1>,
    ) -> Result<(), String> {
        let text = [PlayerId::P0, PlayerId::P1].map(|owner| {
            state
                .engine
                .graveyard_order_v1
                .runner
                .as_ref()
                .and_then(|runner| runner.text_scenes.last())
                .map(|scene| scene.before[owner.index()])
                .unwrap_or_else(|| crate::full_text_v1::graveyard_text_top(state, owner))
        });
        state
            .engine
            .graveyard_order_v1
            .runner
            .as_mut()
            .ok_or("graveyard order batch lost its native operation")?
            .text_scenes
            .push(TextSceneV1 {
                before: text,
                entering: ordered_scene.map(|scene| scene.text.clone()),
                deferred_triggers: Vec::new(),
            });
        Ok(())
    }

    fn actual_arrivals(&self, state: &GameState) -> Result<ArrivalsV1, String> {
        let mut actual: ArrivalsV1 = Default::default();
        for owner in [PlayerId::P0, PlayerId::P1] {
            for (slot, &object) in state.players[owner.index()].graveyard.iter().enumerate() {
                let Some(before) = self
                    .possible_arrivals
                    .iter()
                    .find(|member| member.object == object)
                else {
                    continue;
                };
                let live = state.objects.get(object);
                if before.expected_zone_change_count.checked_add(1) != Some(live.zone_change_count)
                    || !state
                        .engine
                        .event_history
                        .iter()
                        .skip(self.history_start)
                        .any(|event| {
                            matches!(event, CommittedEvent::ZoneChange {
                            object: moved, from, to: Zone::Graveyard, ..
                        } if *moved == object && *from == before.expected_zone)
                        })
                {
                    return Err("graveyard arrival lost its native zone-change occurrence".into());
                }
                actual[owner.index()].push((
                    slot,
                    ArrivalCardV1 {
                        binding: EffectObjectBinding {
                            object,
                            expected_zone: Zone::Graveyard,
                            expected_zone_change_count: live.zone_change_count,
                        },
                        printing: crate::rl::projected_card_def(
                            state,
                            object,
                            live.zone_change_count,
                        ),
                        controller: live.controller,
                    },
                ));
            }
        }
        Ok(actual)
    }

    fn choose_order(
        &self,
        state: &mut GameState,
        actual: &ArrivalsV1,
    ) -> Result<Option<ArrivalsV1>, String> {
        #[cfg(all(test, feature = "eternal-fixtures"))]
        ORDER_CONSTRUCTIONS_V1.with(|count| count.set(count.get() + 1));
        let active = state.active_player;
        let mut ordered: ArrivalsV1 = Default::default();
        let arrivals: [Vec<_>; 2] = actual
            .each_ref()
            .map(|rows| rows.iter().map(|(_, card)| *card).collect());
        for owner in [active, active.opponent()] {
            let rows = &actual[owner.index()];
            let mut remaining = arrivals[owner.index()].clone();
            let mut chosen = Vec::new();
            u16::try_from(remaining.len())
                .map_err(|_| "graveyard order exceeds native action width")?;
            while remaining.len() > 1 {
                let choice = ChoiceV1 {
                    batch: self.batch,
                    history_len: state.engine.event_history.len(),
                    owner,
                    arrivals: arrivals.clone(),
                    chosen: chosen.clone(),
                    remaining: remaining.clone(),
                };
                let Some(card) = pick(state, choice)? else {
                    return Ok(None);
                };
                remaining.retain(|candidate| *candidate != card);
                chosen.push(card);
            }
            chosen.extend(remaining);
            ordered[owner.index()] = rows.iter().map(|(slot, _)| *slot).zip(chosen).collect();
        }
        Ok(Some(ordered))
    }

    pub(crate) fn prepare_ordered_entry(
        &self,
        state: &mut GameState,
        mut quote: GameState,
    ) -> Result<Option<OrderedEntrySceneV1>, String> {
        if quote.engine.halted.is_some() || crate::linked_aura_operation_v1::has_pending(&quote) {
            return Err("graveyard entry quote could not complete its native batch".into());
        }
        let original = self.actual_arrivals(&quote)?;
        let Some(ordered) = self.choose_order(state, &original)? else {
            return Ok(None);
        };
        apply_order(&mut quote, &ordered);
        let final_top = [PlayerId::P0, PlayerId::P1]
            .map(|owner| crate::full_text_v1::graveyard_text_top(&quote, owner));
        let arrivals = self.battlefield_arrivals(&quote);
        Ok(Some(OrderedEntrySceneV1 {
            original,
            ordered,
            text: EntryTextV1 {
                final_top,
                arrivals,
            },
        }))
    }

    fn battlefield_arrivals(&self, state: &GameState) -> Vec<ObjectLinkV4> {
        state
            .engine
            .event_history
            .iter()
            .skip(self.history_start)
            .filter_map(crate::trigger::battlefield_entry_object)
            .filter_map(|object| {
                let live = state.objects.try_get(object)?;
                (live.zone == Zone::Battlefield).then_some(ObjectLinkV4 {
                    object,
                    zone_change_count: live.zone_change_count,
                })
            })
            .collect()
    }

    pub(crate) fn finish(
        self,
        state: &mut GameState,
        ordered_scene: Option<OrderedEntrySceneV1>,
    ) -> Result<(), StopV1> {
        crate::step_bound_v1::crossed_v1(state)?;
        let runner = state
            .engine
            .graveyard_order_v1
            .runner
            .as_mut()
            .ok_or("graveyard order batch lost its native operation")?;
        let scene = runner
            .text_scenes
            .pop()
            .ok_or("graveyard order batch lost its frozen departure scene")?;
        let quoting = runner.quoting;
        if quoting || state.engine.halted.is_some() || paused(state) {
            return Ok(());
        }
        let actual = self.actual_arrivals(state)?;
        let expected_top = ordered_scene.as_ref().map(|plan| plan.text.final_top);
        let ordered = if let Some(plan) = ordered_scene {
            if plan.original != actual || plan.text.arrivals != self.battlefield_arrivals(state) {
                return Err("graveyard entry quote differs from actual native arrivals".into());
            }
            plan.ordered
        } else {
            let Some(ordered) = self.choose_order(state, &actual)? else {
                return Ok(());
            };
            ordered
        };
        apply_order(state, &ordered);
        if expected_top.is_some_and(|expected| {
            [PlayerId::P0, PlayerId::P1]
                .map(|owner| crate::full_text_v1::graveyard_text_top(state, owner))
                != expected
        }) {
            return Err("graveyard entry quote lost its selected final text".into());
        }
        for index in scene.deferred_triggers {
            crate::full_text_v1::record_batch_entry_trigger(state, index)?;
            crate::step_bound_v1::crossed_v1(state)?;
        }
        Ok(())
    }
}

fn apply_order(state: &mut GameState, ordered: &ArrivalsV1) {
    for (player, rows) in state.players.iter_mut().zip(ordered) {
        for (slot, card) in rows {
            player.graveyard[*slot] = card.binding.object;
        }
    }
}

pub(crate) fn refuse_legacy(state: &GameState) -> Result<(), String> {
    if state.engine.runtime_rules.order_graveyard_batches_v1
        || !state.engine.graveyard_order_v1.is_empty()
    {
        return Err("native graveyard ordering requires its distinct public consumer".into());
    }
    Ok(())
}

#[cfg(all(test, feature = "eternal-fixtures"))]
mod tests {
    use super::*;
    use crate::engine::{advance_until_decision, step};
    use crate::policy_observation_v6::tests::put;
    use crate::state::Step;

    fn ready(active: PlayerId) -> GameState {
        let mut state = GameState::new_from_libraries_with_graveyard_order_v1(
            &[],
            &[],
            crate::rl::card_name,
            60_011,
            active,
        );
        state.step = Step::Main1;
        state
    }

    fn pick_next(state: &mut GameState, owner: PlayerId, ids: &[ObjectId], pick: ObjectId) {
        let Decision::ChooseEffectTargets {
            player,
            legal_targets,
            can_finish,
            ..
        } = advance_until_decision(state)
        else {
            panic!("owner order must suspend the native batch");
        };
        assert_eq!(player, owner);
        assert_eq!(
            legal_targets,
            ids.iter().copied().map(Target::Object).collect::<Vec<_>>()
        );
        assert!(!can_finish);
        step(state, Action::ChooseEffectTarget(Target::Object(pick))).unwrap();
    }

    #[test]
    fn actual_effect_arrivals_ignore_replaced_cards_and_keep_native_move_order() {
        for owner in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(owner);
            let old = put(&mut state, owner, "Forest", Zone::Graveyard);
            let first = put(&mut state, owner, "Island", Zone::Library);
            let second = put(&mut state, owner, "Swamp", Zone::Library);
            put(&mut state, owner, "Dauthi Voidwalker", Zone::Battlefield);
            let replaced = put(&mut state, owner.opponent(), "Forest", Zone::Library);
            let history_start = state.engine.event_history.len();
            // Dauthi's replacement runs during materialization, after the
            // ordinary replacement pass has prepared all three proposals.
            let events = vec![
                ProposedEvent::zone_change(first, Zone::Graveyard),
                ProposedEvent::zone_change(replaced, Zone::Graveyard),
                ProposedEvent::zone_change(second, Zone::Graveyard),
            ];
            crate::event::propose_and_commit_batch(&mut state, events);
            assert_eq!(state.objects.get(replaced).zone, Zone::Exile);
            assert!(crate::eternal_e9b_v1::has_void_counter(&state, replaced));
            let json = serde_json::to_vec(&state).unwrap();
            assert!(refuse_legacy(&state).is_err());
            assert!(step(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(replaced))
            )
            .is_err());
            assert_eq!(serde_json::to_vec(&state).unwrap(), json);
            let mut restored: GameState = serde_json::from_slice(&json).unwrap();
            assert_eq!(state.state_hash(), restored.state_hash());
            pick_next(&mut restored, owner, &[first, second], second);
            assert_eq!(
                restored.players[owner.index()].graveyard,
                [old, second, first]
            );
            let moved = restored
                .engine
                .event_history
                .iter()
                .skip(history_start)
                .filter_map(|row| match row {
                    CommittedEvent::ZoneChange { object, to, .. } => Some((*object, *to)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                moved,
                [
                    (first, Zone::Graveyard),
                    (replaced, Zone::Exile),
                    (second, Zone::Graveyard)
                ]
            );
        }
    }

    #[test]
    fn step_bound_first_overrun_beats_the_later_control_transfer_donor_halt() {
        use crate::step_bound_v1::{drive, steps_since_decision_v1, STEP_BOUND_V1};

        let owner = PlayerId::P0;
        let mut state = ready(owner);
        let source = put(
            &mut state,
            owner,
            "Volrath's Shapeshifter",
            Zone::Battlefield,
        );
        put(&mut state, owner.opponent(), "Masticore", Zone::Graveyard);
        state.engine.event_history.take_step_budget_v1();
        for _ in 1..STEP_BOUND_V1 {
            state
                .engine
                .event_history
                .note_step_v1()
                .defer_crossing_v1();
        }

        let donor_halt = (UnsupportedMechanic::FullTextDonorOutsideSetV1, source);
        let mut allowed = state.clone();
        crate::standard_cards_v1::gain_control(&mut allowed, source, owner.opponent());
        assert_eq!(steps_since_decision_v1(&allowed), STEP_BOUND_V1);
        assert_eq!(allowed.engine.halted, Some(donor_halt));
        // This halt was established on the final allowed step. An ensuing
        // history append must preserve it while draining the interval.
        let earlier = drive(&mut allowed, |state| {
            state
                .engine
                .event_history
                .push(CommittedEvent::UpkeepBegan { player: owner })
                .defer_crossing_v1();
            Decision::Halted {
                mechanic: donor_halt.0,
                source,
            }
        });
        assert_eq!(
            earlier,
            Decision::Halted {
                mechanic: donor_halt.0,
                source
            }
        );

        state
            .engine
            .event_history
            .note_step_v1()
            .defer_crossing_v1();
        // This transfer's receipt is the crossing (65,537).
        assert!(
            crate::standard_cards_v1::try_gain_control(&mut state, source, owner.opponent())
                .is_err()
        );
        assert!(matches!(state.engine.event_history.last(),
            Some(CommittedEvent::OrderedGraveyardControlGainedV1 { permanent, .. })
                if permanent.object == source));
        assert_eq!(steps_since_decision_v1(&state), STEP_BOUND_V1 + 1);
        let expected = Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: ObjectId(0),
        };
        assert_eq!(advance_until_decision(&mut state), expected);
        assert_eq!(advance_until_decision(&mut state), expected);
    }

    #[test]
    fn step_bound_charges_the_mixed_graveyard_entry_quote_before_exposing_order() {
        use crate::step_bound_v1::{steps_since_decision_v1, with_bound_v1, STEP_BOUND_V1};

        let owner = PlayerId::P0;
        let mut state = ready(owner);
        let source = put(&mut state, owner, "Volrath's Shapeshifter", Zone::Hand);
        let first = put(&mut state, owner, "Wall of Roots", Zone::Hand);
        let second = put(&mut state, owner, "Birds of Paradise", Zone::Hand);
        let held = put(&mut state, owner, "Pest Infestation", Zone::Hand);
        let mut ctx = crate::effect::ExecCtx::no_targets(held, owner);
        ctx.stack_item_id = Some(crate::ids::StackItemId(1));
        crate::eternal_premodern_p3d_v1::enter_resolution(&mut state, &ctx);
        state.engine.event_history.take_step_budget_v1();
        let events = vec![
            ProposedEvent::zone_change(source, Zone::Battlefield),
            ProposedEvent::zone_change(first, Zone::Graveyard),
            ProposedEvent::zone_change(second, Zone::Graveyard),
        ];
        assert!(needs_ordered_entry_scene(&state, &events));
        let mut control = state.clone();
        crate::event::propose_and_commit_batch(&mut control, events.clone());
        assert!(control.engine.graveyard_order_v1.pending.is_some());
        assert_eq!(
            crate::eternal_premodern_p3d_v1::departure_batch_sizes(&control),
            None
        );
        let quote_steps = steps_since_decision_v1(&control);
        assert!(quote_steps >= 3);

        for extra in [0, 1] {
            let mut branch = state.clone();
            for _ in 0..(STEP_BOUND_V1 - quote_steps + extra) {
                branch
                    .engine
                    .event_history
                    .note_step_v1()
                    .defer_crossing_v1();
            }
            let result = with_bound_v1(STEP_BOUND_V1, || {
                crate::event::try_propose_and_commit_batch(&mut branch, events.clone())
            });
            assert_eq!(result.is_err(), extra == 1);
            assert_eq!(steps_since_decision_v1(&branch), STEP_BOUND_V1 + extra);
            if extra == 0 {
                assert_eq!(branch, control);
            } else {
                assert!(branch.engine.graveyard_order_v1.pending.is_none());
                assert_eq!(branch.objects.get(source).zone, Zone::Hand);
                assert!(branch.engine.graveyard_order_v1.runner.is_some());
                // The crossing is the batch's last charge, in the live
                // commit after its departure scope opened: the scope stays
                // as it was at the crossing, with no departure recorded in it.
                assert_eq!(
                    crate::eternal_premodern_p3d_v1::departure_batch_sizes(&state),
                    None
                );
                assert_eq!(
                    crate::eternal_premodern_p3d_v1::departure_batch_sizes(&branch),
                    Some((0, 0))
                );
                assert_eq!(
                    advance_until_decision(&mut branch),
                    Decision::Halted {
                        mechanic: UnsupportedMechanic::StepBoundExceeded,
                        source: held,
                    }
                );
            }
        }

        // An earlier natural terminal in the interval (the opponent lost to
        // a state-based action) keeps its precedence over a crossing at any
        // charge of the batch.
        let mut lost = state.clone();
        lost.players[owner.opponent().index()].life = 0;
        crate::trigger::sba_fixed_point(&mut lost);
        let terminal = crate::engine::check_game_over(&lost).expect("the opponent lost");
        lost.engine.event_history.take_step_budget_v1();
        let mut lost_control = lost.clone();
        let _ = crate::event::try_propose_and_commit_batch(&mut lost_control, events.clone());
        let lost_steps = steps_since_decision_v1(&lost_control);
        assert!(lost_steps >= 1);
        for spare in 0..lost_steps {
            let mut crossed = lost.clone();
            for _ in 0..(STEP_BOUND_V1 - spare) {
                crossed
                    .engine
                    .event_history
                    .note_step_v1()
                    .defer_crossing_v1();
            }
            let result = with_bound_v1(STEP_BOUND_V1, || {
                crate::event::try_propose_and_commit_batch(&mut crossed, events.clone())
            });
            assert!(result.is_err(), "crossing {spare}");
            // One charge past the bound in the live commit, or past it by the
            // quote's steps carried at once.
            assert!(
                steps_since_decision_v1(&crossed) > STEP_BOUND_V1,
                "crossing {spare}"
            );
            assert!(
                crossed.engine.graveyard_order_v1.pending.is_none(),
                "crossing {spare}"
            );
            assert_eq!(
                advance_until_decision(&mut crossed),
                terminal,
                "crossing {spare}"
            );
        }
    }

    #[test]
    fn step_bound_charges_validation_and_application_of_a_real_graveyard_choice() {
        let owner = PlayerId::P0;
        let mut state = ready(owner);
        let first = put(&mut state, owner, "Triskelion", Zone::Battlefield);
        let second = put(&mut state, owner, "Palinchron", Zone::Battlefield);
        state.objects.get_mut(first).damage = 100;
        state.objects.get_mut(second).damage = 100;
        crate::trigger::sba_fixed_point(&mut state);
        assert!(
            matches!(advance_until_decision(&mut state), Decision::ChooseEffectTargets {
            player, legal_targets, ..
        } if player == owner && legal_targets.contains(&Target::Object(second)))
        );

        let pending = state.engine.graveyard_order_v1.pending.as_ref().unwrap();
        let mut validation = Default::default();
        validate_pending_replay(&state, pending, &mut validation).unwrap();
        assert!(validation.steps > 0);
        let card = *pending
            .choice
            .remaining
            .iter()
            .find(|card| card.binding.object == second)
            .unwrap();
        let mut answers = pending.answers.clone();
        answers.push(AnswerV1 {
            choice: pending.choice.clone(),
            card,
        });
        let (answered, _) = replay(
            &pending.original,
            &pending.operation,
            &answers,
            &mut Default::default(),
            false,
        )
        .unwrap();
        let application_steps = crate::step_bound_v1::steps_since_decision_v1(&answered);
        assert!(application_steps > 0);

        let mut malformed = state.clone();
        let malformed_choice = &mut malformed
            .engine
            .graveyard_order_v1
            .pending
            .as_mut()
            .unwrap()
            .choice;
        malformed_choice.arrivals[owner.index()].clear();
        let bytes = serde_json::to_vec(&malformed).unwrap();
        let mut malformed: GameState = serde_json::from_slice(&bytes).unwrap();
        let mut within_budget = malformed.clone();
        assert!(matches!(
            advance(&mut within_budget),
            Decision::Halted {
                mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                ..
            }
        ));
        let mut budget = malformed.engine.event_history.step_budget_v1();
        budget.steps = crate::step_bound_v1::STEP_BOUND_V1;
        malformed.engine.event_history.set_step_budget_v1(budget);
        assert!(matches!(
            advance(&mut malformed),
            Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                ..
            }
        ));

        let action = Action::ChooseEffectTarget(Target::Object(second));
        let mut control = state.clone();
        crate::step_bound_v1::with_bound_v1(validation.steps + application_steps, || {
            step(&mut control, action.clone()).unwrap();
        });
        assert!(control.engine.halted.is_none());
        assert_eq!(control.players[owner.index()].graveyard, [second, first]);
        assert_eq!(
            crate::step_bound_v1::steps_since_decision_v1(&control),
            validation.steps + application_steps
        );

        // Either replay fits on its own, but both together cross this bound.
        crate::step_bound_v1::with_bound_v1(validation.steps.max(application_steps), || {
            step(&mut state, action).unwrap();
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::Halted {
                    mechanic: UnsupportedMechanic::StepBoundExceeded,
                    ..
                }
            ));
        });
    }

    /// R11 (typed adapters): a live batch crossing after an earlier natural
    /// terminal in the interval keeps that terminal's precedence.
    #[test]
    fn step_bound_direct_batch_crossing_keeps_an_earlier_natural_terminal() {
        use crate::step_bound_v1::{steps_since_decision_v1, STEP_BOUND_V1};

        for owner in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(owner);
            let first = put(&mut state, owner, "Island", Zone::Library);
            let second = put(&mut state, owner, "Swamp", Zone::Library);
            let events = vec![
                ProposedEvent::zone_change(first, Zone::Graveyard),
                ProposedEvent::zone_change(second, Zone::Graveyard),
            ];
            // The opponent loses to a state-based action earlier in the
            // interval (704.5a).
            state.players[owner.opponent().index()].life = 0;
            crate::trigger::sba_fixed_point(&mut state);
            let terminal = crate::engine::check_game_over(&state).expect("the opponent lost");
            let mut budget = state.engine.event_history.step_budget_v1();
            budget.steps = STEP_BOUND_V1;
            state.engine.event_history.set_step_budget_v1(budget);
            take_order_constructions_v1();
            let result = crate::event::try_propose_and_commit_batch(&mut state, events);
            assert!(result.is_err(), "the first append crosses");
            assert_eq!(take_order_constructions_v1(), 0);
            assert!(state.engine.graveyard_order_v1.pending.is_none());
            assert!(steps_since_decision_v1(&state) > STEP_BOUND_V1);
            assert_eq!(advance_until_decision(&mut state), terminal);
        }
    }

    #[test]
    fn step_bound_direct_batch_settles_its_crossing_before_building_the_order() {
        use crate::step_bound_v1::{steps_since_decision_v1, STEP_BOUND_V1};

        for owner in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(owner);
            let first = put(&mut state, owner, "Island", Zone::Library);
            let second = put(&mut state, owner, "Swamp", Zone::Library);
            let events = vec![
                ProposedEvent::zone_change(first, Zone::Graveyard),
                ProposedEvent::zone_change(second, Zone::Graveyard),
            ];
            assert!(state.engine.graveyard_order_v1.pending.is_none());
            let mut control = state.clone();
            take_order_constructions_v1();
            crate::event::propose_and_commit_batch(&mut control, events.clone());
            assert_eq!(take_order_constructions_v1(), 1);
            assert!(control.engine.graveyard_order_v1.pending.is_some());
            assert!(control.engine.halted.is_none());
            let batch_steps = steps_since_decision_v1(&control);
            assert!((1..STEP_BOUND_V1).contains(&batch_steps));

            for prior_steps in [
                STEP_BOUND_V1 - batch_steps,
                STEP_BOUND_V1 + 1 - batch_steps,
                STEP_BOUND_V1,
            ] {
                let mut branch = state.clone();
                let mut budget = branch.engine.event_history.step_budget_v1();
                budget.steps = prior_steps;
                branch.engine.event_history.set_step_budget_v1(budget);
                crate::event::propose_and_commit_batch(&mut branch, events.clone());
                if prior_steps + batch_steps == STEP_BOUND_V1 {
                    // Exactly the bound: the order is exposed as before, and
                    // the batch restored the departure scope it installed.
                    assert_eq!(take_order_constructions_v1(), 1);
                    assert_eq!(steps_since_decision_v1(&branch), STEP_BOUND_V1);
                    assert!(branch.engine.halted.is_none());
                    assert_eq!(
                        crate::eternal_premodern_p3d_v1::departure_batch_sizes(&branch),
                        None
                    );
                    assert_eq!(
                        branch.engine.graveyard_order_v1.pending,
                        control.engine.graveyard_order_v1.pending
                    );
                    continue;
                }
                // The commit's append crossed: the batch settles before it
                // collects arrivals or builds and snapshots an order menu.
                assert_eq!(take_order_constructions_v1(), 0);
                assert!(steps_since_decision_v1(&branch) > STEP_BOUND_V1);
                if prior_steps + batch_steps == STEP_BOUND_V1 + 1 {
                    assert_eq!(steps_since_decision_v1(&branch), STEP_BOUND_V1 + 1);
                    // The crossing append is inside the survivors' commit: the
                    // batch returns with the scope it installed (an empty
                    // batch outside a resolution), unrestored.
                    assert_eq!(
                        crate::eternal_premodern_p3d_v1::departure_batch_sizes(&branch),
                        Some((0, 0))
                    );
                }
                assert!(branch.engine.graveyard_order_v1.pending.is_none());
                let source = branch
                    .engine
                    .event_history
                    .step_budget_v1()
                    .halt_source
                    .expect("crossing records its halt");
                assert_eq!(
                    branch.engine.halted,
                    Some((UnsupportedMechanic::StepBoundExceeded, source))
                );
                assert_eq!(
                    advance_until_decision(&mut branch),
                    Decision::Halted {
                        mechanic: UnsupportedMechanic::StepBoundExceeded,
                        source,
                    }
                );
            }
        }
    }

    /// V5: a sacrifice logged before its batch can carry the interval past
    /// the bound into the ordered batch's direct replay. Its entry guard
    /// runs before any check, copy or stage.
    #[test]
    fn step_bound_sacrifice_crossing_copies_no_graveyard_replay_world() {
        use crate::step_bound_v1::{steps_since_decision_v1, STEP_BOUND_V1};

        for owner in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(owner);
            let victim = put(&mut state, owner, "Palinchron", Zone::Battlefield);
            let batch = vec![ProposedEvent::zone_change(victim, Zone::Graveyard)];
            let mut control = state.clone();
            take_stages_v1();
            crate::event::propose_and_commit_sacrifice_batch(&mut control, victim, batch.clone());
            let (stages, crossed) = take_stages_v1();
            assert!(
                stages >= 1,
                "the sacrifice batch reaches the graveyard replay"
            );
            assert_eq!(crossed, 0);
            assert_eq!(control.objects.get(victim).zone, Zone::Graveyard);
            assert!(control.engine.halted.is_none());
            let batch_steps = steps_since_decision_v1(&control);
            assert!((2..STEP_BOUND_V1).contains(&batch_steps));

            let mut fits = state.clone();
            let mut budget = fits.engine.event_history.step_budget_v1();
            budget.steps = STEP_BOUND_V1 - batch_steps;
            fits.engine.event_history.set_step_budget_v1(budget);
            crate::event::propose_and_commit_sacrifice_batch(&mut fits, victim, batch.clone());
            take_stages_v1();
            assert_eq!(steps_since_decision_v1(&fits), STEP_BOUND_V1);
            assert_eq!(fits, control);

            // An entry whose interval already crossed: the typed sibling
            // returns before any check, copy, stage or receipt.
            let mut entered = state.clone();
            let mut budget = entered.engine.event_history.step_budget_v1();
            budget.steps = STEP_BOUND_V1 + 1;
            entered.engine.event_history.set_step_budget_v1(budget);
            let before = entered.clone();
            let crossed = crate::event::try_propose_and_commit_sacrifice_batch(
                &mut entered,
                victim,
                batch.clone(),
            )
            .unwrap_err();
            assert_eq!(take_stages_v1(), (0, 0));
            assert_eq!(entered, before, "a crossed entry changed the world");
            assert_eq!(steps_since_decision_v1(&entered), STEP_BOUND_V1 + 1);
            crossed.settle(&mut entered);
            let source = entered
                .engine
                .event_history
                .step_budget_v1()
                .halt_source
                .expect("the settlement records its source");
            let events_before = entered.engine.event_history.len();
            assert_eq!(
                advance_until_decision(&mut entered),
                Decision::Halted {
                    mechanic: UnsupportedMechanic::StepBoundExceeded,
                    source,
                }
            );
            assert_eq!(entered.engine.event_history.len(), events_before);

            // The sacrifice append is the crossing (65,537).
            let mut crossed_state = state.clone();
            let mut budget = crossed_state.engine.event_history.step_budget_v1();
            budget.steps = STEP_BOUND_V1;
            crossed_state
                .engine
                .event_history
                .set_step_budget_v1(budget);
            crate::event::propose_and_commit_sacrifice_batch(
                &mut crossed_state,
                victim,
                batch.clone(),
            );
            assert_eq!(
                take_stages_v1(),
                (0, 0),
                "a crossed interval copied a world"
            );
            assert_eq!(steps_since_decision_v1(&crossed_state), STEP_BOUND_V1 + 1);
            assert!(matches!(
                crossed_state.engine.event_history.iter().last(),
                Some(CommittedEvent::Sacrificed { .. })
            ));
            assert_eq!(crossed_state.objects.get(victim).zone, Zone::Battlefield);
            let source = crossed_state
                .engine
                .event_history
                .step_budget_v1()
                .halt_source
                .expect("crossing records its halt");
            assert_eq!(
                crossed_state.engine.halted,
                Some((UnsupportedMechanic::StepBoundExceeded, source))
            );
            assert_eq!(
                advance_until_decision(&mut crossed_state),
                Decision::Halted {
                    mechanic: UnsupportedMechanic::StepBoundExceeded,
                    source,
                }
            );

            // Any other enclosing append that already crossed reaches the
            // direct replay's entry guard, which stops before any copy.
            let mut enclosed = state.clone();
            let mut budget = enclosed.engine.event_history.step_budget_v1();
            budget.steps = STEP_BOUND_V1 + 1;
            enclosed.engine.event_history.set_step_budget_v1(budget);
            crate::event::propose_and_commit_batch(&mut enclosed, batch.clone());
            assert_eq!(
                take_stages_v1(),
                (0, 0),
                "a crossed interval copied a world"
            );
            assert_eq!(enclosed.objects.get(victim).zone, Zone::Battlefield);
            assert!(matches!(
                advance_until_decision(&mut enclosed),
                Decision::Halted {
                    mechanic: UnsupportedMechanic::StepBoundExceeded,
                    ..
                }
            ));
        }
    }

    #[test]
    fn simultaneous_sba_deaths_order_by_owner_in_apnap_order() {
        for active in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(active);
            let mut groups = Vec::new();
            for owner in [active.opponent(), active] {
                let first = put(&mut state, owner, "Triskelion", Zone::Battlefield);
                let second = put(&mut state, owner, "Palinchron", Zone::Battlefield);
                for id in [first, second] {
                    state.objects.get_mut(id).damage = 100;
                }
                groups.push((owner, first, second));
            }
            crate::trigger::sba_fixed_point(&mut state);
            for &(owner, first, second) in groups.iter().rev() {
                pick_next(&mut state, owner, &[first, second], second);
            }
            assert!(state.engine.graveyard_order_v1.is_empty());
            for (owner, first, second) in groups {
                assert_eq!(state.players[owner.index()].graveyard, [second, first]);
            }
        }
    }

    #[test]
    fn only_already_illegal_auras_order_with_the_current_sba_deaths() {
        let owner = PlayerId::P0;
        let mut state = ready(owner);
        let victim = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
        let invalid = put(&mut state, owner, "Ethereal Armor", Zone::Battlefield);
        let attached = put(&mut state, owner, "Ethereal Armor", Zone::Battlefield);
        let victim_generation = state.objects.get(victim).zone_change_count;
        let aura_generation = state.objects.get(attached).zone_change_count;
        state
            .attach_object_exact(attached, aura_generation, victim, victim_generation)
            .unwrap();
        state.objects.get_mut(victim).damage = 100;

        crate::trigger::sba_fixed_point(&mut state);
        assert_eq!(state.objects.get(attached).zone, Zone::Battlefield);
        pick_next(&mut state, owner, &[victim, invalid], invalid);
        assert!(state.engine.graveyard_order_v1.is_empty());
        assert_eq!(
            state.players[owner.index()].graveyard,
            [invalid, victim, attached]
        );
    }

    #[test]
    fn legend_choice_and_current_deaths_resume_one_ordered_sba_pass() {
        let owner = PlayerId::P1;
        let mut state = ready(owner);
        let keep = put(
            &mut state,
            owner,
            "Akroma, Angel of Wrath",
            Zone::Battlefield,
        );
        let lose = put(
            &mut state,
            owner,
            "Akroma, Angel of Wrath",
            Zone::Battlefield,
        );
        let dying = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
        state.objects.get_mut(dying).damage = 100;

        crate::trigger::sba_fixed_point(&mut state);
        assert!(matches!(advance_until_decision(&mut state),
            Decision::ChooseLegendPermanent { player, candidates }
                if player == owner && candidates == [keep, lose]));
        step(&mut state, Action::ChooseLegendPermanent(keep)).unwrap();
        let pending = serde_json::to_vec(&state).unwrap();
        let mut restored: GameState = serde_json::from_slice(&pending).unwrap();
        pick_next(&mut restored, owner, &[lose, dying], dying);
        assert!(restored.engine.graveyard_order_v1.is_empty());
        assert_eq!(restored.objects.get(keep).zone, Zone::Battlefield);
        assert_eq!(restored.players[owner.index()].graveyard, [dying, lose]);
    }

    #[test]
    fn cast_receipt_restore_accepts_a_spell_held_by_graveyard_order_replay() {
        let owner = PlayerId::P0;
        let mut state = ready(owner);
        let first = put(&mut state, owner, "Birds of Paradise", Zone::Battlefield);
        let second = put(&mut state, owner, "Wall of Roots", Zone::Battlefield);
        let wrath = put(&mut state, owner, "Wrath of God", Zone::Hand);
        state.players[owner.index()].mana_pool[crate::mana::ManaColor::W.pool_index()] = 4;
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { castable_spells, .. } if castable_spells.contains(&wrath)
        ));
        step(&mut state, Action::CastSpell(wrath)).unwrap();
        for _ in 0..2 {
            let decision = advance_until_decision(&mut state);
            assert!(
                matches!(decision, Decision::CastSpellOrPass { .. }),
                "expected priority with Wrath on the stack, got {decision:?}"
            );
            step(&mut state, Action::Pass).unwrap();
        }
        let decision = advance_until_decision(&mut state);
        assert!(
            matches!(decision, Decision::ChooseEffectTargets { .. }),
            "expected Wrath to suspend for graveyard order, got {decision:?}"
        );
        assert_eq!(state.objects.get(wrath).zone, Zone::Stack);
        assert!(!state.stack.iter().any(|item| item.source == wrath));

        let mut missing_receipt = state.clone();
        let receipt_index = missing_receipt
            .engine
            .event_history
            .iter()
            .position(|event| {
                matches!(event,
                    CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == wrath
                )
            })
            .unwrap();
        missing_receipt.engine.event_history.remove(receipt_index);
        let mut invalid =
            serde_json::from_slice(&serde_json::to_vec(&missing_receipt).unwrap()).unwrap();
        assert!(step(
            &mut invalid,
            Action::ChooseEffectTarget(Target::Object(second))
        )
        .unwrap_err()
        .contains("lost its cast identity receipt"));
        assert_eq!(invalid, missing_receipt);

        let mut restored = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        pick_next(&mut restored, owner, &[first, second], second);
        assert_eq!(restored.objects.get(wrath).zone, Zone::Graveyard);
        assert_eq!(
            restored.players[owner.index()].graveyard,
            [second, first, wrath]
        );
    }

    /// The serialized variant name of `event`, so the test also builds
    /// against a build whose copy records have other fields.
    fn event_name(event: &CommittedEvent) -> String {
        serde_json::to_value(event)
            .unwrap()
            .as_object()
            .and_then(|fields| fields.keys().next().cloned())
            .unwrap_or_default()
    }

    /// A virtual copy of Wrath of God resolving its batch: the checkpoint
    /// holds the copy's creation record, no row and no departure yet, while
    /// the original operation still holds its row. That copy is detached,
    /// not lost: the checkpoint restores and the copy then ceases. An
    /// original operation without that row, or a creation naming another
    /// stack incarnation, is refused; a checkpoint from before the copy
    /// records restores as before.
    #[test]
    fn cast_receipt_restore_accepts_a_spell_copy_held_by_graveyard_order_replay() {
        let owner = PlayerId::P0;
        let mut state = ready(owner);
        let first = put(&mut state, owner, "Birds of Paradise", Zone::Battlefield);
        let second = put(&mut state, owner, "Wall of Roots", Zone::Battlefield);
        let wrath = put(&mut state, owner, "Wrath of God", Zone::Hand);
        state.players[owner.index()].mana_pool[crate::mana::ManaColor::W.pool_index()] = 4;
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { castable_spells, .. } if castable_spells.contains(&wrath)
        ));
        step(&mut state, Action::CastSpell(wrath)).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        let (copy, copy_row) = crate::engine::copy_spell_for(&mut state, wrath, owner).unwrap();
        for _ in 0..2 {
            let decision = advance_until_decision(&mut state);
            assert!(
                matches!(decision, Decision::CastSpellOrPass { .. }),
                "expected priority with the copy on the stack, got {decision:?}"
            );
            step(&mut state, Action::Pass).unwrap();
        }
        let decision = advance_until_decision(&mut state);
        assert!(
            matches!(decision, Decision::ChooseEffectTargets { .. }),
            "expected the copy to suspend for graveyard order, got {decision:?}"
        );
        assert_eq!(state.objects.get(copy).zone, Zone::Stack);
        assert_eq!(
            state
                .stack
                .iter()
                .map(|item| item.source)
                .collect::<Vec<_>>(),
            [wrath]
        );
        let names = |state: &GameState| {
            state
                .engine
                .event_history
                .iter()
                .map(event_name)
                .filter(|name| name.starts_with("SpellCopy"))
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&state), ["SpellCopyCreatedV1"]);
        let original = pending_original(&state).unwrap();
        assert!(original
            .stack
            .iter()
            .any(|item| item.source == copy && item.v4.stack_item_id == copy_row));

        let round_trip = |state: &GameState| -> GameState {
            serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
        };
        let mut restored = round_trip(&state);
        pick_next(&mut restored, owner, &[first, second], second);
        assert_eq!(restored.players[owner.index()].graveyard, [second, first]);
        assert_eq!(
            restored
                .stack
                .iter()
                .map(|item| item.source)
                .collect::<Vec<_>>(),
            [wrath]
        );
        assert_eq!(
            names(&restored),
            ["SpellCopyCreatedV1", "SpellCopyCeasedV1"]
        );

        let answer = Action::ChooseEffectTarget(Target::Object(second));
        let mut lost = state.clone();
        lost.engine
            .graveyard_order_v1
            .pending
            .as_mut()
            .unwrap()
            .original
            .stack
            .retain(|item| item.source != copy);
        let mut lost = round_trip(&lost);
        assert!(step(&mut lost, answer.clone())
            .unwrap_err()
            .contains("lost its stack row"));

        let mut moved = state.clone();
        let history = &mut moved.engine.event_history;
        let at = (0..history.len())
            .find(|&at| event_name(history.get(at).unwrap()) == "SpellCopyCreatedV1")
            .unwrap();
        let mut creation = serde_json::to_value(history.remove(at)).unwrap();
        let id = &mut creation["SpellCopyCreatedV1"]["stack_item_id"];
        *id = serde_json::json!(id.as_u64().unwrap() + 100);
        history
            .insert(at, serde_json::from_value(creation).unwrap())
            .unwrap();
        let mut moved = round_trip(&moved);
        assert!(step(&mut moved, answer)
            .unwrap_err()
            .contains("differs from its creation"));

        // A build before the records reaches this checkpoint without the
        // creation record, so its choice also counts one event fewer.
        let mut legacy = state.clone();
        let strip = |state: &mut GameState| {
            let history = &mut state.engine.event_history;
            let before = history.len();
            history.retain(|event| !event_name(event).starts_with("SpellCopy"));
            before - history.len()
        };
        assert_eq!(strip(&mut legacy), 1);
        let pending = legacy.engine.graveyard_order_v1.pending.as_mut().unwrap();
        assert_eq!(strip(pending.original.as_mut()), 1);
        pending.choice.history_len -= 1;
        let mut legacy = round_trip(&legacy);
        pick_next(&mut legacy, owner, &[first, second], second);
        assert_eq!(legacy.players[owner.index()].graveyard, [second, first]);
    }

    #[test]
    fn paid_fireblast_orders_actual_sacrificed_mountains_before_publication() {
        use crate::engine::{CastMode, CostKind};
        use crate::state::CastMethodV4;

        let owner = PlayerId::P0;
        let mut state = ready(owner);
        let first = put(&mut state, owner, "Mountain", Zone::Battlefield);
        let second = put(&mut state, owner, "Mountain", Zone::Battlefield);
        let fireblast = put(&mut state, owner, "Fireblast", Zone::Hand);
        assert!(matches!(advance_until_decision(&mut state),
            Decision::CastSpellOrPass { castable_spells, .. } if castable_spells.contains(&fireblast)));
        step(&mut state, Action::CastSpell(fireblast)).unwrap();
        let target = Target::Player(owner.opponent());
        let mut ordered = false;
        for _ in 0..6 {
            match advance_until_decision(&mut state) {
                Decision::ChooseTargets {
                    spell,
                    legal_targets,
                    ..
                } => {
                    assert_eq!(spell, fireblast);
                    assert!(legal_targets.contains(&target));
                    step(&mut state, Action::ChooseTarget(target)).unwrap();
                }
                Decision::ChooseCastMode { options, .. } => {
                    assert!(options.contains(&CastMode::Alternative));
                    step(&mut state, Action::ChooseCastMode(CastMode::Alternative)).unwrap();
                }
                Decision::ChooseCostTargets {
                    cost_kind: CostKind::SacrificeLands,
                    candidates,
                    ..
                } => {
                    step(&mut state, Action::ChooseCostTarget(candidates[0])).unwrap();
                }
                Decision::ChooseEffectTargets { .. } => {
                    pick_next(&mut state, owner, &[first, second], second);
                    ordered = true;
                    break;
                }
                decision => panic!("unexpected Fireblast decision: {decision:?}"),
            }
        }
        assert!(ordered);
        assert_eq!(state.players[owner.index()].graveyard, [second, first]);
        assert_eq!(state.stack.last().unwrap().source, fireblast);
        assert_eq!(
            state.stack.last().unwrap().v4.cast_method,
            Some(CastMethodV4::Alternative)
        );
        for _ in 0..2 {
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. }
            ));
            step(&mut state, Action::Pass).unwrap();
        }
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(state.players[owner.opponent().index()].life, 16);
    }

    /// A spell whose two cost cards go to the graveyard together. The owner is
    /// asked for their order after the cast left `pending_cast` and before its
    /// receipt is written (#1837).
    struct PaymentQuestionV1 {
        game: GameState,
        asked: Decision,
        owner: PlayerId,
        spell: ObjectId,
        /// In the order in which they arrived.
        cards: [ObjectId; 2],
    }

    /// `owner` casts `spell` at `target` for its alternative cost, paid with
    /// `cards`, up to the question about their order.
    fn pay_until_asked(
        mut game: GameState,
        owner: PlayerId,
        spell: ObjectId,
        target: Target,
        cards: [ObjectId; 2],
    ) -> PaymentQuestionV1 {
        use crate::engine::CastMode;

        let decision = advance_until_decision(&mut game);
        assert!(
            matches!(&decision, Decision::CastSpellOrPass { player, castable_spells, .. }
                if *player == owner && castable_spells.contains(&spell)),
            "{decision:?}"
        );
        step(&mut game, Action::CastSpell(spell)).unwrap();
        for _ in 0..8 {
            let action = match advance_until_decision(&mut game) {
                Decision::ChooseTargets { legal_targets, .. } => {
                    assert!(legal_targets.contains(&target));
                    Action::ChooseTarget(target)
                }
                Decision::ChooseCastMode { options, .. } => {
                    assert!(options.contains(&CastMode::Alternative));
                    Action::ChooseCastMode(CastMode::Alternative)
                }
                Decision::ChooseCostTargets { candidates, .. } => {
                    let next = cards.iter().find(|card| candidates.contains(card));
                    Action::ChooseCostTarget(*next.unwrap())
                }
                asked @ Decision::ChooseEffectTargets { .. } => {
                    assert!(
                        matches!(&asked, Decision::ChooseEffectTargets { player, legal_targets, .. }
                            if *player == owner && *legal_targets == cards.map(Target::Object)),
                        "{asked:?}"
                    );
                    let question = PaymentQuestionV1 {
                        game,
                        asked,
                        owner,
                        spell,
                        cards,
                    };
                    check_between_payment_and_receipt(&question);
                    return question;
                }
                other => panic!("unexpected decision: {other:?}"),
            };
            step(&mut game, action).unwrap();
        }
        panic!("the payment never asked for an order");
    }

    /// Fireblast sacrifices two Mountains.
    fn fireblast_question(owner: PlayerId) -> PaymentQuestionV1 {
        let mut game = ready(owner);
        let mountains = [0, 1].map(|_| put(&mut game, owner, "Mountain", Zone::Battlefield));
        let fireblast = put(&mut game, owner, "Fireblast", Zone::Hand);
        let target = Target::Player(owner.opponent());
        pay_until_asked(game, owner, fireblast, target, mountains)
    }

    /// Foil discards an Island card and another card to counter the opponent's
    /// Lightning Bolt, which is returned too.
    fn foil_question(owner: PlayerId) -> (PaymentQuestionV1, ObjectId) {
        let opponent = owner.opponent();
        let mut game = ready(opponent);
        let bolt = put(&mut game, opponent, "Lightning Bolt", Zone::Hand);
        let foil = put(&mut game, owner, "Foil", Zone::Hand);
        let cards = ["Island", "Opt"].map(|name| put(&mut game, owner, name, Zone::Hand));
        game.players[opponent.index()].mana_pool[crate::mana::ManaColor::R.pool_index()] = 1;
        let target = Target::Player(owner);
        for action in [
            Action::CastSpell(bolt),
            Action::ChooseTarget(target),
            Action::Pass,
        ] {
            let decision = advance_until_decision(&mut game);
            step(&mut game, action).unwrap_or_else(|error| panic!("{decision:?}: {error}"));
        }
        let question = pay_until_asked(game, owner, foil, Target::Object(bolt), cards);
        (question, bolt)
    }

    fn receipt_at(state: &GameState, spell: ObjectId) -> Option<usize> {
        state.engine.event_history.iter().position(|event| {
            matches!(event,
                CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == spell
            )
        })
    }

    /// The world this group of tests is about: no pending cast, no receipt, and
    /// the row as it was when the operation began, with the cast still pending.
    fn check_between_payment_and_receipt(question: &PaymentQuestionV1) {
        let PaymentQuestionV1 { game, spell, .. } = question;
        let row = |state: &GameState| {
            let row = state.stack.iter().find(|item| item.source == *spell);
            row.cloned().unwrap()
        };
        let original = pending_original(game).unwrap();
        assert!(game.engine.pending_cast.is_none());
        assert_eq!(receipt_at(game, *spell), None);
        let cast = original.engine.pending_cast.as_ref().unwrap();
        assert_eq!(cast.spell, *spell);
        assert_eq!(row(game), row(original));
    }

    fn text(state: &GameState) -> String {
        serde_json::to_string(state).unwrap()
    }

    fn reload(state: &GameState) -> GameState {
        serde_json::from_str(&text(state)).unwrap()
    }

    /// Everybody passes until the stack is empty.
    fn pass_until_resolved(game: &mut GameState) {
        for _ in 0..8 {
            let decision = advance_until_decision(game);
            assert!(
                matches!(decision, Decision::CastSpellOrPass { .. }),
                "{decision:?}"
            );
            if game.stack.is_empty() {
                return;
            }
            step(game, Action::Pass).unwrap();
        }
        panic!("the stack never emptied");
    }

    /// Both answers, each in the running game, right after loading, and after the
    /// loaded game asked again. All three write the same save right after the
    /// answer and once the stack is empty, where `check` looks at the result.
    fn check_every_answer(question: &PaymentQuestionV1, check: impl Fn(&GameState, [ObjectId; 2])) {
        let PaymentQuestionV1 {
            game: asked_game,
            asked,
            owner,
            spell,
            cards,
        } = question;
        let saved = text(asked_game);
        for order in [*cards, [cards[1], cards[0]]] {
            let mut ends = Vec::new();
            for route in ["running", "loaded", "loaded and asked again"] {
                let what = format!("{owner:?} {order:?} {route}");
                let mut game = if route == "running" {
                    asked_game.clone()
                } else {
                    reload(asked_game)
                };
                if route == "loaded and asked again" {
                    assert_eq!(advance_until_decision(&mut game), *asked, "{what}");
                    assert_eq!(text(&game), saved, "{what}");
                }
                step(
                    &mut game,
                    Action::ChooseEffectTarget(Target::Object(order[0])),
                )
                .unwrap_or_else(|error| panic!("{what}: {error}"));
                let answered = text(&game);
                assert!(pending_original(&game).is_none(), "{what}");
                assert_eq!(game.players[owner.index()].graveyard, order, "{what}");
                assert_eq!(game.stack.last().unwrap().source, *spell, "{what}");
                assert!(receipt_at(&game, *spell).is_some(), "{what}");
                pass_until_resolved(&mut game);
                check(&game, order);
                ends.push((answered, text(&game)));
            }
            assert!(ends.iter().all(|end| *end == ends[0]), "{owner:?}");
        }
    }

    /// Fireblast's two Mountains (601.2h): a game saved at the question about
    /// their order loads, asks the same question and goes on to the 4 damage.
    #[test]
    fn issue1837_fireblast_goes_on_from_a_save_during_its_payment() {
        for owner in [PlayerId::P0, PlayerId::P1] {
            let question = fireblast_question(owner);
            check_every_answer(&question, |game, [first, second]| {
                let fireblast = question.spell;
                assert_eq!(
                    game.players[owner.index()].graveyard,
                    [first, second, fireblast]
                );
                assert_eq!(game.players[owner.opponent().index()].life, 16);
            });
        }
    }

    /// Foil's two discards are one batch too. Under it lies a spell with its own
    /// receipt.
    #[test]
    fn issue1837_foil_goes_on_from_a_save_during_its_payment() {
        for owner in [PlayerId::P0, PlayerId::P1] {
            let (question, bolt) = foil_question(owner);
            assert!(receipt_at(&question.game, bolt).is_some());
            check_every_answer(&question, |game, [first, second]| {
                let foil = question.spell;
                assert_eq!(game.players[owner.index()].graveyard, [first, second, foil]);
                assert_eq!(game.players[owner.opponent().index()].graveyard, [bolt]);
                assert_eq!(game.players[owner.index()].life, 20);
            });
        }
    }

    /// The driver halts on `source` and the answer is refused with `reason`. The
    /// refused game stays as it was.
    fn check_refused(
        state: &GameState,
        answer: &Action,
        source: ObjectId,
        reason: &str,
        what: &str,
    ) {
        let decision = advance_until_decision(&mut reload(state));
        assert_eq!(
            decision,
            Decision::Halted {
                mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                source,
            },
            "{what}"
        );
        let mut loaded = reload(state);
        let error = step(&mut loaded, answer.clone()).unwrap_err();
        assert!(error.contains(reason), "{what}: {error}");
        assert_eq!(text(&loaded), text(state), "{what}");
    }

    /// Only the row of the cast that the original world still holds may lack its
    /// receipt. Each case changes one thing in the save of `foil_question`, which
    /// loads and goes on as it is.
    #[test]
    fn issue1837_a_changed_save_during_a_payment_is_still_refused() {
        use crate::engine::CastMode;

        type Edit = fn(&mut GameState, &mut GameState, [ObjectId; 2]);
        const LOST: &str = "published spell lost its cast identity receipt";

        // An edit gets the present world, the original one, and both spells. After
        // each one nothing excuses Foil any longer. The check starts at the top of
        // the stack, so it stops at Foil, even if the Bolt lacks its receipt.
        let edits: [(&str, Edit); 10] = [
            ("another mode in the row", |game, _, _| {
                game.stack.last_mut().unwrap().mode_chosen = 1;
            }),
            ("a kicked row", |game, _, _| {
                game.stack.last_mut().unwrap().kicked = true;
            }),
            ("a cast occurrence", |game, _, [foil, _]| {
                let controller = game.stack.last().unwrap().controller;
                let history = &mut game.engine.event_history;
                let event = CommittedEvent::SpellCast {
                    spell: foil,
                    controller,
                };
                history.insert(history.len(), event).unwrap();
            }),
            ("another mode in the original's row", |_, original, _| {
                original.stack.last_mut().unwrap().mode_chosen = 1;
            }),
            ("another spell pending", |_, original, [_, bolt]| {
                original.engine.pending_cast.as_mut().unwrap().spell = bolt;
            }),
            ("another contract pending", |_, original, _| {
                let cast = original.engine.pending_cast.as_mut().unwrap();
                cast.source_contract.controller = cast.controller.opponent();
            }),
            ("nothing pending", |_, original, _| {
                original.engine.pending_cast = None;
            }),
            ("the Bolt without its receipt", |game, _, [_, bolt]| {
                let at = receipt_at(game, bolt).unwrap();
                game.engine.event_history.remove(at);
            }),
            // The row is the pending cast's row in these two. The replay of the
            // original world decides.
            (
                "the original's Bolt without its receipt",
                |_, original, [_, bolt]| {
                    let at = receipt_at(original, bolt).unwrap();
                    original.engine.event_history.remove(at);
                },
            ),
            ("another payment pending", |_, original, _| {
                let cast = original.engine.pending_cast.as_mut().unwrap();
                cast.cast_mode = Some(CastMode::Normal);
            }),
        ];
        for owner in [PlayerId::P0, PlayerId::P1] {
            let (question, bolt) = foil_question(owner);
            let foil = question.spell;
            let answer = Action::ChooseEffectTarget(Target::Object(question.cards[0]));
            let mut clean = reload(&question.game);
            assert_eq!(advance_until_decision(&mut clean), question.asked);
            step(&mut clean, answer.clone()).unwrap();

            for (what, edit) in edits {
                let mut game = question.game.clone();
                let mut pending = game.engine.graveyard_order_v1.pending.take().unwrap();
                edit(&mut game, &mut pending.original, [foil, bolt]);
                game.engine.graveyard_order_v1.pending = Some(pending);
                assert_ne!(text(&game), text(&question.game), "{what}");
                check_refused(&game, &answer, foil, LOST, what);
            }

            // The same world without the operation that explains it.
            let mut game = question.game.clone();
            game.engine.graveyard_order_v1.pending = None;
            check_refused(&game, &answer, foil, LOST, "no open operation");
        }
    }

    /// After the payment nothing excuses a missing receipt, although the game got
    /// there from a save during the payment.
    #[test]
    fn issue1837_a_finished_cast_still_needs_its_receipt() {
        for owner in [PlayerId::P0, PlayerId::P1] {
            let question = fireblast_question(owner);
            let mut game = reload(&question.game);
            step(
                &mut game,
                Action::ChooseEffectTarget(Target::Object(question.cards[1])),
            )
            .unwrap();
            let decision = advance_until_decision(&mut game);
            assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
            assert_eq!(advance_until_decision(&mut reload(&game)), decision);
            step(&mut reload(&game), Action::Pass).unwrap();

            let at = receipt_at(&game, question.spell).unwrap();
            game.engine.event_history.remove(at);
            check_refused(
                &game,
                &Action::Pass,
                question.spell,
                "published spell lost its cast identity receipt",
                "a finished cast",
            );
        }
    }

    /// Asking again replays the payment. Every step limit that stops the running
    /// game there stops the loaded one too, as the limit and not as a bad save.
    #[test]
    fn issue1837_the_step_limit_stops_a_loaded_payment_like_a_running_one() {
        use crate::step_bound_v1::with_bound_v1;

        for owner in [PlayerId::P0, PlayerId::P1] {
            let question = fireblast_question(owner);
            let mut stopped = 0;
            for bound in 0.. {
                assert!(bound < 100_000, "the payment never fits");
                let [running, loaded] = [question.game.clone(), reload(&question.game)]
                    .map(|mut game| with_bound_v1(bound, || advance_until_decision(&mut game)));
                if running == question.asked {
                    assert_eq!(loaded, question.asked, "{owner:?} {bound}");
                    break;
                }
                for decision in [running, loaded] {
                    assert!(
                        matches!(
                            decision,
                            Decision::Halted {
                                mechanic: UnsupportedMechanic::StepBoundExceeded,
                                ..
                            }
                        ),
                        "{owner:?} {bound}: {decision:?}"
                    );
                }
                stopped += 1;
            }
            assert!(stopped > 0, "{owner:?}");
        }
    }

    /// An answer to a loaded game first asks the question again and then replays
    /// the payment with the answer. Below the limit for the question the game stops
    /// where it was saved, like the running one. Below the limit for the answer it
    /// still stops at the limit. From there on the answer counts.
    #[test]
    fn issue1837_the_step_limit_stops_an_answer_to_a_loaded_payment() {
        use crate::step_bound_v1::with_bound_v1;

        for owner in [PlayerId::P0, PlayerId::P1] {
            let question = fireblast_question(owner);
            let answer = Action::ChooseEffectTarget(Target::Object(question.cards[1]));
            let mut answered = question.game.clone();
            step(&mut answered, answer.clone()).unwrap();
            let [mut at_question, mut at_answer] = [0; 2];
            for bound in 0.. {
                assert!(bound < 100_000, "the answer never fits");
                let asks = with_bound_v1(bound, || {
                    advance_until_decision(&mut reload(&question.game)) == question.asked
                });
                let mut loaded = reload(&question.game);
                with_bound_v1(bound, || step(&mut loaded, answer.clone())).unwrap();
                if loaded.engine.halted.is_none() {
                    assert!(asks, "{owner:?} {bound}");
                    assert_eq!(text(&loaded), text(&answered), "{owner:?} {bound}");
                    break;
                }
                let mut stopped = vec![loaded];
                if asks {
                    at_answer += 1;
                } else {
                    at_question += 1;
                    let mut running = question.game.clone();
                    with_bound_v1(bound, || step(&mut running, answer.clone())).unwrap();
                    stopped.push(running);
                }
                for mut game in stopped {
                    let halted = game.engine.halted.take();
                    assert!(
                        matches!(halted, Some((UnsupportedMechanic::StepBoundExceeded, _))),
                        "{owner:?} {bound}: {halted:?}"
                    );
                    if !asks {
                        // No answer, and nothing more was paid.
                        assert_eq!(text(&game), text(&question.game), "{owner:?} {bound}");
                    }
                }
            }
            assert!(at_question > 0 && at_answer > 0, "{owner:?}");
        }
    }

    #[test]
    fn absent_runtime_and_pending_bytes_remain_omitted() {
        let legacy = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 60_011);
        let mut selected = legacy.clone();
        selected.engine.runtime_rules = crate::engine::RuntimeRulesV1::OWNER_ORDERED_GRAVEYARD_V1;
        let json = serde_json::to_value(&legacy).unwrap();
        assert!(json["engine"].get("runtime_rules").is_none());
        assert!(json["engine"].get("graveyard_order_v1").is_none());
        assert_ne!(legacy.state_hash(), selected.state_hash());
    }
}
