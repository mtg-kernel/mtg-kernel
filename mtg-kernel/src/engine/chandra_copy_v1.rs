//! Chandra, Hope's Beacon copies the spell as it last existed on the stack
//! (CR 707.10). Its caster keeps the trigger even if the spell changes hands.
//! The same goes for the spell's own casualty and replicate triggers (#1694).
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

/// The contract that a casualty or replicate trigger of `controller` has: that
/// of its spell, but under the player who cast it.
pub(super) fn own_trigger_contract(
    spell: &StackItem,
    controller: PlayerId,
) -> Option<StackSourceContractV4> {
    let source = spell.v4.source_contract?;
    Some(StackSourceContractV4 {
        controller,
        ..source
    })
}

/// Whether `item` is the casualty or replicate trigger of `spell` itself.
fn own_trigger(item: &StackItem, spell: &StackItem) -> bool {
    item.kind == StackItemKind::TriggeredAbility
        && item.source == spell.source
        && item.v4.source_contract == own_trigger_contract(spell, item.controller)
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
        if trigger.controller != caster
            || !(chandra_trigger(trigger) || own_trigger(trigger, before))
        {
            continue;
        }
        let copies_it = trigger
            .inline_effect
            .as_ref()
            .and_then(own_spell_copy_snapshot)
            .is_some_and(|(spell, _)| spell == before);
        if !copies_it {
            continue;
        }
        // Replicate has one snapshot for each copy.
        let ops = match &mut trigger.inline_effect {
            Some(EffectOp::Sequence(ops)) => ops.as_mut_slice(),
            Some(op) => std::slice::from_mut(op),
            None => continue,
        };
        for op in ops {
            let EffectOp::CopySpellSnapshot { spell } = op else {
                continue;
            };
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
}

/// The player whom the history names as the caster of the stack item `id`. It
/// also answers for a spell that has left the stack.
pub(super) fn published_caster(state: &GameState, id: StackItemId) -> Option<PlayerId> {
    let mut casters = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .filter_map(|(_, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.stack_item_id == id => {
                Some(receipt.controller)
            }
            _ => None,
        });
    let caster = casters.next()?;
    casters.next().is_none().then_some(caster)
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
    was_cast_by(state, spell, caster)
}

/// Whether the records prove that `caster` cast `spell`, which another player
/// controls or controlled last.
pub(super) fn was_cast_by(
    state: &GameState,
    spell: &StackItem,
    caster: PlayerId,
) -> Result<bool, String> {
    let source = spell
        .v4
        .source_contract
        .ok_or("copy trigger lost the original spell")?;
    let id = spell.v4.stack_item_id;
    if state.stack.iter().any(|row| row.v4.stack_item_id == id) {
        return Ok(authenticated_spell_cast_receipt(state, spell)?
            .is_some_and(|(_, player)| player == caster));
    }

    // The live caster record goes away with the spell. Its cast receipt, the
    // cast marker right after it and the record of its departure remain.
    let history = &state.engine.event_history;
    let mut receipts = history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .filter_map(|(at, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.stack_item_id == id => {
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
    if !cast_matches || !last_object_targets_match(state, spell) {
        return Ok(false);
    }
    let live = state.objects.get(spell.source);
    if live.zone_change_count == source.zone_change_count {
        // A Prepare spell ceases to exist instead of moving. One record shows
        // that it left, but none shows who controlled it last.
        return Ok(ceased_prepare_cast_v1(state, spell.source, live)?
            && detached_cast_publication_v1(state, spell.source)?.stack_item_id == id
            && prepare_departures_v1(state, id).count() == 1);
    }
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
    Ok(last_controller == Some(spell.controller))
}

/// Whether an infoset export put `object` in place of an object of `owner`.
fn is_placeholder_for(state: &GameState, object: ObjectId, owner: PlayerId) -> bool {
    is_infoset_template_v1(state, object) && state.objects.get(object).owner == owner
}

/// The same for a target, which can also be a token.
fn is_target_placeholder_for(state: &GameState, object: ObjectId, owner: PlayerId) -> bool {
    is_placeholder_for(state, object, owner)
        || state.objects.try_get(object).is_some_and(|tomb| {
            tomb.v4.is_token
                && tomb.owner == owner
                && card_def::CARD_DEFS
                    .get(usize::from(tomb.card_def))
                    .is_some()
                && *tomb
                    == crate::infoset_v1::export::template_object_v1(
                        owner,
                        tomb.card_def,
                        Zone::Command,
                        0,
                    )
                && !object_in_any_zone_list(state, object)
        })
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
                    || count == 0 && is_target_placeholder_for(state, target, owner)
            })
}
