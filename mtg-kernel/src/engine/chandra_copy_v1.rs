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
/// Commandeer changes the copied parent, never the player who cast it, so
/// only a trigger whose saved spell has another controller needs proof that
/// the trigger's controller cast it. A trigger from an older build kept the
/// caster as that controller, with the targets from the cast.
pub(super) fn matches_cast(
    state: &GameState,
    trigger: &StackItem,
    spell: &StackItem,
) -> Result<bool, String> {
    if !chandra_trigger(trigger) {
        return Ok(false);
    }
    let caster = trigger.controller;
    if caster == spell.controller {
        return Ok(true);
    }
    if !cfg!(feature = "eternal-fixtures")
        || !matches!(
            trigger.inline_effect,
            Some(EffectOp::CopySpellSnapshot { .. })
        )
    {
        return Ok(false);
    }
    let source = spell
        .v4
        .source_contract
        .ok_or("Chandra lost the original spell")?;
    if state.objects.get(spell.source).zone_change_count == source.zone_change_count {
        return Ok(authenticated_spell_cast_receipt(state, spell)?
            .is_some_and(|(_, player)| player == caster));
    }

    // The live caster record goes away with the spell. Its cast receipt, the
    // cast marker right after it and its first move off the stack remain.
    let history = &state.engine.event_history;
    let mut receipts = history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .filter_map(|(at, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt }
                if receipt.stack_item_id == spell.v4.stack_item_id =>
            {
                Some((at, receipt))
            }
            _ => None,
        });
    let (Some((at, receipt)), None) = (receipts.next(), receipts.next()) else {
        return Ok(false);
    };
    // An infoset export can no longer link the departed spell to its cast. It
    // puts a placeholder in the receipt, and another in each of these events
    // that it can't link.
    let exported = is_infoset_cast_tombstone(state, receipt, spell.source, source.owner);
    let names_spell = |object: ObjectId| {
        object == spell.source || exported && is_placeholder_for(state, object, source.owner)
    };
    let cast_at = at + 1;
    let cast_matches = (exported
        || receipt.spell == spell.source
            && receipt.stack_zone_change_count == source.zone_change_count)
        && receipt.owner == source.owner
        && receipt.controller == caster
        && source
            .spell_cast_origin
            .is_some_and(|origin| origin.origin_zone == receipt.origin_zone)
        && receipt.public_identity
            == crate::cast_identity_v1::PublicIdentityV1::Known {
                card_def: source.card_def,
            }
        && receipt.spell_cast_history_index == cast_at as u64
        && matches!(
            history.get(cast_at),
            Some(CommittedEvent::SpellCast { spell: cast, controller })
                if *controller == caster && names_spell(*cast)
        );
    let last_controller =
        history
            .of_kinds_v2(&[EventKindV1::ZoneChange])
            .find_map(|(moved, event)| match event {
                CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Stack,
                    controller_before,
                    ..
                } if moved > cast_at
                    && (*object == spell.source
                        || *controller_before == spell.controller && names_spell(*object)) =>
                {
                    Some(*controller_before)
                }
                _ => None,
            });
    Ok(cast_matches
        && last_controller == Some(spell.controller)
        && last_object_targets_match(state, spell))
}

/// Whether an infoset export put `object` in place of an object of `owner`.
fn is_placeholder_for(state: &GameState, object: ObjectId, owner: PlayerId) -> bool {
    is_infoset_template_v1(state, object) && state.objects.get(object).owner == owner
}

/// Each choice of a spell's targets records its stack and battlefield targets
/// together, once per incarnation and in slot order
/// (`log_final_targeting_events`). The last such group must be the saved
/// targets, so a departed spell cannot fall back to targets that Commandeer
/// or Misdirection changed. Players and graveyard cards have no record here.
fn last_object_targets_match(state: &GameState, spell: &StackItem) -> bool {
    let mut expected = Vec::new();
    for contract in &spell.v4.target_contracts {
        if let StackTargetContractV4::Object {
            object,
            zone: Zone::Stack | Zone::Battlefield,
            zone_change_count,
            owner,
            ..
        } = *contract
        {
            if !expected.contains(&(object, zone_change_count, owner)) {
                expected.push((object, zone_change_count, owner));
            }
        }
    }
    if expected.is_empty() {
        return true;
    }
    let mut group: Vec<(usize, ObjectId, u32)> = Vec::new();
    for (at, event) in state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::Targeted])
    {
        let CommittedEvent::Targeted {
            target,
            target_zone_change_count,
            targeting_stack_item,
            ..
        } = event
        else {
            continue;
        };
        if *targeting_stack_item != spell.v4.stack_item_id {
            continue;
        }
        if group.last().is_some_and(|(before, ..)| before + 1 != at) {
            group.clear();
        }
        group.push((at, *target, *target_zone_change_count));
    }
    // An infoset export puts a placeholder at count 0 in the record of a
    // target that has moved since.
    group.len() == expected.len()
        && group
            .iter()
            .zip(expected)
            .all(|(&(_, target, count), (object, saved_count, owner))| {
                (target, count) == (object, saved_count)
                    || count == 0 && is_placeholder_for(state, target, owner)
            })
}
