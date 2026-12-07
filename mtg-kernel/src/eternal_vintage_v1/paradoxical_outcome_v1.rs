//! Draw continuation for the actual return batch of Paradoxical Outcome.

use super::{paradoxical_outcome, vintage, VintageOpV1};
use crate::card_def::CARD_DEFS;
use crate::effect::{EffectContinuation, EffectFrame, EffectOp, ExecCtx, PlayerRef};
use crate::eternal_cards_v1::owned_draws_v1::{self, JournalV1};
use crate::event::{self, CommittedEvent, ProposedEvent};
use crate::ids::{PlayerId, StackItemId};
use crate::state::{
    GameState, ObjectLinkV4, StackItemKind, StackSourceContractV4, StackTargetContractV4, Target,
    Zone,
};
use crate::step_bound_v1::{classify_refusal_v1, crossed_v1, BoundCrossedV1, StopV1};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DrawProgressV1 {
    item: StackItemId,
    source: StackSourceContractV4,
    controller: PlayerId,
    returned: ReturnBatch,
    completed: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReturnBatch {
    start: usize,
    end: usize,
    pub(super) arrivals: Vec<ObjectLinkV4>,
}

fn owned_arrivals(
    state: &GameState,
    ctx: &ExecCtx,
    events: &[CommittedEvent],
) -> Vec<ObjectLinkV4> {
    events
        .iter()
        .filter_map(|event| {
            let CommittedEvent::ZoneChange {
                object,
                from: Zone::Battlefield,
                to: Zone::Hand,
                controller_before,
            } = event
            else {
                return None;
            };
            if *controller_before != ctx.controller {
                return None;
            }
            let original_generation =
                ctx.target_contracts
                    .iter()
                    .find_map(|target| match target {
                        StackTargetContractV4::Object {
                            object: bound,
                            owner,
                            zone: Zone::Battlefield,
                            zone_change_count,
                            ..
                        } if bound == object && *owner == ctx.controller => {
                            Some(*zone_change_count)
                        }
                        _ => None,
                    })?;
            let generation = original_generation.checked_add(1)?;
            let card = state.objects.try_get(*object)?;
            (card.owner == ctx.controller
                && card.zone == Zone::Hand
                && card.zone_change_count == generation)
                .then_some(ObjectLinkV4 {
                    object: *object,
                    zone_change_count: generation,
                })
        })
        .collect()
}

pub(super) fn return_targets(state: &mut GameState, ctx: &ExecCtx) -> ReturnBatch {
    match try_return_targets(state, ctx) {
        Ok(returned) => returned,
        Err(crossed) => {
            crossed.settle_at(state, ctx.source);
            // The synchronous dispatch only reads the arrival count.
            let end = state.engine.event_history.len();
            ReturnBatch {
                start: end,
                end,
                arrivals: Vec::new(),
            }
        }
    }
}

pub(super) fn try_return_targets(
    state: &mut GameState,
    ctx: &ExecCtx,
) -> Result<ReturnBatch, BoundCrossedV1> {
    crossed_v1(state)?;
    let start = state.engine.event_history.len();
    if let Some(spec) = state
        .objects
        .try_get(ctx.source)
        .and_then(|source| CARD_DEFS.get(usize::from(source.card_def)))
        .map(|def| def.target_spec)
    {
        let events = ctx
            .targets
            .iter()
            .enumerate()
            .filter_map(|(index, target)| {
                let Target::Object(object) = *target else {
                    return None;
                };
                (ctx.target_incarnation_matches(index, state)
                    && crate::engine::effect_target_is_legal(
                        state,
                        ctx.source,
                        ctx.controller,
                        spec,
                        &ctx.targets,
                        index,
                    ))
                .then(|| ProposedEvent::zone_change(object, Zone::Hand))
            })
            .collect::<Vec<_>>();
        if !events.is_empty() {
            event::try_propose_and_commit_batch(state, events)?;
        }
    }
    let end = state.engine.event_history.len();
    let arrivals = owned_arrivals(state, ctx, &state.engine.event_history[start..end]);
    Ok(ReturnBatch {
        start,
        end,
        arrivals,
    })
}

pub(crate) fn spell_source(
    state: &GameState,
    pending: &EffectContinuation,
) -> Option<StackSourceContractV4> {
    let item = &pending.resolving_item;
    if item.kind != StackItemKind::Spell || item.inline_effect.is_some() {
        return None;
    }
    let source = item.v4.source_contract?;
    state.objects.try_get(item.source)?;
    let def = CARD_DEFS.get(usize::from(source.card_def))?;
    (source.zone == Zone::Stack
        && StackSourceContractV4::capture(state, item.source, source.cast_method) == source
        && (def.spell_effect)().as_ref() == Some(&paradoxical_outcome()))
    .then_some(source)
}

pub(crate) fn native_return_count(
    state: &GameState,
    ctx: &ExecCtx,
    item: StackItemId,
    returned_at: usize,
) -> Option<u32> {
    let CommittedEvent::EternalOwnedDrawV1 { journal } =
        state.engine.event_history.get(returned_at)?
    else {
        return None;
    };
    let JournalV1::OutcomeReturnedV1 {
        item: returned_item,
        start,
    } = **journal
    else {
        return None;
    };
    if returned_item != item {
        return None;
    }
    let batch = state.engine.event_history.get(start..returned_at)?;
    u32::try_from(owned_arrivals(state, ctx, batch).len()).ok()
}

fn completion(ordinal: u16) -> EffectFrame {
    EffectFrame::Program {
        op: vintage(VintageOpV1::ParadoxicalOutcomeDrawCompletedV1 { ordinal }),
        path: vec![ordinal, 0],
    }
}

fn stage(pending: &mut EffectContinuation, ordinal: u16) {
    pending.frames.push(completion(ordinal));
    pending.frames.push(EffectFrame::Program {
        op: EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        },
        path: vec![ordinal],
    });
}

