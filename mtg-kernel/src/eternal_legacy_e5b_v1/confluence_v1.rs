//! Eldrazi Confluence resolves in printed order. Each targeted mode precedes
//! all Scion modes, so its index is also its original target slot.

use super::{
    bind, confluence, confluence_target, definition_name, legal_object_target, live_link,
    targets_of, token_id, E5bChoiceV1, CONFLUENCE_MODES, ELDRAZI_SCION_TOKEN,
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
use crate::state::{
    AbilitySourceContractV4, GameState, ObjectLinkV4, StackItemKind, StackTargetContractV4, Target,
    Zone,
};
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

pub(super) fn resolve(
    state: &mut GameState,
    ctx: &ExecCtx,
    modes: [u8; 3],
    first: usize,
) -> Result<Option<E3ChoiceV1>, BoundCrossedV1> {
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
            if let Some(choice) = attachment(state, object) {
                return Ok(Some(choice));
            }
            continue;
        }
        return_tapped(state, object)?;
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
    let Some(choice) =
        resolve(state, &pending.ctx, modes, first).map_err(BoundCrossedV1::into_native_v1)?
    else {
        return Ok(false);
    };
    e3::offer(pending, choice);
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

/// Resolve the cursor from the spell's original target contract. Repeating
/// a target cannot repeat its flicker once its incarnation has changed.
fn departure(
    state: &GameState,
    pending: &EffectContinuation,
    aura: ObjectLinkV4,
) -> Option<(usize, AbilitySourceContractV4)> {
    let modes = modes(pending)?;
    let live = state.objects.try_get(aura.object)?;
    let moves = match live.zone {
        Zone::Exile => 1,
        Zone::Battlefield => 2,
        _ => return None,
    };
    if live.v4.is_token
        || definition_name(state, aura.object)? != "Animate Dead"
        || aura.zone_change_count.checked_add(moves)? != live.zone_change_count
    {
        return None;
    }
    let slot = pending
        .ctx
        .target_contracts
        .iter()
        .enumerate()
        .position(|(i, contract)| {
            modes.get(i) == Some(&1)
                && pending.ctx.targets.get(i) == Some(&Target::Object(aura.object))
                && matches!(contract, StackTargetContractV4::Object {
                object, zone: Zone::Battlefield, zone_change_count, ..
            } if *object == aura.object && *zone_change_count == aura.zone_change_count)
        })?;
    let controller = state
        .engine
        .event_log
        .iter()
        .rev()
        .find_map(|event| match event {
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Battlefield,
                to: Zone::Exile,
                controller_before,
            } if *object == aura.object => Some(*controller_before),
            _ => None,
        })?;
    Some((
        slot,
        AbilitySourceContractV4 {
            source: aura.object,
            owner: live.owner,
            card_def: live.card_def,
            controller,
            zone: Zone::Battlefield,
            zone_change_count: aura.zone_change_count,
            attached_to: None,
        },
    ))
}

/// Until resolution finishes the departure is still in the event batch,
/// before APNAP places the leave trigger. Preserve its public source even
/// when a later flicker of the same Confluence is awaiting a choice.
pub(crate) fn leaving_source(
    state: &GameState,
    aura: ObjectLinkV4,
) -> Option<AbilitySourceContractV4> {
    let pending = state.engine.pending_effect.as_ref()?;
    departure(state, pending, aura).map(|(_, contract)| contract)
}

fn expected(state: &GameState, pending: &EffectContinuation) -> Option<(usize, E3ChoiceV1)> {
    let CommittedEvent::ZoneChange {
        object,
        from: Zone::Battlefield,
        to: Zone::Exile,
        ..
    } = state
        .engine
        .event_log
        .iter()
        .rev()
        .find(|event| matches!(event, CommittedEvent::ZoneChange { .. }))?
    else {
        return None;
    };
    let live = state.objects.try_get(*object)?;
    if live.zone != Zone::Exile {
        return None;
    }
    let (slot, _) = departure(
        state,
        pending,
        ObjectLinkV4 {
            object: *object,
            zone_change_count: live.zone_change_count.checked_sub(1)?,
        },
    )?;
    Some((slot, attachment(state, *object)?))
}

fn is_attachment(choice: &E3ChoiceV1) -> bool {
    matches!(
        choice.kind,
        E3ChoiceKindV1::E5bV1(E5bChoiceV1::ConfluenceAnimateDeadV1 { .. })
    )
}

pub(crate) fn validate(state: &GameState, pending: &EffectContinuation) -> Result<(), String> {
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
