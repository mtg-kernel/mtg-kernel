//! Chandra, Hope's Beacon copies the spell as it last existed on the stack
//! (CR 707.10). Its caster keeps the trigger even if the spell changes hands.
use super::*;

fn chandra_trigger(item: &StackItem) -> bool {
    item.kind == StackItemKind::TriggeredAbility
        && item.v4.source_contract.is_none()
        && item.v4.ability_source_contract.is_some_and(|source| {
            source.source == item.source
                && source.controller == item.controller
                && source.zone == Zone::Battlefield
                && card_def::CARD_DEFS
                    .get(usize::from(source.card_def))
                    .is_some_and(|def| def.name == "Chandra, Hope's Beacon")
        })
}

/// Follow only a successful change to the exact spell under the trigger.
/// This keeps the last targets through departure even for player targets,
/// which have no Targeted marker.
pub(super) fn follow_original(state: &mut GameState, before: &StackItem) {
    if !cfg!(feature = "eternal-fixtures")
        || step_bound_v1::work_exceeded_v1(state)
        || before.is_copy
        || before.kind != StackItemKind::Spell
        || before.v4.source_contract.is_none()
    {
        return;
    }
    let caster =
        crate::eternal_vintage_e7b_v1::spell_caster(state, before).unwrap_or(before.controller);
    let mut rows = state.stack.iter_mut();
    let Some(original) = rows.find(|row| row.v4.stack_item_id == before.v4.stack_item_id) else {
        return;
    };
    for trigger in rows {
        if trigger.controller != caster || !chandra_trigger(trigger) {
            continue;
        }
        let Some(EffectOp::CopySpellSnapshot { spell }) = &mut trigger.inline_effect else {
            continue;
        };
        if spell.as_ref() != before {
            continue;
        }
        if original.controller != before.controller {
            spell.controller = original.controller;
            if let Some(source) = &mut spell.v4.source_contract {
                source.controller = original.controller;
            }
        } else {
            spell.targets.clone_from(&original.targets);
            spell
                .v4
                .target_contracts
                .clone_from(&original.v4.target_contracts);
        }
    }
}

/// The ordinary snapshot validator still requires exact live spell equality.
/// Commandeer changes the copied parent, never the player who cast it.
pub(super) fn matches_cast(
    state: &GameState,
    trigger: &StackItem,
    spell: &StackItem,
) -> Result<bool, String> {
    if !chandra_trigger(trigger)
        || !matches!(
            trigger.inline_effect,
            Some(EffectOp::CopySpellSnapshot { .. })
        )
        || spell.v4.stack_item_id >= trigger.v4.stack_item_id
    {
        return Ok(false);
    }
    let caster = trigger.controller;
    if !cfg!(feature = "eternal-fixtures") {
        return Ok(caster == spell.controller);
    }
    let source = spell
        .v4
        .source_contract
        .ok_or("Chandra lost the original spell")?;
    if state.objects.get(spell.source).zone_change_count == source.zone_change_count {
        // Substituting an unused id must not turn a live cast into a
        // departed one and skip the shared snapshot comparison.
        if state.stack.iter().any(|row| {
            row.kind == StackItemKind::Spell
                && row.source == spell.source
                && row.v4.stack_item_id != spell.v4.stack_item_id
        }) {
            return Ok(false);
        }
        let Some(recorded) = crate::eternal_vintage_e7b_v1::spell_caster(state, spell) else {
            return Ok(caster == spell.controller);
        };
        return Ok(recorded == caster
            && authenticated_spell_cast_receipt(state, spell)?
                .is_some_and(|(_, player)| player == caster));
    }

    // The live caster record goes away with the spell. Bind its last
    // controller to the first move off the stack after this exact cast.
    let history = &state.engine.event_history;
    let Some((at, receipt)) = history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .find_map(|(at, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt }
                if receipt.stack_item_id == spell.v4.stack_item_id
                    || (receipt.spell == spell.source
                        && receipt.stack_zone_change_count == source.zone_change_count) =>
            {
                Some((at, receipt))
            }
            _ => None,
        })
    else {
        // A legacy snapshot without a receipt cannot prove a control change.
        return Ok(caster == spell.controller);
    };
    let Some(departure) = parent_stack_departure_v1(state, spell.source, at + 1) else {
        return Ok(false);
    };
    Ok(receipt.stack_item_id == spell.v4.stack_item_id
        && receipt.spell == spell.source
        && receipt.controller == caster
        && receipt.stack_zone_change_count == source.zone_change_count
        && source
            .spell_cast_origin
            .is_some_and(|origin| origin.origin_zone == receipt.origin_zone)
        && crate::cast_identity_v1::checked_printing(state, at, receipt, source.owner)
            == Ok(Some(source.card_def))
        && matches!(
            history.get(departure),
            Some(CommittedEvent::ZoneChange { controller_before, .. })
                if *controller_before == spell.controller
        )
        && last_object_target_matches(state, spell, departure))
}

/// A single stack or battlefield target has independent incarnation
/// evidence. In particular a departed counterspell cannot fall back to
/// its first target after Misdirection changed it.
fn last_object_target_matches(state: &GameState, spell: &StackItem, departure: usize) -> bool {
    let [StackTargetContractV4::Object {
        object,
        zone: Zone::Stack | Zone::Battlefield,
        zone_change_count,
        ..
    }] = spell.v4.target_contracts.as_slice()
    else {
        return true;
    };
    state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::Targeted])
        .filter_map(|(at, event)| match event {
            CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item,
                ..
            } if *targeting_stack_item == spell.v4.stack_item_id => {
                Some((at, target, target_zone_change_count))
            }
            _ => None,
        })
        .last()
        .is_some_and(|(at, target, count)| {
            at < departure && target == object && count == zone_change_count
        })
}