pub(crate) fn begin(
    state: &mut GameState,
    pending: &mut EffectContinuation,
    path: &[u16],
) -> Result<(), String> {
    try_begin(state, pending, path).map_err(|stop| match stop {
        StopV1::Crossed(crossed) => {
            crossed.settle_at(state, pending.ctx.source);
            crate::step_bound_v1::RECONSTRUCTION_CROSSED_V1.to_owned()
        }
        StopV1::Refused(reason) => reason,
    })
}

fn try_begin(
    state: &mut GameState,
    pending: &mut EffectContinuation,
    path: &[u16],
) -> Result<(), StopV1> {
    crossed_v1(state)?;
    let source =
        spell_source(state, pending).ok_or("Paradoxical Outcome lost its original spell")?;
    if !path.is_empty()
        || !pending.frames.is_empty()
        || state.paradoxical_outcome_draw_progress_v1.is_some()
    {
        return Err("Paradoxical Outcome lost its original return stage".into());
    }
    owned_draws_v1::require_new_instruction(state, pending)?;
    let returned = try_return_targets(state, &pending.ctx)?;
    if state.engine.halted.is_some() {
        return Err("Paradoxical Outcome return batch halted".into());
    }
    if returned.arrivals.is_empty() {
        return Ok(());
    }
    let count = u32::try_from(returned.arrivals.len())
        .map_err(|_| "Paradoxical Outcome draw count overflow")?;
    owned_draws_v1::begin_outcome(state, pending, source, returned.start, count)
        .map_err(|reason| classify_refusal_v1(state, reason))
}

fn progress<'a>(state: &'a GameState, pending: &EffectContinuation) -> Option<&'a DrawProgressV1> {
    let progress = state.paradoxical_outcome_draw_progress_v1.as_ref()?;
    (progress.item == pending.resolving_item.v4.stack_item_id
        && Some(progress.source) == spell_source(state, pending)
        && progress.controller == pending.resolving_item.controller
        && usize::from(progress.completed) < progress.returned.arrivals.len())
    .then_some(progress)
}

pub(crate) fn complete(
    state: &mut GameState,
    pending: &mut EffectContinuation,
    ordinal: u16,
    path: &[u16],
) -> Result<(), String> {
    let progress = progress(state, pending).ok_or("Paradoxical Outcome lost its draw owner")?;
    if ordinal != progress.completed || path != [ordinal, 0] || !pending.frames.is_empty() {
        return Err("Paradoxical Outcome completed the wrong draw".into());
    }
    let completed = ordinal
        .checked_add(1)
        .ok_or("Paradoxical Outcome draw count overflow")?;
    if usize::from(completed) == progress.returned.arrivals.len() {
        state.paradoxical_outcome_draw_progress_v1 = None;
    } else {
        state
            .paradoxical_outcome_draw_progress_v1
            .as_mut()
            .unwrap()
            .completed = completed;
        stage(pending, completed);
    }
    Ok(())
}

