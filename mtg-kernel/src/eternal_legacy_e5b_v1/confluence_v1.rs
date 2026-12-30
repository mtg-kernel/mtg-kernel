//! Eldrazi Confluence resolves in printed order. Each targeted mode precedes
//! all Scion modes, so its index is also its original target slot.

use super::{
    bind, confluence, confluence_target, definition_name, legal_object_target, live_link,
    targets_of, token_id, E5bChoiceV1, E5bOpV1, CONFLUENCE_MODES, ELDRAZI_SCION_TOKEN,
};
use crate::card_def::{Keywords, CARD_DEFS};
use crate::effect::{
    self, EffectAnsweredChoiceGuard, EffectContinuation, EffectFrame, EffectObjectBinding,
    EffectOp, EffectTargetSelectionPurpose, ExecCtx, PendingEffectChoice, PlayerRef,
};
use crate::eternal_cards_v1::e3::{self, E3ChoiceKindV1, E3ChoiceV1};
use crate::eternal_legacy_e7a_v1 as e7a;
use crate::event::{self, CommittedEvent, ProposedEvent};
use crate::ids::ObjectId;
use crate::standard_cards_v1::StandardTargetV1;
use crate::state::{GameState, StackItem, StackItemKind, StackTargetContractV4, Target, Zone};
use crate::step_bound_v1::{crossed_v1, BoundCrossedV1, ChargeV1};

fn stopped(state: &GameState) -> bool {
    state.engine.halted.is_some()
        || crate::linked_aura_operation_v1::entry_checkpoint_in_flight_v1(state)
}

fn return_tapped(state: &mut GameState, object: ObjectId) -> ChargeV1 {
    let owner = state.objects.get(object).owner;
    let mut proposal = ProposedEvent::zone_change_to_battlefield_under_controller(object, owner);
    if let ProposedEvent::ZoneChange(change) = &mut proposal {
        change.force_battlefield_tapped = true;
    }
    event::try_propose_and_commit(state, proposal)
}

/// CR 303.4f-g. The Aura's incoming controller chooses, without targeting.
/// In particular the old enchanted creature has not yet been sacrificed.
fn attachment(state: &GameState, object: ObjectId) -> Option<E3ChoiceV1> {
    let player = state.objects.get(object).owner;
    let bindings: Vec<_> = state
        .players
        .iter()
        .flat_map(|seat| seat.graveyard.iter().copied())
        .filter(|&card| {
            e7a::graveyard_target_matches(
                StandardTargetV1::CreatureCardInAGraveyardV1,
                player,
                card,
                state,
            )
        })
        .map(|card| bind(state, card))
        .collect();
    if bindings.is_empty() {
        return None;
    }
    Some(E3ChoiceV1 {
        kind: E3ChoiceKindV1::E5bV1(E5bChoiceV1::ConfluenceAnimateDeadV1 {
            aura: bind(state, object),
        }),
        player,
        candidates: targets_of(&bindings),
        bindings,
        min: 1,
        max: 1,
        ordered: false,
        path: Vec::new(),
        remaining: Vec::new(),
    })
}

pub(super) enum Pause {
    Attach(Box<E3ChoiceV1>),
    Entry(u8),
}

/// Keep the old link visible to every later trigger collection, even when
/// no Aura can return and another permanent dies at the SBA checkpoint.
fn hold_triggers(state: &mut GameState, item: &StackItem) -> ChargeV1 {
    let captures = crate::trigger::capture_triggers_without_sba_owning(state, item);
    crossed_v1(state)?;
    if !stopped(state)
        && (!captures.is_empty()
            || crate::eternal_vintage_e7b_v1::dredge::deferring_captures(state))
    {
        crate::eternal_vintage_e7b_v1::dredge::defer_captures(state, captures);
    }
    Ok(())
}

pub(super) fn resolve(
    state: &mut GameState,
    ctx: &ExecCtx,
    modes: [u8; 3],
    first: usize,
    owner: Option<&StackItem>,
) -> Result<Option<Pause>, BoundCrossedV1> {
    let spec = confluence_target(modes);
    for (slot, mode) in modes.into_iter().enumerate().skip(first) {
        crossed_v1(state)?;
        if stopped(state) {
            break;
        }
        if mode == 2 {
            effect::try_execute_v1(
                &EffectOp::CreateToken {
                    token_def: token_id(ELDRAZI_SCION_TOKEN),
                    controller: PlayerRef::Controller,
                },
                ctx,
                state,
            )?;
            continue;
        }
        let Some(object) = legal_object_target(ctx, state, slot, spec) else {
            continue;
        };
        if mode == 0 {
            effect::install_temporary_boost(state, bind(state, object), 3, -3, Keywords::NONE);
            continue;
        }
        event::try_propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Exile))?;
        if stopped(state) {
            break;
        }
        let live = state.objects.get(object);
        if live.zone != Zone::Exile || live.v4.is_token {
            continue;
        }
        if definition_name(state, object) == Some("Animate Dead") {
            if let Some(item) = owner {
                hold_triggers(state, item)?;
                if stopped(state) {
                    break;
                }
            }
            if let Some(choice) = attachment(state, object) {
                return Ok(Some(Pause::Attach(Box::new(choice))));
            }
            continue;
        }
        return_tapped(state, object)?;
        // Finish this entry before the next mode. A later choice must
        // neither jump ahead of it nor use an outdated graveyard.
        if !stopped(state)
            && slot + 1 < modes.len()
            && matches!(e3::entry_choice_decision(state),
                Some(crate::engine::Decision::ChooseEffectOption { source, .. }) if source == object)
        {
            return Ok(Some(Pause::Entry(slot as u8)));
        }
    }
    crossed_v1(state)?;
    Ok(None)
}