pub(crate) fn abandon(state: &mut GameState, ctx: &ExecCtx) {
    if state
        .paradoxical_outcome_draw_progress_v1
        .as_ref()
        .is_some_and(|progress| {
            Some(progress.item) == ctx.stack_item_id
                && progress.source.source == ctx.source
                && progress.controller == ctx.controller
        })
    {
        state.paradoxical_outcome_draw_progress_v1 = None;
    }
}

pub(crate) fn validate(state: &GameState, pending: &EffectContinuation) -> Result<(), String> {
    if spell_source(state, pending).is_none() {
        return if state.paradoxical_outcome_draw_progress_v1.is_none() {
            Ok(())
        } else {
            Err("Paradoxical Outcome draw progress lost its original spell".into())
        };
    }
    if owned_draws_v1::has_started(state, pending.resolving_item.v4.stack_item_id) {
        if state.eternal_owned_draw_progress_v1.is_some()
            && state.paradoxical_outcome_draw_progress_v1.is_none()
        {
            return Ok(()); // The shared owned-draw validator checks the native instruction.
        }
        return Err("Paradoxical Outcome already started its original draw".into());
    }
    if state.paradoxical_outcome_draw_progress_v1.is_none()
        && matches!((&pending.choice, pending.frames.as_slice()),
            (None, [EffectFrame::Program { op, path }]) if *op == paradoxical_outcome() && path.is_empty())
    {
        return Ok(());
    }
    let progress = progress(state, pending).ok_or("Paradoxical Outcome lost its draw progress")?;
    let returned = &progress.returned;
    let batch = state
        .engine
        .event_history
        .get(returned.start..returned.end)
        .ok_or("Paradoxical Outcome lost its return batch")?;
    if returned.arrivals != owned_arrivals(state, &pending.ctx, batch) {
        return Err("Paradoxical Outcome changed its actual hand arrivals".into());
    }
    let Some((path, remaining)) = crate::eternal_vintage_e7b_v1::dredge::draw_stage(pending) else {
        // The staged next draw waits for a miracle reveal.
        if miracle_draw_stage(state, pending) {
            return Ok(());
        }
        return Err("Paradoxical Outcome lost its original draw stage".into());
    };
    if !draw_stage_matches(state, pending, path, remaining) {
        return Err("Paradoxical Outcome draw changed its progress or remaining effects".into());
    }
    crate::eternal_vintage_e7b_v1::dredge::validate_draw_choice(
        state,
        pending,
        progress.controller,
        path,
        remaining,
        "Paradoxical Outcome draw",
    )
}

/// The next draw of a copied Paradoxical Outcome, staged with no
/// replacement choice yet, while its controller's first draw this turn (a
/// miracle card, drawn by an earlier draw of this copy after its return
/// batch) waits for its reveal (702.94a). Its frames are exactly the stage
/// `complete` leaves.
pub(crate) fn miracle_draw_stage(state: &GameState, pending: &EffectContinuation) -> bool {
    let Some(progress) = progress(state, pending) else {
        return false;
    };
    let Some((
        EffectFrame::Program {
            op:
                EffectOp::DrawCards {
                    player: PlayerRef::Controller,
                    count: 1,
                },
            path,
        },
        below,
    )) = pending.frames.split_last()
    else {
        return false;
    };
    pending.choice.is_none()
        && pending.answered_choice_guard.is_none()
        && progress.completed > 0
        && crate::eternal_legacy_e5b_v1::first_miracle_draw_at(state, progress.controller)
            .is_some_and(|(at, _)| at >= progress.returned.end)
        && draw_stage_matches(state, pending, path, below)
}

pub(crate) fn draw_stage_matches(
    state: &GameState,
    pending: &EffectContinuation,
    path: &[u16],
    remaining: &[EffectFrame],
) -> bool {
    progress(state, pending).is_some_and(|progress| {
        path == [progress.completed] && remaining == [completion(progress.completed)]
    })
}