pub(super) fn drive(
    state: &mut GameState,
    pending: &mut EffectContinuation,
    modes: [u8; 3],
    first: usize,
) -> Result<bool, String> {
    let Some(pause) = resolve(
        state,
        &pending.ctx,
        modes,
        first,
        Some(&pending.resolving_item),
    )
    .map_err(BoundCrossedV1::into_native_v1)?
    else {
        return Ok(false);
    };
    match pause {
        Pause::Attach(choice) => e3::offer(pending, *choice),
        Pause::Entry(slot) => {
            hold_triggers(state, &pending.resolving_item)
                .map_err(BoundCrossedV1::into_native_v1)?;
            if stopped(state) {
                return Ok(false);
            }
            pending.frames.push(EffectFrame::Program {
                op: super::e5b(E5bOpV1::ConfluenceAfterEntryV1 { slot }),
                path: Vec::new(),
            });
        }
    }
    Ok(true)
}

fn modes(pending: &EffectContinuation) -> Option<[u8; 3]> {
    let item = &pending.resolving_item;
    let source = item.v4.source_contract?;
    if item.kind != StackItemKind::Spell
        || item.inline_effect.is_some()
        || CARD_DEFS.get(usize::from(source.card_def))?.name != "Eldrazi Confluence"
    {
        return None;
    }
    CONFLUENCE_MODES.get(usize::from(item.mode_chosen)).copied()
}

/// Authenticate the completed flicker against its original target and both
/// moves. The entry answer may itself have moved the returned permanent.
fn entry_slot(state: &GameState, pending: &EffectContinuation) -> Option<usize> {
    let modes = modes(pending)?;
    let history = &state.engine.event_history;
    let (at, object) = history
        .iter()
        .enumerate()
        .rev()
        .find_map(|(at, event)| match event {
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Exile,
                to: Zone::Battlefield,
                ..
            } => Some((at, *object)),
            _ => None,
        })?;
    let previous =
        history.range_v2(..at).iter().rev().find(
            |ev| matches!(ev, CommittedEvent::ZoneChange { object: id, .. } if *id == object),
        );
    if !matches!(
        previous,
        Some(CommittedEvent::ZoneChange {
            from: Zone::Battlefield,
            to: Zone::Exile,
            ..
        })
    ) {
        return None;
    }
    let live = state.objects.try_get(object)?;
    let mut returned = live.zone_change_count;
    for event in history.range_v2(at + 1..).iter() {
        if let CommittedEvent::ZoneChange {
            object: changed, ..
        } = event
        {
            if *changed == object {
                returned = returned.checked_sub(1)?;
            } else if matches!(
                event,
                CommittedEvent::ZoneChange {
                    from: Zone::Battlefield,
                    to: Zone::Exile,
                    ..
                }
            ) && pending.ctx.targets.contains(&Target::Object(*changed))
            {
                // Another flicker has already started. A discard from
                // hand can instead be a new incarnation of a stale target.
                return None;
            }
        }
    }
    let slot = pending
        .ctx
        .target_contracts
        .iter()
        .enumerate()
        .position(|(slot, contract)| {
            modes.get(slot) == Some(&1)
                && pending.ctx.targets.get(slot) == Some(&Target::Object(object))
                && matches!(contract, StackTargetContractV4::Object {
                object: target, zone: Zone::Battlefield, zone_change_count, ..
            } if *target == object && zone_change_count.checked_add(2) == Some(returned))
        })?;
    (slot + 1 < modes.len()).then_some(slot)
}

pub(super) fn after_entry(
    state: &mut GameState,
    pending: &mut EffectContinuation,
    slot: u8,
) -> Result<bool, String> {
    let modes = modes(pending).ok_or("lost resolving Eldrazi Confluence")?;
    if entry_slot(state, pending) != Some(usize::from(slot)) {
        return Err("Eldrazi Confluence lost its completed flicker".into());
    }
    drive(state, pending, modes, usize::from(slot) + 1)
}

/// Reconstruct the interrupted Aura mode from its committed departure and
/// original target. The pending event batch has already been drained.
fn expected(state: &GameState, pending: &EffectContinuation) -> Option<(usize, E3ChoiceV1)> {
    let modes = modes(pending)?;
    let CommittedEvent::ZoneChange {
        object,
        from: Zone::Battlefield,
        to: Zone::Exile,
        ..
    } = state
        .engine
        .event_history
        .iter()
        .rev()
        .find(|event| matches!(event, CommittedEvent::ZoneChange { .. }))?
    else {
        return None;
    };
    let live = state.objects.try_get(*object)?;
    if live.zone != Zone::Exile
        || live.v4.is_token
        || definition_name(state, *object)? != "Animate Dead"
    {
        return None;
    }
    let departed = live.zone_change_count.checked_sub(1)?;
    let slot = pending
        .ctx
        .target_contracts
        .iter()
        .enumerate()
        .position(|(i, contract)| {
            modes.get(i) == Some(&1)
                && pending.ctx.targets.get(i) == Some(&Target::Object(*object))
                && matches!(contract, StackTargetContractV4::Object {
                    object: target, zone: Zone::Battlefield, zone_change_count, ..
                } if target == object && *zone_change_count == departed)
        })?;
    Some((slot, attachment(state, *object)?))
}

fn is_attachment(choice: &E3ChoiceV1) -> bool {
    matches!(
        choice.kind,
        E3ChoiceKindV1::E5bV1(E5bChoiceV1::ConfluenceAnimateDeadV1 { .. })
    )
}

pub(crate) fn validate(state: &GameState, pending: &EffectContinuation) -> Result<(), String> {
    if let Some(slot) = pending.frames.iter().find_map(|frame| match frame {
        EffectFrame::Program {
            op:
                EffectOp::StandardV1(crate::standard_cards_v1::StandardOpV1::EternalV1(
                    crate::eternal_cards_v1::EternalOpV1::E5bV1(E5bOpV1::ConfluenceAfterEntryV1 {
                        slot,
                    }),
                )),
            ..
        } => Some(*slot),
        _ => None,
    }) {
        return if pending.choice.is_none()
            && pending.answered_choice_guard.is_none()
            && matches!(pending.frames.as_slice(), [EffectFrame::Program { path, .. }] if path.is_empty())
            && entry_slot(state, pending) == Some(usize::from(slot))
        {
            Ok(())
        } else {
            Err("Eldrazi Confluence lost its entry continuation".into())
        };
    }
    let prompt = matches!(pending.choice.as_ref(), Some(PendingEffectChoice::SelectTargets {
        purpose: EffectTargetSelectionPurpose::EternalV1 { choice }, ..
    }) if is_attachment(choice));
    let answer = pending.frames.iter().any(|frame|
        matches!(frame, EffectFrame::EternalSelectionV1 { choice, .. } if is_attachment(choice)));
    if modes(pending).is_none() {
        return if prompt || answer {
            Err("Animate Dead choice lost its resolving Confluence".into())
        } else {
            Ok(())
        };
    }
    let expected = expected(state, pending);
    match (
        &pending.choice,
        pending.frames.as_slice(),
        &pending.answered_choice_guard,
    ) {
        (None, [EffectFrame::Program { op, path }], None)
            if expected.is_none()
                && path.is_empty()
                && *op == confluence(usize::from(pending.resolving_item.mode_chosen)) =>
        {
            Ok(())
        }
        (Some(actual), [], None)
            if expected
                .as_ref()
                .is_some_and(|(_, choice)| choice.prompt() == *actual) =>
        {
            Ok(())
        }
        (
            None,
            [frame @ EffectFrame::EternalSelectionV1 { choice, selected }],
            Some(EffectAnsweredChoiceGuard::StandardSelection { frame: guard }),
        ) if guard.as_ref() == frame && expected.as_ref().is_some_and(|(_, original)| {
            original == choice.as_ref()
                && matches!(selected.as_slice(), [target] if original.candidates.contains(target))
        }) =>
        {
            Ok(())
        }
        _ => Err("Eldrazi Confluence lost its exact Aura entry choice".into()),
    }
}

pub(super) fn resume(
    state: &mut GameState,
    pending: &mut EffectContinuation,
    offered: &E3ChoiceV1,
    aura: EffectObjectBinding,
    picked: &[EffectObjectBinding],
) -> Result<bool, String> {
    let modes = modes(pending).ok_or("lost resolving Eldrazi Confluence")?;
    let (slot, choice) = expected(state, pending).ok_or("lost exiled Animate Dead")?;
    let [card] = picked else {
        return Err("expected one Animate Dead attachment".into());
    };
    if &choice != offered || !choice.bindings.contains(card) {
        return Err("Animate Dead attachment changed".into());
    }
    let host = live_link(state, card.object);
    return_tapped(state, aura.object).map_err(BoundCrossedV1::into_native_v1)?;
    if stopped(state) {
        return Ok(false);
    }
    e7a::bind_animate_dead_entry(state, aura.object, host);
    drive(state, pending, modes, slot + 1)
}
