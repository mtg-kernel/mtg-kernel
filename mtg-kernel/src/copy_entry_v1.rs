//! Copiable characteristics frozen before a simultaneous entry batch (CR 614.12, 707.2).
use crate::card_def::{card_id_by_name, Subtype, CARD_DEFS};
use crate::effect::EffectOp;
use crate::eternal_cube_c8b_v1::{current_copy_mods, read_state, C8bCopyModsV1};
use crate::event::{self, CommittedEvent};
use crate::event_history_v1::EventKindV1;
use crate::ids::{ObjectId, PlayerId, StackItemId};
use crate::state::{
    AbilitySourceContractV4, GameState, ObjectLinkV4, StackItem, StackItemKind, Target, Zone,
};
#[allow(unused_imports)] // Some deferring sites are feature-gated.
use crate::step_bound_v1::DeferCrossingV1 as _;
#[cfg(feature = "eternal-fixtures")]
use crate::step_bound_v1::StopV1;
use crate::step_bound_v1::{crossed_v1, ChargeV1};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

#[cfg(feature = "popular-202612-fixtures")]
mod creature;
#[cfg(feature = "popular-202612-fixtures")]
pub(crate) use creature::{
    answer_creature_copy, creature_candidates, creature_grant, creature_observer_waiting,
    named_creature_entry_matches, precommit_creature_menu, CreatureCopyRuleV1, CreatureEntryPlanV1,
    CreatureGrantV1, CreatureOfferV1, CreatureRosterV1,
};
#[cfg(feature = "popular-202612-fixtures")]
use creature::{creature_inherited_values, entry_rule_for_link};

#[cfg(feature = "popular-202612-fixtures")]
pub(crate) fn has_creature_copy_rule(name: &str) -> bool {
    crate::popular_w08_v1::copy_entry_rule(name).is_some()
}

#[cfg(not(feature = "popular-202612-fixtures"))]
pub(crate) fn has_creature_copy_rule(_: &str) -> bool {
    false
}

/// Only these native resolution paths own a noncast copy menu in this phase.
/// Selection programs supply their authenticated hand answer. Ordinary resolving
/// effects are intercepted at the zone proposal, including simultaneous batches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    ResolvingSpell {
        from: Zone,
        targeted: bool,
        under_owner: bool,
    },
    ShowAndTell,
    PaidHandAbility,
    ResolvingAbility {
        kind: StackItemKind,
        from: Zone,
        targeted: bool,
        under_owner: bool,
    },
}

/// Authenticated stack publication for a registered activated or triggered
/// copy-entry producer (CR 602.2, 603.3, 614.12, 707.9).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AbilityPublicationV1 {
    pub(crate) item: StackItemId,
    pub(crate) kind: StackItemKind,
    pub(crate) source: AbilitySourceContractV4,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) targets: Vec<Target>,
    /// History anchor proving cost payment (activated) or the triggering event (triggered).
    pub(crate) evidence_at: usize,
}

pub(crate) fn registered_route(definition: u16) -> Option<Route> {
    if !cfg!(feature = "eternal-fixtures") {
        return None;
    }
    match CARD_DEFS.get(usize::from(definition))?.name {
        "Reanimate" => Some(Route::ResolvingSpell {
            from: Zone::Graveyard,
            targeted: true,
            under_owner: false,
        }),
        "Exhume" => Some(Route::ResolvingSpell {
            from: Zone::Graveyard,
            targeted: false,
            under_owner: true,
        }),
        "Flash" => Some(Route::ResolvingSpell {
            from: Zone::Hand,
            targeted: false,
            under_owner: false,
        }),
        "Tinker" => Some(Route::ResolvingSpell {
            from: Zone::Library,
            targeted: false,
            under_owner: false,
        }),
        "Shallow Grave" => Some(Route::ResolvingSpell {
            from: Zone::Graveyard,
            targeted: false,
            under_owner: false,
        }),
        "Through the Breach" => Some(Route::ResolvingSpell {
            from: Zone::Hand,
            targeted: false,
            under_owner: false,
        }),
        "Corpse Dance" => Some(Route::ResolvingSpell {
            from: Zone::Graveyard,
            targeted: false,
            under_owner: false,
        }),
        "Show and Tell" => Some(Route::ShowAndTell),
        "Aether Vial" => Some(Route::PaidHandAbility),
        "Goblin Welder" => Some(Route::ResolvingAbility {
            kind: StackItemKind::ActivatedAbility,
            from: Zone::Graveyard,
            targeted: true,
            under_owner: true,
        }),
        "Oath of Druids" => Some(Route::ResolvingAbility {
            kind: StackItemKind::TriggeredAbility,
            from: Zone::Library,
            targeted: false,
            under_owner: true,
        }),
        "Recurring Nightmare" => Some(Route::ResolvingAbility {
            kind: StackItemKind::ActivatedAbility,
            from: Zone::Graveyard,
            targeted: true,
            under_owner: false,
        }),
        "Animate Dead" => Some(Route::ResolvingAbility {
            kind: StackItemKind::TriggeredAbility,
            from: Zone::Graveyard,
            targeted: false,
            under_owner: false,
        }),
        _ => None,
    }
}

pub(crate) fn entering_controller(
    producer: AbilitySourceContractV4,
    physical: AbilitySourceContractV4,
) -> PlayerId {
    match registered_route(producer.card_def) {
        Some(
            Route::ResolvingSpell {
                under_owner: true, ..
            }
            | Route::ResolvingAbility {
                under_owner: true, ..
            },
        ) => physical.owner,
        _ => producer.controller,
    }
}

fn ability_effect_matches(name: &str, inline_effect: Option<&EffectOp>) -> bool {
    use crate::eternal_cards_v1::EternalOpV1;
    use crate::eternal_e5a_v1::E5aOpV1;
    use crate::standard_cards_v1::StandardOpV1;
    match name {
        "Goblin Welder" => inline_effect == Some(&crate::eternal_legacy_e7a_v1::goblin_welder()),
        "Recurring Nightmare" => {
            inline_effect == Some(&crate::eternal_cube_c5c_v1::nightmare_return())
        }
        "Animate Dead" => {
            inline_effect == Some(&crate::eternal_legacy_e7a_v1::animate_dead_return())
        }
        "Oath of Druids" => matches!(
            inline_effect,
            Some(EffectOp::StandardV1(StandardOpV1::EternalV1(
                EternalOpV1::E5aV1(E5aOpV1::OathV1 { .. })
            )))
        ),
        _ => false,
    }
}

pub(crate) fn ability_route(item: &StackItem) -> Option<(Zone, bool, AbilitySourceContractV4)> {
    if !cfg!(feature = "eternal-fixtures")
        || item.is_copy
        || item.v4.granted_by.is_some()
        || item.v4.cauldron_grant.0.is_some()
    {
        return None;
    }
    let source = item.v4.ability_source_contract?;
    if source.zone != Zone::Battlefield
        || item.source != source.source
        || item.controller != source.controller
    {
        return None;
    }
    let Route::ResolvingAbility {
        kind,
        from,
        targeted,
        ..
    } = registered_route(source.card_def)?
    else {
        return None;
    };
    let name = CARD_DEFS.get(usize::from(source.card_def))?.name;
    (item.kind == kind && ability_effect_matches(name, item.inline_effect.as_ref()))
        .then_some((from, targeted, source))
}

pub(crate) fn is_step_boundary(event: &CommittedEvent) -> bool {
    matches!(
        event,
        CommittedEvent::UpkeepBegan { .. }
            | CommittedEvent::BeginningPrecombatMainV1 { .. }
            | CommittedEvent::BeginningOfCombat { .. }
            | CommittedEvent::BeginningEndStep { .. }
    )
}

#[cfg(feature = "eternal-fixtures")]
pub(crate) fn record_activated_ability(
    state: &mut GameState,
    id: StackItemId,
    payment_history_start: usize,
) -> Result<(), StopV1> {
    crossed_v1(state)?;
    let Some(row) = state
        .stack
        .last()
        .filter(|row| row.v4.stack_item_id == id)
        .cloned()
    else {
        return Ok(());
    };
    let Some((_, _, source)) = ability_route(&row) else {
        return Ok(());
    };
    if row.kind != StackItemKind::ActivatedAbility {
        return Ok(());
    }
    let publication = AbilityPublicationV1 {
        item: id,
        kind: row.kind,
        source,
        targets: row.targets,
        evidence_at: payment_history_start,
    };
    let published_at = state.engine.event_history.len();
    if !ability_publication_evidence_matches(state, published_at, &publication) {
        return Err("copy-producer activation lost its paid cost evidence".into());
    }
    state
        .engine
        .event_history
        .push(CommittedEvent::CopyProducerAbilityPublishedV1 {
            publication: Box::new(publication),
        })?;
    Ok(())
}

fn latest_battlefield_entry(
    state: &GameState,
    source: ObjectId,
    published_at: usize,
) -> Option<usize> {
    state
        .engine
        .event_history
        .get_range_v2(..published_at)?
        .iter()
        .enumerate()
        .rev()
        .find_map(|(at, event)| match event {
            CommittedEvent::ZoneChange {
                object,
                from,
                to: Zone::Battlefield,
                ..
            } if *object == source && *from != Zone::Battlefield => Some(at),
            _ => None,
        })
}

#[cfg(feature = "eternal-fixtures")]
pub(crate) fn record_triggered_ability(
    state: &mut GameState,
    item: &StackItem,
) -> Result<(), StopV1> {
    use crate::eternal_cards_v1::EternalOpV1;
    use crate::eternal_e5a_v1::E5aOpV1;
    use crate::standard_cards_v1::StandardOpV1;
    crossed_v1(state)?;
    let Some((_, _, source)) = ability_route(item) else {
        return Ok(());
    };
    if item.kind != StackItemKind::TriggeredAbility {
        return Ok(());
    }
    let name = CARD_DEFS[usize::from(source.card_def)].name;
    let history = &state.engine.event_history;
    let evidence_at = match name {
        "Oath of Druids" => {
            let Some(EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::E5aV1(
                E5aOpV1::OathV1 { player },
            )))) = item.inline_effect.as_ref()
            else {
                return Err("Oath of Druids trigger lost its upkeep player".into());
            };
            history
                .iter()
                .enumerate()
                .rev()
                .find_map(|(at, event)| match event {
                    CommittedEvent::UpkeepBegan { player: began } if began == player => Some(at),
                    _ => None,
                })
                .ok_or("Oath of Druids trigger has no upkeep event")?
        }
        "Animate Dead" => latest_battlefield_entry(state, source.source, history.len())
            .ok_or("Animate Dead trigger has no battlefield entry event")?,
        _ => return Err("unknown copy-producer triggered ability".into()),
    };
    let publication = AbilityPublicationV1 {
        item: item.v4.stack_item_id,
        kind: item.kind,
        source,
        targets: item.targets.clone(),
        evidence_at,
    };
    let published_at = state.engine.event_history.len();
    if !ability_publication_evidence_matches(state, published_at, &publication) {
        return Err("copy-producer trigger lost its event evidence".into());
    }
    state
        .engine
        .event_history
        .push(CommittedEvent::CopyProducerAbilityPublishedV1 {
            publication: Box::new(publication),
        })?;
    Ok(())
}

pub(crate) fn ability_publication_evidence_matches(
    state: &GameState,
    published_at: usize,
    publication: &AbilityPublicationV1,
) -> bool {
    if !cfg!(feature = "eternal-fixtures")
        || publication.source.zone != Zone::Battlefield
        || publication.evidence_at >= published_at
        || published_at > state.engine.event_history.len()
    {
        return false;
    }
    let Some(Route::ResolvingAbility { kind, .. }) = registered_route(publication.source.card_def)
    else {
        return false;
    };
    if publication.kind != kind {
        return false;
    }
    let Some(def) = CARD_DEFS.get(usize::from(publication.source.card_def)) else {
        return false;
    };
    let history = &state.engine.event_history;
    match def.name {
        "Goblin Welder" => {
            let paid = &history[publication.evidence_at..published_at];
            publication.targets.len() == 2
                && publication
                    .targets
                    .iter()
                    .all(|t| matches!(t, Target::Object(_)))
                && !paid.iter().any(|event| {
                    is_step_boundary(event)
                        || matches!(
                            event,
                            CommittedEvent::SpellCast { .. }
                                | CommittedEvent::CopyProducerAbilityPublishedV1 { .. }
                                | CommittedEvent::DeclaredAttacker { .. }
                                | CommittedEvent::ControllerAttacked { .. }
                        )
                        || matches!(event, CommittedEvent::ZoneChange { object, .. } if *object == publication.source.source)
                })
                && paid.iter().any(
                    |event| matches!(event, CommittedEvent::Tap { object } if *object == publication.source.source),
                )
        }
        "Recurring Nightmare" => {
            let paid = &history[publication.evidence_at..published_at];
            publication.targets.len() == 1
                && matches!(publication.targets[0], Target::Object(_))
                && !paid.iter().any(|event| {
                    is_step_boundary(event)
                        || matches!(
                            event,
                            CommittedEvent::SpellCast { .. }
                                | CommittedEvent::CopyProducerAbilityPublishedV1 { .. }
                                | CommittedEvent::DeclaredAttacker { .. }
                                | CommittedEvent::ControllerAttacked { .. }
                        )
                })
                && paid.iter().any(|event| matches!(event, CommittedEvent::Sacrificed { controller_before, .. } if *controller_before == publication.source.controller))
                && paid.iter().any(|event| matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Battlefield, to, controller_before } if *object == publication.source.source && *to != Zone::Battlefield && *controller_before == publication.source.controller))
        }
        "Oath of Druids" => {
            publication.targets.is_empty()
                && matches!(
                    history.get(publication.evidence_at),
                    Some(CommittedEvent::UpkeepBegan { .. })
                )
                && !history[publication.evidence_at + 1..published_at]
                    .iter()
                    .any(is_step_boundary)
        }
        "Animate Dead" => {
            let Some(live) = state.objects.try_get(publication.source.source) else {
                return false;
            };
            publication.targets.is_empty()
                && live.owner == publication.source.owner
                && latest_battlefield_entry(state, publication.source.source, published_at)
                    == Some(publication.evidence_at)
                && entered_incarnation_matches(state, publication)
        }
        _ => false,
    }
}

/// Does the Animate Dead receipt name the incarnation created by its entry?
///
/// - The card's first such event after the entry, if any, is a zone change
///   from the battlefield to another zone. With none, the live card still
///   has the receipt's incarnation (phasing keeps it).
/// - An entry whose card's last such event before it is a `SpellCast`
///   resolved that cast: no production path takes a finalized spell off the
///   stack without a zone change. It comes from the stack, and the cast's
///   published identity passes the engine's own validator
///   (`cast_identity_v1::checked_printing`) with the receipt's owner and
///   names the stack incarnation directly before the receipt's.
/// - Rewind later movement to the entry, including both moves of a
///   reversed cast and the one move of a validated pending cast.
fn entered_incarnation_matches(state: &GameState, publication: &AbilityPublicationV1) -> bool {
    let source = publication.source.source;
    let generation = publication.source.zone_change_count;
    let Some(live) = state.objects.try_get(source) else {
        return false;
    };
    let history = &state.engine.event_history;
    let Some(CommittedEvent::ZoneChange {
        from: entered_from, ..
    }) = history.get(publication.evidence_at)
    else {
        return false;
    };
    let names_source = |event: &CommittedEvent| match event {
        CommittedEvent::ZoneChange { object, .. } => *object == source,
        CommittedEvent::Draw {
            object: Some(drawn),
            ..
        } => *drawn == source,
        CommittedEvent::SpellCast { spell, .. } => *spell == source,
        CommittedEvent::PaidCostCardCastAbortedV1 { restored }
        | CommittedEvent::HarvesterCastReversedV1 { restored, .. } => restored.object == source,
        _ => false,
    };
    let later = history.range_v2(publication.evidence_at + 1..);
    let departed_or_unmoved = match later.iter().find(|event| names_source(event)) {
        None => live.zone_change_count == generation,
        Some(first) => matches!(
            first,
            CommittedEvent::ZoneChange {
                from: Zone::Battlefield,
                to,
                ..
            } if *to != Zone::Battlefield
        ),
    };
    let previous = history
        .range_v2(..publication.evidence_at)
        .iter()
        .enumerate()
        .rev()
        .find(|(_, event)| names_source(event));
    let cast_entry_matches = match previous {
        Some((cast_at, CommittedEvent::SpellCast { .. })) => {
            *entered_from == Zone::Stack
                && finalized_cast(state, cast_at, publication.source.owner).is_some_and(|cast| {
                    cast.stack_zone_change_count.checked_add(1) == Some(generation)
                })
        }
        _ => true,
    };
    departed_or_unmoved
        && cast_entry_matches
        && zone_and_zcc_at(state, source, publication.evidence_at)
            == Some((Zone::Battlefield, generation))
}

/// Whether the engine's pending cast is a validated announced cast of
/// `source`: it names the card, which is on the stack; the card's cast origin
/// is unfinalized and its origin incarnation directly precedes the live one;
/// and the pending cast's stack source contract names the card, its owner,
/// the stack and the live incarnation, with that same cast origin.
fn pending_cast_of(state: &GameState, source: ObjectId) -> bool {
    let (Some(pending), Some(live)) = (
        state.engine.pending_cast.as_ref(),
        state.objects.try_get(source),
    ) else {
        return false;
    };
    let Some(origin) = live.v4.spell_cast_origin.as_ref() else {
        return false;
    };
    let contract = &pending.source_contract;
    pending.spell == source
        && live.zone == Zone::Stack
        && origin.finalized_method.is_none()
        && origin.origin_zone_change_count.checked_add(1) == Some(live.zone_change_count)
        && contract.source == source
        && contract.owner == live.owner
        && contract.zone == Zone::Stack
        && contract.zone_change_count == live.zone_change_count
        && contract.spell_cast_origin.as_ref() == Some(origin)
}

/// The published cast identity of the finalized cast whose `SpellCast` is at
/// history index `cast_at`, if the engine's own validator accepts it: it
/// directly precedes that `SpellCast` and names it, its owner is `owner`, its
/// stack item id is nonzero and unique, its origin is not the stack and its
/// stack incarnation directly follows its origin.
fn finalized_cast(
    state: &GameState,
    cast_at: usize,
    owner: PlayerId,
) -> Option<&crate::cast_identity_v1::ReceiptV1> {
    let at = cast_at.checked_sub(1)?;
    let Some(CommittedEvent::PublishedCastIdentityV1 { receipt }) =
        state.engine.event_history.get(at)
    else {
        return None;
    };
    crate::cast_identity_v1::checked_printing(state, at, receipt, owner).ok()?;
    Some(receipt)
}

pub(crate) fn published_ability_index(
    state: &GameState,
    item: &StackItem,
) -> Result<usize, String> {
    let (_, _, source) =
        ability_route(item).ok_or("copy-entry ability is not a registered route")?;
    let mut matches = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::CopyProducerAbilityPublishedV1])
        .filter_map(|(at, event)| match event {
            CommittedEvent::CopyProducerAbilityPublishedV1 { publication }
                if publication.item == item.v4.stack_item_id =>
            {
                Some((at, publication.as_ref()))
            }
            _ => None,
        });
    let (at, publication) = matches
        .next()
        .ok_or("copy-entry ability has no stack publication receipt")?;
    if matches.next().is_some()
        || publication.kind != item.kind
        || publication.source != source
        || publication.targets != item.targets
        || !ability_publication_evidence_matches(state, at, publication)
        || state.engine.event_history[at + 1..]
            .iter()
            .any(is_step_boundary)
    {
        return Err("copy-entry ability lost its exact stack publication".into());
    }
    Ok(at)
}

pub(crate) fn ability_publication_at(
    state: &GameState,
    published_at: usize,
) -> Option<&AbilityPublicationV1> {
    match state.engine.event_history.get(published_at)? {
        CommittedEvent::CopyProducerAbilityPublishedV1 { publication } => Some(publication),
        _ => None,
    }
}

fn ability_publication_collides_in_history(
    state: &GameState,
    publication: &AbilityPublicationV1,
    at: usize,
) -> bool {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1 as MageJournal;
    let allow_targeted = matches!(
        registered_route(publication.source.card_def),
        Some(Route::ResolvingAbility { targeted: true, .. })
    );
    state
        .engine
        .event_history
        .iter()
        .enumerate()
        .any(|(i, ev)| {
            if i == at || !event_uses_stack_item(ev, publication.item, allow_targeted) {
                return false;
            }
            match ev {
                CommittedEvent::CopyEntryProvenanceV1 { journal } => {
                    !matches!(journal.as_ref(), ProvenanceV1::CopyDiscardPaid { .. })
                }
                CommittedEvent::MeddlingMageEntryV1 { journal } => !matches!(
                    journal.as_ref(),
                    MageJournal::NoncastCopyPrepared { copy }
                        | MageJournal::MetamorphCopied { copy, .. }
                        if copy.ability.is_some()
                ),
                _ => true,
            }
        })
}

pub(crate) fn validate_retained_abilities(state: &GameState) -> Result<(), String> {
    use crate::eternal_cards_v1::EternalOpV1;
    use crate::eternal_e5a_v1::E5aOpV1;
    use crate::standard_cards_v1::StandardOpV1;

    let has_receipts = state
        .engine
        .event_history
        .has_any(&[EventKindV1::CopyProducerAbilityPublishedV1]);
    let live_has_route = state
        .stack
        .iter()
        .chain(
            state
                .engine
                .pending_effect
                .as_ref()
                .map(|p| &p.resolving_item),
        )
        .any(|row| ability_route(row).is_some());
    if !has_receipts && !live_has_route {
        return Ok(());
    }
    let mut publications: HashMap<StackItemId, (usize, &AbilityPublicationV1)> = HashMap::new();
    for (at, event) in state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::CopyProducerAbilityPublishedV1])
    {
        let CommittedEvent::CopyProducerAbilityPublishedV1 { publication } = event else {
            continue;
        };
        if !cfg!(feature = "eternal-fixtures") {
            return Err("copy-producer ability receipt is invalid without eternal fixtures".into());
        }
        // The published ability may still be on the stack or resolving (the
        // live rows below); no other live claim may hold its identity.
        if publication.item.0 == 0
            || publication.item.0 > state.engine.next_stack_item_id
            || claimed_off_the_stack(state, publication.item)
            || !ability_publication_evidence_matches(state, at, publication)
            || ability_publication_collides_in_history(state, publication, at)
            || publications
                .insert(publication.item, (at, publication.as_ref()))
                .is_some()
        {
            return Err("copy-producer ability receipt failed validation".into());
        }
    }
    if live_has_route && !cfg!(feature = "eternal-fixtures") {
        return Err("copy-producer ability receipt is invalid without eternal fixtures".into());
    }
    let live_items = state.stack.iter().chain(
        state
            .engine
            .pending_effect
            .as_ref()
            .map(|p| &p.resolving_item),
    );
    for row in live_items {
        if let Some((_, _, source)) = ability_route(row) {
            let Some(&(at, publication)) = publications.get(&row.v4.stack_item_id) else {
                return Err(
                    "live copy-producer ability lacks its stack publication receipt".into(),
                );
            };
            let oath_player_matches = match row.inline_effect.as_ref() {
                Some(EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::E5aV1(
                    E5aOpV1::OathV1 { player },
                )))) => matches!(
                    state.engine.event_history.get(publication.evidence_at),
                    Some(CommittedEvent::UpkeepBegan { player: began }) if began == player
                ),
                _ => true,
            };
            if publication.kind != row.kind
                || publication.source != source
                || publication.targets != row.targets
                || !oath_player_matches
                || state.engine.event_history[at + 1..]
                    .iter()
                    .any(is_step_boundary)
            {
                return Err("live copy-producer ability disagrees with its receipt".into());
            }
        } else if publications.contains_key(&row.v4.stack_item_id) {
            return Err("stack item mutated away from its published copy-producer ability".into());
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopiableValuesV1 {
    pub(crate) card_def: u16,
    pub(crate) face_index: u8,
    pub(crate) mods: C8bCopyModsV1,
    pub(crate) copied_end_step_sacrifices_v1: u32,
    pub(crate) copied_nightmare_v1: bool,
    pub(crate) prototyped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum CounteredAbilityKindV1 {
    AbsorbingMan,
    SaheeliCopy,
    VaultbornDeathCopy,
    SpringheartLandfall {
        producer: AbilitySourceContractV4,
    },
    LandAnimate {
        host: ObjectLinkV4,
    },
    EffectDiscard {
        source: ObjectLinkV4,
        ability_index: usize,
    },
}

/// History-only provenance receipts emitted exclusively in Eternal builds
/// (`cfg!(feature = "eternal-fixtures")`) to bind completed noncast copy
/// validation to exact entry-time animations, Saheeli host applications,
/// donor copy-mod lineage, and Mox Diamond copy-discard payments.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ProvenanceV1 {
    LandAnimated {
        host: ObjectLinkV4,
        card_def: u16,
        until_end_of_turn: bool,
        stack_item: crate::ids::StackItemId,
        animation_timestamp: u64,
    },
    SaheeliApplied {
        source: AbilitySourceContractV4,
        stack_item: crate::ids::StackItemId,
        host: ObjectLinkV4,
        model: ObjectLinkV4,
        values: CopiableValuesV1,
    },
    EntryCopyApplied {
        host: ObjectLinkV4,
        donor: ObjectLinkV4,
        values: CopiableValuesV1,
    },
    AbsorbingCopyApplied {
        host: ObjectLinkV4,
        donor: ObjectLinkV4,
        until_turn_of: PlayerId,
        card_def: u16,
        face_index: u8,
        added_artifact: bool,
        stack_item: crate::ids::StackItemId,
    },
    TokenCopyCreated {
        token: ObjectLinkV4,
        create_at: usize,
        producer: AbilitySourceContractV4,
        donor: ObjectLinkV4,
        values: CopiableValuesV1,
        stack_item: crate::ids::StackItemId,
    },
    CopyDiscardPaid {
        stack_item: crate::ids::StackItemId,
        physical: AbilitySourceContractV4,
        land: AbilitySourceContractV4,
        discard_at: usize,
    },
    AbilityCountered {
        stack_item: crate::ids::StackItemId,
        kind: CounteredAbilityKindV1,
    },
}

fn push_provenance(state: &mut GameState, journal: ProvenanceV1) {
    try_push_provenance(state, journal).defer_crossing_v1();
}

fn try_push_provenance(state: &mut GameState, journal: ProvenanceV1) -> ChargeV1 {
    crossed_v1(state)?;
    if !cfg!(feature = "eternal-fixtures") {
        return Ok(());
    }
    state
        .engine
        .event_history
        .push(event::CommittedEvent::CopyEntryProvenanceV1 {
            journal: Box::new(journal),
        })
}

#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(crate) fn record_land_animated(
    state: &mut GameState,
    host: ObjectLinkV4,
    card_def: u16,
    until_end_of_turn: bool,
    stack_item: crate::ids::StackItemId,
    animation_timestamp: u64,
) -> ChargeV1 {
    try_push_provenance(
        state,
        ProvenanceV1::LandAnimated {
            host,
            card_def,
            until_end_of_turn,
            stack_item,
            animation_timestamp,
        },
    )
}

#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(crate) fn record_saheeli_applied(
    state: &mut GameState,
    source: AbilitySourceContractV4,
    stack_item: crate::ids::StackItemId,
    host: ObjectLinkV4,
    model: ObjectLinkV4,
    values: CopiableValuesV1,
) {
    push_provenance(
        state,
        ProvenanceV1::SaheeliApplied {
            source,
            stack_item,
            host,
            model,
            values,
        },
    );
}

#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(crate) fn record_entry_copy_applied(
    state: &mut GameState,
    host: ObjectLinkV4,
    donor: ObjectLinkV4,
    values: CopiableValuesV1,
) -> ChargeV1 {
    try_push_provenance(
        state,
        ProvenanceV1::EntryCopyApplied {
            host,
            donor,
            values,
        },
    )
}

#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_absorbing_copy_applied(
    state: &mut GameState,
    host: ObjectLinkV4,
    donor: ObjectLinkV4,
    until_turn_of: PlayerId,
    card_def: u16,
    face_index: u8,
    added_artifact: bool,
    stack_item: crate::ids::StackItemId,
) {
    push_provenance(
        state,
        ProvenanceV1::AbsorbingCopyApplied {
            host,
            donor,
            until_turn_of,
            card_def,
            face_index,
            added_artifact,
            stack_item,
        },
    );
}

#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(crate) fn record_token_copy_created(
    state: &mut GameState,
    token: ObjectLinkV4,
    create_at: usize,
    producer: AbilitySourceContractV4,
    donor: ObjectLinkV4,
    values: CopiableValuesV1,
    stack_item: crate::ids::StackItemId,
) -> ChargeV1 {
    try_push_provenance(
        state,
        ProvenanceV1::TokenCopyCreated {
            token,
            create_at,
            producer,
            donor,
            values,
            stack_item,
        },
    )
}

#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(crate) fn record_copy_discard_paid(
    state: &mut GameState,
    stack_item: crate::ids::StackItemId,
    physical: AbilitySourceContractV4,
    land: AbilitySourceContractV4,
    discard_at: usize,
) {
    push_provenance(
        state,
        ProvenanceV1::CopyDiscardPaid {
            stack_item,
            physical,
            land,
            discard_at,
        },
    );
}

#[cfg(feature = "eternal-fixtures")]
pub(crate) fn record_ability_countered_if_relevant(
    state: &mut GameState,
    item: &crate::state::StackItem,
) -> ChargeV1 {
    use crate::effect::EffectOp;
    use crate::eternal_cards_v1::EternalOpV1;
    use crate::eternal_cube_c8b_v1::C8bOpV1;
    use crate::eternal_cube_c8c_v1::C8cOpV1;
    use crate::standard_cards_v1::StandardOpV1;

    crossed_v1(state)?;
    if item.kind == crate::state::StackItemKind::Spell {
        return Ok(());
    }
    let kind = match item.inline_effect.as_ref() {
        Some(EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::C8bV1(
            C8bOpV1::SpringheartLandfallV1,
        )))) => {
            let producer = item
                .v4
                .ability_source_contract
                .unwrap_or_else(|| AbilitySourceContractV4::capture(state, item.source));
            CounteredAbilityKindV1::SpringheartLandfall { producer }
        }
        Some(EffectOp::AnimateSource | EffectOp::AnimateSourcePermanentlyV1) => {
            let Some(host) = item
                .v4
                .ability_source_contract
                .map(|c| ObjectLinkV4 {
                    object: c.source,
                    zone_change_count: c.zone_change_count,
                })
                .or_else(|| {
                    state.objects.try_get(item.source).map(|live| ObjectLinkV4 {
                        object: item.source,
                        zone_change_count: live.zone_change_count,
                    })
                })
            else {
                return Ok(());
            };
            CounteredAbilityKindV1::LandAnimate { host }
        }
        Some(EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::C8bV1(
            C8bOpV1::SaheeliCopyV1,
        )))) => CounteredAbilityKindV1::SaheeliCopy,
        Some(EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::C8bV1(
            C8bOpV1::VaultbornDeathCopyV1,
        )))) => CounteredAbilityKindV1::VaultbornDeathCopy,
        Some(EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::C8cV1(
            C8cOpV1::AbsorbingManCopyV1,
        )))) if !item.v4.target_contracts.is_empty() => CounteredAbilityKindV1::AbsorbingMan,
        Some(effect)
            if item.kind == crate::state::StackItemKind::ActivatedAbility
                && crate::eternal_sideboard_s1b_v1::meddling_mage_entry::has_mandatory_effect_discard(
                    effect,
                ) =>
        {
            let Some(ability_index) = item.v4.activated_ability_index.map(usize::from) else {
                return Ok(());
            };
            let Some(source) = item
                .v4
                .ability_source_contract
                .map(|c| ObjectLinkV4 {
                    object: c.source,
                    zone_change_count: c.zone_change_count,
                })
                .or_else(|| {
                    state.objects.try_get(item.source).map(|live| ObjectLinkV4 {
                        object: item.source,
                        zone_change_count: live.zone_change_count,
                    })
                })
            else {
                return Ok(());
            };
            CounteredAbilityKindV1::EffectDiscard {
                source,
                ability_index,
            }
        }
        _ => return Ok(()),
    };
    try_push_provenance(
        state,
        ProvenanceV1::AbilityCountered {
            stack_item: item.v4.stack_item_id,
            kind,
        },
    )
}

fn object_was_link_on_battlefield_prior_to(
    state: &GameState,
    link: ObjectLinkV4,
    at: usize,
) -> bool {
    battlefield_until_v1(state, link, at).is_some()
}

/// Exclusive end of this battlefield incarnation, capped at the observation.
/// Phasing leaves this interval intact, as in the movement rewind.
fn battlefield_until_v1(state: &GameState, link: ObjectLinkV4, at: usize) -> Option<usize> {
    if at > state.engine.event_history.len() {
        return None;
    }
    if zone_and_zcc_before(state, link.object, at)
        == Some((crate::state::Zone::Battlefield, link.zone_change_count))
    {
        return Some(at);
    }
    state.engine.event_history[..at]
        .iter()
        .enumerate()
        .position(|(i, ev)| {
            matches!(
                ev,
                event::CommittedEvent::ZoneChange {
                    object,
                    from: crate::state::Zone::Battlefield,
                    ..
                } if *object == link.object
            ) && zone_and_zcc_before(state, link.object, i)
                == Some((crate::state::Zone::Battlefield, link.zone_change_count))
        })
}

fn any_object_named_on_battlefield_prior_to(state: &GameState, name: &str, at: usize) -> bool {
    let Some(target_id) = card_id_by_name(name) else {
        return false;
    };
    let matches_def = |id: ObjectId, _live: &crate::state::GameObject, zcc: u32| -> bool {
        incarnation_had_card_def_v1(state, id, zcc, target_id)
    };
    if state.objects.iter().any(|(id, live)| {
        matches!(
            zone_and_zcc_before(state, id, at),
            Some((crate::state::Zone::Battlefield, zcc)) if matches_def(id, live, zcc)
        )
    }) {
        return true;
    }
    state.engine.event_history[..at]
        .iter()
        .enumerate()
        .any(|(i, ev)| {
            let event::CommittedEvent::ZoneChange {
                object,
                from: crate::state::Zone::Battlefield,
                ..
            } = ev
            else {
                return false;
            };
            let Some(live) = state.objects.try_get(*object) else {
                return false;
            };
            matches!(
                zone_and_zcc_before(state, *object, i),
                Some((crate::state::Zone::Battlefield, zcc)) if matches_def(*object, live, zcc)
            )
        })
}

pub(crate) fn validate_ability_countered_receipt(
    state: &GameState,
    at: usize,
    stack_item: crate::ids::StackItemId,
    kind: &CounteredAbilityKindV1,
) -> bool {
    // Springheart's landfall has no targets. A spell can target that
    // trigger, but the trigger can never own a targeting or crime row.
    let allow_targeted = !matches!(kind, CounteredAbilityKindV1::SpringheartLandfall { .. });
    if at >= state.engine.event_history.len()
        || !stack_item_in_bounds(state, stack_item, None)
        || stack_item_collides_in_history(state, stack_item, at, allow_targeted)
    {
        return false;
    }
    let history_before = &state.engine.event_history[..at];
    match kind {
        CounteredAbilityKindV1::SpringheartLandfall { producer } => {
            let link = ObjectLinkV4 {
                object: producer.source,
                zone_change_count: producer.zone_change_count,
            };
            card_id_by_name(crate::eternal_cube_c8b_v1::SPRINGHEART_NANTUKO)
                == Some(producer.card_def)
                && producer.zone == crate::state::Zone::Battlefield
                && state.objects.try_get(producer.source).is_some_and(|live| {
                    live.owner == producer.owner
                        && live.zone_change_count >= producer.zone_change_count
                        && incarnation_had_card_def_v1(
                            state,
                            producer.source,
                            producer.zone_change_count,
                            producer.card_def,
                        )
                })
                && object_was_link_on_battlefield_prior_to(state, link, at)
                // If the trigger captured a host, require the same live
                // attachment or resolved Bestow evidence as a paid copy.
                // Either permanent may have left before the counter.
                && producer.attached_to.is_none_or(|host| {
                    host.object != link.object
                        && object_was_link_on_battlefield_prior_to(state, host, at)
                        && springheart_attached_v1(state, producer, &host, at) == Some(true)
                })
                && springheart_counter_witnessed_v1(state, at, producer)
        }
        CounteredAbilityKindV1::LandAnimate { host } => {
            let has_animate = |card_def: u16| -> bool {
                crate::card_def::CARD_DEFS
                    .get(usize::from(card_def))
                    .is_some_and(|def| {
                        def.activated_abilities.iter().any(|a| {
                            matches!(
                                (a.effect)(),
                                crate::effect::EffectOp::AnimateSource
                                    | crate::effect::EffectOp::AnimateSourcePermanentlyV1
                            )
                        })
                    })
            };
            let saheeli_saved = read_state(state)
                .and_then(|c8b| c8b.saheeli_copies.iter().find(|c| c.host == *host))
                .is_some_and(|c| has_animate(c.card_def));
            state.objects.try_get(host.object).is_some_and(|live| {
                live.zone_change_count >= host.zone_change_count
                    && (has_animate(live.card_def)
                        || saheeli_saved
                        || crate::standard_cards_v1::had_card_def_matching(
                            state,
                            host.object,
                            host.zone_change_count,
                            has_animate,
                        ))
            }) && object_was_link_on_battlefield_prior_to(state, *host, at)
        }
        CounteredAbilityKindV1::AbsorbingMan => {
            let targeted_count = history_before
                .iter()
                .filter(|ev| {
                    matches!(
                        ev,
                        event::CommittedEvent::Targeted {
                            targeting_stack_item,
                            ..
                        } if *targeting_stack_item == stack_item
                    )
                })
                .count();
            targeted_count >= 1
                && any_object_named_on_battlefield_prior_to(
                    state,
                    crate::eternal_cube_c8c_v1::ABSORBING_MAN,
                    at,
                )
        }
        CounteredAbilityKindV1::SaheeliCopy => {
            let targeted_count = history_before
                .iter()
                .filter(|ev| {
                    matches!(
                        ev,
                        event::CommittedEvent::Targeted {
                            targeting_stack_item,
                            ..
                        } if *targeting_stack_item == stack_item
                    )
                })
                .count();
            targeted_count >= 2
                && any_object_named_on_battlefield_prior_to(
                    state,
                    crate::eternal_cube_c8b_v1::SAHEELI,
                    at,
                )
        }
        CounteredAbilityKindV1::VaultbornDeathCopy => {
            let Some(vaultborn_id) = card_id_by_name(crate::eternal_cube_c8b_v1::VAULTBORN_TYRANT)
            else {
                return false;
            };
            history_before.iter().enumerate().any(|(i, ev)| {
                let event::CommittedEvent::ZoneChange {
                    object,
                    from: crate::state::Zone::Battlefield,
                    to: crate::state::Zone::Graveyard,
                    ..
                } = ev
                else {
                    return false;
                };
                matches!(
                    zone_and_zcc_before(state, *object, i),
                    Some((crate::state::Zone::Battlefield, zcc))
                        if incarnation_had_card_def_v1(state, *object, zcc, vaultborn_id)
                )
            })
        }
        CounteredAbilityKindV1::EffectDiscard {
            source,
            ability_index,
        } => {
            let has_discard = |card_def: u16| -> bool {
                crate::card_def::CARD_DEFS
                    .get(usize::from(card_def))
                    .and_then(|def| def.activated_abilities.get(*ability_index))
                    .is_some_and(|ability| {
                        ability.activation_zone == crate::state::Zone::Battlefield
                            && crate::eternal_sideboard_s1b_v1::meddling_mage_entry::has_mandatory_effect_discard(
                                &(ability.effect)(),
                            )
                    })
            };
            state.objects.try_get(source.object).is_some_and(|live| {
                live.zone_change_count >= source.zone_change_count
                    && (has_discard(live.card_def)
                        || crate::standard_cards_v1::had_card_def_matching(
                            state,
                            source.object,
                            source.zone_change_count,
                            has_discard,
                        ))
            }) && object_was_link_on_battlefield_prior_to(state, *source, at)
        }
    }
}

/// Reads the CR 707.2 copiable values of a battlefield permanent `object`,
/// propagating any existing C8b copy modifications, Phyrexian Metamorph's
/// added artifact type, and face-down anonymous blueprint.
pub(crate) fn capture_battlefield_copiable_values(
    state: &GameState,
    object: ObjectId,
) -> Option<CopiableValuesV1> {
    let live = state.objects.try_get(object)?;
    if live.v4.face_down_v1.is_some() {
        let anonymous = card_id_by_name(crate::self_reflection_v1::ANONYMOUS_BLUEPRINT)
            .filter(|id| crate::self_reflection_v1::anonymous_blueprint_is_exact(*id))?;
        return Some(CopiableValuesV1 {
            card_def: anonymous,
            face_index: 0,
            mods: C8bCopyModsV1::default(),
            copied_end_step_sacrifices_v1: 0,
            copied_nightmare_v1: false,
            prototyped: false,
        });
    }
    let link = ObjectLinkV4 {
        object,
        zone_change_count: live.zone_change_count,
    };
    let has_saheeli = read_state(state)
        .is_some_and(|c8b| c8b.saheeli_copies.iter().any(|copy| copy.host == link));
    let mods = if !has_saheeli && crate::eternal_cube_c8c_v1::is_absorbing_copy(state, object) {
        let mut absorbing = C8bCopyModsV1 {
            added_artifact: crate::eternal_cube_c8c_v1::absorbing_copy_adds_artifact(state, object),
            override_name: Some(crate::eternal_cube_c8c_v1::ABSORBING_MAN.to_string()),
            base_pt: Some((4, 4)),
            added_creature: true,
            added_legendary: true,
            added_vigilance: true,
            ..Default::default()
        };
        absorbing.merge_subtypes(&[Subtype::Human, Subtype::Villain]);
        absorbing
    } else {
        let mut current =
            crate::eternal_cube_c8b_v1::active_copy_mods(state, object).unwrap_or_default();
        if crate::eternal_vintage_v1::shows_metamorph_artifact(state, link) {
            current.added_artifact = true;
        }
        current
    };
    let copied_end_step_sacrifices_v1 =
        event::copiable_token_abilities_v1(state, object).unwrap_or(0);
    let copied_nightmare_v1 =
        crate::effect::harvester_v1::copiable_nightmare(state, object).unwrap_or(false);
    // The borrowed card supplies its normal form, even when both cards
    // have the same printing. The raw PF2c link belongs to the lower layer.
    let prototyped = crate::eternal_pauper_pf2c_v1::shows_prototype(state, object);
    Some(CopiableValuesV1 {
        card_def: live.card_def,
        face_index: live.v4.face_index,
        mods,
        copied_end_step_sacrifices_v1,
        copied_nightmare_v1,
        prototyped,
    })
}

pub(crate) type CandidateValues = BTreeMap<ObjectId, CopiableValuesV1>;

pub(crate) fn capture_menu(
    state: &GameState,
    entrant: ObjectId,
    controller: PlayerId,
) -> Result<(Vec<AbilitySourceContractV4>, CandidateValues), String> {
    let mut contracts = Vec::new();
    let mut values = CandidateValues::new();
    if crate::eternal_legacy_e7a_v1::active_dress_down_timestamp(state, Some(entrant)).is_none() {
        for candidate in crate::effect::metamorph_copy_candidates(state, controller)? {
            let object = candidate.object;
            if state.objects.get(object).v4.face_down_v1.is_some() {
                let mut contract = AbilitySourceContractV4::capture(state, object);
                // CR 708.2: the public contract must not disclose the face-down printing.
                contract.card_def =
                    crate::rl::projected_card_def(state, object, contract.zone_change_count);
                contracts.push(contract);
                continue;
            }
            // Freeze every value observable on this incarnation (CR 707.2).
            // Older Saheeli and Phantasmal Image records omit inherited sacrifices
            // and nightmare. Their original donor cannot be recovered here.
            let captured = capture_battlefield_copiable_values(state, object)
                .ok_or("copy candidate lost its copiable characteristics")?;
            let mut contract = AbilitySourceContractV4::capture(state, object);
            contract.card_def = captured.card_def;
            contracts.push(contract);
            if captured.face_index != 0
                || captured.mods != C8bCopyModsV1::default()
                || captured.prototyped
                || captured.copied_end_step_sacrifices_v1 != 0
                || captured.copied_nightmare_v1
            {
                values.insert(object, captured);
            }
        }
    }
    Ok((contracts, values))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicStepV1 {
    Copy,
    Color,
    CardType,
    Name,
    Discard,
    CreatureType,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicMenuV1 {
    pub player: PlayerId,
    pub step: PublicStepV1,
    /// Printed names in menu order, as on the schema-5 Meddling Mage name menu.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub option_text: Vec<String>,
    pub can_decline: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<EntryAnswer>,
    pub candidates: Vec<AbilitySourceContractV4>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: CandidateValues,
}

/// The choice itself contains the public menu. Never inspect the original world or
/// the players' prior Show and Tell hand answers to build this projection.
pub(crate) fn public_menu(state: &GameState, viewer: PlayerId) -> Option<PublicMenuV1> {
    use crate::linked_aura_operation_v1::GeneralChoiceV36 as Choice;
    let checkpoint = state
        .engine
        .linked_aura_operation_v1
        .pending_meddling_mage_v1
        .as_ref()?;
    if let Choice::CopyEntryOptionV1 { choice, .. } = &checkpoint.choice {
        let (step, can_decline) = match choice.options.first()? {
            EntryAnswer::Color(_) => (PublicStepV1::Color, false),
            EntryAnswer::ProtectionType(_) => (PublicStepV1::CardType, false),
            EntryAnswer::RevokerName(_) | EntryAnswer::NeedleName(_) => (PublicStepV1::Name, false),
            EntryAnswer::CreatureType(_) => (PublicStepV1::CreatureType, false),
            EntryAnswer::Discard(_) => (PublicStepV1::Discard, true),
            #[cfg(feature = "popular-202612-fixtures")]
            EntryAnswer::CreatureCopy(_) => (PublicStepV1::Copy, true),
            #[cfg(feature = "popular-202612-fixtures")]
            EntryAnswer::PeacekeeperGroup(_) | EntryAnswer::PeacekeeperName(_) => {
                (PublicStepV1::Name, false)
            }
        };
        return Some(PublicMenuV1 {
            player: choice.player,
            step,
            option_text: if viewer == choice.player && step == PublicStepV1::Name {
                choice
                    .options
                    .iter()
                    .filter_map(|option| match option {
                        #[cfg(feature = "popular-202612-fixtures")]
                        EntryAnswer::PeacekeeperGroup(id) => CARD_DEFS
                            .get(usize::from(*id))?
                            .object_name
                            .chars()
                            .next()
                            .map(|initial| initial.to_ascii_uppercase().to_string()),
                        #[cfg(feature = "popular-202612-fixtures")]
                        EntryAnswer::PeacekeeperName(id) => CARD_DEFS
                            .get(usize::from(*id))
                            .map(|def| def.object_name.to_owned()),
                        EntryAnswer::NeedleName(id) | EntryAnswer::RevokerName(id) => {
                            crate::card_def::CARD_DEFS
                                .get(usize::from(*id))
                                .map(|def| def.object_name.to_owned())
                        }
                        _ => None,
                    })
                    .collect()
            } else {
                Vec::new()
            },
            can_decline,
            candidates: Vec::new(),
            values: Default::default(),
            options: if choice.player == viewer {
                choice.options.clone()
            } else {
                Vec::new()
            },
        });
    }
    let (player, candidates, values) = match &checkpoint.choice {
        Choice::ReanimateMetamorphV1 { choice, .. } | Choice::VialMetamorphV1 { choice, .. } => {
            (choice.chooser(), &choice.candidates, &choice.values)
        }
        Choice::ShowAndTellV1 { choice, .. } if choice.physical.is_some() => {
            (choice.player, &choice.candidates, &choice.values)
        }
        _ => return None,
    };
    Some(PublicMenuV1 {
        player,
        step: PublicStepV1::Copy,
        option_text: Vec::new(),
        can_decline: true,
        options: Vec::new(),
        candidates: candidates.clone(),
        values: values.clone(),
    })
}

pub(crate) fn flat_requires_successor(state: &GameState) -> bool {
    flat_pending_requires_successor(state) || flat_history_requires_successor(state)
}

/// The pending part of [`flat_requires_successor`]: an entry checkpoint other
/// than Show and Tell's private hand stage.
pub(crate) fn flat_pending_requires_successor(state: &GameState) -> bool {
    use crate::linked_aura_operation_v1::GeneralChoiceV36;
    state.engine.linked_aura_operation_v1.pending_meddling_mage_v1.as_ref().is_some_and(
        |p| !matches!(&p.choice, GeneralChoiceV36::ShowAndTellV1 { choice, .. } if choice.physical.is_none()))
}

/// The history part of [`flat_requires_successor`].
pub(crate) fn flat_history_requires_successor(state: &GameState) -> bool {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::{self as mage, JournalV1};
    state.engine.event_history.of_kinds_v2(&[crate::event_history_v1::EventKindV1::MeddlingMageEntryV1])
        .any(|(_, event)| matches!(event, crate::event::CommittedEvent::MeddlingMageEntryV1 { journal }
            if match journal.as_ref() {
                JournalV1::MetamorphCopied { copy, .. } | JournalV1::ShowAndTellMetamorphChosen { copy } => mage::owns_definition(copy.copied.card_def),
                JournalV1::VialMetamorphChosen { .. } | JournalV1::NoncastCopyPrepared { .. } => false,
                _ => true,
            }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EntryAnswer {
    Color(crate::mana::ManaColor),
    ProtectionType(u8),
    NeedleName(u16),
    RevokerName(u16),
    CreatureType(u16),
    Discard(Option<AbilitySourceContractV4>),
    #[cfg(feature = "popular-202612-fixtures")]
    CreatureCopy(Option<ObjectLinkV4>),
    #[cfg(feature = "popular-202612-fixtures")]
    PeacekeeperGroup(u16),
    #[cfg(feature = "popular-202612-fixtures")]
    PeacekeeperName(u16),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requirement {
    pub(crate) physical: AbilitySourceContractV4,
    pub(crate) copied: AbilitySourceContractV4,
    pub(crate) player: PlayerId,
    pub(crate) options: Vec<EntryAnswer>,
}

fn unsupported_copy_face(
    def: &crate::card_def::CardDef,
    face_index: u8,
    face_name: &str,
) -> Option<&'static str> {
    if matches!(
        face_name,
        "Anointed Peacekeeper"
            | "Disruptor Flute"
            | "Heraldic Banner"
            | "Banner of Kinship"
            | "Phantasmal Image"
            | "Superior Spider-Man"
            | "Phyrexian Metamorph"
            | "Valgavoth's Lair"
            | "Alpine Moon"
            | "Echoing Deeps"
            | "Secluded Courtyard"
            | "Engineered Plague"
            | "Phyrexian Processor"
            | "Shared Triumph"
    ) {
        return Some("chosen copy requires an unsupported entry replacement");
    }
    if crate::eternal_cube_c2a_v1::as_enters_life_cost(face_name).is_some()
        || (face_index == 1 && crate::eternal_cards_v1::e3::has_land_back_face(def.name))
    {
        return Some("copy requires an entry life payment");
    }
    None
}

pub(crate) fn requirement(
    state: &GameState,
    player: PlayerId,
    copy: &crate::eternal_sideboard_s1b_v1::meddling_mage_entry::MetamorphCopyV1,
) -> Result<Option<Requirement>, String> {
    use crate::card_def::CARD_DEFS;
    let contract = copy.copied;
    let live = state.objects.get(contract.source);
    if live.v4.face_down_v1.is_some() {
        return Err("Eternal has no nameless face-up blueprint for a face-down copy".into());
    }
    let definition = &CARD_DEFS[usize::from(contract.card_def)];
    let face_index = copy.values.as_ref().map_or(0, |values| values.face_index);
    let name = if face_index != 0 {
        definition
            .transform_face
            .as_ref()
            .ok_or("copy lost its battlefield face")?
            .name
    } else {
        definition.object_name
    };
    if let Some(reason) = unsupported_copy_face(definition, face_index, name) {
        return Err(reason.into());
    }
    let options = match name {
        "Painter's Servant" => crate::eternal_legacy_e9a_v1::statics::COLORS
            .into_iter()
            .map(EntryAnswer::Color)
            .collect(),
        "Serra's Emissary" => (0..crate::eternal_e5a_v1::statics::PROTECTION_CHOICE_COUNT as u8)
            .map(EntryAnswer::ProtectionType)
            .collect(),
        "Pithing Needle" => crate::eternal_lurrus_v1::needle_name_options(state, player)
            .into_iter()
            .map(EntryAnswer::NeedleName)
            .collect(),
        "Phyrexian Revoker" => {
            crate::eternal_vintage_e7b_v1::statics::revoker_name_options(state, player)
                .into_iter()
                .map(EntryAnswer::RevokerName)
                .collect()
        }
        "Cavern of Souls" => crate::eternal_cards_v1::e3::cavern_type_options(state, player)
            .into_iter()
            .map(|ty| EntryAnswer::CreatureType(ty.stable_id()))
            .collect(),
        "Mox Diamond" => std::iter::once(EntryAnswer::Discard(None))
            .chain(
                crate::eternal_legacy_e7a_v1::hand_land_cards(state, player)
                    .into_iter()
                    .map(|land| {
                        EntryAnswer::Discard(Some(AbilitySourceContractV4::capture(state, land)))
                    }),
            )
            .collect(),
        _ => return Ok(None),
    };
    Ok(Some(Requirement {
        physical: copy.physical,
        copied: contract,
        player,
        options,
    }))
}

pub(crate) fn install_answer(state: &mut GameState, host: ObjectLinkV4, answer: EntryAnswer) {
    match answer {
        EntryAnswer::Color(color) => {
            state.objects.get_mut(host.object).v4.chosen_color = Some(color)
        }
        EntryAnswer::ProtectionType(index) => crate::eternal_e5a_v1::e5a_state(state)
            .emissary_types
            .push((host, index)),
        EntryAnswer::NeedleName(named) => crate::eternal_lurrus_v1::lurrus_state(state)
            .needle_names
            .push((host, named)),
        EntryAnswer::RevokerName(named) => crate::eternal_vintage_e7b_v1::e7b_state(state)
            .revoker_names
            .push((host, named)),
        EntryAnswer::CreatureType(id) => crate::eternal_cards_v1::e3::e3_mut(state)
            .cavern_types
            .push((
                host,
                Subtype::from_stable_id(id).expect("validated creature type"),
            )),
        EntryAnswer::Discard(_) => {}
        #[cfg(feature = "popular-202612-fixtures")]
        EntryAnswer::CreatureCopy(_)
        | EntryAnswer::PeacekeeperGroup(_)
        | EntryAnswer::PeacekeeperName(_) => {
            // Consumed only by the creature entry owner, never by Metamorph.
        }
    }
}

/// CR 701.28a: a single-faced physical card cannot transform in place,
/// including when its copied ability or the day/night designation directs it.
pub(crate) fn is_noncast_copy(state: &GameState, object: ObjectId) -> bool {
    if !cfg!(feature = "eternal-fixtures") || !crate::eternal_vintage_v1::active_copy(state, object)
    {
        return false;
    }
    let source = AbilitySourceContractV4::capture(state, object);
    noncast_entry(state, source, state.engine.event_history.len()).is_some()
}

/// CR 701.28a: a single-faced physical card copying a double-faced permanent
/// cannot transform in place (covers noncast Metamorph copies as well as cast
/// Metamorph, Phantasmal Image, and Superior Spider-Man copies).
pub(crate) fn cannot_transform_in_place(state: &GameState, object: ObjectId) -> bool {
    if is_noncast_copy(state, object) {
        return true;
    }
    if !cfg!(feature = "eternal-fixtures") {
        return false;
    }
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    if live.zone != crate::state::Zone::Battlefield {
        return false;
    }
    let link = ObjectLinkV4 {
        object,
        zone_change_count: live.zone_change_count,
    };
    crate::standard_cards_v1::archived_copy_printing(state, link, live.card_def).is_some_and(
        |physical| {
            physical != live.card_def
                && crate::card_def::CARD_DEFS[usize::from(physical)]
                    .transform_face
                    .is_none()
        },
    )
}

/// Reconstruct the zone and generation before history index `start`.
/// Draws, zone changes and validated casts each move the object once.
/// A pending cast has moved to the stack. Either rollback record covers
/// both moves of an aborted cast, from the zone it announced from to the
/// zone it restored: Harvester's from its checked announcement, the other
/// from the object's nearest earlier movement (`abort_origin_v1`; rulings
/// 1017-1028 on PR #1173), since a failed Madness cast restores to the
/// graveyard what its discard exiled. Phasing preserves the incarnation.
pub(crate) fn zone_and_zcc_from(
    state: &GameState,
    object: ObjectId,
    start: usize,
) -> Option<(crate::state::Zone, u32)> {
    let live = state.objects.try_get(object)?;
    let history = &state.engine.event_history;
    // The engine parks phased-out permanents in Command. Phasing creates
    // no zone change, so rewind from their battlefield incarnation.
    let mut zone =
        if live.zone == Zone::Command && crate::state::object_is_phased_out(state, object) {
            Zone::Battlefield
        } else {
            live.zone
        };
    let mut generation = live.zone_change_count;
    if pending_cast_of(state, object) {
        zone = live.v4.spell_cast_origin.as_ref()?.origin_zone;
        generation = generation.checked_sub(1)?;
    }
    // Each movement must end where the next one began, including the
    // transition into a cast that was later reversed. At the most recent
    // move the destination is the live zone, adjusted for a pending cast
    // and phasing above.
    for (offset, event) in history.get_range_v2(start..)?.iter().enumerate().rev() {
        let (from, destination, moves) = match event {
            CommittedEvent::CreateToken {
                object: created, ..
            } if *created == object => return None,
            CommittedEvent::ZoneChange {
                object: moved,
                from,
                to,
                ..
            } if *moved == object => (*from, *to, 1),
            CommittedEvent::Draw {
                object: Some(drawn),
                ..
            } if *drawn == object => (Zone::Library, Zone::Hand, 1),
            CommittedEvent::SpellCast { spell, .. } if *spell == object => {
                let cast = finalized_cast(state, start.checked_add(offset)?, live.owner)?;
                (cast.origin_zone, Zone::Stack, 1)
            }
            CommittedEvent::PaidCostCardCastAbortedV1 { restored }
            | CommittedEvent::HarvesterCastReversedV1 { restored, .. }
                if restored.object == object =>
            {
                if restored.expected_zone_change_count != generation
                    || !matches!(
                        zone,
                        Zone::Hand | Zone::Library | Zone::Graveyard | Zone::Exile
                    )
                {
                    return None;
                }
                // The matching Harvester announcement has no separate move.
                // The restored zone, validated above, may differ from the
                // origin: a failed Madness cast restores to the graveyard.
                let origin = if let CommittedEvent::HarvesterCastReversedV1 {
                    announcement, ..
                } = event
                {
                    let at = usize::try_from(*announcement).ok()?;
                    let CommittedEvent::HarvesterCastAnnouncedV1 { cast } = history.get(at)? else {
                        return None;
                    };
                    if at >= start.checked_add(offset)?
                        || cast.source != object
                        || cast.stack_generation.checked_add(1) != Some(generation)
                    {
                        return None;
                    }
                    cast.origin.origin_zone
                } else {
                    let origin = abort_origin_v1(state, object, start.checked_add(offset)?, zone)?;
                    // `engine::abort_cast` restores a cast to its origin,
                    // or a failed Madness cast from exile to the graveyard
                    // (the prestate of a Madness cast requires a madness
                    // cost); any other pair contradicts the nearest
                    // evidence (rulings 1039-1048 on PR #1173).
                    // The card in exile is its physical printing, whatever a
                    // later incarnation's copy layer shows today (rulings
                    // 1053-1062).
                    let madness = origin == Zone::Exile
                        && zone == Zone::Graveyard
                        && (if live.v4.is_token {
                            Some(live.card_def)
                        } else {
                            physical_printing_v1(state, object)
                        })
                        .and_then(|printing| crate::card_def::CARD_DEFS.get(usize::from(printing)))
                        .is_some_and(|def| def.madness_cost.is_some());
                    if origin != zone && !madness {
                        return None;
                    }
                    origin
                };
                (origin, restored.expected_zone, 2)
            }
            _ => continue,
        };
        if destination != zone {
            return None;
        }
        generation = generation.checked_sub(moves)?;
        zone = from;
    }
    Some((zone, generation))
}

/// The zone an aborted cast of `object` announced from, for the rollback
/// row at `at` that restored it to `restored` (rulings 1017-1028 on PR
/// #1173): the destination of the object's nearest earlier movement (a zone
/// change's destination, a draw's hand, or an earlier rollback's restored
/// zone), read backwards from the row and stopping there, so a newer
/// movement is never skipped for older evidence. A cast or a creation there
/// is no origin (None). With no earlier movement in the history the cast
/// left the zone it returned to. A failed Madness cast so reads the exile
/// its discard made, and an ordinary graveyard cast its graveyard; the
/// read is bounded by the distance back to that movement. The caller then
/// requires a pair the engine restores: the origin itself, or exile to the
/// graveyard for a card with a madness cost.
fn abort_origin_v1(
    state: &GameState,
    object: ObjectId,
    at: usize,
    restored: crate::state::Zone,
) -> Option<crate::state::Zone> {
    for event in state.engine.event_history[..at].iter().rev() {
        match event {
            CommittedEvent::ZoneChange {
                object: moved, to, ..
            } if *moved == object => return Some(*to),
            CommittedEvent::Draw {
                object: Some(drawn),
                ..
            } if *drawn == object => return Some(Zone::Hand),
            CommittedEvent::PaidCostCardCastAbortedV1 { restored: earlier }
            | CommittedEvent::HarvesterCastReversedV1 {
                restored: earlier, ..
            } if earlier.object == object => return Some(earlier.expected_zone),
            CommittedEvent::SpellCast { spell, .. } if *spell == object => return None,
            CommittedEvent::CreateToken {
                object: created, ..
            } if *created == object => return None,
            _ => {}
        }
    }
    Some(restored)
}

/// Whether retained copy evidence that rewinds `object`'s movement history
/// names it (rulings 1017-1028 on PR #1173): a Phyrexian Metamorph copy's
/// copied source (every producer), an entry, Absorbing Man or token copy's
/// donor, either permanent in a Saheeli application, or a Springheart
/// host. Bestow also rewinds prior targets of the very same cast, including
/// after a retarget. A landfall can still be waiting for its counter.
pub(crate) fn names_retained_copy_donor_v1(state: &GameState, object: ObjectId) -> bool {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    state
        .engine
        .event_history
        .of_kinds_v2(&[
            EventKindV1::CopyEntryProvenanceV1,
            EventKindV1::MeddlingMageEntryV1,
        ])
        .any(|(_, event)| match event {
            CommittedEvent::CopyEntryProvenanceV1 { journal } => match journal.as_ref() {
                ProvenanceV1::EntryCopyApplied { donor, .. }
                | ProvenanceV1::AbsorbingCopyApplied { donor, .. }
                | ProvenanceV1::TokenCopyCreated { donor, .. } => donor.object == object,
                ProvenanceV1::SaheeliApplied { host, model, .. } => {
                    host.object == object || model.object == object
                }
                ProvenanceV1::AbilityCountered {
                    kind: CounteredAbilityKindV1::SpringheartLandfall { producer },
                    ..
                } => producer
                    .attached_to
                    .is_some_and(|host| host.object == object),
                _ => false,
            },
            CommittedEvent::MeddlingMageEntryV1 { journal } => matches!(
                journal.as_ref(),
                JournalV1::MetamorphCopied { copy, .. } if copy.copied.source == object
            ),
            _ => false,
        })
        || springheart_needs_movement_v1(state, object)
}

fn springheart_needs_movement_v1(state: &GameState, object: ObjectId) -> bool {
    use crate::cast_identity_v1::PublicIdentityV1;
    use crate::eternal_cards_v1::EternalOpV1;
    use crate::eternal_cube_c8b_v1::{C8bOpV1, SPRINGHEART_NANTUKO};
    use crate::standard_cards_v1::StandardOpV1;
    use std::collections::BTreeSet;

    let Some(card_def) = card_id_by_name(SPRINGHEART_NANTUKO) else {
        return false;
    };
    let history = &state.engine.event_history;
    let mut producers = BTreeSet::new();
    for item in &state.stack {
        if !matches!(
            item.inline_effect.as_ref(),
            Some(EffectOp::StandardV1(StandardOpV1::EternalV1(
                EternalOpV1::C8bV1(C8bOpV1::SpringheartLandfallV1)
            )))
        ) {
            continue;
        }
        let Some(producer) = item.v4.ability_source_contract else {
            continue;
        };
        if let Some(host) = producer.attached_to {
            if host.object == object {
                return true;
            }
            producers.insert((producer.source, producer.zone_change_count));
        }
    }

    // A target row alone says nothing about which spell chose it.
    let targeted: BTreeSet<_> = history
        .of_kinds_v2(&[EventKindV1::Targeted])
        .filter_map(|(_, event)| match event {
            CommittedEvent::Targeted {
                target,
                targeting_stack_item,
                ..
            } if *target == object => Some(*targeting_stack_item),
            _ => None,
        })
        .collect();
    if targeted.is_empty() {
        return false;
    }
    for (_, event) in history.of_kinds_v2(&[EventKindV1::CopyEntryProvenanceV1]) {
        let CommittedEvent::CopyEntryProvenanceV1 { journal } = event else {
            continue;
        };
        match journal.as_ref() {
            ProvenanceV1::TokenCopyCreated { producer, .. }
            | ProvenanceV1::AbilityCountered {
                kind: CounteredAbilityKindV1::SpringheartLandfall { producer },
                ..
            } if producer.card_def == card_def && producer.attached_to.is_some() => {
                producers.insert((producer.source, producer.zone_change_count));
            }
            _ => {}
        }
    }
    history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .any(|(_, event)| {
            let CommittedEvent::PublishedCastIdentityV1 { receipt } = event else {
                return false;
            };
            if receipt.public_identity != (PublicIdentityV1::Known { card_def })
                || !targeted.contains(&receipt.stack_item_id)
            {
                return false;
            }
            // The reference may already be retained, or the very same spell or
            // attached permanent can still supply a later landfall.
            state.stack.iter().any(|item| {
                item.kind == StackItemKind::Spell
                    && item.source == receipt.spell
                    && item.v4.stack_item_id == receipt.stack_item_id
            }) || receipt
                .stack_zone_change_count
                .checked_add(1)
                .is_some_and(|generation| {
                    producers.contains(&(receipt.spell, generation))
                        || state.objects.try_get(receipt.spell).is_some_and(|live| {
                            live.zone_change_count == generation && live.v4.attached_to.is_some()
                        })
                })
        })
}

fn zone_and_zcc_at(
    state: &GameState,
    object: ObjectId,
    at: usize,
) -> Option<(crate::state::Zone, u32)> {
    zone_and_zcc_from(state, object, at.checked_add(1)?)
}

fn zone_and_zcc_before(
    state: &GameState,
    object: ObjectId,
    at: usize,
) -> Option<(crate::state::Zone, u32)> {
    zone_and_zcc_from(state, object, at)
}

fn object_was_named_on_battlefield_at(
    state: &GameState,
    object: ObjectId,
    name: &str,
    at: usize,
) -> bool {
    let Some(target_id) = card_id_by_name(name) else {
        return false;
    };
    let Some((crate::state::Zone::Battlefield, zcc_at)) = zone_and_zcc_at(state, object, at) else {
        return false;
    };
    incarnation_had_card_def_v1(state, object, zcc_at, target_id)
}

fn any_permanent_named_on_battlefield_at(
    state: &GameState,
    name: &str,
    exclude: Option<ObjectId>,
    at: usize,
) -> bool {
    let Some(target_id) = card_id_by_name(name) else {
        return false;
    };
    state.objects.iter().any(|(id, _)| {
        if Some(id) == exclude {
            return false;
        }
        let Some((crate::state::Zone::Battlefield, zcc_at)) = zone_and_zcc_at(state, id, at) else {
            return false;
        };
        incarnation_had_card_def_v1(state, id, zcc_at, target_id)
    })
}

fn has_cleanup_boundary_after(state: &GameState, entry: usize) -> bool {
    // An effect can take the turn straight from a main phase through
    // expiration to cleanup priority, skipping the entire end step.
    state.engine.event_history[entry + 1..]
        .iter()
        .any(|ev| matches!(ev, CommittedEvent::BeginningEndStep { .. }) || saheeli_expired_v1(ev))
}

/// Ordinary cleanup and an effect ending the turn can both open priority
/// after Saheeli's copy expires. A discard answer alone leaves expiration
/// pending on both paths.
fn saheeli_expired_v1(row: &CommittedEvent) -> bool {
    matches!(row, CommittedEvent::UpkeepBegan { .. })
        || matches!(row, CommittedEvent::OrdinaryCleanupStageV1 { stage }
            if stage.opens_priority())
        || matches!(row, CommittedEvent::TimeStopJournalV1 { journal }
            if journal.expires_effects())
}

// During cleanup priority the preceding expiration only covers earlier
// effects. A fresh activation must survive until cleanup repeats.
// A stopped drive can have expired the effect before updating the phase.
fn temporary_copy_may_have_expired_v1(state: &GameState, at: usize) -> bool {
    use crate::engine::{ordinary_cleanup_v1, time_stop_v1};
    let history = &state.engine.event_history;
    (at < history.len() && history[at + 1..].iter().any(saheeli_expired_v1))
        || state.step == crate::state::Step::Untap
        || (state.step == crate::state::Step::Cleanup
            && ((!ordinary_cleanup_v1::awaiting_expiration(state)
                && !ordinary_cleanup_v1::at_priority(state)
                && !time_stop_v1::awaiting_expiration(state)
                && !time_stop_v1::at_priority(state))
                || state.engine.halted.is_some()
                || crate::step_bound_v1::work_exceeded_v1(state)))
}

fn has_upkeep_between(state: &GameState, start: usize, end: usize) -> bool {
    start < end
        && state.engine.event_history[start..end]
            .iter()
            .any(|ev| matches!(ev, event::CommittedEvent::UpkeepBegan { .. }))
}

fn has_player_upkeep_between(
    state: &GameState,
    player: PlayerId,
    start: usize,
    end: usize,
) -> bool {
    start < end
        && state.engine.event_history[start..end].iter().any(
            |ev| matches!(ev, event::CommittedEvent::UpkeepBegan { player: p } if *p == player),
        )
}

/// C8c expires at untap. A land choice can expose that state before
/// UpkeepBegan is committed. Only the full history reaches the current
/// step. Earlier captures still use the recorded upkeeps alone.
fn absorbing_expired_before_v1(
    state: &GameState,
    until_turn_of: PlayerId,
    start: usize,
    before: usize,
) -> bool {
    has_player_upkeep_between(state, until_turn_of, start, before)
        || (before == state.engine.event_history.len()
            && state.step == crate::state::Step::Untap
            && state.active_player == until_turn_of)
}

/// Reconstructs the donor's exact `face_index` as of `entry` by inverting each
/// committed in-place `Transformed` event for the same battlefield incarnation
/// after `entry` (CR 707.2, 712.8).
fn reconstruct_face_at_entry(
    state: &GameState,
    donor: ObjectId,
    current_face: u8,
    entry: usize,
) -> Option<u8> {
    if current_face > 1 {
        return None;
    }
    let mut face = current_face;
    for ev in state.engine.event_history[entry + 1..].iter().rev() {
        if let event::CommittedEvent::Transformed { object, face_index } = ev {
            if *object == donor {
                if *face_index != face || *face_index > 1 {
                    return None;
                }
                face = 1 - face;
            }
        }
    }
    Some(face)
}

fn face_after_transforms_between(
    state: &GameState,
    donor: ObjectId,
    start_face: u8,
    start_exclusive: usize,
    end_exclusive: usize,
) -> Option<u8> {
    if start_face > 1 || start_exclusive > end_exclusive {
        return None;
    }
    let mut face = start_face;
    for ev in &state.engine.event_history[start_exclusive..end_exclusive] {
        if let event::CommittedEvent::Transformed { object, face_index } = ev {
            if *object == donor {
                if *face_index > 1 || *face_index == face {
                    return None;
                }
                face = *face_index;
            }
        }
    }
    Some(face)
}

/// Whether a live object that is neither a stack row nor a resolving item
/// claims `stack_item`: an activation being announced (or the announcement a
/// special action left, `spellbench_neutral_v1.pending_activation`), or a
/// spell whose copy choice suspended its resolution. Such a claim is never
/// a resolved ability's or a published one's (review of PR #1173, findings
/// 2 at 6a3156f91 and 8e79bfd27).
fn claimed_off_the_stack(state: &GameState, stack_item: crate::ids::StackItemId) -> bool {
    let engine = &state.engine;
    engine
        .spellbench_neutral_v1
        .pending_activation
        .as_ref()
        .is_some_and(|row| row.v4.stack_item_id == stack_item)
        || engine
            .pending_spell_copy
            .as_ref()
            .is_some_and(|copy| copy.resolving_stack_item == stack_item)
}

/// `stack_item` is an identity the allocator issued that no live object
/// holds (review of PR #1173, finding 2): no stack row, no activation being
/// announced (or the announcement a special action left), no spell whose
/// resolution a copy choice suspended, and no resolving item, unless that
/// item is an ability of the record's own `producer` (its record may be
/// written while it resolves).
fn stack_item_in_bounds(
    state: &GameState,
    stack_item: crate::ids::StackItemId,
    producer: Option<ObjectId>,
) -> bool {
    let engine = &state.engine;
    stack_item.0 > 0
        && stack_item.0 <= engine.next_stack_item_id
        && !state
            .stack
            .iter()
            .any(|row| row.v4.stack_item_id == stack_item)
        && !claimed_off_the_stack(state, stack_item)
        && engine.pending_effect.as_ref().is_none_or(|pending| {
            let row = &pending.resolving_item;
            row.v4.stack_item_id != stack_item
                || (producer == Some(row.source)
                    && matches!(
                        row.kind,
                        StackItemKind::ActivatedAbility | StackItemKind::TriggeredAbility
                    ))
        })
}

fn event_uses_stack_item(
    ev: &event::CommittedEvent,
    stack_item: crate::ids::StackItemId,
    allow_targeted: bool,
) -> bool {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1 as MageJournal;
    match ev {
        event::CommittedEvent::PublishedCastIdentityV1 { receipt } => {
            receipt.stack_item_id == stack_item
        }
        event::CommittedEvent::Targeted {
            targeting_stack_item,
            ..
        }
        | event::CommittedEvent::CrimeCommitted {
            targeting_stack_item,
            ..
        } => !allow_targeted && *targeting_stack_item == stack_item,
        event::CommittedEvent::CastLifeXPaidV1 {
            stack_item: item, ..
        }
        | event::CommittedEvent::MartyrRevealPaidV1 { item, .. } => *item == stack_item,
        event::CommittedEvent::SpellCopyCostPaidV1 { parent, .. } => *parent == stack_item,
        event::CommittedEvent::StormCopiesCreatedV1 {
            trigger, copies, ..
        } => *trigger == stack_item || copies.contains(&stack_item),
        event::CommittedEvent::StormTriggerPlacedV1 { trigger, .. } => *trigger == stack_item,
        event::CommittedEvent::StormCopyTargetsFinalizedV1 { copy } => *copy == stack_item,
        event::CommittedEvent::MiracleDrawSuspendedV1 { stack_item_id, .. }
        | event::CommittedEvent::MiracleDrawResumedV1 { stack_item_id, .. }
        | event::CommittedEvent::ResolutionDiscardWaitsV1 { stack_item_id, .. }
        | event::CommittedEvent::ResolutionDrawChoiceOfferedV1 { stack_item_id, .. }
        | event::CommittedEvent::ResolutionDrawChoiceAnsweredV1 { stack_item_id, .. }
        | event::CommittedEvent::NivMizzetVisionaryDrawEndedV1 { stack_item_id, .. }
        | event::CommittedEvent::CopiedTokenSacrificeFinishedV1 { stack_item_id, .. } => {
            *stack_item_id == stack_item
        }
        event::CommittedEvent::CopiedTokenSacrificePublishedV1 { item, .. } => {
            item.v4.stack_item_id == stack_item
        }
        // Records that name a stack object by its own identity (review of
        // PR #1173, finding 2): a spell copy's creation and cessation, a
        // Prepare copy's cessation, a physical spell's resolution-time cost
        // offer, a cast's chosen route, a virtual extra-turn copy, and the
        // resolution or activation records of other cards' spells and
        // abilities. None is written for an ability this module records
        // (Saheeli's -2, Absorbing Man's trigger, a token-copy trigger, a
        // land animation, a countered Springheart Nantuko landfall or a copy
        // producer's publication), so a match is another object's identity.
        // References are not matched: a copy's recorded parent
        // (`SpellCopyCreatedV1::origin`) names a stack object it does not own.
        event::CommittedEvent::SpellCopyCreatedV1 { stack_item_id, .. }
        | event::CommittedEvent::SpellCopyCeasedV1 { stack_item_id, .. }
        | event::CommittedEvent::PrepareCopyCeasedV1 { stack_item_id }
        | event::CommittedEvent::SphinxLoreCastSelectedV1 { stack_item_id, .. }
        | event::CommittedEvent::OmniscienceCastSelectedV1 { stack_item_id, .. }
        | event::CommittedEvent::ExtraTurnVirtualCeasedV1 { stack_item_id, .. }
        | event::CommittedEvent::SourcePowerActivationFinishedV1 { stack_item_id }
        | event::CommittedEvent::AuthorityEntryCompletedV1 { stack_item_id, .. }
        | event::CommittedEvent::AuthorityEntryOperationV1 { stack_item_id, .. }
        | event::CommittedEvent::WildwoodTriggerResolvingV1 { stack_item_id }
        | event::CommittedEvent::WildwoodTriggerOperationV1 { stack_item_id, .. }
        | event::CommittedEvent::WildwoodTriggerClosedV1 { stack_item_id, .. }
        | event::CommittedEvent::CerberusOperationV1 { stack_item_id, .. }
        | event::CommittedEvent::CerberusCompletedV1 { stack_item_id, .. }
        | event::CommittedEvent::LibrarianActivationFinishedV1 { stack_item_id, .. }
        | event::CommittedEvent::BanishingFinishedV1 { stack_item_id }
        | event::CommittedEvent::NivMizzetVisionaryTriggerStackedV1 { stack_item_id, .. }
        | event::CommittedEvent::GreatwurmFinishedV1 { stack_item_id }
        | event::CommittedEvent::FiendArtisanSearchStartedV1 { stack_item_id, .. }
        | event::CommittedEvent::FiendArtisanSearchFinishedV1 { stack_item_id }
        | event::CommittedEvent::GenesisWaveFinishedV1 { stack_item_id, .. } => {
            *stack_item_id == stack_item
        }
        // An archived resolution-time cost offer keeps its spell's identity
        // twice, in the record and in the row it kept; the engine reads
        // either (`native_optional_cost_offers_v1`), so both are owners
        // (review of PR #1173 at 8e79bfd27, finding 3).
        event::CommittedEvent::SpellResolutionOptionalCostOfferedV1 {
            stack_item_id,
            item,
        } => *stack_item_id == stack_item || item.v4.stack_item_id == stack_item,
        event::CommittedEvent::PrivateKeepOneLibraryConsumedV1 {
            resolving_stack_item,
            ..
        }
        | event::CommittedEvent::PrivateKeepOneRaidSkippedV1 {
            resolving_stack_item,
            ..
        }
        | event::CommittedEvent::ExilePlaySelectionCapturedV1 {
            resolving_stack_item,
            ..
        }
        | event::CommittedEvent::ExilePlaySelectionConsumedV1 {
            resolving_stack_item,
            ..
        }
        | event::CommittedEvent::StrongboxRaidSkippedV1 {
            resolving_stack_item,
            ..
        } => *resolving_stack_item == stack_item,
        event::CommittedEvent::MeddlingMageEntryV1 { journal } => match journal.as_ref() {
            MageJournal::VialPaid { item, .. } => *item == stack_item,
            MageJournal::NoncastCopyPrepared { copy }
            | MageJournal::ShowAndTellMetamorphChosen { copy }
            | MageJournal::MetamorphCopied { copy, .. } => copy.stack_item == stack_item,
            _ => false,
        },
        event::CommittedEvent::CopyProducerAbilityPublishedV1 { publication } => {
            publication.item == stack_item
        }
        event::CommittedEvent::CopyEntryProvenanceV1 { journal } => match journal.as_ref() {
            ProvenanceV1::LandAnimated {
                stack_item: item, ..
            }
            | ProvenanceV1::SaheeliApplied {
                stack_item: item, ..
            }
            | ProvenanceV1::AbsorbingCopyApplied {
                stack_item: item, ..
            }
            | ProvenanceV1::TokenCopyCreated {
                stack_item: item, ..
            }
            | ProvenanceV1::CopyDiscardPaid {
                stack_item: item, ..
            }
            | ProvenanceV1::AbilityCountered {
                stack_item: item, ..
            } => *item == stack_item,
            ProvenanceV1::EntryCopyApplied { .. } => false,
        },
        _ => false,
    }
}

fn stack_item_collides_in_history(
    state: &GameState,
    stack_item: crate::ids::StackItemId,
    exclude_at: usize,
    allow_targeted: bool,
) -> bool {
    state
        .engine
        .event_history
        .iter()
        .enumerate()
        .any(|(i, ev)| i != exclude_at && event_uses_stack_item(ev, stack_item, allow_targeted))
}

fn turn_window_containing(state: &GameState, at: usize) -> (usize, usize) {
    let history = &state.engine.event_history;
    let start = history[..at]
        .iter()
        .rposition(|ev| matches!(ev, event::CommittedEvent::UpkeepBegan { .. }))
        .map_or(0, |idx| idx + 1);
    let end = history[at + 1..]
        .iter()
        .position(|ev| matches!(ev, event::CommittedEvent::UpkeepBegan { .. }))
        .map_or(history.len(), |offset| at + 1 + offset);
    (start, end)
}

/// Whether the incarnation `generation` of `object` possibly had
/// `card_def` (rulings 1053-1062 on PR #1173): while that incarnation is the
/// live one, its live definition; after a generation change, for a nontoken
/// card, its physical printing (`physical_printing_v1`, which no copy layer
/// of the later incarnation changes) and never today's definition, which a
/// later incarnation's copy layer can borrow; and for any incarnation a
/// definition a copy effect recorded for it
/// (`standard_cards_v1::had_card_def`).
pub(crate) fn incarnation_had_card_def_v1(
    state: &GameState,
    object: ObjectId,
    generation: u32,
    card_def: u16,
) -> bool {
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    let own = if live.zone_change_count == generation || live.v4.is_token {
        live.card_def == card_def
    } else {
        physical_printing_v1(state, object) == Some(card_def)
    };
    own || crate::standard_cards_v1::had_card_def(state, object, generation, card_def)
}

fn link_could_have_card_def(state: &GameState, link: ObjectLinkV4, card_def: u16) -> bool {
    incarnation_had_card_def_v1(state, link.object, link.zone_change_count, card_def)
}

/// The checks of an Absorbing Man copy record at `at` that read the record
/// and its own history only, never another copy's provenance (round 7 of
/// PR #1173, the lead's corrections of 20:58Z): its identity in bounds and
/// unshared, a known copied definition on a face it has, its host an
/// Absorbing Man that had the copied definition, host
/// and donor on the battlefield there, its targets ending on the donor
/// within the turn, and, while the host is unchanged and unexpired, the
/// live copy. `validate_absorbing_provenance` adds the donor's binding.
#[allow(clippy::too_many_arguments)]
fn absorbing_application_direct_v1(
    state: &GameState,
    at: usize,
    host: ObjectLinkV4,
    donor: ObjectLinkV4,
    until_turn_of: PlayerId,
    card_def: u16,
    face_index: u8,
    stack_item: crate::ids::StackItemId,
) -> bool {
    // The source can itself be a legal artifact target. Both links must
    // still match the battlefield incarnation, and a self-copy reads its
    // donor's earlier form strictly before this application.
    if !crate::card_def::CARD_DEFS
        .get(usize::from(card_def))
        .is_some_and(|copied| {
            face_index == 0 || (face_index == 1 && copied.transform_face.is_some())
        })
        || !stack_item_in_bounds(state, stack_item, Some(host.object))
        || stack_item_collides_in_history(state, stack_item, at, true)
        || !link_had_name(state, host, crate::eternal_cube_c8c_v1::ABSORBING_MAN)
        || zone_and_zcc_at(state, host.object, at)
            != Some((crate::state::Zone::Battlefield, host.zone_change_count))
        || zone_and_zcc_at(state, donor.object, at)
            != Some((crate::state::Zone::Battlefield, donor.zone_change_count))
        || !crate::standard_cards_v1::had_card_def(
            state,
            host.object,
            host.zone_change_count,
            card_def,
        )
    {
        return false;
    }
    let history = &state.engine.event_history;
    // No `Targeted` event for `stack_item` may appear after `at`, nor with a
    // mismatched controller anywhere before `at`.
    if history[at + 1..].iter().any(|ev| {
        matches!(
            ev,
            event::CommittedEvent::Targeted {
                targeting_stack_item,
                ..
            } if *targeting_stack_item == stack_item
        )
    }) || history[..at].iter().any(|ev| {
        matches!(
            ev,
            event::CommittedEvent::Targeted {
                targeting_stack_item,
                targeting_controller,
                ..
            } if *targeting_stack_item == stack_item && *targeting_controller != until_turn_of
        )
    }) {
        return false;
    }
    let targets: Vec<(usize, ObjectId, u32)> = history[..at]
        .iter()
        .enumerate()
        .filter_map(|(t_at, ev)| match ev {
            event::CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item,
                targeting_controller,
            } if *targeting_stack_item == stack_item && *targeting_controller == until_turn_of => {
                Some((t_at, *target, *target_zone_change_count))
            }
            _ => None,
        })
        .collect();
    let (Some(&(first_target_at, _, _)), Some(&(_, last_target, last_zcc))) =
        (targets.first(), targets.last())
    else {
        return false;
    };
    if last_target != donor.object
        || last_zcc != donor.zone_change_count
        || has_upkeep_between(state, first_target_at + 1, at)
        || zone_and_zcc_at(state, host.object, first_target_at)
            != Some((crate::state::Zone::Battlefield, host.zone_change_count))
    {
        return false;
    }
    let Some(live) = state.objects.try_get(host.object) else {
        return false;
    };
    let host_still_same = live.zone == crate::state::Zone::Battlefield
        && live.zone_change_count == host.zone_change_count;
    if host_still_same
        && !absorbing_expired_before_v1(state, until_turn_of, at + 1, history.len())
        && !crate::eternal_cube_c8c_v1::active_copy(state, host.object)
    {
        return false;
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn validate_absorbing_provenance(
    state: &GameState,
    at: usize,
    host: ObjectLinkV4,
    donor: ObjectLinkV4,
    until_turn_of: PlayerId,
    card_def: u16,
    face_index: u8,
    added_artifact: bool,
    stack_item: crate::ids::StackItemId,
    depth: u8,
) -> bool {
    if depth > 8
        || !absorbing_application_direct_v1(
            state,
            at,
            host,
            donor,
            until_turn_of,
            card_def,
            face_index,
            stack_item,
        )
    {
        return false;
    }
    // The trigger is placed in time by its `Targeted` records and this
    // record, never by its `StackItemId` number: a B21 rebuild renumbers
    // stack identities consistently but may reverse their order (#1151).
    // Casts published before its first target or after it resolved are
    // ordered by their history positions alone, and none shares its
    // identity (`stack_item_collides_in_history`).
    if !donor_def_and_face_match(state, donor, at, card_def, face_index, None, depth + 1) {
        return false;
    }
    authenticated_mods_for_link(state, donor, at, depth + 1).is_some_and(|donor_mods| {
        // The receiver records only the copied Artifact exception. Being
        // an artifact by printing or through Lattice made the target legal
        // but does not supply this bit.
        captured_mods_match_v1(
            state,
            donor,
            at,
            (card_def, face_index, false),
            &donor_mods,
            |visible| visible.added_artifact == added_artifact,
        )
    })
}

/// Entry already proved the receiver's capture. A later application or
/// expiry can change all of the donor's modifiers without changing its
/// printing. Check the new form against its own evidence.
fn absorbing_change_after_entry_v1(
    state: &GameState,
    link: ObjectLinkV4,
    entry: usize,
    visible: &CopiableValuesV1,
) -> bool {
    let history = &state.engine.event_history;
    for (at, row) in history.iter().enumerate().rev() {
        let CommittedEvent::CopyEntryProvenanceV1 { journal } = row else {
            continue;
        };
        let ProvenanceV1::AbsorbingCopyApplied {
            host,
            donor,
            until_turn_of,
            card_def,
            face_index,
            added_artifact,
            stack_item,
        } = journal.as_ref()
        else {
            continue;
        };
        if *host != link {
            continue;
        }
        let expired = absorbing_expired_before_v1(state, *until_turn_of, at + 1, history.len());
        // Entry checked the original application. A newer receipt must
        // establish its own controller and donor even after expiry.
        let authenticated = || {
            validate_absorbing_provenance(
                state,
                at,
                link,
                *donor,
                *until_turn_of,
                *card_def,
                *face_index,
                *added_artifact,
                *stack_item,
                0,
            )
        };
        if let Some(live) = state.eternal_v1.as_ref().and_then(|eternal| {
            eternal
                .c8c
                .absorbing_copies
                .iter()
                .find(|copy| copy.host == link)
        }) {
            return at > entry
                && !expired
                && live.until_turn_of == *until_turn_of
                && live.added_artifact == *added_artifact
                && visible.card_def == *card_def
                && face_after_transforms_between(
                    state,
                    link.object,
                    *face_index,
                    at + 1,
                    history.len(),
                ) == Some(visible.face_index)
                && authenticated();
        }
        return expired
            && has_unexpired_absorbing_before(state, link, entry)
            && (at <= entry || authenticated())
            && authenticated_mods_for_link(state, link, history.len(), 0).as_ref()
                == Some(&visible.mods);
    }
    false
}

fn has_unexpired_absorbing_before(state: &GameState, link: ObjectLinkV4, before: usize) -> bool {
    state.engine.event_history[..before]
        .iter()
        .enumerate()
        .rev()
        .any(|(i, ev)| {
            let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
                return false;
            };
            let ProvenanceV1::AbsorbingCopyApplied {
                host,
                until_turn_of,
                ..
            } = journal.as_ref()
            else {
                return false;
            };
            *host == link && !absorbing_expired_before_v1(state, *until_turn_of, i + 1, before)
        })
}

/// Payment may be inspected after the host has left. Require a copy that
/// was still active at payment and validate its original target and form.
pub(crate) fn absorbing_form_at_payment(
    state: &GameState,
    host: ObjectLinkV4,
    before: usize,
    card_def: u16,
) -> bool {
    before <= state.engine.event_history.len()
        && has_unexpired_absorbing_before(state, host, before)
        && donor_def_and_face_match(state, host, before, card_def, 0, None, 0)
}

/// A token can have a printed card's definition. Its creation still
/// identifies the object, including after a copy effect or departure.
fn has_token_origin_v1(state: &GameState, object: ObjectId) -> bool {
    state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::CreateToken, EventKindV1::CopyEntryProvenanceV1])
        .any(|(_, row)| match row {
            CommittedEvent::CreateToken {
                object: created, ..
            } => *created == object,
            CommittedEvent::CopyEntryProvenanceV1 { journal } => matches!(
                journal.as_ref(),
                ProvenanceV1::TokenCopyCreated { token, .. } if token.object == object
            ),
            _ => false,
        })
}

/// These two transfers need not target the permanent or leave a
/// control record in a game without graveyard order.
fn untracked_transfer_possible_v1(state: &GameState, host: ObjectLinkV4) -> bool {
    !crate::graveyard_order_v1::enabled(state)
        && ["Coveted Jewel", "Wishclaw Talisman"]
            .iter()
            .any(|name| link_had_name(state, host, name))
}

fn curie_payment_at_v1(
    state: &GameState,
    host: ObjectLinkV4,
    i: usize,
    row: &CommittedEvent,
) -> Option<ObjectLinkV4> {
    let CommittedEvent::ZoneChange {
        object,
        from: Zone::Battlefield,
        to: Zone::Exile,
        controller_before,
        ..
    } = row
    else {
        return None;
    };
    let card = state.objects.try_get(*object)?;
    if *object == host.object || card.v4.is_token {
        return None;
    }
    let Some((Zone::Exile, generation)) = zone_and_zcc_at(state, *object, i) else {
        return None;
    };
    if card.zone == Zone::Exile
        && card.zone_change_count == generation
        && card.v4.exiled_by.is_some()
    {
        return None;
    }
    if zone_and_zcc_before(state, host.object, i)
        != Some((Zone::Battlefield, host.zone_change_count))
    {
        return None;
    }
    // Curie's controller exiles a permanent they control.
    let untracked = untracked_transfer_possible_v1(state, host);
    let payer = controller_at_history_v1(state, host, i);
    if !untracked && payer.is_some_and(|seat| seat != *controller_before) {
        return None;
    }
    Some(ObjectLinkV4 {
        object: *object,
        zone_change_count: generation.checked_sub(1)?,
    })
}

/// Curie can copy the creature exiled for its activation even if another
/// copy ends in response. The host records its definitions by incarnation.
/// The payment is a plain move to exile, unlike an Aegis-linked card.
/// There is no lasting link from the move to the activation, so require
/// the opportunity before capture and the permanent record while it lasts.
fn curie_definition_at_v1(
    state: &GameState,
    host: ObjectLinkV4,
    original: u16,
    copied: u16,
    face: u8,
    at: usize,
) -> bool {
    let Some(curie) = card_id_by_name("Curie, Emergent Intelligence") else {
        return false;
    };
    if ![curie, original, copied].into_iter().all(|id| {
        crate::standard_cards_v1::had_card_def(state, host.object, host.zone_change_count, id)
    }) || !CARD_DEFS
        .get(usize::from(copied))
        .is_some_and(crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def)
        || (crate::state::battlefield_incarnation_holds(state, host)
            && !crate::eternal_legacy_e7a_v1::active_copy(state, host.object))
    {
        return false;
    }
    let history = &state.engine.event_history;
    history
        .of_kinds_v2(&[EventKindV1::ZoneChange])
        .take_while(|(i, _)| *i < at)
        .any(|(i, row)| {
            curie_payment_at_v1(state, host, i, row).is_some_and(|model| {
                incarnation_had_card_def_v1(state, model.object, model.zone_change_count, copied)
            }) && (face == 0
                || face_after_transforms_between(state, host.object, 0, i + 1, at) == Some(face))
        })
}

// A renewal over Saheeli places Stage above her temporary copy. Once
// Saheeli has been used again, the current order says nothing about the
// earlier capture.
fn stage_position_possible_v1(state: &GameState, host: ObjectLinkV4, at: usize) -> bool {
    if !crate::eternal_cube_c8b_v1::has_saheeli_copy_link(state, host) {
        return true;
    }
    for (i, row) in state.engine.event_history.iter().enumerate().rev() {
        if saheeli_expired_v1(row) {
            break;
        }
        if matches!(row, CommittedEvent::CopyEntryProvenanceV1 { journal }
            if matches!(journal.as_ref(), ProvenanceV1::SaheeliApplied { host: applied, .. }
                if *applied == host))
        {
            if i >= at {
                return true;
            }
            let lower = crate::standard_cards_v1::aegis_copies_beneath_saheeli(state, host);
            let total = crate::standard_cards_v1::temporary_copy_count(state, host);
            return state.eternal_v1.as_ref().is_some_and(|et| {
                et.e7a.copies.iter().any(|record| {
                    record.host == host
                        && record.temporaries_beneath_v1 > lower
                        && record.temporaries_beneath_v1 <= total
                })
            });
        }
    }
    true
}

fn stage_payment_at_v1(
    state: &GameState,
    host: ObjectLinkV4,
    i: usize,
    row: &CommittedEvent,
) -> Option<ObjectLinkV4> {
    let history = &state.engine.event_history;
    let CommittedEvent::Targeted {
        target,
        target_zone_change_count,
        targeting_stack_item,
        targeting_controller,
    } = row
    else {
        return None;
    };
    // The last cost after mana is tapping this Stage. The activation
    // publishes the land target immediately after the tap.
    if !matches!(i.checked_sub(1).and_then(|tap| history.get(tap)),
            Some(CommittedEvent::Tap { object }) if *object == host.object)
        || zone_and_zcc_before(state, *target, i)
            != Some((Zone::Battlefield, *target_zone_change_count))
        || zone_and_zcc_before(state, host.object, i)
            != Some((Zone::Battlefield, host.zone_change_count))
        || !unclaimed_ability_target_v1(state, *targeting_stack_item)
        || (!untracked_transfer_possible_v1(state, host)
            && controller_at_history_v1(state, host, i)
                .is_some_and(|controller| controller != *targeting_controller))
    {
        return None;
    }
    Some(ObjectLinkV4 {
        object: *target,
        zone_change_count: *target_zone_change_count,
    })
}

/// Stage records each host incarnation, including after it leaves. The
/// activation has no dedicated receipt. Look for a possible land target
/// after the installed form and before the receiver took its snapshot.
/// Return the earliest possible start of the copied form so that an
/// activation it supplies cannot use a model that was already gone.
fn stage_definition_start_v1(
    state: &GameState,
    host: ObjectLinkV4,
    original: u16,
    copied: u16,
    face: u8,
    since: usize,
    at: usize,
) -> Option<usize> {
    if !state
        .eternal_v1
        .as_ref()
        .is_some_and(|et| et.e7a.stage_hosts.contains(&host))
        || !definition_is_land_v1(copied, None)
    {
        return None;
    }
    let stage = card_id_by_name("Thespian's Stage")?;
    if ![stage, original, copied].into_iter().all(|id| {
        crate::standard_cards_v1::had_card_def(state, host.object, host.zone_change_count, id)
    }) {
        return None;
    }
    // Only a subsequent Woodland expiration can remove the permanent
    // record without ending the host incarnation.
    if crate::state::battlefield_incarnation_holds(state, host)
        && !crate::eternal_legacy_e7a_v1::active_copy(state, host.object)
        && !link_had_name(state, host, "Shifting Woodland")
    {
        return None;
    }
    let land = CARD_DEFS.get(usize::from(copied))?;
    let mut start = None;
    let history = &state.engine.event_history;
    let mut since_expiration = true;
    for i in (since..at).rev() {
        let row = &history[i];
        if saheeli_expired_v1(row) {
            since_expiration = false;
        }
        // An older Stage activation cannot hide an active Saheeli
        // grant. Modifier comparisons can start at the very first row.
        if since_expiration
            && matches!(row, CommittedEvent::CopyEntryProvenanceV1 { journal }
            if matches!(journal.as_ref(), ProvenanceV1::SaheeliApplied { host: applied, .. } if *applied == host))
        {
            break;
        }
        if !stage_payment_at_v1(state, host, i, row).is_some_and(|model| {
            incarnation_had_card_def_v1(state, model.object, model.zone_change_count, copied)
        }) {
            continue;
        }
        if (0..=u8::from(land.transform_face.is_some())).any(|first| {
            definition_is_land_v1(copied, Some(first))
                && face_after_transforms_between(state, host.object, first, i + 1, at) == Some(face)
        }) {
            start = Some(i + 1);
        }
    }
    start.filter(|_| stage_position_possible_v1(state, host, at))
}

fn woodland_form_possible_v1(
    state: &GameState,
    host: ObjectLinkV4,
    copied: u16,
    face: u8,
    since: usize,
    at: usize,
    saheeli_controller: Option<PlayerId>,
) -> bool {
    use crate::card_def::CardType;
    let Some(def) = CARD_DEFS.get(usize::from(copied)) else {
        return false;
    };
    if ![
        CardType::Land,
        CardType::Creature,
        CardType::Artifact,
        CardType::Enchantment,
        CardType::Planeswalker,
    ]
    .into_iter()
    .any(|kind| def.has_type(kind))
    {
        return false;
    }
    let Some(start) = woodland_model_start_v1(state, host, copied, since, at, saheeli_controller)
    else {
        return false;
    };
    face == 0
        || (def.transform_face.is_some()
            && face_after_transforms_between(state, host.object, 0, start, at) == Some(face))
}

/// An uncovered Woodland or a Stage that copied it may have supplied
/// the temporary form before cleanup. The graveyard model need only be
/// available after the land could activate and before the capture.
fn expired_woodland_form_v1(
    state: &GameState,
    host: ObjectLinkV4,
    original: u16,
    copied: u16,
    face: u8,
    since: usize,
    at: usize,
) -> bool {
    let Some(woodland) = card_id_by_name("Shifting Woodland") else {
        return false;
    };
    let history = &state.engine.event_history;
    if at >= history.len()
        || !temporary_copy_may_have_expired_v1(state, at)
        || ![woodland, copied].into_iter().all(|id| {
            crate::standard_cards_v1::had_card_def(state, host.object, host.zone_change_count, id)
        })
    {
        return false;
    }
    let since = if original == woodland {
        since
    } else if Some(original) == card_id_by_name("Thespian's Stage") {
        let Some(first) = stage_definition_start_v1(state, host, original, woodland, 0, since, at)
        else {
            return false;
        };
        first
    } else {
        return false;
    };
    let (turn_start, _) = turn_window_containing(state, at);
    woodland_form_possible_v1(state, host, copied, face, since.max(turn_start), at, None)
}

/// A Woodland copy lives through the end step. Before cleanup only a
/// lasting renewal on this incarnation can retire its pending expiry.
fn woodland_lifetime_matches_v1(
    state: &GameState,
    host: ObjectLinkV4,
    since: usize,
    at: usize,
) -> bool {
    use crate::eternal_legacy_e7a_v1::{kept_ability, RetainedAbilityV1};
    if !crate::state::battlefield_incarnation_holds(state, host)
        || temporary_copy_may_have_expired_v1(state, at)
    {
        return true;
    }
    let Some(et) = state.eternal_v1.as_ref() else {
        return false;
    };
    let Some(record) = et.e7a.copies.iter().find(|record| record.host == host) else {
        return false;
    };
    if et.c5c.woodland_copies.contains(&host) {
        return true;
    }

    // A lasting activation can be waiting underneath the receiver. Check
    // from the start of the possible Woodland form through the present.
    // A later cover can hide the new definition, but cannot erase the cost.
    let shown = state.objects.try_get(host.object).filter(|card| {
        crate::eternal_legacy_e7a_v1::copy_on_top(state, host)
            && !crate::eternal_cube_c8c_v1::active_copy(state, host.object)
            && card.v4.face_down_v1.is_none()
    });
    let compatible = |model: ObjectLinkV4| {
        shown.is_none_or(|card| {
            incarnation_had_card_def_v1(state, model.object, model.zone_change_count, card.card_def)
                || physical_printing_v1(state, model.object).is_none()
        })
    };
    let history = &state.engine.event_history;
    match kept_ability(record) {
        RetainedAbilityV1::ThespiansStage => {
            et.e7a.stage_hosts.contains(&host)
                && shown.is_none_or(|card| definition_is_land_v1(card.card_def, None))
                && history
                    .of_kinds_v2(&[EventKindV1::Targeted])
                    .any(|(i, row)| {
                        i >= since
                            && stage_payment_at_v1(state, host, i, row).is_some_and(compatible)
                    })
        }
        RetainedAbilityV1::Curie => {
            link_had_name(state, host, "Curie, Emergent Intelligence")
                && shown.is_none_or(|card| {
                    CARD_DEFS
                        .get(usize::from(card.card_def))
                        .is_some_and(crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def)
                })
                && history
                    .of_kinds_v2(&[EventKindV1::ZoneChange])
                    .any(|(i, row)| {
                        i >= since
                            && curie_payment_at_v1(state, host, i, row).is_some_and(compatible)
                    })
        }
        RetainedAbilityV1::NoAbility => false,
    }
}

/// The latest Saheeli form can activate Woodland. A receiver keeps the
/// resulting front face (or a subsequent transform) even after both
/// temporary copies and the donor itself have gone.
fn woodland_over_saheeli_v1(
    state: &GameState,
    host: ObjectLinkV4,
    original: u16,
    copied: u16,
    face: u8,
    since: usize,
    at: usize,
) -> bool {
    let recorded =
        |id| crate::standard_cards_v1::had_card_def(state, host.object, host.zone_change_count, id);
    let Some(woodland) = card_id_by_name("Shifting Woodland") else {
        return false;
    };
    if !recorded(woodland) || !recorded(copied) || (original != woodland && original != copied) {
        return false;
    }
    let history = &state.engine.event_history;
    for applied in (0..at).rev() {
        if saheeli_expired_v1(&history[applied]) {
            break;
        }
        let CommittedEvent::CopyEntryProvenanceV1 { journal } = &history[applied] else {
            continue;
        };
        let ProvenanceV1::SaheeliApplied {
            source,
            stack_item,
            host: link,
            model,
            values,
        } = journal.as_ref()
        else {
            continue;
        };
        if *link != host {
            continue;
        }
        if applied + 1 < since
            || values.card_def != woodland
            || values.face_index != 0
            || !saheeli_application_direct_v1(
                state,
                applied,
                *source,
                *stack_item,
                host,
                *model,
                values,
            )
        {
            return false;
        }
        return woodland_lifetime_matches_v1(state, host, applied + 1, applied)
            && woodland_form_possible_v1(
                state,
                host,
                copied,
                face,
                applied + 1,
                at,
                Some(source.controller),
            );
    }
    false
}

/// At a receiver's capture, a later copy can supply a normal printing
/// in place of the donor's installed form.
fn overwriting_definition_at_v1(
    state: &GameState,
    donor: ObjectLinkV4,
    original: u16,
    borrowed: u16,
    face: u8,
    since: usize,
    at: usize,
) -> bool {
    aegis_borrow_at_v1(state, donor, (original, borrowed, face), since, at, None)
        || curie_definition_at_v1(state, donor, original, borrowed, face, at)
        || stage_definition_start_v1(state, donor, original, borrowed, face, since, at).is_some()
        || woodland_over_saheeli_v1(state, donor, original, borrowed, face, since, at)
}

/// A target announcing a different, identified operation cannot be the
/// missing equip, exile or Skydiver choice. Keep the common identity
/// checks for spells, copies and copy producers too.
fn other_target_owner_v1(row: &CommittedEvent, item: StackItemId) -> bool {
    use crate::drakuseth_damage_source_v76::JournalV76;
    use crate::eternal_cards_v1::owned_draws_v1::JournalV1;
    use crate::event::CommittedEvent as Event;
    match row {
        Event::BanishingPublishedV1 { item: published }
        | Event::SourcePowerActivationCommittedV1 {
            item: published, ..
        }
        | Event::TemporaryControlResolutionV1 {
            item: published, ..
        }
        | Event::SowerRestrictionResolutionV1 {
            item: published, ..
        } => published.v4.stack_item_id == item,
        Event::FixedDamagePaidV3 { payment } => payment.item.v4.stack_item_id == item,
        Event::EquipmentDamagePublishedV4 { publication } => {
            publication.item.v4.stack_item_id == item
        }
        Event::GorehornPublishedV1 { publication } => publication.item.v4.stack_item_id == item,
        Event::RaidEntryPublishedV1 { publication } => publication.item.v4.stack_item_id == item,
        Event::FrenziedGoblinPublishedV1 { publication } => {
            publication.item.v4.stack_item_id == item
        }
        Event::ZulAshurPublishedV1 { publication } => publication.item.v4.stack_item_id == item,
        Event::DrakusethDamageSourceV76 { journal } => matches!(
            journal.as_ref(), JournalV76::Published { item: published }
                if published.v4.stack_item_id == item
        ),
        Event::EternalOwnedDrawV1 { journal } => matches!(
            journal.as_ref(), JournalV1::MinscTarget(publication)
                if publication.stack_item_id() == item
        ),
        _ => event_uses_stack_item(row, item, true),
    }
}

fn unclaimed_ability_target_v1(state: &GameState, item: StackItemId) -> bool {
    stack_item_in_bounds(state, item, None)
        && !state
            .engine
            .event_history
            .iter()
            .any(|row| other_target_owner_v1(row, item))
}

/// Find the last possible activation or trigger, skipping newer spells
/// and abilities whose own receipts identify a different operation.
/// Both ordinary equip and the Skydiver trigger have finished before the
/// borrowed form can be captured. Neither has a separate publication.
fn aegis_target_in_v1(
    state: &GameState,
    history: &[CommittedEvent],
    link: ObjectLinkV4,
) -> Option<usize> {
    history.iter().rposition(|event| {
        let CommittedEvent::Targeted {
            target,
            target_zone_change_count,
            targeting_stack_item,
            ..
        } = event
        else {
            return false;
        };
        *target == link.object
            && *target_zone_change_count == link.zone_change_count
            && unclaimed_ability_target_v1(state, *targeting_stack_item)
    })
}

/// Older choices could offer an exile linked by a different ability of
/// this same permanent before it became Aegis. Neither a later incarnation
/// nor an unrelated object with that ability can supply that history.
fn previous_exile_ability_v1(state: &GameState, source: ObjectLinkV4, from: Zone) -> bool {
    crate::standard_cards_v1::had_card_def_matching(
        state,
        source.object,
        source.zone_change_count,
        |id| {
            let Some(def) = CARD_DEFS.get(usize::from(id)) else {
                return false;
            };
            match from {
                Zone::Battlefield => matches!(def.name, "Temporary Lockdown" | "Pinnacle Starcage"),
                Zone::Graveyard => def.name == "Agatha's Soul Cauldron",
                Zone::Hand => crate::effect::linked_hand_exile_kind(id).is_some(),
                _ => false,
            }
        },
    )
}

/// Aegis reads the physical card after the move. An older choice could
/// also expose a card exiled by another ability of this very permanent.
/// Check the printed source of the surviving record, not its form now.
fn matching_exile_record_v1(
    state: &GameState,
    record: &crate::state::LinkedExileRecordV4,
    from: Zone,
    borrowed: u16,
) -> bool {
    let source = record.source;
    let Some(def) = CARD_DEFS.get(usize::from(source.card_def)) else {
        return false;
    };
    if source.zone != Zone::Battlefield
        || state
            .objects
            .try_get(source.source)
            .is_none_or(|o| o.owner != source.owner)
        || state
            .objects
            .try_get(record.exiled)
            .is_none_or(|o| o.owner != record.exiled_owner)
        || !incarnation_had_card_def_v1(
            state,
            source.source,
            source.zone_change_count,
            source.card_def,
        )
    {
        return false;
    }
    // Lagrella records the form before the move. Its victim may itself
    // have been a copy that reverted on the way to exile.
    if from == Zone::Battlefield && def.name == "Lagrella, the Magpie" {
        return record.exiled_card_def == borrowed
            || record
                .exiled_zone_change_count
                .checked_sub(1)
                .is_some_and(|prior| {
                    incarnation_had_card_def_v1(state, record.exiled, prior, record.exiled_card_def)
                });
    }
    record.exiled_card_def == borrowed
        && match from {
            Zone::Battlefield => {
                def.name == "Journey to Nowhere"
                    || crate::effect::battlefield_exile_until_source_leaves(source.card_def)
            }
            Zone::Hand => crate::effect::linked_hand_exile_kind(source.card_def).is_some(),
            _ => false,
        }
}

/// First possible equip following a Woodland activation on a different Aegis.
fn woodland_aegis_start_v1(
    state: &GameState,
    source: ObjectLinkV4,
    applied: usize,
    end: usize,
) -> Option<usize> {
    let aegis = card_id_by_name("Assimilation Aegis")?;
    woodland_model_start_v1(state, source, aegis, applied + 1, end, None)
}

fn temporary_control_of_v1(
    installation: &crate::effect::temporary_control_v1::authority::InstallationV1,
    host: ObjectLinkV4,
) -> bool {
    matches!(installation.target, crate::state::StackTargetContractV4::Object {
        object, zone_change_count, .. } if object == host.object
            && zone_change_count == host.zone_change_count)
}

// Saheeli had to control the artifact as her ability resolved. An undated
// Jewel or Talisman name can itself come from the Woodland activation.
// Keep her seat until a transfer could intervene in this window. Only
// combat can trigger the Jewel, and the Talisman costs a tap.
fn woodland_transfer_possible_v1(
    state: &GameState,
    host: ObjectLinkV4,
    start: usize,
    end: usize,
) -> bool {
    let history = &state.engine.event_history;
    history[start..end]
        .iter()
        .enumerate()
        .any(|(offset, row)| match row {
            CommittedEvent::Tap { object } => {
                *object == host.object && link_had_name(state, host, "Wishclaw Talisman")
            }
            CommittedEvent::BeginningOfCombat { .. } | CommittedEvent::DeclaredAttacker { .. } => {
                link_had_name(state, host, "Coveted Jewel")
            }
            CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                ..
            } => {
                *target == host.object
                    && *target_zone_change_count == host.zone_change_count
                    && bloodletter_transfer_possible_v1(state, host, start + offset)
            }
            CommittedEvent::TemporaryControlInstalledV1 { installation } => {
                temporary_control_of_v1(installation, host)
            }
            CommittedEvent::TemporaryControlExpiredV1 {
                installation_history_index,
                ..
            } => matches!(history.get(*installation_history_index),
                Some(CommittedEvent::TemporaryControlInstalledV1 { installation })
                    if temporary_control_of_v1(installation, host)),
            _ => false,
        })
}
/// The Woodland target need not be published. A different physical card
/// must have been in its owner's graveyard while that player could have
/// activated this Woodland. A change of control after activation is fine.
fn woodland_model_start_v1(
    state: &GameState,
    source: ObjectLinkV4,
    definition: u16,
    start: usize,
    end: usize,
    saheeli_controller: Option<PlayerId>,
) -> Option<usize> {
    let window = state.engine.event_history.get_range_v2(start..end)?;
    let untracked = untracked_transfer_possible_v1(state, source);
    let fixed = saheeli_controller
        .filter(|_| untracked && !woodland_transfer_possible_v1(state, source, start, end));
    state
        .objects
        .iter()
        .filter_map(|(object, live)| {
            if object == source.object
                || fixed.is_some_and(|player| player != live.owner)
                || live.v4.is_token
                || live.spell_copy_origin.is_some()
                || !incarnation_had_card_def_v1(state, object, live.zone_change_count, definition)
                || physical_printing_v1(state, object).is_some_and(|printed| printed != definition)
            {
                return None;
            }
            let available = |before: usize| {
                if !matches!(
                    zone_and_zcc_before(state, object, before),
                    Some((Zone::Graveyard, _))
                ) {
                    return false;
                }
                untracked
                    || controller_before_history_v1(state, source, before)
                        .is_none_or(|player| player == live.owner)
            };
            if available(start) {
                return Some(start);
            }
            // Check again when this model enters the graveyard or a
            // control record can change the seat allowed to use it.
            window.iter().enumerate().find_map(|(offset, row)| {
                let changed = match row {
                    CommittedEvent::ZoneChange {
                        object: moved,
                        to: Zone::Graveyard,
                        ..
                    } => *moved == object,
                    CommittedEvent::OrderedGraveyardControlGainedV1 { permanent, .. } => {
                        *permanent == source
                    }
                    CommittedEvent::TemporaryControlInstalledV1 { .. }
                    | CommittedEvent::TemporaryControlExpiredV1 { .. } => true,
                    _ => false,
                };
                let at = start + offset;
                (changed && available(at + 1)).then_some(at + 1)
            })
        })
        .min()
}

/// The Aura can have left before the host is copied. Conversely an Aura
/// first applied after the change cannot keep the equipment attached then.
fn creature_aura_at_host_change_v1(state: &GameState, host: ObjectLinkV4, at: usize) -> bool {
    use crate::card_def::AttachmentDef;
    CARD_DEFS.iter().enumerate().any(|(index, form)| {
        if !matches!(
            form.attachment,
            Some(AttachmentDef::AuraArtifactAnimation(_) | AttachmentDef::AuraCreatureOverride(_))
        ) || !form.is_executable()
        {
            return false;
        }
        let Ok(printing) = u16::try_from(index) else {
            return false;
        };
        state.objects.iter().any(|(object, _)| {
            if object == host.object {
                return false;
            }
            let Some((Zone::Battlefield, zone_change_count)) = zone_and_zcc_at(state, object, at)
            else {
                return false;
            };
            let source = ObjectLinkV4 {
                object,
                zone_change_count,
            };
            earlier_attachment_form_v1(state, source, printing)
                && aura_enchanted_v1(state, host, source, printing, at) != Some(false)
        })
    })
}

/// A noncreature printing can still carry equipment through an independent
/// type effect. Preserve both live grants and ones that could have ended
/// since the change. The host may itself have left after the capture.
fn aegis_host_could_stay_creature_v1(
    state: &GameState,
    host: ObjectLinkV4,
    values: &CopiableValuesV1,
    at: usize,
) -> bool {
    use crate::card_def::CardType;
    let Some(def) = CARD_DEFS.get(usize::from(values.card_def)) else {
        return false;
    };
    let id = host.object;
    let types = def.types_for_face(values.face_index);
    if types.contains(&CardType::Creature)
        || values.mods.added_creature
        || has_unexpired_absorbing_before(state, host, at)
        || crate::eternal_vintage_v1::has_type_override(state, id, CardType::Creature) == Some(true)
        || crate::standard_creatures_v1::animated_creature(state, id)
        || crate::eternal_cube_c9a_v1::is_earthbent(state, id)
        || crate::eternal_cube_c9c_v1::nissa_animated_timestamp(state, id).is_some()
        || crate::eternal_sideboard_s1q_v1::animated(state, id)
        || crate::standard_cards_v1::is_crewed_creature(state, id)
    {
        return true;
    }
    if types.contains(&CardType::Enchantment)
        && any_permanent_named_on_battlefield_at(state, "Opalescence", Some(id), at)
    {
        return true;
    }
    // A prior land or vehicle form may have acquired an animation which
    // outlasts that form. The self-activations do not all name a target.
    if crate::standard_cards_v1::had_card_def_matching(state, id, host.zone_change_count, |index| {
        CARD_DEFS.get(usize::from(index)).is_some_and(|form| {
            form.has_type(CardType::Land)
                || form.subtypes.contains(&Subtype::Vehicle)
                || matches!(
                    form.name,
                    "Invasion Submersible"
                        | "The Fantasticar"
                        | "Kaito, Bane of Nightmares"
                        | "Extinguisher Battleship"
                        | "Lurking Skirge"
                )
        })
    }) {
        return true;
    }
    if creature_aura_at_host_change_v1(state, host, at)
        || ["Unable to Scream", "Swift Reconfiguration"]
            .into_iter()
            .any(|name| any_permanent_named_on_battlefield_at(state, name, Some(id), at))
    {
        return true;
    }
    state.engine.event_history[..at]
        .iter()
        .enumerate()
        .any(|(time, row)| {
            let CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_controller,
                ..
            } = row
            else {
                return false;
            };
            if *target != id || *target_zone_change_count != host.zone_change_count {
                return false;
            }
            let present = |name| any_permanent_named_on_battlefield_at(state, name, None, time);
            present("Oko, Thief of Crowns")
                || (present("Tough Cookie") && !has_upkeep_between(state, time + 1, at))
                || (present("Karn, the Great Creator")
                    && !has_player_upkeep_between(state, *targeting_controller, time + 1, at))
                || state
                    .eternal_v1
                    .as_ref()
                    .is_some_and(|e| !e.vintage.tezzeret_emblems.is_empty())
        })
}

/// Only an attachment made after a forced detach can explain the borrow.
/// Another Aura form can change what the source may legally enchant.
fn aegis_host_window_v1(
    state: &GameState,
    equipment: ObjectLinkV4,
    host: ObjectLinkV4,
    start: usize,
    before: usize,
) -> Option<usize> {
    for (offset, row) in state
        .engine
        .event_history
        .get_range_v2(start..before)?
        .iter()
        .enumerate()
        .rev()
    {
        let CommittedEvent::CopyEntryProvenanceV1 { journal } = row else {
            continue;
        };
        let ProvenanceV1::SaheeliApplied {
            source,
            stack_item,
            host: changed,
            model,
            values,
        } = journal.as_ref()
        else {
            continue;
        };
        if *changed != host {
            continue;
        }
        let at = start + offset;
        if !saheeli_application_direct_v1(state, at, *source, *stack_item, host, *model, values) {
            return None;
        }
        if !aegis_host_could_stay_creature_v1(state, host, values, at)
            && !crate::standard_cards_v1::had_card_def_matching(
                state,
                equipment.object,
                equipment.zone_change_count,
                |i| {
                    CARD_DEFS.get(usize::from(i)).is_some_and(|form| {
                        form.bestow.is_some()
                            || crate::standard_cards_v1::is_aura(form)
                            || form.subtypes.contains(&Subtype::Aura)
                    })
                },
            )
        {
            return Some(at + 1);
        }
    }
    Some(start)
}

/// Search disjoint intervals for a possible attachment. Greaves can keep
/// an earlier borrow, but equipping while showing Greaves cannot start
/// one. A nonattachment form ends all earlier borrows. Read only direct
/// applications here, since the model proof could revisit the borrow.
fn aegis_attachment_possible_v1(
    state: &GameState,
    link: ObjectLinkV4,
    start: usize,
    before: usize,
    aimed: impl Fn(usize, usize) -> bool,
) -> bool {
    let history = &state.engine.event_history;
    if start > before || before > history.len() {
        return false;
    }
    let mut current = true;
    let mut found = false;
    let mut upper = before;
    // A Cauldron form can predate the exile it caused. Read the form
    // covering the start of the window, but count only later targets.
    let aimed = |lo: usize, hi: usize| {
        let lo = lo.max(start);
        lo < hi && aimed(lo, hi)
    };
    for at in (0..before).rev() {
        if upper <= start {
            break;
        }
        let event = &history[at];
        if saheeli_expired_v1(event) {
            if at < start {
                break;
            }
            // The prior temporary copy has ended by this row.
            found = found || aimed(at + 1, upper);
            upper = at;
            current = false;
            continue;
        }
        let CommittedEvent::CopyEntryProvenanceV1 { journal } = event else {
            continue;
        };
        let ProvenanceV1::SaheeliApplied {
            source,
            stack_item,
            host,
            model,
            values,
        } = journal.as_ref()
        else {
            continue;
        };
        if *host != link {
            continue;
        }
        if !saheeli_application_direct_v1(state, at, *source, *stack_item, *host, *model, values) {
            return false;
        }
        // Lion Sash can stay attached despite being printed as a creature.
        let Some(def) = CARD_DEFS.get(usize::from(values.card_def)) else {
            return false;
        };
        if def.name == "Shifting Woodland" && values.face_index == 0 {
            // The land detaches. A fresh aim after Woodland can start a
            // different borrow if its ability could have restored the Aegis.
            return found
                || woodland_aegis_start_v1(state, link, at, upper)
                    .is_some_and(|lo| aimed(lo, upper));
        }
        let can_stay = |face| {
            let subtypes = def.subtypes_for_face(face);
            def.equipment.is_some()
                || subtypes.contains(&Subtype::Equipment)
                || def.attachment.is_some()
                || def.bestow.is_some()
                || subtypes.contains(&Subtype::Aura)
                || crate::standard_cards_v1::is_aura(def)
        };
        if current {
            let Some(face) = face_after_transforms_between(
                state,
                link.object,
                values.face_index,
                at + 1,
                before,
            ) else {
                return false;
            };
            if !can_stay(face) {
                return false;
            }
            current = false;
        }
        if !can_stay(values.face_index) {
            return found;
        }
        if def.name == "Assimilation Aegis" {
            found = found || aimed(at + 1, upper);
        }
        upper = at;
    }
    found || aimed(start, upper)
}

/// A surviving attachment elsewhere can rule out a borrow only if its
/// last change of host predates the capture. Reconfiguring the receiver
/// can raise its timestamp even after it has become unattached again.
fn aegis_elsewhere_at_entry_v1(
    state: &GameState,
    source: ObjectLinkV4,
    donor: ObjectLinkV4,
    at: usize,
) -> bool {
    let Some(equipment) = state.objects.try_get(source.object) else {
        return false;
    };
    if equipment.zone_change_count != source.zone_change_count {
        return false;
    }
    // An indirect phase keeps the attachment. A direct phase parks
    // that same link on the exact phasing record until phase-in.
    let attached = equipment.v4.attached_to.or_else(|| {
        if equipment.zone != Zone::Command {
            return None;
        }
        crate::eternal_e5a_v1::read_state(state)?
            .phased_out
            .iter()
            .find(|row| row.object == source)?
            .attached_to
    });
    if attached.is_none_or(|host| host == donor) {
        return false;
    }
    let Some(moved) = equipment.v4.layer_timestamp else {
        return false;
    };
    let Some(CommittedEvent::ZoneChange {
        object,
        to: Zone::Battlefield,
        ..
    }) = state.engine.event_history.get(at)
    else {
        return false;
    };
    let Some((Zone::Battlefield, generation)) = zone_and_zcc_at(state, *object, at) else {
        return false;
    };
    generation
        .checked_sub(1)
        .and_then(|prior| return_entry_time_v1(state, (*object, prior)))
        .is_some_and(|time| time.exact && moved < time.latest)
}

/// A copy with a later stack position must finish before the lower
/// response or exile trigger can resolve. A permanent spell copy can
/// move to the battlefield as a token instead of writing a cessation.
fn spell_copy_outstanding_v1(state: &GameState, q: usize, at: usize) -> bool {
    let history = &state.engine.event_history;
    match history.get(q) {
        Some(CommittedEvent::SpellCopyCreatedV1 {
            copy,
            stack_item_id,
            ..
        }) => !(q + 1..at).any(|m| match history.get(m) {
            Some(CommittedEvent::SpellCopyCeasedV1 {
                copy: ceased,
                stack_item_id: identity,
            }) => ceased == copy && identity == stack_item_id,
            Some(CommittedEvent::ZoneChange {
                object,
                from: Zone::Stack,
                ..
            }) => object == copy,
            _ => false,
        }),
        _ => false,
    }
}

/// For a cast or copy creation, whether that exact spell is still
/// waiting just before the given event. Other rows give no constraint.
fn spell_waiting_v1(state: &GameState, position: usize, at: usize) -> Option<bool> {
    match state.engine.event_history.get(position)? {
        CommittedEvent::PublishedCastIdentityV1 { receipt } => Some(stack_incarnation_live_v1(
            state,
            (receipt.spell, receipt.stack_zone_change_count),
            at,
        )),
        CommittedEvent::SpellCopyCreatedV1 { .. } => {
            Some(spell_copy_outstanding_v1(state, position, at))
        }
        _ => None,
    }
}

/// A resolving response or exile trigger cannot still have a later spell
/// above it. Prepare can leave a stack marker after cessation. A copy can
/// outlive the original spell or enter the battlefield as a token.
fn later_spell_outstanding_v1(state: &GameState, after: usize, at: usize) -> bool {
    (after + 1..at).any(|position| spell_waiting_v1(state, position, at) == Some(true))
}

/// A spell published during a noncast entry can leave from below the
/// waiting trigger. For example, a counter can target the Beseech whose
/// payment returned the Equipment. The trigger must already have aimed
/// when that answer targeted the exact spell, before its departure.
fn lower_spell_removal_aim_v1(state: &GameState, cast: usize, before: usize) -> Option<usize> {
    let history = &state.engine.event_history;
    let CommittedEvent::PublishedCastIdentityV1 { receipt } = history.get(cast)? else {
        return None;
    };
    let spell = (receipt.spell, receipt.stack_zone_change_count);
    (cast + 1..before).rev().find(|&at| {
        matches!(history.get(at), Some(CommittedEvent::Targeted {
            target, target_zone_change_count, targeting_stack_item, ..
        }) if (*target, *target_zone_change_count) == spell
            && *targeting_stack_item != receipt.stack_item_id
            && stack_item_in_bounds(state, *targeting_stack_item, None)
            && spell_copy_creation_v1(state, *targeting_stack_item).is_none_or(|made| {
                made < at && removal_copy_v1(state, made, before).is_some()
            })
            && stack_incarnation_live_v1(state, spell, at))
    })
}

fn aegis_step_crossed_v1(row: &CommittedEvent) -> bool {
    is_step_boundary(row)
        || matches!(
            row,
            CommittedEvent::DeclaredAttacker { .. }
                | CommittedEvent::ControllerAttacked { .. }
                | CommittedEvent::CombatDamageToPlayer { .. }
        )
}

/// The permanent whose departure returned the Aegis must be a possible
/// payment by this caster. A sacrifice is logged before that exact move.
/// Keep other destinations open to replacements and other kinds of cost.
fn aegis_return_cost_v1(state: &GameState, departure: usize, publication: usize) -> bool {
    use crate::card_def::{CostComponent, OptionalAdditionalCostDef};
    let history = &state.engine.event_history;
    let Some(CommittedEvent::PublishedCastIdentityV1 { receipt }) = history.get(publication) else {
        return true;
    };
    let Some(CommittedEvent::ZoneChange {
        object,
        from: Zone::Battlefield,
        to: destination @ (Zone::Hand | Zone::Graveyard),
        controller_before,
    }) = history.get(departure)
    else {
        return true;
    };
    if receipt.controller != *controller_before {
        return false;
    }
    let sacrifice = *destination == Zone::Graveyard;
    if sacrifice
        && !history[..departure]
            .iter()
            .rev()
            .find_map(|row| match row {
                CommittedEvent::ZoneChange { object: moved, .. } if moved == object => Some(false),
                CommittedEvent::Sacrificed {
                    object: paid,
                    controller_before: payer,
                    ..
                } if paid == object => Some(payer == controller_before),
                _ => None,
            })
            .unwrap_or(false)
    {
        return false;
    }

    // A sacrifice to activate the permanent itself is not payment for
    // the next spell. Its printing must offer a compatible cost.
    let Some(spell) = state.objects.try_get(receipt.spell) else {
        return false;
    };
    let printing =
        crate::cast_identity_v1::checked_printing(state, publication, receipt, spell.owner);
    let definition = match printing {
        Ok(None) => return true,
        Ok(Some(id)) => CARD_DEFS.get(usize::from(id)),
        Err(()) => None,
    };
    let Some(def) = definition else {
        return false;
    };
    if sacrifice
        && (matches!(
            def.optional_additional_cost,
            Some(OptionalAdditionalCostDef::Bargain | OptionalAdditionalCostDef::Casualty(_))
        ) || crate::eternal_cost_choice_v1::applies(def))
    {
        return true;
    }
    [
        def.additional_cost,
        def.alt_cost.as_ref().map(|alt| alt.components),
        def.flashback.as_ref().map(|flashback| flashback.cost),
        def.escape.as_ref().map(|escape| escape.cost),
    ]
    .into_iter()
    .flatten()
    .flatten()
    .any(|cost| match cost {
        CostComponent::SacrificeLands(_)
        | CostComponent::SacrificeControlled { .. }
        | CostComponent::SacrificeOtherControlledCreatures(_)
        | CostComponent::SacrificeCreatureOrPayMana(_) => sacrifice,
        CostComponent::ReturnControlledPermanentToOwnersHand(_)
        | CostComponent::ReturnControlledPermanentsToOwnersHandV1 { .. } => !sacrifice,
        _ => false,
    })
}

/// Bargaining away a source can return the Equipment during payment.
/// Otherwise a child can be announced while a parent is still resolving.
/// In either case a spell may be below the trigger despite being published
/// after the entry. More than one linked card can return in the same move.
fn aegis_deferral_possible_v1(
    state: &GameState,
    entered: usize,
    origin: Option<Zone>,
    publication: usize,
    exile: usize,
) -> bool {
    if origin == Some(Zone::Stack) {
        return false;
    }
    let prior = &state.engine.event_history[..entered];
    // A resolving parent finishes before players can respond to the child.
    // An older spell countered by such a response was only waiting below it.
    let history = &state.engine.event_history;
    let parent_limit = (publication + 1..exile).find(|&i| {
        // A copy announces its own targets after creation. A separate
        // announcement or activation requires priority after the parent.
        if let CommittedEvent::Targeted {
            targeting_stack_item,
            ..
        } = &history[i]
        {
            return !event_uses_stack_item(&history[publication], *targeting_stack_item, false);
        }
        matches!(
            history[i],
            CommittedEvent::PublishedCastIdentityV1 { .. }
                | CommittedEvent::SpellCopyCreatedV1 { .. }
                | CommittedEvent::CopyProducerAbilityPublishedV1 { .. }
                | CommittedEvent::ZoneChange {
                    from: Zone::Stack,
                    ..
                }
                | CommittedEvent::SpellCopyCeasedV1 { .. }
                | CommittedEvent::PrepareCopyCeasedV1 { .. }
        )
    });
    let mut payment = origin == Some(Zone::Exile);
    for (at, row) in prior.iter().enumerate().rev() {
        if aegis_step_crossed_v1(row) {
            break;
        }
        if payment {
            match row {
                CommittedEvent::ZoneChange {
                    from: Zone::Battlefield,
                    ..
                } => {
                    if aegis_return_cost_v1(state, at, publication) {
                        return true;
                    }
                    payment = false;
                }
                CommittedEvent::ZoneChange {
                    from: Zone::Exile,
                    to: Zone::Battlefield | Zone::Exile,
                    ..
                } => {}
                CommittedEvent::ZoneChange { .. } => payment = false,
                _ => {}
            }
        }
        if parent_limit.is_some_and(|limit| {
            spell_waiting_v1(state, at, publication) == Some(true)
                && spell_waiting_v1(state, at, limit + 1) == Some(false)
        }) {
            return true;
        }
    }
    false
}

/// Etali exiles both cards before either cast. A second child below a
/// deferred trigger must already have been in that exile at the first cast.
fn second_etali_cast_possible_v1(
    state: &GameState,
    at: usize,
    first: &crate::cast_identity_v1::ReceiptV1,
    next: &crate::cast_identity_v1::ReceiptV1,
) -> bool {
    if first.origin_zone != Zone::Exile
        || next.origin_zone != Zone::Exile
        || next.controller != first.controller
        || next.owner == first.owner
        || zone_and_zcc_before(state, next.spell, at)
            != Some((Zone::Exile, next.origin_zone_change_count))
    {
        return false;
    }
    let history = &state.engine.event_history;
    let hit = |cast: &crate::cast_identity_v1::ReceiptV1| {
        let i = history[..at].iter().rposition(|row| {
            matches!(row,
                CommittedEvent::ZoneChange { object, from: Zone::Library, to: Zone::Exile, .. }
                if *object == cast.spell
            )
        })?;
        (zone_and_zcc_at(state, cast.spell, i)
            == Some((Zone::Exile, cast.origin_zone_change_count)))
        .then_some(i)
    };
    let (Some(a), Some(b)) = (hit(first), hit(next)) else {
        return false;
    };
    // Either spell can be chosen first. Both library scans finish before
    // the first cast starts. Only the second library can supply extra lands
    // between the two hits. A cast can itself cause zone changes as it pays.
    let (start, end, owner) = if a < b {
        (a, b, next.owner)
    } else {
        (b, a, first.owner)
    };
    for (i, row) in history[..at].iter().enumerate().skip(start + 1) {
        if aegis_step_crossed_v1(row) {
            return false;
        }
        match row {
            CommittedEvent::PublishedCastIdentityV1 { .. }
            | CommittedEvent::SpellCopyCreatedV1 { .. }
            | CommittedEvent::PrepareCopyCeasedV1 { .. }
            | CommittedEvent::SpellCopyCeasedV1 { .. }
            | CommittedEvent::ZoneChange {
                from: Zone::Stack, ..
            } => return false,
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Library,
                to: Zone::Exile,
                ..
            } if i < end => {
                let land = physical_printing_v1(state, *object)
                    .and_then(|id| CARD_DEFS.get(usize::from(id)))
                    .is_none_or(|def| def.types.contains(&crate::card_def::CardType::Land));
                if !land
                    || state
                        .objects
                        .try_get(*object)
                        .is_none_or(|o| o.owner != owner)
                {
                    return false;
                }
            }
            // The two libraries are scanned synchronously. In particular,
            // Ragavan makes a Treasure before exiling the opponent's card.
            CommittedEvent::ZoneChange { .. } | CommittedEvent::CreateToken { .. } if i < end => {
                return false;
            }
            _ => {}
        }
    }
    true
}

/// A later incarnation of the equipment, model or Aura can be under
/// several copies. Recover its bottom printing for the earlier incarnation.
/// The earlier incarnation can also have acquired the name by copying.
fn earlier_attachment_form_v1(state: &GameState, link: ObjectLinkV4, printing: u16) -> bool {
    if link_could_have_card_def(state, link, printing) {
        return true;
    }
    let Some(live) = state.objects.try_get(link.object) else {
        return false;
    };
    !live.v4.is_token
        && live.zone_change_count > link.zone_change_count
        && physical_printing_v1(state, link.object).is_none()
        && crate::standard_cards_v1::stacked_printing_after_exile(
            state,
            ObjectLinkV4 {
                object: link.object,
                zone_change_count: live.zone_change_count,
            },
            link.zone_change_count,
        ) == Some(printing)
        && entering_definition_v1(state, link).is_none_or(|printed| printed == printing)
}

/// A cast Metamorph need not name its model. A later change on another
/// permanent is not evidence that it could supply the earlier Aegis.
fn aegis_model_at_entry_v1(
    state: &GameState,
    object: ObjectId,
    aegis: u16,
    entered: usize,
) -> bool {
    let Some((Zone::Battlefield, zone_change_count)) = zone_and_zcc_at(state, object, entered)
    else {
        return false;
    };
    let link = ObjectLinkV4 {
        object,
        zone_change_count,
    };
    if !earlier_attachment_form_v1(state, link, aegis) {
        return false;
    }
    let history = &state.engine.event_history;
    // A later Woodland activation can supersede even a recorded form.
    // Its model must have been available after that form took effect.
    let woodland_since = |since: usize| {
        if !link_had_name(state, link, "Shifting Woodland") {
            return false;
        }
        let (turn_start, _) = turn_window_containing(state, entered);
        woodland_model_start_v1(state, link, aegis, since.max(turn_start), entered, None).is_some()
    };
    let mut initial = noncast_entry_link(state, link, entered).map(|copy| copy.copied.card_def);
    let mut saheeli = false;
    let mut absorbing = false;
    for (i, row) in history[..entered].iter().enumerate().rev() {
        let CommittedEvent::CopyEntryProvenanceV1 { journal } = row else {
            if let CommittedEvent::CreateToken {
                object: created,
                token_def,
                ..
            } = row
            {
                if *created == object {
                    initial.get_or_insert(*token_def);
                    break;
                }
            }
            continue;
        };
        match journal.as_ref() {
            ProvenanceV1::SaheeliApplied {
                host,
                model,
                source,
                stack_item,
                values,
            } if *host == link && !saheeli => {
                saheeli = true;
                if !history[i + 1..entered].iter().any(saheeli_expired_v1) {
                    // The newest active form hides earlier copies as well as
                    // the printed or token definition.
                    return (values.card_def == aegis
                        && saheeli_application_direct_v1(
                            state,
                            i,
                            *source,
                            *stack_item,
                            link,
                            *model,
                            values,
                        ))
                        || woodland_since(i + 1);
                }
            }
            ProvenanceV1::AbsorbingCopyApplied {
                host,
                donor,
                until_turn_of,
                card_def,
                face_index,
                stack_item,
                ..
            } if *host == link && !absorbing => {
                absorbing = true;
                if !absorbing_expired_before_v1(state, *until_turn_of, i + 1, entered) {
                    return (*card_def == aegis
                        && absorbing_application_direct_v1(
                            state,
                            i,
                            link,
                            *donor,
                            *until_turn_of,
                            *card_def,
                            *face_index,
                            *stack_item,
                        ))
                        || woodland_since(i + 1);
                }
            }
            ProvenanceV1::EntryCopyApplied { host, values, .. } if *host == link => {
                initial = Some(values.card_def);
                break;
            }
            _ => {}
        }
    }
    let Some(printing) = initial
        .or_else(|| physical_printing_v1(state, object))
        .or_else(|| entering_definition_v1(state, link))
    else {
        return true;
    };
    if printing == aegis {
        return true;
    }
    // Some entry copies have no timed choice. Do not demand a receipt
    // for them or for a possible Woodland activation.
    if initial.is_none()
        && CARD_DEFS.get(usize::from(printing)).is_some_and(|def| {
            matches!(
                def.name,
                "Phyrexian Metamorph"
                    | crate::eternal_cube_c8b_v1::PHANTASMAL_IMAGE
                    | crate::eternal_cube_c8b_v1::SUPERIOR_SPIDER_MAN
            ) || has_creature_copy_rule(def.name)
        })
    {
        return true;
    }
    woodland_since(latest_battlefield_entry(state, object, entered).map_or(0, |i| i + 1))
}

/// A later change into an Aegis cannot supply an earlier exile trigger.
/// Preserve older writers that let the same source lend a card from
/// another linked ability. A retained link is checked independently.
fn linked_exile_entry_possible_v1(
    state: &GameState,
    source: ObjectLinkV4,
    entered: usize,
    exile: usize,
) -> bool {
    let linked = |id: u16| {
        CARD_DEFS.get(usize::from(id)).is_some_and(|def| {
            matches!(def.name, "Journey to Nowhere" | "Lagrella, the Magpie")
                || crate::effect::battlefield_exile_until_source_leaves(id)
        })
    };
    if let Some(copy) = noncast_entry_link(state, source, exile) {
        return linked(copy.copied.card_def);
    }
    let history = &state.engine.event_history;
    for (_, row) in history
        .of_kinds_v2(&[EventKindV1::CopyEntryProvenanceV1])
        .take_while(|(at, _)| *at < exile)
    {
        let CommittedEvent::CopyEntryProvenanceV1 { journal } = row else {
            continue;
        };
        if let ProvenanceV1::EntryCopyApplied { host, values, .. } = journal.as_ref() {
            if *host == source {
                return values.face_index == 0 && linked(values.card_def);
            }
        }
    }
    if let Some(CommittedEvent::CreateToken { token_def, .. }) = history.get(entered) {
        return linked(*token_def);
    }
    let Some(printing) = physical_printing_v1(state, source.object)
        .or_else(|| entering_definition_v1(state, source))
    else {
        return true;
    };
    if linked(printing) {
        return true;
    }
    let Some(def) = CARD_DEFS.get(usize::from(printing)) else {
        return false;
    };
    if def.name != "Phyrexian Metamorph" {
        // Older entry copies may lack the application row.
        return matches!(
            def.name,
            crate::eternal_cube_c8b_v1::PHANTASMAL_IMAGE
                | crate::eternal_cube_c8b_v1::SUPERIOR_SPIDER_MAN
        ) || has_creature_copy_rule(def.name);
    }
    // A cast Metamorph records definitions without naming its model.
    crate::standard_cards_v1::had_card_def_matching(
        state,
        source.object,
        source.zone_change_count,
        |id| {
            if !linked(id) {
                return false;
            }
            let name = CARD_DEFS[usize::from(id)].name;
            if name == "Assimilation Aegis" {
                return state.objects.iter().any(|(object, _)| {
                    object != source.object && aegis_model_at_entry_v1(state, object, id, entered)
                });
            }
            any_permanent_named_on_battlefield_at(state, name, Some(source.object), entered)
        },
    )
}

/// Find the physical Show that started an old copy chain. A copy can
/// outlive its parent, but cannot survive a step that emptied the stack.
fn legacy_show_cast_v1(
    state: &GameState,
    mut origin: crate::state::SpellCopyOriginV4,
    entered: usize,
    recorded_from: usize,
) -> bool {
    let history = &state.engine.event_history;
    let printing = origin.parent_card_def;
    let mut seen = std::collections::BTreeSet::new();
    let parent = loop {
        let Some(parent) = state.objects.try_get(origin.parent) else {
            return false;
        };
        if parent.owner != origin.parent_owner || origin.parent_card_def != printing {
            return false;
        }
        if !origin.parent_was_copy {
            if parent.spell_copy_origin.is_some() {
                return false;
            }
            break parent;
        }
        let Some(previous) = parent.spell_copy_origin else {
            return false;
        };
        if !seen.insert(origin.parent)
            || parent.card_def != printing
            || parent.zone != Zone::Stack
            || parent.zone_change_count != origin.parent_stack_zone_change_count
        {
            return false;
        }
        // A child made before the records cannot have a recorded creation
        // for its own parent. That copy must have existed even earlier.
        if history
            .of_kinds_v2(&[EventKindV1::SpellCopyCreatedV1])
            .any(|(_, row)| {
                matches!(row, CommittedEvent::SpellCopyCreatedV1 { copy, .. }
                    if *copy == origin.parent)
            })
        {
            return false;
        }
        origin = previous;
    };
    history
        .of_kinds_v2(&[EventKindV1::SpellCast])
        .take_while(|(at, _)| *at < entered && *at < recorded_from)
        .any(|(at, row)| {
            if !matches!(row, CommittedEvent::SpellCast { spell, .. } if *spell == origin.parent)
                || zone_and_zcc_at(state, origin.parent, at)
                    != Some((Zone::Stack, origin.parent_stack_zone_change_count))
                || history[at + 1..entered].iter().any(aegis_step_crossed_v1)
            {
                return false;
            }
            // Older casts can lack a receipt. Honor an existing one.
            let Some(CommittedEvent::PublishedCastIdentityV1 { receipt }) =
                at.checked_sub(1).and_then(|i| history.get(i))
            else {
                return true;
            };
            receipt.spell == origin.parent
                && receipt.stack_zone_change_count == origin.parent_stack_zone_change_count
                && crate::cast_identity_v1::checked_printing(state, at - 1, receipt, parent.owner)
                    .is_ok_and(|known| known.is_none_or(|id| id == printing))
        })
}

/// A copy from before the copy records can resume on the stack and
/// record just its departure, or already have resolved with neither row.
fn legacy_show_batch_v1(state: &GameState, entered: usize, later: usize, limit: usize) -> bool {
    state.objects.iter().any(|(copy, card)| {
        let Some(origin) = card.spell_copy_origin else {
            return false;
        };
        if card.zone != Zone::Stack
            || card.zone_change_count != 0
            || card.card_def != origin.parent_card_def
            || !matches!(registered_route(card.card_def), Some(Route::ShowAndTell))
            || state
                .stack
                .iter()
                .any(|item| item.kind == StackItemKind::Spell && item.source == copy)
        {
            return false;
        }
        // A recorded creation has its own window. A surviving departure
        // must follow both entries and precede the first trigger target.
        // Storm records came later. Even an empty batch or a placement
        // without a batch proves copy recording had begun by that row.
        let kinds = [
            EventKindV1::SpellCopyCreatedV1,
            EventKindV1::SpellCopyCeasedV1,
            EventKindV1::StormTriggerPlacedV1,
            EventKindV1::StormCopiesCreatedV1,
            EventKindV1::StormCopyTargetsFinalizedV1,
        ];
        let mut recorded_from = state.engine.event_history.len();
        let mut departed = false;
        for (at, row) in state.engine.event_history.of_kinds_v2(&kinds) {
            // A full scan also visits unrelated rows, including the root cast.
            if !kinds.contains(&row.kind_v1()) {
                continue;
            }
            recorded_from = recorded_from.min(at);
            match row {
                CommittedEvent::SpellCopyCreatedV1 { copy: id, .. } if *id == copy => return false,
                CommittedEvent::SpellCopyCeasedV1 { copy: id, .. } if *id == copy => {
                    if departed || !(later < at && at < limit) {
                        return false;
                    }
                    departed = true;
                }
                _ => {}
            }
        }
        // An old copy can resume before a new response above it. In
        // that case the writer also records its eventual departure.
        // With neither row, both entries must predate the first record.
        (departed || later < recorded_from)
            && legacy_show_cast_v1(state, origin, entered, recorded_from)
    })
}

/// A later hand entry can supply a target of its own. Keep the two
/// entries together only if a common spell could have made both before
/// the triggers aimed. An earlier ability can outlive its source.
fn separate_hand_entry_v1(
    state: &GameState,
    entered: usize,
    later: usize,
    player: PlayerId,
    exile: usize,
) -> bool {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    let history = &state.engine.event_history;
    if (entered + 1..later).any(|i| {
        matches!(&history[i],
            CommittedEvent::MeddlingMageEntryV1 { journal }
            if matches!(journal.as_ref(), JournalV1::VialPaid { tap_at, .. } if *tap_at > entered)
        )
    }) {
        return true;
    }
    let Some(CommittedEvent::ZoneChange {
        from,
        controller_before,
        ..
    }) = history.get(entered)
    else {
        return false;
    };
    if !matches!(from, Zone::Stack | Zone::Hand) {
        return false;
    }
    let tap = |i: usize| {
        matches!(&history[i], CommittedEvent::Tap { object }
        if object_was_named_on_battlefield_at(state, *object, "Aether Vial", i)
            && zone_and_zcc_at(state, *object, entered) == zone_and_zcc_at(state, *object, i))
    };
    // An activation between entries rules out a synchronous hand batch.
    let mut intervening_entry = false;
    for i in entered + 1..later {
        if tap(i) {
            return true;
        }
        if matches!(
            history[i],
            CommittedEvent::ZoneChange {
                from: Zone::Hand,
                to: Zone::Battlefield,
                ..
            }
        ) {
            intervening_entry = true;
        }
    }
    if *from != Zone::Hand {
        return false;
    }
    let limit = (later + 1..exile)
        .find(|&i| matches!(history[i], CommittedEvent::Targeted { .. }))
        .unwrap_or(exile);
    // Show and Tell takes at most one card from each hand. Multiple
    // Through the Breach effects can be spliced onto one Arcane spell.
    let same_hand = *controller_before == player;
    if same_hand && [entered, later].into_iter().any(|i| {
        matches!(&history[i], CommittedEvent::ZoneChange { object, .. }
            if physical_printing_v1(state, *object)
                .and_then(|id| CARD_DEFS.get(usize::from(id)))
                .is_some_and(|def| !crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def(def)))
    }) {
        return true;
    }
    let recorded = (0..entered).any(|at| {
        let printing = match &history[at] {
            CommittedEvent::PublishedCastIdentityV1 { receipt } => {
                state.objects.try_get(receipt.spell).and_then(|card| {
                    crate::cast_identity_v1::checked_printing(state, at, receipt, card.owner)
                        .ok()
                        .flatten()
                })
            }
            CommittedEvent::SpellCopyCreatedV1 { origin, .. } => {
                if copy_announcement_v1(state, at, limit).is_none() {
                    return false;
                }
                Some(origin.parent_card_def)
            }
            // An older cast with no printing receipt still has to span
            // both entries and leave before the trigger aims.
            CommittedEvent::SpellCast { spell, .. }
                if !matches!(
                    at.checked_sub(1).and_then(|i| history.get(i)),
                    Some(CommittedEvent::PublishedCastIdentityV1 { .. })
                ) =>
            {
                let Some((Zone::Stack, generation)) = zone_and_zcc_at(state, *spell, at) else {
                    return false;
                };
                let link = (*spell, generation);
                return stack_incarnation_live_v1(state, link, entered)
                    && stack_incarnation_live_v1(state, link, later)
                    && !stack_incarnation_live_v1(state, link, limit);
            }
            _ => return false,
        };
        printing.is_none_or(|id| {
            if same_hand {
                CARD_DEFS
                    .get(usize::from(id))
                    .is_some_and(crate::eternal_pauper_e8b_v1::is_spliceable_arcane)
            } else {
                // With two hands, a third entry cannot belong to the
                // same Show, even if no earlier trigger chose a target.
                !intervening_entry && matches!(registered_route(id), Some(Route::ShowAndTell))
            }
        }) && spell_waiting_v1(state, at, entered) == Some(true)
            && spell_waiting_v1(state, at, later) == Some(true)
            && spell_waiting_v1(state, at, limit) == Some(false)
    });
    !recorded
        && (same_hand || intervening_entry || !legacy_show_batch_v1(state, entered, later, limit))
}

/// Aegis chooses its target as the entry trigger goes on the stack.
/// A later ability can target the same creature, so keep every possible
/// aim between the last spell below the trigger and the first above it.
fn aegis_entry_aim_v1(
    state: &GameState,
    source: ObjectLinkV4,
    creature: ObjectLinkV4,
    exile: usize,
) -> bool {
    // The caller has already established this incarnation at exile.
    let prior = &state.engine.event_history[..exile];
    let Some((entered, origin)) = prior
        .iter()
        .enumerate()
        .rev()
        .find_map(|(at, row)| match row {
            CommittedEvent::ZoneChange {
                object,
                from,
                to: Zone::Battlefield,
                ..
            } if *object == source.object => Some((at, Some(*from))),
            CommittedEvent::CreateToken { object, .. } if *object == source.object => {
                Some((at, None))
            }
            _ => None,
        })
    else {
        return false;
    };
    if !linked_exile_entry_possible_v1(state, source, entered, exile) {
        return false;
    }
    let mut start = entered + 1;
    let mut end = exile;
    enum LowerSpell {
        First,
        AfterFirst(usize),
        Closed,
    }
    let mut lower = LowerSpell::First;
    let mut aimed = None;
    for (at, row) in prior.iter().enumerate().skip(start) {
        if aegis_step_crossed_v1(row) {
            return false;
        }
        let item = match row {
            CommittedEvent::Targeted {
                targeting_stack_item,
                ..
            } => {
                // The lower spell can choose targets during its announcement.
                // A distinct item's target means this is a response.
                if aimed
                    .replace(*targeting_stack_item)
                    .is_some_and(|was| was != *targeting_stack_item)
                {
                    lower = LowerSpell::Closed;
                }
                continue;
            }
            CommittedEvent::ZoneChange {
                from: Zone::Hand,
                to: Zone::Battlefield,
                controller_before,
                ..
            } if separate_hand_entry_v1(state, entered, at, *controller_before, exile) => {
                end = end.min(at);
                lower = LowerSpell::Closed;
                continue;
            }
            // A permanent spell can have been below the effect that
            // put the Aegis into play. Its own entry trigger chooses a
            // target too late, even without a new cast in this window.
            CommittedEvent::ZoneChange {
                from: Zone::Stack,
                to: Zone::Battlefield,
                ..
            } => {
                end = end.min(at);
                lower = LowerSpell::Closed;
                continue;
            }
            CommittedEvent::ZoneChange {
                from: Zone::Stack, ..
            }
            | CommittedEvent::SpellCopyCeasedV1 { .. }
            | CommittedEvent::PrepareCopyCeasedV1 { .. } => {
                lower = LowerSpell::Closed;
                continue;
            }
            CommittedEvent::PublishedCastIdentityV1 { receipt } => receipt.stack_item_id,
            CommittedEvent::SpellCopyCreatedV1 { stack_item_id, .. } => *stack_item_id,
            _ => continue,
        };
        let below = at < end
            && aimed.take().is_none_or(|id| id == item)
            && match lower {
                LowerSpell::First => aegis_deferral_possible_v1(state, entered, origin, at, exile),
                // Etali can publish two casts before the deferred triggers.
                // The later card comes from the other player's library.
                LowerSpell::AfterFirst(first) => matches!(
                    (&prior[first], row),
                    (CommittedEvent::PublishedCastIdentityV1 { receipt: a },
                     CommittedEvent::PublishedCastIdentityV1 { receipt: b })
                        if second_etali_cast_possible_v1(state, first, a, b)
                ),
                LowerSpell::Closed => false,
            };
        lower = match lower {
            LowerSpell::First if below => LowerSpell::AfterFirst(at),
            _ => LowerSpell::Closed,
        };
        match spell_waiting_v1(state, at, exile) {
            Some(true) if !below => return false,
            Some(true) => start = at + 1,
            Some(false) if below => {
                end = end.min(lower_spell_removal_aim_v1(state, at, exile).unwrap_or(at));
            }
            Some(false) => end = end.min(at),
            None => return false,
        }
    }
    aegis_target_in_v1(state, &prior[start..end], creature).is_some()
}

/// Follow only the first move out of this exile. A retrieval before
/// departure (for instance by Karn) ends the link's claim on the card.
/// Otherwise the same departure returns it, possibly into a new exile.
fn aegis_return_possible_v1(
    state: &GameState,
    equipment: ObjectLinkV4,
    card: ObjectLinkV4,
    start: usize,
    movement: Option<(usize, Zone, Zone)>,
) -> bool {
    let history = &state.engine.event_history;
    let end = movement.map_or(history.len(), |(at, ..)| at);
    let rows = &history[start..end];
    let returns = |when, to| {
        to == Zone::Battlefield
            || (to == Zone::Exile
                && any_permanent_named_on_battlefield_at(
                    state,
                    crate::eternal_sideboard_s1a_v1::CONTAINMENT_PRIEST,
                    Some(card.object),
                    when,
                ))
    };
    let Some(left) = rows.iter().position(|row| {
        matches!(row, CommittedEvent::ZoneChange {
            object, from: Zone::Battlefield, ..
        } if *object == equipment.object)
    }) else {
        // An earlier retrieval to hand is possible. A direct return,
        // including a return replaced by Priest, needs this departure.
        return movement.is_none_or(|(when, _, to)| !returns(when, to));
    };
    if zone_and_zcc_before(state, equipment.object, start + left)
        != Some((Zone::Battlefield, equipment.zone_change_count))
    {
        return false;
    }
    // An older Journey ability on this incarnation returns through a
    // separate trigger. Its card can still be waiting when the source leaves.
    if link_had_name(state, equipment, "Journey to Nowhere") {
        return true;
    }
    let Some((when, Zone::Exile, to)) = movement else {
        return false;
    };
    if zone_and_zcc_before(state, card.object, when) != Some((Zone::Exile, card.zone_change_count))
    {
        return false;
    }
    if !returns(when, to) {
        return false;
    }
    // Other cards can return in the same commit. No player can respond
    // between the Equipment's departure and the return.
    !rows[left + 1..].iter().any(|row| {
        aegis_step_crossed_v1(row)
            || matches!(
                row,
                CommittedEvent::Targeted { .. }
                    | CommittedEvent::PublishedCastIdentityV1 { .. }
                    | CommittedEvent::SpellCast { .. }
                    | CommittedEvent::SpellCopyCreatedV1 { .. }
                    | CommittedEvent::PrepareCopyCeasedV1 { .. }
                    | CommittedEvent::SpellCopyCeasedV1 { .. }
                    | CommittedEvent::ZoneChange {
                        from: Zone::Stack,
                        ..
                    }
            )
    })
}

/// An old capture may have outlived its equipment. A form still saved
/// beneath Saheeli must come from the exact surviving Aegis at that rank.
fn aegis_borrow_at_v1(
    state: &GameState,
    donor: ObjectLinkV4,
    (original, borrowed, face): (u16, u16, u8),
    since: usize,
    at: usize,
    required: Option<ObjectLinkV4>,
) -> bool {
    let Some(def) = CARD_DEFS.get(usize::from(borrowed)) else {
        return false;
    };
    let recorded = |id| {
        crate::standard_cards_v1::had_card_def(state, donor.object, donor.zone_change_count, id)
    };
    if !recorded(original)
        || !recorded(borrowed)
        || !(def.has_type(crate::card_def::CardType::Creature)
            || crate::eternal_cube_c9c_v1::is_grist_card(def.name))
    {
        return false;
    }
    let Some(equipment) = card_id_by_name("Assimilation Aegis") else {
        return false;
    };
    // Check the Equipment at the copy, including after it has left play
    // in the save. An Aegis arriving only later cannot explain this copy.
    let source = |object| {
        let (Zone::Battlefield, generation) = zone_and_zcc_before(state, object, at)? else {
            return None;
        };
        let link = ObjectLinkV4 {
            object,
            zone_change_count: generation,
        };
        (object != donor.object
            && required.is_none_or(|matched| matched == link)
            && earlier_attachment_form_v1(state, link, equipment))
        .then_some(link)
    };
    let history = &state.engine.event_history[..at];
    if face != 0
        && history[since..].iter().rev().find_map(|event| match event {
            CommittedEvent::Transformed { object, face_index } if *object == donor.object => {
                Some(*face_index)
            }
            _ => None,
        }) != Some(face)
    {
        return false;
    }
    history.iter().enumerate().any(|(i, event)| {
        let CommittedEvent::ZoneChange {
            object,
            from,
            to: Zone::Exile,
            ..
        } = event
        else {
            return false;
        };
        let Some(card) = state.objects.try_get(*object) else {
            return false;
        };
        let Some((Zone::Exile, generation)) = zone_and_zcc_at(state, *object, i) else {
            return false;
        };
        if card.v4.is_token
            || physical_printing_v1(state, *object).or_else(|| {
                crate::standard_cards_v1::stacked_printing_after_exile(
                    state,
                    ObjectLinkV4 {
                        object: *object,
                        zone_change_count: card.zone_change_count,
                    },
                    generation,
                )
            }) != Some(borrowed)
        {
            return false;
        }
        let Some(prior) = generation.checked_sub(1) else {
            return false;
        };
        // Either the original record or its Banishing Light receipt
        // can bind the exile to one source after the card has left.
        let mut links = state.engine.linked_exile_records.iter().filter(|record| {
            record.exiled == *object && record.exiled_zone_change_count == generation
        });
        let stored_return = links.next();
        let banishing = state
            .engine
            .event_history
            .of_kinds_v2(&[EventKindV1::BanishingLinkInstalledV1])
            .find_map(|(_, event)| match event {
                CommittedEvent::BanishingLinkInstalledV1 {
                    record,
                    exile_history_index,
                    ..
                } if *exile_history_index == i as u64 => Some(record),
                _ => None,
            });
        if links.next().is_some()
            || banishing.is_some_and(|r| {
                r.exiled != *object
                    || r.exiled_zone_change_count != generation
                    || stored_return.is_some_and(|live| live != r)
                    || Some(r.source.card_def) != card_id_by_name("Banishing Light")
            })
        {
            return false;
        }
        let record = stored_return.or(banishing);
        if record.is_some_and(|r| !matching_exile_record_v1(state, r, *from, borrowed)) {
            return false;
        }
        let retained = record.map(|r| ObjectLinkV4 {
            object: r.source.source,
            zone_change_count: r.source.zone_change_count,
        });
        // An independent departure receipt outlives the return record.
        // Only Journey, Fiend and Sculler write one for the linked card.
        let departure = state
            .engine
            .event_history
            .of_kinds_v2(&[EventKindV1::LinkedExileDepartureV1])
            .any(|(_, event)| {
                matches!(event, CommittedEvent::LinkedExileDepartureV1 { exiled, .. }
                    if exiled.object == *object && exiled.zone_change_count == generation)
            });
        let victim = ObjectLinkV4 {
            object: *object,
            zone_change_count: prior,
        };
        // The exiled card must still be available for the attachment
        // trigger. Karn can take it to hand without ending the borrow.
        let start = i + 1;
        let movement = state.engine.event_history[start..]
            .iter()
            .enumerate()
            .find_map(|(offset, row)| match row {
                CommittedEvent::ZoneChange {
                    object: moved,
                    from,
                    to,
                    ..
                } if moved == object => Some((start + offset, *from, *to)),
                _ => None,
            });
        let end = movement.map_or(at, |(when, ..)| at.min(when));
        let direct_return =
            *from == Zone::Battlefield && !def.has_type(crate::card_def::CardType::Land);
        let window = &history[start..end];
        let equipped = aegis_target_in_v1(state, window, donor);
        let skydiver =
            || link_had_name(state, donor, crate::eternal_cube_c8c_v1::THIEVING_SKYDIVER);
        if equipped.is_none() && !skydiver() {
            return false;
        }
        let eligible = |aegis: ObjectId| {
            source(aegis).filter(|&link| {
                let present = |when| {
                    zone_and_zcc_before(state, aegis, when)
                        == Some((Zone::Battlefield, link.zone_change_count))
                };
                if !present(i)
                    || (direct_return
                        && !aegis_return_possible_v1(
                            state,
                            link,
                            ObjectLinkV4 {
                                object: *object,
                                zone_change_count: generation,
                            },
                            start,
                            movement,
                        ))
                    || aegis_elsewhere_at_entry_v1(state, link, donor, at)
                {
                    return false;
                }
                // The linked card may have moved again, including to hand
                // via Karn. A return record lasts until the equipment's
                // departure. Old Cauldron exiles from the graveyard used
                // only the card's own exiled_by link.
                if stored_return.is_none()
                    && *from != Zone::Graveyard
                    && crate::state::battlefield_incarnation_holds(state, link)
                {
                    return false;
                }
                if departure {
                    let possible = |id: u16| {
                        CARD_DEFS.get(usize::from(id)).is_some_and(|def| {
                            matches!(
                                (*from, def.name),
                                (Zone::Battlefield, "Journey to Nowhere")
                                    | (Zone::Hand, "Mesmeric Fiend" | "Tidehollow Sculler")
                            )
                        })
                    };
                    if !record.map_or_else(
                        || {
                            crate::standard_cards_v1::had_card_def_matching(
                                state,
                                aegis,
                                link.zone_change_count,
                                possible,
                            )
                        },
                        |r| possible(r.source.card_def),
                    ) {
                        return false;
                    }
                }
                if banishing.is_none() {
                    let targeted =
                        *from == Zone::Battlefield && aegis_entry_aim_v1(state, link, victim, i);
                    if !targeted && !previous_exile_ability_v1(state, link, *from) {
                        return false;
                    }
                }
                let Some(since) = aegis_host_window_v1(state, link, donor, start, at) else {
                    return false;
                };
                aegis_attachment_possible_v1(state, link, since, at, |lo, hi| {
                    let hi = hi.min(end);
                    if lo >= hi {
                        return false;
                    }
                    // Reuse the last equip candidate when it lies in this
                    // interval. An anonymous later aim cannot mask an older one.
                    if let Some(last) = equipped.map(|offset| start + offset) {
                        if last >= lo
                            && (last < hi
                                || aegis_target_in_v1(state, &history[lo..hi], donor).is_some())
                        {
                            return true;
                        }
                    }
                    // A kicked Skydiver targets the Equipment, not the host.
                    skydiver()
                        && aegis_target_in_v1(state, &history[lo..hi], link).is_some_and(|offset| {
                            zone_and_zcc_before(state, donor.object, lo + offset)
                                == Some((Zone::Battlefield, donor.zone_change_count))
                        })
                })
            })
        };
        // The return link can outlast the card's stay in exile. While
        // both links survive they must name the same Equipment.
        if card.zone == Zone::Exile && card.zone_change_count == generation {
            return card.v4.exiled_by.is_some_and(|link| {
                retained.is_none_or(|other| other == link) && eligible(link.object) == Some(link)
            });
        }
        if let Some(link) = retained {
            return eligible(link.object) == Some(link);
        }
        state.objects.iter().any(|(id, _)| eligible(id).is_some())
    })
}

/// A Metamorph that entered as Woodland or acquired it through Stage
/// can activate the land itself. The later copy hides the Vintage grant,
/// even for the same printing. A cast needs a possible model at entry.
/// A return has the earlier copy's exact receipt.
fn metamorph_woodland_at_v1(
    state: &GameState,
    host: ObjectLinkV4,
    copied: u16,
    face: u8,
    at: usize,
) -> bool {
    let Some(woodland) = card_id_by_name("Shifting Woodland") else {
        return false;
    };
    if ![woodland, copied].into_iter().all(|id| {
        crate::standard_cards_v1::had_card_def(state, host.object, host.zone_change_count, id)
    }) {
        return false;
    }
    let Some(entered) = latest_battlefield_entry(state, host.object, at) else {
        return false;
    };
    if zone_and_zcc_at(state, host.object, entered)
        != Some((Zone::Battlefield, host.zone_change_count))
    {
        return false;
    }
    let history = &state.engine.event_history;
    let prior = noncast_entry_link(state, host, at);
    if prior.is_none() {
        let Some(live) = state.objects.try_get(host.object) else {
            return false;
        };
        let Some(metamorph) = card_id_by_name("Phyrexian Metamorph") else {
            return false;
        };
        if !matches!(history[entered], CommittedEvent::ZoneChange { from: Zone::Stack, .. })
            || !history[..entered].iter().enumerate().any(|(i, row)| {
                matches!(row, CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.spell == host.object
                        && receipt.stack_zone_change_count.checked_add(1) == Some(host.zone_change_count)
                        && crate::cast_identity_v1::checked_printing(state, i, receipt, live.owner)
                            == Ok(Some(metamorph)))
            })
        {
            return false;
        }
    }
    let possible = |id: u16, name: &str| {
        prior.map_or_else(
            || any_permanent_named_on_battlefield_at(state, name, Some(host.object), entered),
            |receipt| receipt.copied.card_def == id,
        )
    };
    let first = if possible(woodland, "Shifting Woodland") {
        entered + 1
    } else {
        let Some(stage) = card_id_by_name("Thespian's Stage") else {
            return false;
        };
        if !possible(stage, "Thespian's Stage") {
            return false;
        }
        let Some(start) =
            stage_definition_start_v1(state, host, stage, woodland, 0, entered + 1, at)
        else {
            return false;
        };
        start
    };
    let since = history[first..at]
        .iter()
        .rposition(|ev| matches!(ev, CommittedEvent::UpkeepBegan { .. }))
        .map_or(first, |offset| first + 1 + offset);
    woodland_lifetime_matches_v1(state, host, since, at)
        && woodland_form_possible_v1(state, host, copied, face, since, at, None)
}

/// Check the modifiers inherited by a receiver. Installation, including a
/// covered token's own receipt, always uses the original modifiers. A later
/// receiver can instead see the normal exiled printing where the evidence
/// supports that form at capture.
/// In either case the receiver applies its own exceptions to what it saw.
fn captured_mods_match_v1(
    state: &GameState,
    donor: ObjectLinkV4,
    at: usize,
    printing: (u16, u8, bool),
    installed: &C8bCopyModsV1,
    accepts: impl Fn(&C8bCopyModsV1) -> bool,
) -> bool {
    if accepts(installed) {
        return true;
    }
    let (card_def, face, prototype) = printing;
    if prototype || installed.is_empty() {
        return false;
    }
    let saheeli = || {
        state.engine.event_history[..at]
            .iter()
            .rev()
            .take_while(|ev| !saheeli_expired_v1(ev))
            .any(|ev| {
                matches!(ev,
                    CommittedEvent::CopyEntryProvenanceV1 { journal }
                        if matches!(journal.as_ref(), ProvenanceV1::SaheeliApplied { host, .. }
                            if *host == donor)
                )
            })
    };
    if !(overwriting_definition_at_v1(state, donor, card_def, card_def, face, 0, at)
        || (installed.added_artifact
            && !saheeli()
            && metamorph_woodland_at_v1(state, donor, card_def, face, at)))
    {
        return false;
    }
    // Absorbing Man's own exception is supplied by C8c. It is only
    // replaced on this path if Saheeli has taken over that host.
    if has_unexpired_absorbing_before(state, donor, at) && !saheeli() {
        return false;
    }
    // A borrowed printing hides the donor's Vintage exception too.
    // Any exception of the new receiver is applied to the visible form
    // by that receiver, independently of the donor's entry record.
    accepts(&C8bCopyModsV1::default())
}

/// Saheeli and Vaultborn each add Artifact after taking the donor's form.
fn artifact_capture_matches_v1(
    state: &GameState,
    donor: ObjectLinkV4,
    at: usize,
    installed: &C8bCopyModsV1,
    values: &CopiableValuesV1,
) -> bool {
    captured_mods_match_v1(
        state,
        donor,
        at,
        (values.card_def, values.face_index, values.prototyped),
        installed,
        |visible| {
            let mut expected = visible.clone();
            expected.added_artifact = true;
            values.mods == expected
        },
    )
}

/// For the same printing, only a recorded normal borrow can hide a
/// prototype. A borrow can never supply a missing prototype. Check the
/// borrow at capture, since the equipment can enter or leave afterward.
fn prototype_capture_matches_v1(
    state: &GameState,
    donor: ObjectLinkV4,
    at: usize,
    card_def: u16,
    face: u8,
    installed: bool,
    captured: bool,
) -> bool {
    installed == captured
        || (installed
            && !captured
            && overwriting_definition_at_v1(state, donor, card_def, card_def, face, 0, at))
}

/// Compare a later receiver with the values installed on this donor. Aegis
/// exposes the exiled printing at its normal cost and size, while the host
/// keeps its own prototype marker for reversion.
fn installed_donor_matches_v1(
    state: &GameState,
    donor: ObjectLinkV4,
    at: usize,
    installed: (usize, &CopiableValuesV1),
    card_def: u16,
    face_index: u8,
    prototyped: Option<bool>,
) -> bool {
    let (start, values) = installed;
    if values.card_def == card_def {
        return prototyped.is_none_or(|p| {
            prototype_capture_matches_v1(
                state,
                donor,
                at,
                card_def,
                face_index,
                values.prototyped,
                p,
            )
        }) && face_after_transforms_between(
            state,
            donor.object,
            values.face_index,
            start + 1,
            at,
        ) == Some(face_index);
    }
    prototyped != Some(true)
        && overwriting_definition_at_v1(
            state,
            donor,
            values.card_def,
            card_def,
            face_index,
            start + 1,
            at,
        )
}

fn donor_def_and_face_match(
    state: &GameState,
    donor: ObjectLinkV4,
    at: usize,
    card_def: u16,
    face_index: u8,
    prototyped: Option<bool>,
    depth: u8,
) -> bool {
    if depth > 8 || face_index > 1 {
        return false;
    }
    let Some(def) = crate::card_def::CARD_DEFS.get(usize::from(card_def)) else {
        return false;
    };
    if face_index == 1 && def.transform_face.is_none() {
        return false;
    }
    if !link_could_have_card_def(state, donor, card_def) {
        return false;
    }
    let Some(live) = state.objects.try_get(donor.object) else {
        return false;
    };
    if !live.v4.is_token && has_token_origin_v1(state, donor.object) {
        return false;
    }
    if let Some(applied) = saheeli_applied_at_entry(state, donor, at, depth + 1) {
        return installed_donor_matches_v1(
            state, donor, at, applied, card_def, face_index, prototyped,
        );
    }
    let history = &state.engine.event_history[..at];
    // If `donor` has an active `AbsorbingCopyApplied` at `at`, authenticate it
    // and bind `card_def` and `face_index` to that exact copy.
    for (abs_at, ev) in history.iter().enumerate().rev() {
        let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
            continue;
        };
        let ProvenanceV1::AbsorbingCopyApplied {
            host,
            donor: abs_donor,
            until_turn_of,
            card_def: abs_def,
            face_index: abs_face,
            added_artifact,
            stack_item,
        } = journal.as_ref()
        else {
            continue;
        };
        if *host != donor {
            continue;
        }
        if absorbing_expired_before_v1(state, *until_turn_of, abs_at + 1, at) {
            break;
        }
        if !validate_absorbing_provenance(
            state,
            abs_at,
            *host,
            *abs_donor,
            *until_turn_of,
            *abs_def,
            *abs_face,
            *added_artifact,
            *stack_item,
            depth + 1,
        ) {
            return false;
        }
        // The upkeep receipt binds the underlying artifact. A later
        // Aegis equip can replace the exposed definition while Absorbing
        // Man keeps its copy exceptions and battlefield incarnation.
        return if *abs_def == card_def {
            face_after_transforms_between(state, donor.object, *abs_face, abs_at + 1, at)
                == Some(face_index)
        } else {
            overwriting_definition_at_v1(
                state,
                donor,
                *abs_def,
                card_def,
                face_index,
                abs_at + 1,
                at,
            )
        };
    }
    // A receiver that captured prototype status also witnesses this
    // entry copy after its donor leaves. The intervening Saheeli and
    // Absorbing Man layers have their own branches above.
    let entry = history.iter().enumerate().rev().find_map(|(i, ev)| {
        let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
            return None;
        };
        let ProvenanceV1::EntryCopyApplied { host, values, .. } = journal.as_ref() else {
            return None;
        };
        (*host == donor).then_some((i, values))
    });
    if entry.is_none()
        && crate::eternal_vintage_v1::anonymous_metamorph_is_exact(card_def)
        && !anonymous_origin_at_entry(state, donor, card_def, at)
    {
        return false;
    }
    let mut origin = entry;
    if live.v4.is_token {
        // A receipt is found by its token's object over the complete
        // history (`token_copy_receipt_of_v1`). One naming the object under
        // another generation contradicts the token (the writer records
        // generation 0), so it is refused, not passed over as if the token
        // had no receipt (reviews of PR #1173 at 12afcb5ff, finding 1, and
        // edfd38332, finding 3).
        let Some(receipt_at) = token_copy_receipt_of_v1(state, donor.object, at) else {
            return false;
        };
        if let Some((tok, tok_create_at, tok_values)) = receipt_at.and_then(
            |receipt_at| match state.engine.event_history.get(receipt_at) {
                Some(event::CommittedEvent::CopyEntryProvenanceV1 { journal }) => {
                    match journal.as_ref() {
                        ProvenanceV1::TokenCopyCreated {
                            token,
                            create_at,
                            values,
                            ..
                        } => Some((*token, *create_at, values)),
                        _ => None,
                    }
                }
                _ => None,
            },
        ) {
            // A saved creation index at or past `at` is refused before the
            // window below is built, so it never overflows.
            if tok != donor || tok_create_at >= at {
                return false;
            }
            match entry {
                // An as-enters copy (a Phantasmal Image token) followed the
                // creation: the receipt, written before it, describes the
                // creation, and the entry application bound above describes
                // the values in use (round 7 of PR #1173, ruling of 22:21Z).
                Some((entry_at, _)) => {
                    if receipt_at.is_none_or(|receipt_at| receipt_at >= entry_at)
                        || !matches!(
                            state.engine.event_history.get(tok_create_at),
                            Some(event::CommittedEvent::CreateToken { object, token_def, .. })
                                if *object == donor.object && *token_def == tok_values.card_def
                        )
                    {
                        return false;
                    }
                }
                None => origin = Some((tok_create_at, tok_values)),
            }
        }
    }
    if let Some(installed) = origin {
        if !installed_donor_matches_v1(
            state, donor, at, installed, card_def, face_index, prototyped,
        ) {
            return false;
        }
        if installed.1.card_def != card_def {
            return true;
        }
    }
    if !crate::state::battlefield_incarnation_holds(state, donor) {
        return true;
    }
    // This capture predates any current Saheeli overlay. Phasing preserves
    // both the incarnation and the marker underneath that overlay. Aegis
    // can hide it when the captured printing does not have a prototype.
    let saved =
        read_state(state).and_then(|c8b| c8b.saheeli_copies.iter().find(|c| c.host == donor));
    if crate::eternal_pauper_pf2c_v1::prototype_profile(def).is_some() {
        let marker = state.eternal_v1.as_ref().is_some_and(|et| {
            if saved.is_some() {
                et.pf2c.saheeli_prev_prototyped.contains(&donor)
            } else {
                et.pf2c.prototyped_permanents.contains(&donor)
            }
        });
        if prototyped.is_some_and(|p| {
            !prototype_capture_matches_v1(state, donor, at, card_def, face_index, marker, p)
        }) {
            return false;
        }
    }
    // An Aegis above Saheeli changes the visible form, never her save.
    if (saved.is_some()
        || (live.zone == crate::state::Zone::Battlefield
            && !crate::standard_cards_v1::active_aegis_copy(state, donor.object)
            && !crate::eternal_legacy_e7a_v1::active_copy(state, donor.object)))
        && !crate::eternal_cube_c8c_v1::active_copy(state, donor.object)
    {
        if let Some(row) = saved {
            let start = latest_battlefield_entry(state, donor.object, at).map_or(0, |i| i + 1);
            if let Some(matches) = saved_lower_copy_v1(state, row, card_def, start) {
                return matches;
            }
        }
        // The host may have been covered by Saheeli only after this
        // capture. Her saved definition and face then play exactly the
        // same role as the uncovered values. An earlier Aegis equip can
        // have ended before she saved them.
        let (underlying, face) = saved
            .map(|c| (c.card_def, c.face_index))
            .unwrap_or((live.card_def, live.v4.face_index));
        if underlying != card_def {
            let since = latest_battlefield_entry(state, donor.object, at).map_or(0, |i| i + 1);
            return origin.is_none()
                && (overwriting_definition_at_v1(
                    state, donor, underlying, card_def, face_index, since, at,
                ) || (prototyped != Some(true)
                    && expired_woodland_form_v1(
                        state, donor, underlying, card_def, face_index, since, at,
                    )));
        }
        if reconstruct_face_at_entry(state, donor.object, face, at) != Some(face_index) {
            return false;
        }
    }
    true
}

/// The checks of a Saheeli, Sublime Artificer -2 record at `saheeli_at`
/// that read the record and its own history only, never another copy's
/// provenance (round 7 of PR #1173, the lead's corrections of 20:58Z): its
/// identity in bounds and unshared, its source a loyalty ability of Saheeli on
/// the battlefield owned by her live owner, an artifact-adding copy of
/// structurally possible values (`token_copy_values_structurally_valid_v1`:
/// definition, face, modifications, prototype) onto a host that had the
/// copied definition, host and model on the battlefield there, one
/// activation of that Saheeli per turn, its exact ordered host and model
/// target pair by her controller within the turn, sorcery timing, and,
/// while that turn lasts, Saheeli's recorded use of the ability.
/// `validate_saheeli_provenance` adds the model's binding.
fn saheeli_application_direct_v1(
    state: &GameState,
    saheeli_at: usize,
    source: AbilitySourceContractV4,
    stack_item: crate::ids::StackItemId,
    host: ObjectLinkV4,
    model: ObjectLinkV4,
    values: &CopiableValuesV1,
) -> bool {
    if host.object == model.object
        || source.zone != crate::state::Zone::Battlefield
        || state
            .objects
            .try_get(source.source)
            .is_none_or(|live| live.owner != source.owner)
        || !values.mods.added_artifact
        || !stack_item_in_bounds(state, stack_item, Some(source.source))
        || stack_item_collides_in_history(state, stack_item, saheeli_at, true)
        || card_id_by_name(crate::eternal_cube_c8b_v1::SAHEELI) != Some(source.card_def)
        || zone_and_zcc_at(state, host.object, saheeli_at)
            != Some((crate::state::Zone::Battlefield, host.zone_change_count))
        || zone_and_zcc_at(state, model.object, saheeli_at)
            != Some((crate::state::Zone::Battlefield, model.zone_change_count))
        || !crate::standard_cards_v1::had_card_def(
            state,
            host.object,
            host.zone_change_count,
            values.card_def,
        )
    {
        return false;
    }
    // A known definition, its face, modifications and prototype as the
    // writer can record them (round 7, ruling of 21:19Z).
    if !token_copy_values_structurally_valid_v1(values) {
        return false;
    }
    // Planeswalker loyalty abilities can be activated at most once per turn per
    // battlefield incarnation (CR 606.3). Reject duplicate SaheeliApplied
    // receipts for the same Saheeli incarnation in the same turn.
    let (turn_start, turn_end) = turn_window_containing(state, saheeli_at);
    if state.engine.event_history[turn_start..turn_end]
        .iter()
        .enumerate()
        .any(|(offset, ev)| {
            let idx = turn_start + offset;
            idx != saheeli_at
                && matches!(
                    ev,
                    event::CommittedEvent::CopyEntryProvenanceV1 { journal }
                        if matches!(
                            journal.as_ref(),
                            ProvenanceV1::SaheeliApplied {
                                source: other_source,
                                ..
                            } if other_source.source == source.source
                                && other_source.zone_change_count == source.zone_change_count
                        )
                )
        })
    {
        return false;
    }
    // No `Targeted` event for `stack_item` may appear after `saheeli_at`, nor
    // with a mismatched controller anywhere in history.
    if state.engine.event_history[saheeli_at + 1..]
        .iter()
        .any(|ev| {
            matches!(
                ev,
                event::CommittedEvent::Targeted {
                    targeting_stack_item,
                    ..
                } if *targeting_stack_item == stack_item
            )
        }) || state.engine.event_history[..saheeli_at].iter().any(|ev| {
        matches!(
            ev,
            event::CommittedEvent::Targeted {
                targeting_stack_item,
                targeting_controller,
                ..
            } if *targeting_stack_item == stack_item && *targeting_controller != source.controller
        )
    }) {
        return false;
    }
    // Bind slot 0 = host and slot 1 = model via the exact slot-ordered
    // `Targeted` pair committed when this Saheeli activation announced/retargeted.
    let targets: Vec<(usize, ObjectId, u32)> = state.engine.event_history[..saheeli_at]
        .iter()
        .enumerate()
        .filter_map(|(at, ev)| match ev {
            event::CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item,
                targeting_controller,
            } if *targeting_stack_item == stack_item
                && *targeting_controller == source.controller =>
            {
                Some((at, *target, *target_zone_change_count))
            }
            _ => None,
        })
        .collect();
    if targets.len() < 2 || !targets.len().is_multiple_of(2) {
        return false;
    }
    let first_target_at = targets[0].0;
    let slot0 = targets[targets.len() - 2];
    let slot1 = targets[targets.len() - 1];
    if slot0.1 != host.object
        || slot0.2 != host.zone_change_count
        || slot1.1 != model.object
        || slot1.2 != model.zone_change_count
        || slot0.0.checked_add(1) != Some(slot1.0)
        || has_upkeep_between(state, first_target_at + 1, saheeli_at)
        || zone_and_zcc_at(state, source.source, first_target_at)
            != Some((crate::state::Zone::Battlefield, source.zone_change_count))
        || !object_was_named_on_battlefield_at(
            state,
            source.source,
            crate::eternal_cube_c8b_v1::SAHEELI,
            first_target_at,
        )
    {
        return false;
    }
    // The activation's place among the casts is its first `Targeted` record
    // in history, never its `StackItemId` number: a B21 rebuild renumbers
    // stack identities consistently but may reverse their order (#1151).
    // Casts published after that record came later; none shares the
    // activation's identity (`stack_item_collides_in_history`). Every cast
    // published before it had left the stack by then: sorcery-speed timing
    // (CR 606.3: Saheeli's loyalty ability cannot be activated while a cast
    // spell is still on the stack). A spell leaves by its card's move off the
    // stack; a Prepare copy, cast from exile, ceases with no move and records
    // its departure by its own cast identity (`PrepareCopyCeasedV1`).
    for (cast_idx, ev) in state.engine.event_history[..first_target_at]
        .iter()
        .enumerate()
    {
        let event::CommittedEvent::PublishedCastIdentityV1 { receipt } = ev else {
            continue;
        };
        let spell_left_before = state.engine.event_history[cast_idx + 1..first_target_at]
            .iter()
            .any(|later| match later {
                event::CommittedEvent::ZoneChange {
                    object,
                    from: crate::state::Zone::Stack,
                    ..
                } => *object == receipt.spell,
                event::CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => {
                    *stack_item_id == receipt.stack_item_id
                }
                _ => false,
            });
        if !spell_left_before {
            return false;
        }
    }
    // Same-turn live activation check on Saheeli herself.
    if !has_upkeep_between(state, saheeli_at + 1, state.engine.event_history.len())
        && state.step != crate::state::Step::Untap
    {
        if let Some(saheeli_live) = state.objects.try_get(source.source) {
            if saheeli_live.zone == crate::state::Zone::Battlefield
                && saheeli_live.zone_change_count == source.zone_change_count
                && !saheeli_live.v4.ability_uses_this_turn.iter().any(|entry| {
                    entry.ability_kind == crate::state::AbilityKindV4::Activated
                        && entry.ability_index == 0
                        && entry.uses > 0
                })
            {
                return false;
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn validate_saheeli_provenance(
    state: &GameState,
    saheeli_at: usize,
    source: AbilitySourceContractV4,
    stack_item: crate::ids::StackItemId,
    host: ObjectLinkV4,
    model: ObjectLinkV4,
    values: &CopiableValuesV1,
    depth: u8,
) -> bool {
    if depth > 8
        || !saheeli_application_direct_v1(
            state, saheeli_at, source, stack_item, host, model, values,
        )
    {
        return false;
    }
    // Bind `values` to `model` at `saheeli_at`.
    if !donor_def_and_face_match(
        state,
        model,
        saheeli_at,
        values.card_def,
        values.face_index,
        Some(values.prototyped),
        depth + 1,
    ) {
        return false;
    }
    let Some(expected_mods) = authenticated_mods_for_link(state, model, saheeli_at, depth + 1)
    else {
        return false;
    };
    if !artifact_capture_matches_v1(state, model, saheeli_at, &expected_mods, values) {
        return false;
    }
    let host_still_same = state.objects.try_get(host.object).is_some_and(|live| {
        live.zone == crate::state::Zone::Battlefield
            && live.zone_change_count == host.zone_change_count
    });
    if host_still_same && !has_cleanup_boundary_after(state, saheeli_at) {
        if !crate::eternal_cube_c8b_v1::has_saheeli_copy(state, host.object) {
            return false;
        }
        let overwritten_later = state.engine.event_history[saheeli_at + 1..]
            .iter()
            .enumerate()
            .any(|(offset, ev)| {
                let later_at = saheeli_at + 1 + offset;
                let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
                    return false;
                };
                let ProvenanceV1::SaheeliApplied {
                    source: ls,
                    stack_item: li,
                    host: lh,
                    model: lm,
                    values: lv,
                } = journal.as_ref()
                else {
                    return false;
                };
                *lh == host
                    && validate_saheeli_provenance(
                        state,
                        later_at,
                        *ls,
                        *li,
                        *lh,
                        *lm,
                        lv,
                        depth + 1,
                    )
            });
        if !overwritten_later
            && !crate::standard_cards_v1::active_aegis_copy(state, host.object)
            && !crate::eternal_cube_c8c_v1::is_absorbing_copy(state, host.object)
            && !crate::eternal_legacy_e7a_v1::active_copy(state, host.object)
        {
            let Some(live_vals) = capture_battlefield_copiable_values(state, host.object) else {
                return false;
            };
            if live_vals.card_def != values.card_def
                || live_vals.mods != values.mods
                || live_vals.prototyped != values.prototyped
                || live_vals.copied_end_step_sacrifices_v1 != values.copied_end_step_sacrifices_v1
                || live_vals.copied_nightmare_v1 != values.copied_nightmare_v1
                || reconstruct_face_at_entry(state, host.object, live_vals.face_index, saheeli_at)
                    != Some(values.face_index)
            {
                return false;
            }
        }
    }
    true
}

/// Authenticates the latest Saheeli, Sublime Artificer `-2` resolution covering
/// exact slot-0 `host_link` as of `before`, without an intervening expiration.
/// Never accepts a post-entry record or a slot-1 model target.
fn saheeli_applied_at_entry(
    state: &GameState,
    host_link: ObjectLinkV4,
    before: usize,
    depth: u8,
) -> Option<(usize, &CopiableValuesV1)> {
    if depth > 8 {
        return None;
    }
    for (at, ev) in state.engine.event_history[..before]
        .iter()
        .enumerate()
        .rev()
    {
        if saheeli_expired_v1(ev) {
            break;
        }
        let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
            continue;
        };
        let ProvenanceV1::SaheeliApplied {
            source,
            stack_item,
            host,
            model,
            values,
        } = journal.as_ref()
        else {
            continue;
        };
        if *host != host_link {
            continue;
        }
        return validate_saheeli_provenance(
            state,
            at,
            *source,
            *stack_item,
            *host,
            *model,
            values,
            depth,
        )
        .then_some((at, values));
    }
    None
}

fn has_valid_post_entry_saheeli(state: &GameState, host_link: ObjectLinkV4, entry: usize) -> bool {
    for (offset, ev) in state.engine.event_history[entry + 1..]
        .iter()
        .enumerate()
        .rev()
    {
        if saheeli_expired_v1(ev) {
            break;
        }
        let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
            continue;
        };
        let ProvenanceV1::SaheeliApplied {
            source,
            stack_item,
            host,
            model,
            values,
        } = journal.as_ref()
        else {
            continue;
        };
        if *host != host_link {
            continue;
        }
        let at = entry + 1 + offset;
        return validate_saheeli_provenance(
            state,
            at,
            *source,
            *stack_item,
            *host,
            *model,
            values,
            0,
        );
    }
    false
}

fn link_had_name(state: &GameState, link: ObjectLinkV4, name: &str) -> bool {
    let Some(target_id) = card_id_by_name(name) else {
        return false;
    };
    link_could_have_card_def(state, link, target_id)
}

fn noncast_entry_link(
    state: &GameState,
    link: ObjectLinkV4,
    before: usize,
) -> Option<&crate::eternal_sideboard_s1b_v1::meddling_mage_entry::MetamorphCopyV1> {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    if !cfg!(feature = "eternal-fixtures") {
        return None;
    }
    state
        .engine
        .event_history
        .of_kinds_v2(&[crate::event_history_v1::EventKindV1::MeddlingMageEntryV1])
        .take_while(|(at, _)| *at < before)
        .find_map(|(at, event)| {
            let crate::event::CommittedEvent::MeddlingMageEntryV1 { journal } = event else {
                return None;
            };
            let JournalV1::MetamorphCopied {
                entrant,
                copy,
                entry_history_index,
            } = journal.as_ref()
            else {
                return None;
            };
            (entry_history_index.checked_add(1) == Some(at)
                && entrant.source == link.object
                && entrant.zone_change_count == link.zone_change_count
                && copy.physical.zone != crate::state::Zone::Stack)
                .then_some(copy)
        })
}

fn absorbing_mods(added_artifact: bool) -> C8bCopyModsV1 {
    let mut mods = C8bCopyModsV1 {
        added_artifact,
        override_name: Some(crate::eternal_cube_c8c_v1::ABSORBING_MAN.to_string()),
        base_pt: Some((4, 4)),
        added_creature: true,
        added_legendary: true,
        added_vigilance: true,
        ..Default::default()
    };
    mods.merge_subtypes(&[Subtype::Human, Subtype::Villain]);
    mods
}

fn spider_man_mods() -> C8bCopyModsV1 {
    let mut mods = C8bCopyModsV1 {
        override_name: Some(crate::eternal_cube_c8b_v1::SUPERIOR_SPIDER_MAN.to_string()),
        base_pt: Some((4, 4)),
        ..Default::default()
    };
    mods.merge_subtypes(&[Subtype::Spider, Subtype::Human, Subtype::Hero]);
    mods
}

/// The receipt of the token `object` used at history index `use_at`,
/// searched over the complete history (review of PR #1173 at edfd38332,
/// finding 3): `Some(None)` when no `TokenCopyCreated` record names the
/// object (an ordinary token), `Some(Some(at))` when exactly one does and it
/// precedes the use, and None when two do or the one does not precede the
/// use, so a late or second receipt never falls through to the ordinary
/// token default. The receipt's own creation precedes it
/// (`token_copy_receipt_owns_its_creation_v1`).
fn token_copy_receipt_of_v1(
    state: &GameState,
    object: ObjectId,
    use_at: usize,
) -> Option<Option<usize>> {
    let mut receipts = state
        .engine
        .event_history
        .iter()
        .enumerate()
        .filter(|(_, event)| {
            matches!(
                event,
                event::CommittedEvent::CopyEntryProvenanceV1 { journal }
                    if matches!(
                        journal.as_ref(),
                        ProvenanceV1::TokenCopyCreated { token, .. } if token.object == object
                    )
            )
        })
        .map(|(at, _)| at);
    match (receipts.next(), receipts.next()) {
        (None, _) => Some(None),
        (Some(at), None) if at < use_at => Some(Some(at)),
        _ => None,
    }
}

/// A `TokenCopyCreated` record at `at` binds its own creation (review of PR
/// #1173 at 873dfc8af): its token is new (generation 0), the creation it
/// names is a `CreateToken` of that object, with the copied definition,
/// under the producer's controller, before the record. Only one creation
/// can allocate that object. Its token flag survives every departure, and
/// no other receipt can use it or its creation. The object is owned
/// by that creation's controller: the commit makes a token's owner the
/// controller it records (`event.rs`, `ProposedEvent::CreateToken`), the
/// arena keeps every object after it leaves, and nothing reassigns an
/// owner, so another owner contradicts the creation, live or departed,
/// whoever controls the token now (round 12a of PR #1173, finding 6 of the
/// review at ffb7a3db2, rulings 1511-1518).
fn token_copy_receipt_owns_its_creation_v1(
    state: &GameState,
    at: usize,
    token: ObjectLinkV4,
    create_at: usize,
    values: &CopiableValuesV1,
    producer: &AbilitySourceContractV4,
) -> bool {
    let history = &state.engine.event_history;
    token.zone_change_count == 0
        && create_at < at
        && matches!(
            history.get(create_at),
            Some(event::CommittedEvent::CreateToken {
                object,
                token_def,
                controller,
                ..
            }) if *object == token.object
                && *token_def == values.card_def
                && *controller == producer.controller
                && state
                    .objects
                    .try_get(token.object)
                    .is_some_and(|created| created.v4.is_token && created.owner == *controller)
        )
        && !history.iter().enumerate().any(|(i, other)| match other {
            event::CommittedEvent::CreateToken { object, .. } => {
                i != create_at && *object == token.object
            }
            event::CommittedEvent::CopyEntryProvenanceV1 { journal } if i != at => matches!(
                journal.as_ref(),
                ProvenanceV1::TokenCopyCreated {
                    token: other_token,
                    create_at: other_create,
                    ..
                } if other_token.object == token.object || *other_create == create_at
            ),
            _ => false,
        })
}

/// The history positions of the creation batch that the `TokenCopyCreated`
/// record at `at` belongs to (reviews of PR #1173 at 8e79bfd27 and
/// 873dfc8af): the contiguous run of records around `at` with its producer,
/// donor and identity. `eternal_cube_c8b_v1::create_token_copy` commits the
/// whole batch (a power of two under Elspeth, Storm Slayer), then writes one
/// receipt per creation in creation order, so the run is the batch only when
/// every creation precedes the run's first receipt, the creations strictly
/// increase at every adjacent pair of receipts across the whole run, and
/// every other member binds its own creation
/// (`token_copy_receipt_owns_its_creation_v1`, not a recursive provenance
/// check). One resolution commits the whole batch, so no cast, upkeep or end
/// step and no permanent entering the battlefield lies between its earliest
/// creation (or the earliest replacement request a creation records) and
/// its first receipt (review of PR #1173 at 12afcb5ff: a claimed batch
/// across separate resolutions is a recorded contradiction). Batches of any
/// size. None when the run is not a batch.
fn token_copy_batch_v1(state: &GameState, at: usize) -> Option<std::ops::Range<usize>> {
    let history = &state.engine.event_history;
    let receipt = |k: usize| match history.get(k) {
        Some(event::CommittedEvent::CopyEntryProvenanceV1 { journal }) => match journal.as_ref() {
            ProvenanceV1::TokenCopyCreated {
                token,
                create_at,
                producer,
                donor,
                values,
                stack_item,
            } => Some((*token, *create_at, producer, donor, values, *stack_item)),
            _ => None,
        },
        _ => None,
    };
    let (_, _, producer, donor, selected, stack_item) = receipt(at)?;
    let member = |k: usize| {
        receipt(k).filter(|&(_, _, p, d, _, s)| p == producer && d == donor && s == stack_item)
    };
    let first = (0..at)
        .rev()
        .find(|&k| member(k).is_none())
        .map_or(0, |k| k + 1);
    let end = (at + 1..history.len())
        .find(|&k| member(k).is_none())
        .unwrap_or(history.len());
    let mut previous: Option<usize> = None;
    let mut earliest = first;
    for k in first..end {
        let (token, create_at, _, _, values, _) = member(k)?;
        // `eternal_cube_c8b_v1::create_token_copy` stages one set of
        // modifications, one prototype flag and one token initialization
        // for the whole batch (round 7 of PR #1173, finding 5): those values
        // are the selected receipt's on every member. Its definition and
        // face are each member's own, checked structurally.
        if create_at >= first
            || previous.is_some_and(|previous| previous >= create_at)
            || !token_copy_values_structurally_valid_v1(values)
            || values.mods != selected.mods
            || values.prototyped != selected.prototyped
            || values.copied_end_step_sacrifices_v1 != selected.copied_end_step_sacrifices_v1
            || values.copied_nightmare_v1 != selected.copied_nightmare_v1
            || (k != at
                && !token_copy_receipt_owns_its_creation_v1(
                    state, k, token, create_at, values, producer,
                ))
        {
            return None;
        }
        previous = Some(create_at);
        earliest = earliest.min(create_at);
        if let Some(event::CommittedEvent::CreateToken {
            replacement_input_v48,
            ..
        }) = history.get(create_at)
        {
            if let Some(input) = replacement_input_v48
                .0
                .and_then(|input| usize::try_from(input).ok())
            {
                earliest = earliest.min(input);
            }
        }
    }
    let separate_resolution = (earliest + 1..first).any(|i| {
        matches!(
            history.get(i),
            Some(
                event::CommittedEvent::PublishedCastIdentityV1 { .. }
                    | event::CommittedEvent::SpellCast { .. }
                    | event::CommittedEvent::UpkeepBegan { .. }
                    | event::CommittedEvent::BeginningEndStep { .. }
                    | event::CommittedEvent::ZoneChange {
                        to: crate::state::Zone::Battlefield,
                        ..
                    }
            )
        )
    });
    (!separate_resolution).then_some(first..end)
}

/// The identity and chronology checks every `TokenCopyCreated` receipt at
/// `at` faces, shared by its own authentication and by Springheart's
/// paid-Insect exemption, without recursion (reviews of PR #1173 at
/// 8e79bfd27, 873dfc8af and 12afcb5ff): its batch is well formed
/// (`token_copy_batch_v1`); it binds its own creation
/// (`token_copy_receipt_owns_its_creation_v1`), so `create_at < at` holds
/// before the window between them is read, and no cast, upkeep or end step
/// lies in it; its identity is in bounds, off the live stack and unclaimed,
/// the producer's own resolving ability excepted (`stack_item_in_bounds`);
/// outside the batch no history row uses its identity and no receipt of the
/// same producer and donor overlaps it (`token_copy_overlaps_v1`); and its
/// copied definition, face and modifications are structurally possible.
/// Even an unselected singleton must agree with its token's native records
/// of end-step sacrifices and Nightmare status. Those survive departure.
/// It must also agree with its token's installed modifications wherever
/// those are visible and nothing can have rewritten them since the
/// creation (`installed_values_since_v1`): the writer
/// (`eternal_cube_c8b_v1::create_token_copy`) records what it captures
/// from that token (round 11a of PR #1173, finding 5 of the review at
/// dec9bec72, rulings 1455-1462). Prototype status survives phasing, so
/// the same comparison applies even after later untaps (round 12a, finding
/// 5 of the review at ffb7a3db2, rulings 1511-1518).
/// Returns the batch.
fn token_copy_receipt_admissible_v1(
    state: &GameState,
    at: usize,
) -> Option<std::ops::Range<usize>> {
    let history = &state.engine.event_history;
    let Some(event::CommittedEvent::CopyEntryProvenanceV1 { journal }) = history.get(at) else {
        return None;
    };
    let ProvenanceV1::TokenCopyCreated {
        token,
        create_at,
        producer,
        donor,
        values,
        stack_item,
    } = journal.as_ref()
    else {
        return None;
    };
    let batch = token_copy_batch_v1(state, at)?;
    let admissible =
        token_copy_receipt_owns_its_creation_v1(state, at, *token, *create_at, values, producer)
            && !token_copy_window_broken_v1(state, *create_at, at)
            && stack_item_in_bounds(state, *stack_item, Some(producer.source))
            && token_copy_values_structurally_valid_v1(values)
            && native_token_abilities_v1(state, *token)
                == Some((
                    values.copied_end_step_sacrifices_v1,
                    values.copied_nightmare_v1,
                ))
            && saved_saheeli_values_match_v1(
                state,
                *token,
                Some(*create_at),
                values.card_def,
                Some(values),
            )
            && installed_values_since_v1(state, *token, *create_at, CopyRoleV1::Host).is_none_or(
                |installed| {
                    installed.mods == values.mods && installed.prototyped == values.prototyped
                },
            )
            && !history.iter().enumerate().any(|(i, other)| {
                !batch.contains(&i)
                    && (event_uses_stack_item(other, *stack_item, false)
                        || token_copy_overlaps_v1(other, i, (at, *create_at), producer, donor))
            });
    admissible.then_some(batch)
}

/// The rank counts the temporary effects below the Legacy copy, including
/// Saheeli if she was applied earlier. Equality with the number of Aegises
/// beneath her puts that copy immediately below her. Otherwise the last
/// marked Aegis is adjacent, or the caller must check the original form.
fn saved_lower_copy_v1(
    state: &GameState,
    saved: &crate::eternal_cube_c8b_v1::C8bTempCopyV1,
    original: u16,
    start: usize,
) -> Option<bool> {
    let host = saved.host;
    let eternal = state.eternal_v1.as_ref()?;
    let mut permanent = eternal.e7a.copies.iter().filter(|copy| copy.host == host);
    let rank = permanent.next().map(|copy| copy.temporaries_beneath_v1);
    if permanent.next().is_some()
        || rank.is_some_and(|r| r > crate::standard_cards_v1::temporary_copy_count(state, host))
    {
        return Some(false);
    }
    let lower = crate::standard_cards_v1::aegis_copies_beneath_saheeli(state, host);
    let aegis = if rank == Some(lower) {
        None
    } else {
        Some(crate::standard_cards_v1::nearest_aegis_beneath_saheeli(
            state, host,
        )?)
    };
    Some(saved_borrow_matches_v1(
        state, saved, original, start, aegis,
    ))
}

/// A renewal moves newer copies below Saheeli. Use her last application
/// and the source that can still supply the form she will uncover.
fn saved_borrow_matches_v1(
    state: &GameState,
    saved: &crate::eternal_cube_c8b_v1::C8bTempCopyV1,
    original: u16,
    start: usize,
    aegis: Option<ObjectLinkV4>,
) -> bool {
    for (offset, event) in state.engine.event_history[start..].iter().enumerate().rev() {
        if matches!(event, CommittedEvent::UpkeepBegan { .. }) {
            break;
        }
        let CommittedEvent::CopyEntryProvenanceV1 { journal } = event else {
            continue;
        };
        let ProvenanceV1::SaheeliApplied {
            source,
            stack_item,
            host,
            model,
            values,
        } = journal.as_ref()
        else {
            continue;
        };
        if *host != saved.host {
            continue;
        }
        let at = start + offset;
        if !saheeli_application_direct_v1(state, at, *source, *stack_item, *host, *model, values) {
            return false;
        }
        if aegis.is_some() {
            return aegis_borrow_at_v1(
                state,
                *host,
                (original, saved.card_def, saved.face_index),
                start,
                at,
                aegis,
            );
        }
        // Stage, Woodland and Deeps share the permanent record. A history
        // that also allows one of them does not imply a Curie payment.
        let other = state.eternal_v1.as_ref().is_some_and(|et| {
            et.e7a.stage_hosts.contains(host) || et.c5c.woodland_copies.contains(host)
        }) || link_had_name(state, *host, "Echoing Deeps");
        if other {
            return crate::standard_cards_v1::had_card_def(
                state,
                host.object,
                host.zone_change_count,
                saved.card_def,
            );
        }
        return curie_definition_at_v1(
            state,
            *host,
            original,
            saved.card_def,
            saved.face_index,
            at,
        );
    }
    false
}

/// Saheeli saves the raw modifiers and prototype on first use. Renewing
/// over an intervening Aegis can replace the definition she will uncover.
/// An entry copy can supersede a token's creation before either effect.
fn saved_saheeli_values_match_v1(
    state: &GameState,
    host: ObjectLinkV4,
    installed_at: Option<usize>,
    definition: u16,
    values: Option<&CopiableValuesV1>,
) -> bool {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    let Some(c8b) = read_state(state) else {
        return true;
    };
    let mut covers = c8b.saheeli_copies.iter().filter(|s| s.host == host);
    let Some(saved) = covers.next() else {
        return true;
    };
    if covers.next().is_some() {
        return false;
    }
    if !crate::state::battlefield_incarnation_holds(state, host) {
        return true;
    }
    let history = &state.engine.event_history;
    let start = installed_at
        .or_else(|| latest_battlefield_entry(state, host.object, history.len()))
        .map_or(0, |at| at + 1);
    let mut overlay = history.len();
    for (offset, event) in history[start..].iter().enumerate() {
        match event {
            CommittedEvent::UpkeepBegan { .. } => {
                overlay = history.len();
            }
            CommittedEvent::CopyEntryProvenanceV1 { journal } => match journal.as_ref() {
                ProvenanceV1::EntryCopyApplied { host: later, .. }
                    if installed_at.is_some() && *later == host =>
                {
                    return true
                }
                ProvenanceV1::SaheeliApplied { host: target, .. }
                    if *target == host && overlay == history.len() =>
                {
                    overlay = start + offset;
                }
                _ => {}
            },
            CommittedEvent::MeddlingMageEntryV1 { journal }
                if installed_at.is_some()
                    && matches!(
                        journal.as_ref(), JournalV1::MetamorphCopied { entrant, .. }
                            if entrant.source == host.object && entrant.zone_change_count == host.zone_change_count
                    ) =>
            {
                return true
            }
            _ => {}
        }
    }
    let prototype = state
        .eternal_v1
        .as_ref()
        .is_some_and(|et| et.pf2c.saheeli_prev_prototyped.contains(&host));
    let expected_mods = values.map(|v| &v.mods).filter(|mods| !mods.is_empty());
    if prototype != values.is_some_and(|v| v.prototyped)
        || saved.prev_mods.as_ref().filter(|mods| !mods.is_empty()) != expected_mods
    {
        return false;
    }
    // Absorbing Man can still supply the form independently.
    if has_unexpired_absorbing_before(state, host, overlay) {
        return true;
    }
    if let Some(matches) = saved_lower_copy_v1(state, saved, definition, start) {
        return matches;
    }
    saved.card_def == definition
        && face_after_transforms_between(
            state,
            host.object,
            values.map_or(0, |v| v.face_index),
            start,
            overlay,
        ) == Some(saved.face_index)
}

enum CopyRoleV1 {
    Host,
    Donor,
}

/// Check the same face-up incarnation, including phased permanents.
/// Saheeli's cleanup restores the host's underlying modifications and
/// prototype. For a donor we may instead be checking what another object
/// saw during the temporary effect, so keep that history exclusion.
/// Absorbing Man, a later entry copy or a later Metamorph installation
/// can still displace the values being checked. Aegis and the Legacy
/// overlay change the printing without writing these modifications.
fn installed_values_since_v1(
    state: &GameState,
    link: ObjectLinkV4,
    from: usize,
    role: CopyRoleV1,
) -> Option<CopiableValuesV1> {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    let live = state.objects.try_get(link.object)?;
    if !crate::state::battlefield_incarnation_holds(state, link)
        || live.v4.face_down_v1.is_some()
        || read_state(state)
            .is_some_and(|c8b| c8b.saheeli_copies.iter().any(|saved| saved.host == link))
        || crate::eternal_cube_c8c_v1::is_absorbing_copy(state, link.object)
    {
        return None;
    }
    let rewritten = state
        .engine
        .event_history
        .of_kinds_v2(&[
            EventKindV1::CopyEntryProvenanceV1,
            EventKindV1::MeddlingMageEntryV1,
        ])
        .any(|(at, event)| match event {
            CommittedEvent::CopyEntryProvenanceV1 { journal } => match journal.as_ref() {
                ProvenanceV1::SaheeliApplied { host, .. } => {
                    matches!(role, CopyRoleV1::Donor) && *host == link
                }
                ProvenanceV1::AbsorbingCopyApplied { host, .. } => *host == link,
                ProvenanceV1::EntryCopyApplied { host, .. } => *host == link && at > from,
                _ => false,
            },
            CommittedEvent::MeddlingMageEntryV1 { journal } => matches!(
                journal.as_ref(),
                JournalV1::MetamorphCopied { entrant, .. }
                    if entrant.source == link.object && at > from
            ),
            _ => false,
        });
    if rewritten {
        return None;
    }
    let mut installed = capture_battlefield_copiable_values(state, link.object)?;
    // Recover the stored values even while the host is phased out or
    // another printing is visible. A later capture is checked separately.
    if live.zone == Zone::Command
        || crate::standard_cards_v1::active_aegis_copy(state, link.object)
        || crate::eternal_legacy_e7a_v1::active_copy(state, link.object)
    {
        installed.mods = current_copy_mods(state, link).unwrap_or_default();
        if crate::eternal_vintage_v1::active_copy(state, link.object) {
            installed.mods.added_artifact = true;
        }
        installed.prototyped = state
            .eternal_v1
            .as_ref()
            .is_some_and(|eternal| eternal.pf2c.prototyped_permanents.contains(&link));
    }
    Some(installed)
}

/// Whether a token-copy receipt's copied values are structurally possible,
/// read from the values alone: a known definition, face 0 or a transform's
/// face 1, modifications that definition and face admit, and a prototype
/// only on face 0 of a prototype card (the guard every copy entry faces,
/// `validate_completed_copy`). Checked for every member of a batch, not
/// only the copied receipt (reviews of PR #1173 at edfd38332 and d0c2221e7,
/// finding 5).
fn token_copy_values_structurally_valid_v1(values: &CopiableValuesV1) -> bool {
    crate::card_def::CARD_DEFS
        .get(usize::from(values.card_def))
        .is_some_and(|copied| {
            (values.face_index == 0 || (values.face_index == 1 && copied.transform_face.is_some()))
                && copy_mods_structurally_valid(copied, values.face_index, &values.mods)
                && (!values.prototyped
                    || (values.face_index == 0
                        && crate::eternal_pauper_pf2c_v1::prototype_profile(copied).is_some()))
        })
}

/// Whether `other`, the history row at `i`, is a token-copy receipt of
/// `producer`'s source and incarnation and of `donor` (stable identities,
/// whatever else its producer contract records: review of PR #1173 at
/// edfd38332, finding 5) whose creation-to-receipt interval overlaps the
/// one of the receipt at `at` (creation `create_at`) in recorded
/// chronology: its creation precedes that receipt, and `create_at` precedes
/// its receipt. `eternal_cube_c8b_v1::create_token_copy` commits a
/// resolution's whole batch before any of its receipts, and a later
/// resolution creates only after them, so receipts of one producer and donor
/// overlap only within one batch, under any identity (reviews of PR #1173 at
/// 873dfc8af and 12afcb5ff, finding 2).
fn token_copy_overlaps_v1(
    other: &event::CommittedEvent,
    i: usize,
    (at, create_at): (usize, usize),
    producer: &AbilitySourceContractV4,
    donor: &ObjectLinkV4,
) -> bool {
    matches!(
        other,
        event::CommittedEvent::CopyEntryProvenanceV1 { journal }
            if matches!(
                journal.as_ref(),
                ProvenanceV1::TokenCopyCreated {
                    producer: p,
                    donor: d,
                    create_at: c,
                    ..
                } if p.source == producer.source
                    && p.zone_change_count == producer.zone_change_count
                    && d == donor
                    && *c < at
                    && create_at < i
            )
    )
}

/// The creation positions of `controller`'s Springheart Nantuko paid copies
/// that are themselves Green Insect tokens, authenticated by receipts before
/// `end` (`springheart_paid_insect_claim_v1`): the creations Springheart's
/// trigger conservation must not also count as declined payments, siblings
/// of a doubled batch included (review of PR #1173 at 12afcb5ff). One scan
/// of the bound finds the candidates; only receipts of the Green Insect
/// token's definition are then checked, so ordinary copies and fallback
/// Insects add no further pass.
fn springheart_paid_insects_v1(
    state: &GameState,
    end: usize,
    controller: PlayerId,
) -> std::collections::BTreeSet<usize> {
    let Some(insect) = card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN) else {
        return std::collections::BTreeSet::new();
    };
    state.engine.event_history[..end]
        .iter()
        .enumerate()
        .filter_map(|(at, ev)| match ev {
            event::CommittedEvent::CopyEntryProvenanceV1 { journal } => match journal.as_ref() {
                // The writer is resolved from the source, not the claim
                // alone (round 9, finding 6).
                ProvenanceV1::TokenCopyCreated {
                    token,
                    create_at,
                    producer,
                    values,
                    ..
                } if springheart_writer_v1(state, producer, *create_at)
                    && springheart_receipt_concerns_v1(
                        state,
                        producer,
                        (*token, *create_at),
                        controller,
                    )
                    && values.card_def == insect =>
                {
                    springheart_paid_insect_claim_v1(state, at)
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Whether the Springheart Nantuko receipt of `producer`, naming `token`
/// and its creation at `create_at`, concerns `controller`'s trigger
/// conservation: it claims that controller, or the creation it names was
/// made for that controller. A claim that contradicts its creation is so
/// selected by the creation and refused by the receipt's direct checks,
/// before any selection by the claim (review of PR #1173 at c1bcc9281,
/// finding 4). An opponent's receipt that agrees with its creation stays
/// the opponent's, and one naming no such creation is selected by its
/// claim alone.
fn springheart_receipt_concerns_v1(
    state: &GameState,
    producer: &AbilitySourceContractV4,
    (token, create_at): (ObjectLinkV4, usize),
    controller: PlayerId,
) -> bool {
    producer.controller == controller
        || matches!(
            state.engine.event_history.get(create_at),
            Some(event::CommittedEvent::CreateToken {
                object,
                controller: created_for,
                ..
            }) if *object == token.object && *created_for == controller
        )
}

/// The Green Insect creation runs before `end` that count as `controller`'s
/// declined Springheart payments: maximal runs of adjacent Green Insect
/// creations of `controller` (a doubled creation is one run), skipping the
/// authenticated paid creations `paid`, less the runs that a recorded
/// receipt-free copy opportunity explains, matched for this bound alone
/// (`springheart_external_insect_credits_v1`).
fn springheart_fallback_runs_v1(
    state: &GameState,
    end: usize,
    controller: PlayerId,
    paid: &std::collections::BTreeSet<usize>,
) -> usize {
    let Some(insect) = card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN) else {
        return 0;
    };
    let runs = springheart_insect_runs_v1(state, end, controller, paid, insect);
    if runs.is_empty() {
        return 0;
    }
    runs.len()
        .saturating_sub(springheart_external_insect_credits_v1(
            state, end, controller, insect, &runs,
        ))
}

fn springheart_insect_runs_v1(
    state: &GameState,
    end: usize,
    controller: PlayerId,
    paid: &std::collections::BTreeSet<usize>,
    insect: u16,
) -> Vec<Vec<usize>> {
    let mut runs: Vec<Vec<usize>> = Vec::new();
    let mut open = false;
    for (at, event) in state.engine.event_history[..end].iter().enumerate() {
        if paid.contains(&at) {
            continue;
        }
        let is_insect = matches!(
            event,
            event::CommittedEvent::CreateToken {
                token_def,
                controller: created_for,
                ..
            } if *token_def == insect && *created_for == controller
        );
        if is_insect {
            match runs.last_mut() {
                Some(run) if open => run.push(at),
                _ => runs.push(vec![at]),
            }
        }
        open = is_insect;
    }
    runs
}

/// Match each run to at most one stack identity, with one additional
/// constraint for Chariot triggers: each needs its own attack. A response
/// can produce the first run while an attack is waiting and be gone before
/// the second. Assigning the attack irrevocably to the first run then loses
/// a genuine copy. Use unit capacities and search for an augmenting path
/// for each run in history order. Earlier credits stay covered but can move
/// to other witnesses. The chosen runs are independent of identity order.
fn matched_insect_runs_v1(
    state: &GameState,
    end: usize,
    controller: PlayerId,
    insect: u16,
    firsts: &[usize],
) -> std::collections::BTreeSet<usize> {
    use std::collections::{btree_map::Entry, BTreeMap, BTreeSet, VecDeque};

    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum Node {
        Run(usize),
        Identity(StackItemId),
        Trigger(StackItemId),
        Attack(usize),
        Finish,
    }

    type Edges = BTreeMap<Node, BTreeSet<Node>>;
    fn match_run(edges: &mut Edges, start: Node) -> bool {
        let mut parent = BTreeMap::from([(start, start)]);
        let mut queue = VecDeque::from([start]);
        while let Some(node) = queue.pop_front() {
            if node == Node::Finish {
                let mut to = node;
                while to != start {
                    let from = parent[&to];
                    edges.entry(from).or_default().remove(&to);
                    edges.entry(to).or_default().insert(from);
                    to = from;
                }
                return true;
            }
            for &next in edges.get(&node).into_iter().flatten() {
                if let Entry::Vacant(entry) = parent.entry(next) {
                    entry.insert(node);
                    queue.push_back(next);
                }
            }
        }
        false
    }

    if firsts.is_empty() {
        return BTreeSet::new();
    }
    let mut edges = Edges::new();
    for copy in receipt_free_copy_opportunities_v1(state, end, controller) {
        let identity = Node::Identity(copy.identity);
        for &first in firsts {
            if receipt_free_copy_definition_v1(state, &copy, first, controller) == Some(insect) {
                edges.entry(Node::Run(first)).or_default().insert(identity);
                edges.entry(identity).or_default().insert(Node::Finish);
            }
        }
    }
    for copy in chariot_opportunities_v1(state, end, controller) {
        let identity = Node::Identity(copy.identity);
        // A published spell cannot be an attack trigger. A possible
        // Reflection tap can share the same final target marker. In that
        // case use the tap's own checked runs and spend the identity once.
        if edges
            .get(&identity)
            .is_some_and(|out| out.contains(&Node::Finish))
        {
            continue;
        }
        for &first in firsts {
            if chariot_target_definition_v1(state, &copy, first, controller) != Some(insect) {
                continue;
            }
            // All eligible attacks for one identity precede its first mark
            // and share the final marker, target, generation and closing
            // boundary. Any of them can supply this identity's attack.
            let trigger = Node::Trigger(copy.identity);
            let attack = Node::Attack(copy.attack);
            edges.entry(Node::Run(first)).or_default().insert(identity);
            edges.entry(identity).or_default().insert(trigger);
            edges.entry(trigger).or_default().insert(attack);
            edges.entry(attack).or_default().insert(Node::Finish);
        }
    }
    firsts
        .iter()
        .copied()
        .filter(|&first| {
            let start = Node::Run(first);
            edges.contains_key(&start) && match_run(&mut edges, start)
        })
        .collect()
}

/// How many of the fallback `runs` (Green Insect creation runs before `end`)
/// a recorded receipt-free copy explains, each run matched at most once to
/// one opportunity recorded before it (the lead's rulings on finding 1 of
/// the review of PR #1173 at edfd38332). Esika's Chariot and Ocelot Pride
/// copy a token through `standard_cards_v1::try_create_token_copy` with no
/// receipt, so a copy of a Green Insect token looks like a declined payment.
/// This is a bounded possibility from recorded evidence, computed for this
/// bound alone; it never reduces the paid or countered counts. Control is
/// ruled out only by recorded evidence (`may_control_at_v1`), never by the
/// live controller.
///
/// A run is creditable only when none of its creations is named by any
/// `TokenCopyCreated` receipt, valid or not, and, where a creation carries a
/// token replacement request (V48), every creation of the run carries the
/// same one and it requests copied Green Insect tokens for `controller`.
///
/// Esika's Chariot (its windows end at the end step): a `DeclaredAttacker`
/// of `controller` naming an Esika's Chariot on the battlefield at that
/// incarnation; then, the same turn before the end step, a `Targeted` row of
/// `controller`, the last one under its identity (the final target; review
/// of PR #1173 at c1bcc9281, finding 5), whose identity is a possible
/// allocated trigger identity
/// (`stack_item_in_bounds`) owning no other live or archived record (not a
/// published spell cast, a counter record or another owner) and marking
/// targets only after the attack and before the run (round 7 of PR #1173,
/// finding 4), naming a token created earlier, on the battlefield at the
/// marked generation and possibly `controller`'s, still there, possibly
/// `controller`'s and a Green Insect (`token_def_at_v1`, finding 1) just
/// before the run: the Chariot rechecks control and copies the live
/// definition as it resolves. Each attack and each identity is used once.
/// No record links the target row to the trigger, so this is only a
/// possibility.
///
/// Ocelot Pride: `controller`'s end step after a life gain of `controller`
/// that turn (the trigger's condition, checked as the end step begins), with
/// Ocelot Prides possibly `controller`'s on the battlefield there, and the
/// city's blessing (a permanent designation, read live: necessary, with no
/// assumption about when it was acquired). Each resolution begins with its
/// own Cat Token creation. A creation request (V48) is one creation however
/// many tokens it made; a request asking only for explicitly copied Cats,
/// or a Cat that a receipt claims, is no new Cat, and otherwise a copy
/// cannot be told from a new one. So every other Cat creation is a possible
/// start, and up to one per Pride is chosen, keeping the most credits (the
/// least fallback count the evidence permits) by an exact selector over all
/// of them (`springheart_pride_selection_v1`). Each chosen resolution may
/// explain one run per token created that turn before its Cat that is a
/// Green Insect then (`token_def_at_v1`, round 7 finding 1), on the
/// battlefield and possibly `controller`'s (never its own outputs), among
/// the runs after its Cat and before the next chosen one or the next turn.
fn springheart_external_insect_credits_v1(
    state: &GameState,
    end: usize,
    controller: PlayerId,
    insect: u16,
    runs: &[Vec<usize>],
) -> usize {
    let history = &state.engine.event_history;
    let row = |at: usize| history.get(at).filter(|_| at < end);
    let claimed = token_copy_claims_v1(state);
    let creditable = |run: &[usize]| {
        if run.iter().any(|at| claimed.contains(at)) {
            return false;
        }
        let requests: Vec<Option<u64>> = run
            .iter()
            .map(|&at| match row(at) {
                Some(event::CommittedEvent::CreateToken {
                    replacement_input_v48,
                    ..
                }) => replacement_input_v48.0,
                _ => None,
            })
            .collect();
        match requests.first().copied().flatten() {
            None => requests.iter().all(Option::is_none),
            Some(index) => {
                requests.iter().all(|request| *request == Some(index))
                    && usize::try_from(index)
                        .ok()
                        .and_then(row)
                        .is_some_and(|event| {
                            matches!(
                                event,
                                event::CommittedEvent::TokenCreationInputV48 { input }
                                    if input.index == index
                                        && !input.requests.is_empty()
                                        && input.requests.iter().all(|template| {
                                            template.definition == insect
                                                && template.controller == controller
                                                && template
                                                    .initialization
                                                    .as_ref()
                                                    .is_some_and(|entry| entry.copied)
                                        })
                            )
                        })
            }
        }
    };
    let firsts: Vec<usize> = runs
        .iter()
        .filter(|run| creditable(run.as_slice()))
        .filter_map(|run| run.first().copied())
        .collect();
    let credited = matched_insect_runs_v1(state, end, controller, insect, &firsts);
    let mut credits = credited.len();

    // Ocelot Pride resolutions, per end step of `controller`.
    if !city_blessed_v1(state, controller) {
        return credits;
    }
    // The tokens created from `from` up to `start` that are Green Insects at
    // `start` (`pride_source_v1`), counted up to `cap`.
    let eligible = |from: usize, start: usize, cap: usize| {
        (from..start)
            .filter(|&at| {
                pride_source_v1(state, end, controller, at, start)
                    .is_some_and(|(_, definition)| definition == insect)
            })
            .take(cap)
            .count()
    };
    for end_step in 0..end {
        if !matches!(
            row(end_step),
            Some(event::CommittedEvent::BeginningEndStep { active_player, .. })
                if *active_player == controller
        ) {
            continue;
        }
        let next_turn = (end_step + 1..end)
            .find(|&at| matches!(row(at), Some(event::CommittedEvent::UpkeepBegan { .. })))
            .unwrap_or(end);
        // The runs a resolution here could explain; an empty window is
        // skipped before any other evidence is examined.
        let window_runs: Vec<usize> = firsts
            .iter()
            .copied()
            .filter(|first| end_step < *first && *first < next_turn && !credited.contains(first))
            .collect();
        let Some(&last_run) = window_runs.last() else {
            continue;
        };
        let Some((upkeep, prides)) = pride_end_step_v1(state, end, controller, end_step) else {
            continue;
        };
        // A start after the last run explains none.
        let mut requests = std::collections::BTreeSet::new();
        let starts: Vec<usize> = (end_step + 1..last_run)
            .filter(|&at| pride_fresh_cat_v1(state, end, controller, at, &claimed, &mut requests))
            .collect();
        credits += springheart_pride_selection_v1(&window_runs, &starts, prides, |start, cap| {
            eligible(upkeep, start, cap)
        });
    }
    credits
}

/// The creation positions any `TokenCopyCreated` receipt claims, valid or
/// not, over the whole history.
fn token_copy_claims_v1(state: &GameState) -> std::collections::BTreeSet<usize> {
    state
        .engine
        .event_history
        .iter()
        .filter_map(|event| match event {
            event::CommittedEvent::CopyEntryProvenanceV1 { journal } => match journal.as_ref() {
                ProvenanceV1::TokenCopyCreated { create_at, .. } => Some(*create_at),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// A possible Esika's Chariot trigger of one attack
/// (`chariot_opportunities_v1`): the attack, its trigger's final target row
/// (`marker`) and identity, the target's incarnation and creator, the
/// first and last rows marking targets under that identity, and the end of
/// the attack's window.
struct ChariotOpportunityV1 {
    attack: usize,
    marker: usize,
    identity: StackItemId,
    target: ObjectId,
    generation: u32,
    creator: PlayerId,
    marked: (usize, usize),
    window: usize,
}

/// The possible Esika's Chariot triggers of `controller` from the rows
/// before `end`, as `springheart_external_insect_credits_v1` describes
/// them, shared with `copied_token_grant_v1` (rulings 905-917 on PR #1173):
/// a `DeclaredAttacker` of `controller` naming an Esika's Chariot on the
/// battlefield at that incarnation, and in its window (to the next upkeep
/// or end step) a `Targeted` row of `controller` that is the last one under
/// its identity, an identity possibly allocated and owning no other record,
/// naming a token created earlier, on the battlefield at the marked
/// generation and possibly `controller`'s there.
fn chariot_opportunities_v1(
    state: &GameState,
    end: usize,
    controller: PlayerId,
) -> Vec<ChariotOpportunityV1> {
    let history = &state.engine.event_history;
    let row = |at: usize| history.get(at).filter(|_| at < end);
    let battlefield = crate::state::Zone::Battlefield;
    let next_boundary = |from: usize| {
        (from + 1..end)
            .find(|&at| {
                matches!(
                    row(at),
                    Some(
                        event::CommittedEvent::UpkeepBegan { .. }
                            | event::CommittedEvent::BeginningEndStep { .. }
                    )
                )
            })
            .unwrap_or(end)
    };
    // The creator of `object`'s token creation before `before`, whatever
    // its definition: the copy writers read the definition as they resolve
    // (`token_def_at_v1`; round 7 of PR #1173, finding 1).
    let token_creator = |object: ObjectId, before: usize| {
        (0..before).find_map(|at| match row(at) {
            Some(event::CommittedEvent::CreateToken {
                object: created,
                controller: creator,
                ..
            }) if *created == object => Some(*creator),
            _ => None,
        })
    };
    // The earliest and latest rows marking a target under `identity`
    // anywhere in the history (round 7, finding 4), and its latest
    // `Targeted` row: the target it resolves with, a retarget recording the
    // new target under the same identity; a `CrimeCommitted` row names no
    // target (review of PR #1173 at c1bcc9281, finding 5). One pass.
    let identity_marks = |identity: StackItemId| {
        let mut marked: Option<(usize, usize)> = None;
        let mut last_target = None;
        for (at, event) in history.iter().enumerate() {
            let target = matches!(
                event,
                event::CommittedEvent::Targeted { targeting_stack_item, .. }
                    if *targeting_stack_item == identity
            );
            if target
                || matches!(
                    event,
                    event::CommittedEvent::CrimeCommitted { targeting_stack_item, .. }
                        if *targeting_stack_item == identity
                )
            {
                marked = Some((marked.map_or(at, |(first, _)| first), at));
            }
            if target {
                last_target = Some(at);
            }
        }
        Some((marked?, last_target?))
    };

    // Chariot opportunities, each a possible trigger of one attack.
    let mut chariot = Vec::new();
    for attack in 0..end {
        let Some(event::CommittedEvent::DeclaredAttacker {
            source,
            source_zone_change_count,
            controller: attacker,
        }) = row(attack)
        else {
            continue;
        };
        if *attacker != controller
            || !object_was_named_on_battlefield_at(
                state,
                *source,
                crate::eternal_cube_c4c_v1::ESIKAS_CHARIOT,
                attack,
            )
            || zone_and_zcc_at(state, *source, attack)
                != Some((battlefield, *source_zone_change_count))
        {
            continue;
        }
        let window = next_boundary(attack);
        for marker in attack + 1..window {
            let Some(event::CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item,
                targeting_controller,
            }) = row(marker)
            else {
                continue;
            };
            let Some(creator) = token_creator(*target, marker) else {
                continue;
            };
            let Some((marked, final_target)) = identity_marks(*targeting_stack_item) else {
                continue;
            };
            // Only the identity's final target is the token the trigger
            // copies: Esika's Chariot has one target, rechecked as it
            // resolves (finding 5).
            if final_target == marker
                && *targeting_controller == controller
                && may_control_at_v1(
                    state,
                    (*target, *target_zone_change_count),
                    marker,
                    controller,
                    Some(creator),
                )
                && zone_and_zcc_at(state, *target, marker)
                    == Some((battlefield, *target_zone_change_count))
                && stack_item_in_bounds(state, *targeting_stack_item, None)
                && !history
                    .iter()
                    .any(|event| event_uses_stack_item(event, *targeting_stack_item, true))
            {
                chariot.push(ChariotOpportunityV1 {
                    attack,
                    marker,
                    identity: *targeting_stack_item,
                    target: *target,
                    generation: *target_zone_change_count,
                    creator,
                    marked,
                    window,
                });
            }
        }
    }
    chariot
}

/// The definition the target of `opportunity` has just before the creation
/// at `first` (`token_def_at_v1`: the Chariot copies the live definition as
/// it resolves), when that opportunity can explain it: its target row
/// before `first` within the attack's window, the target there at the
/// marked generation and possibly `controller`'s just before (the Chariot
/// rechecks control), and its identity marking targets only between the
/// attack and `first` (round 7 of PR #1173, findings 1 and 4). None
/// otherwise.
fn chariot_target_definition_v1(
    state: &GameState,
    opportunity: &ChariotOpportunityV1,
    first: usize,
    controller: PlayerId,
) -> Option<u16> {
    if opportunity.marker < first
        && first < opportunity.window
        && zone_and_zcc_before(state, opportunity.target, first)
            == Some((crate::state::Zone::Battlefield, opportunity.generation))
        && may_control_at_v1(
            state,
            (opportunity.target, opportunity.generation),
            first - 1,
            controller,
            Some(opportunity.creator),
        )
        && opportunity.attack < opportunity.marked.0
        && opportunity.marked.1 < first
    {
        token_def_at_v1(state, opportunity.target, first)
    } else {
        None
    }
}

/// Whether `controller` has the city's blessing, a permanent designation
/// read live (necessary for Ocelot Pride's copies, with no assumption about
/// when it was acquired).
fn city_blessed_v1(state: &GameState, controller: PlayerId) -> bool {
    state
        .eternal_v1
        .as_ref()
        .and_then(|eternal| eternal.e5b.city_blessing.get(controller.index()).copied())
        .unwrap_or(false)
}

/// Whether the creation at `at` (before `end`) is possibly an Ocelot Pride
/// resolution's own new Cat: a Cat Token creation for `controller` that no
/// receipt claims (`claimed`), and, for a creation request (V48), the first
/// of that request (`requests` holds those seen), which exists before it
/// and asks for a Cat for `controller` that is not explicitly a copy.
fn pride_fresh_cat_v1(
    state: &GameState,
    end: usize,
    controller: PlayerId,
    at: usize,
    claimed: &std::collections::BTreeSet<usize>,
    requests: &mut std::collections::BTreeSet<u64>,
) -> bool {
    let history = &state.engine.event_history;
    let row = |position: usize| history.get(position).filter(|_| position < end);
    let cat_token = card_id_by_name("Cat Token");
    match row(at) {
        Some(event::CommittedEvent::CreateToken {
            token_def,
            controller: created_for,
            replacement_input_v48,
            ..
        }) if Some(*token_def) == cat_token
            && *created_for == controller
            && !claimed.contains(&at) =>
        {
            match replacement_input_v48.0 {
                None => true,
                Some(index) => {
                    requests.insert(index)
                        && usize::try_from(index)
                            .ok()
                            .filter(|&position| position < at)
                            .and_then(row)
                            .is_some_and(|event| {
                                matches!(
                                    event,
                                    event::CommittedEvent::TokenCreationInputV48 { input }
                                        if input.index == index
                                            && input.requests.iter().any(|template| {
                                                Some(template.definition) == cat_token
                                                    && template.controller == controller
                                                    && template
                                                        .initialization
                                                        .as_ref()
                                                        .is_none_or(|entry| !entry.copied)
                                            })
                                )
                            })
                }
            }
        }
        _ => false,
    }
}

/// The Ocelot Pride evidence of `controller`'s end step at `end_step`
/// (rows before `end`): the turn's upkeep and the number of Ocelot Prides
/// possibly `controller`'s on the battlefield there, when `controller`
/// gained life that turn before the end step began (the trigger's
/// condition) and there is at least one.
fn pride_end_step_v1(
    state: &GameState,
    end: usize,
    controller: PlayerId,
    end_step: usize,
) -> Option<(usize, usize)> {
    let history = &state.engine.event_history;
    let row = |at: usize| history.get(at).filter(|_| at < end);
    let battlefield = crate::state::Zone::Battlefield;
    let upkeep = (0..end_step)
        .rev()
        .find(|&at| matches!(row(at), Some(event::CommittedEvent::UpkeepBegan { .. })))
        .unwrap_or(0);
    let gained = (upkeep..end_step).any(|at| {
        matches!(
            row(at),
            Some(event::CommittedEvent::LifeGain { player, amount })
                if *player == controller && *amount > 0
        )
    });
    if !gained {
        return None;
    }
    let prides = state
        .objects
        .iter()
        .filter(|(object, _)| {
            object_was_named_on_battlefield_at(state, *object, "Ocelot Pride", end_step)
                && zone_and_zcc_at(state, *object, end_step).is_some_and(|(zone, generation)| {
                    zone == battlefield
                        && may_control_at_v1(
                            state,
                            (*object, generation),
                            end_step,
                            controller,
                            None,
                        )
                })
        })
        .count();
    (prides > 0).then_some((upkeep, prides))
}

/// The token created at `at` (before `end`) and its definition at `start`
/// (`token_def_at_v1`: an Ocelot Pride resolution beginning with its Cat at
/// `start` copies each token's definition as it resolves; round 7 of PR
/// #1173, finding 1), when it is on the battlefield at `start` at its first
/// generation and possibly `controller`'s there. None otherwise.
fn pride_source_v1(
    state: &GameState,
    end: usize,
    controller: PlayerId,
    at: usize,
    start: usize,
) -> Option<(ObjectId, u16)> {
    let Some(event::CommittedEvent::CreateToken {
        object,
        controller: creator,
        ..
    }) = state.engine.event_history.get(at).filter(|_| at < end)
    else {
        return None;
    };
    if zone_and_zcc_at(state, *object, start) == Some((crate::state::Zone::Battlefield, 0))
        && may_control_at_v1(state, (*object, 0), start, controller, Some(*creator))
    {
        token_def_at_v1(state, *object, start).map(|definition| (*object, definition))
    } else {
        None
    }
}

/// The most of `runs` that at most `prides` chosen resolution `starts`
/// explain (the lead's exact selector for the Ocelot Pride credits; it
/// replaces a capped search over subsets). `runs` and `starts` are ascending
/// history positions. A chosen start explains the runs after it and before
/// the next chosen start, at most as many as its eligible Insects;
/// `eligible(start, cap)` counts those up to `cap`, and is called at most
/// once per start.
///
/// For a start with `s` runs before it and `e` eligible Insects, it can
/// explain runs `s + 1..=j` for `s < j <= s + e`. With `best[k][j]` the most
/// of the first `j` runs that `k` starts explain, `best[k][j]` is the larger
/// of `best[k][j - 1]` and `best[k - 1][s] + (j - s)` for the start with the
/// fewest runs before it among those that can explain run `j`: `best[k - 1]`
/// grows by at most 1 per run, so that start is best. The starts are
/// ascending, so one cursor passes each start whose reach has expired once.
fn springheart_pride_selection_v1(
    runs: &[usize],
    starts: &[usize],
    prides: usize,
    mut eligible: impl FnMut(usize, usize) -> usize,
) -> usize {
    let total = runs.len();
    let mut earliest: Vec<Option<usize>> = vec![None; total + 1];
    let mut cursor = 0;
    let mut current: Option<(usize, usize)> = None;
    for (j, slot) in earliest.iter_mut().enumerate().skip(1) {
        while let Some(&start) = starts.get(cursor) {
            let (before, reach) = *current.get_or_insert_with(|| {
                let before = runs.partition_point(|run| *run < start);
                (before, before + eligible(start, total - before))
            });
            if reach < j {
                cursor += 1;
                current = None;
                continue;
            }
            if before < j {
                *slot = Some(before);
            }
            break;
        }
    }
    let mut previous = vec![0; total + 1];
    let mut next = vec![0; total + 1];
    for _ in 0..prides.min(total) {
        let mut carried = 0;
        for (j, (slot, start)) in next.iter_mut().zip(&earliest).enumerate() {
            if let Some(before) = *start {
                carried = carried.max(previous[before] + (j - before));
            }
            *slot = carried;
        }
        std::mem::swap(&mut previous, &mut next);
    }
    previous[total]
}

/// The definition the token `token` (generation 0, created before `at`)
/// has at history index `at`, for the receipt-free copy writers that read
/// the live definition as they resolve (round 7 of PR #1173, finding 1):
/// its creation's definition, unless a copy effect recorded on this exact
/// incarnation before `at` still applies there. The latest such application
/// decides (a later one overwrites an earlier one). A Saheeli, Sublime
/// Artificer -2 lasts until cleanup, so an upkeep after it ends it (the end
/// step is not cleanup); an Absorbing Man copy ends at its controller's
/// next upkeep. The deciding application must pass its writer's direct
/// checks (`saheeli_application_direct_v1`, `absorbing_application_direct_v1`:
/// identity, ordered targets, timing, zones, the added artifact type), and
/// its model or donor could have had the applied definition; the model's or
/// donor's own provenance is never authenticated here, which would recurse
/// into the same count. A contradictory deciding application gives None,
/// with no fallback to an earlier one. A present-day or once-seen definition
/// alone proves nothing. None too when the creation is not found. A recorded
/// as-enters copy (`EntryCopyApplied`, `entry_application_direct_v1`) lasts
/// as long as the incarnation. `eternal_legacy_e7a_v1::become_copy`
/// definitions leave no record and are not reconstructed (#1166).
fn token_def_at_v1(state: &GameState, token: ObjectId, at: usize) -> Option<u16> {
    let history = &state.engine.event_history;
    let (created_at, created_def) =
        (0..at.min(history.len())).find_map(|i| match history.get(i) {
            Some(event::CommittedEvent::CreateToken {
                object, token_def, ..
            }) if *object == token => Some((i, *token_def)),
            _ => None,
        })?;
    let link = ObjectLinkV4 {
        object: token,
        zone_change_count: 0,
    };
    for i in (created_at + 1..at).rev() {
        let Some(event::CommittedEvent::CopyEntryProvenanceV1 { journal }) = history.get(i) else {
            continue;
        };
        match journal.as_ref() {
            ProvenanceV1::SaheeliApplied {
                source,
                stack_item,
                host,
                model,
                values,
            } if *host == link => {
                if (i + 1..at).any(|k| {
                    matches!(
                        history.get(k),
                        Some(event::CommittedEvent::UpkeepBegan { .. })
                    )
                }) {
                    continue;
                }
                let agrees = saheeli_application_direct_v1(
                    state,
                    i,
                    *source,
                    *stack_item,
                    *host,
                    *model,
                    values,
                ) && link_could_have_card_def(state, *model, values.card_def);
                return agrees.then_some(values.card_def);
            }
            // An as-enters copy lasts as long as the incarnation (finding 1,
            // the ruling of 21:19Z): it decides unless a later application
            // still applies.
            ProvenanceV1::EntryCopyApplied {
                host,
                donor,
                values,
            } if *host == link => {
                return entry_application_direct_v1(state, i, *host, *donor, values)
                    .map(|_| values.card_def);
            }
            ProvenanceV1::AbsorbingCopyApplied {
                host,
                donor,
                until_turn_of,
                card_def,
                face_index,
                stack_item,
                ..
            } if *host == link => {
                if absorbing_expired_before_v1(state, *until_turn_of, i + 1, at) {
                    continue;
                }
                let agrees = absorbing_application_direct_v1(
                    state,
                    i,
                    *host,
                    *donor,
                    *until_turn_of,
                    *card_def,
                    *face_index,
                    *stack_item,
                ) && link_could_have_card_def(state, *donor, *card_def);
                return agrees.then_some(*card_def);
            }
            _ => {}
        }
    }
    Some(created_def)
}

/// Recorded control facts of permanent incarnations, keyed by (object,
/// generation), read once per check (round 7 of PR #1173, the lead's
/// corrections of 20:58Z on finding 2). Only where every control change is
/// recorded (`graveyard_order_v1::enabled`) can they rule a controller out:
/// elsewhere control can change with no row, and a controller observed at
/// another time disproves nothing.
struct ControlFactsV1 {
    /// Recorded control changes (`OrderedGraveyardControlGainedV1`): the
    /// position and the new controller.
    changes: BTreeMap<(ObjectId, u32), Vec<(usize, PlayerId)>>,
    /// Positions where the incarnation's controller is observed: its own
    /// published cast (the controller it enters under), a Springheart trigger
    /// contract (a receipt's producer or a countered landfall's), its
    /// departure from the battlefield (`controller_before`), and the live
    /// controller of an incarnation still on the battlefield.
    observed: BTreeMap<(ObjectId, u32), Vec<(usize, PlayerId)>>,
}

impl ControlFactsV1 {
    fn read(state: &GameState) -> Self {
        let history = &state.engine.event_history;
        let mut facts = Self {
            changes: BTreeMap::new(),
            observed: BTreeMap::new(),
        };
        for (i, event) in history.iter().enumerate() {
            match event {
                event::CommittedEvent::OrderedGraveyardControlGainedV1 {
                    permanent,
                    controller,
                } => facts
                    .changes
                    .entry((permanent.object, permanent.zone_change_count))
                    .or_default()
                    .push((i, *controller)),
                event::CommittedEvent::PublishedCastIdentityV1 { receipt } => {
                    if let Some(generation) = receipt.stack_zone_change_count.checked_add(1) {
                        facts
                            .observed
                            .entry((receipt.spell, generation))
                            .or_default()
                            .push((i, receipt.controller));
                    }
                }
                event::CommittedEvent::CopyEntryProvenanceV1 { journal } => {
                    if let ProvenanceV1::TokenCopyCreated { producer, .. }
                    | ProvenanceV1::AbilityCountered {
                        kind: CounteredAbilityKindV1::SpringheartLandfall { producer },
                        ..
                    } = journal.as_ref()
                    {
                        facts
                            .observed
                            .entry((producer.source, producer.zone_change_count))
                            .or_default()
                            .push((i, producer.controller));
                    }
                }
                event::CommittedEvent::ZoneChange {
                    object,
                    from: crate::state::Zone::Battlefield,
                    controller_before,
                    ..
                } => {
                    if let Some((crate::state::Zone::Battlefield, generation)) =
                        zone_and_zcc_before(state, *object, i)
                    {
                        facts
                            .observed
                            .entry((*object, generation))
                            .or_default()
                            .push((i, *controller_before));
                    }
                }
                _ => {}
            }
        }
        for (object, live) in state.objects.iter() {
            if live.zone == crate::state::Zone::Battlefield {
                facts
                    .observed
                    .entry((object, live.zone_change_count))
                    .or_default()
                    .push((history.len(), live.controller));
            }
        }
        facts
    }

    /// Whether `controller` possibly controlled `incarnation` at `at`, every
    /// control change being recorded: the latest change at or before `at`
    /// names the controller then; otherwise the controller observed in the
    /// same unchanged interval (before the next change), if any, must be
    /// `controller` (among them, where observations disagree), and a next
    /// change to `controller` shows it was someone else's before. With no
    /// observation in the interval nothing rules it out.
    fn possible(&self, incarnation: (ObjectId, u32), at: usize, controller: PlayerId) -> bool {
        let changes = self
            .changes
            .get(&incarnation)
            .map_or(&[][..], Vec::as_slice);
        if let Some(&(_, then)) = changes.iter().rev().find(|(i, _)| *i <= at) {
            return then == controller;
        }
        let next = changes.iter().find(|(i, _)| *i > at).copied();
        let bound = next.map_or(usize::MAX, |(i, _)| i);
        let mut observed = self
            .observed
            .get(&incarnation)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter(|(i, _)| *i < bound)
            .peekable();
        if observed.peek().is_none() {
            return next.is_none_or(|(_, to)| to != controller);
        }
        observed.any(|&(_, seen)| seen == controller)
    }
}

/// The as-enters copy an entering incarnation made.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryCopyKindV1 {
    #[cfg(feature = "popular-202612-fixtures")]
    Creature(CreatureCopyRuleV1),
    PhantasmalImage,
    SuperiorSpiderMan,
}

/// The definition `host` entered the battlefield as, before any as-enters
/// copy applied (round 7 of PR #1173, rulings of 22:12Z, 22:21Z and 22:28Z),
/// from the entering card's own evidence: a token's creation, or that
/// incarnation's own cast, its checked public printing
/// (`cast_identity_v1::checked_printing`). While that incarnation keeps its
/// copy, its saved physical card (`permanent_copies`) must be unique and
/// agree with that evidence, a token's on the face its receipt records
/// where it has one; after it departs none is required. With no cast (an
/// effect put it there), the saved physical card of that incarnation, or
/// once departed the card's own definition as now known: the physical card
/// saved for its current copy, or its live definition when no copy effect
/// applies to it. Never a definition a later incarnation borrowed, nor the
/// definitions it had, which hold both the entering card's and the copied
/// one's. None when unknown or contradictory.
fn entering_definition_v1(state: &GameState, host: ObjectLinkV4) -> Option<u16> {
    let live = state.objects.try_get(host.object)?;
    let still = live.zone == crate::state::Zone::Battlefield
        && live.zone_change_count == host.zone_change_count;
    let c8b = read_state(state);
    let mut saved = c8b
        .into_iter()
        .flat_map(|c8b| c8b.permanent_copies.iter())
        .filter(|saved| saved.host == host);
    let (saved, another) = (saved.next(), saved.next());
    if another.is_some() {
        return None;
    }
    let history = &state.engine.event_history;
    let evidence = if live.v4.is_token {
        let created = history.iter().find_map(|event| match event {
            event::CommittedEvent::CreateToken {
                object, token_def, ..
            } if *object == host.object => Some(*token_def),
            _ => None,
        })?;
        let receipt_face = history.iter().find_map(|event| match event {
            event::CommittedEvent::CopyEntryProvenanceV1 { journal } => match journal.as_ref() {
                ProvenanceV1::TokenCopyCreated { token, values, .. }
                    if token.object == host.object =>
                {
                    Some(values.face_index)
                }
                _ => None,
            },
            _ => None,
        });
        if saved.is_some_and(|saved| {
            saved.card_def != created || receipt_face.is_some_and(|face| face != saved.face_index)
        }) {
            return None;
        }
        Some(created)
    } else {
        let cast = history
            .iter()
            .enumerate()
            .find_map(|(at, event)| match event {
                event::CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.spell == host.object
                        && receipt.stack_zone_change_count.checked_add(1)
                            == Some(host.zone_change_count) =>
                {
                    Some((at, receipt))
                }
                _ => None,
            });
        match cast {
            Some((at, receipt)) => {
                let printed =
                    crate::cast_identity_v1::checked_printing(state, at, receipt, live.owner)
                        .ok()
                        .flatten()?;
                if saved.is_some_and(|saved| saved.card_def != printed) {
                    return None;
                }
                Some(printed)
            }
            None => None,
        }
    };
    match (evidence, saved) {
        (Some(def), Some(_)) => Some(def),
        (Some(def), None) => (!still).then_some(def),
        (None, Some(saved)) => Some(saved.card_def),
        (None, None) if still => None,
        (None, None) => {
            let link = ObjectLinkV4 {
                object: host.object,
                zone_change_count: live.zone_change_count,
            };
            if let Some(saved) =
                c8b.and_then(|c8b| c8b.permanent_copies.iter().find(|saved| saved.host == link))
            {
                return Some(saved.card_def);
            }
            (!copy_layer_over_v1(state, host.object)).then_some(live.card_def)
        }
    }
}

/// Whether a temporary or other copy effect currently covers the live
/// permanent `object`'s own or as-enters values: Saheeli, Sublime
/// Artificer's -2, an Aegis copy, `eternal_legacy_e7a_v1`'s or Absorbing
/// Man's copy.
fn copy_layer_over_v1(state: &GameState, object: ObjectId) -> bool {
    state
        .objects
        .try_get(object)
        .is_some_and(|live| live.zone == crate::state::Zone::Battlefield)
        && (crate::eternal_cube_c8b_v1::has_saheeli_copy(state, object)
            || crate::standard_cards_v1::active_aegis_copy(state, object)
            || crate::eternal_legacy_e7a_v1::active_copy(state, object)
            || crate::eternal_cube_c8c_v1::active_copy(state, object))
}

/// The physical printing of `object` as its card now records it (review of
/// PR #1173 at c1bcc9281, findings 1 and 2): off the battlefield its own
/// definition, every copy effect having ended as it left; on the
/// battlefield the printing its current incarnation's copy records save,
/// or its own definition when none applies
/// (`standard_cards_v1::archived_copy_printing`). None when that evidence
/// is contradictory.
fn physical_printing_v1(state: &GameState, object: ObjectId) -> Option<u16> {
    let live = state.objects.try_get(object)?;
    crate::standard_cards_v1::archived_copy_printing(
        state,
        ObjectLinkV4 {
            object,
            zone_change_count: live.zone_change_count,
        },
        live.card_def,
    )
}

/// Whether `card_def` is a land on `face`, or on either face when the face
/// is not recorded.
fn definition_is_land_v1(card_def: u16, face: Option<u8>) -> bool {
    let land = crate::card_def::CardType::Land;
    CARD_DEFS
        .get(usize::from(card_def))
        .is_some_and(|def| match face {
            Some(face) => def.types_for_face(face).contains(&land),
            None => {
                def.has_type(land)
                    || def
                        .transform_face
                        .as_ref()
                        .is_some_and(|back| back.types.contains(&land))
            }
        })
}

/// Whether `card_def` is a creature on `face`, or on either face when the
/// face is not recorded (as `definition_is_land_v1` reads a land).
fn definition_is_creature_v1(card_def: u16, face: Option<u8>) -> bool {
    let creature = crate::card_def::CardType::Creature;
    CARD_DEFS
        .get(usize::from(card_def))
        .is_some_and(|def| match face {
            Some(face) => def.types_for_face(face).contains(&creature),
            None => {
                def.has_type(creature)
                    || def
                        .transform_face
                        .as_ref()
                        .is_some_and(|back| back.types.contains(&creature))
            }
        })
}

/// The as-enters copy records of battlefield entries, read in one pass per
/// trigger count (review of PR #1173 at c1bcc9281, finding 1): the
/// `EntryCopyApplied` records by host incarnation, and each Phyrexian
/// Metamorph copy (`MetamorphCopied`) by the history index of its entry.
struct EntryCopiesV1 {
    applied: BTreeMap<(ObjectId, u32), Vec<usize>>,
    metamorph: BTreeMap<usize, usize>,
}

impl EntryCopiesV1 {
    fn read(state: &GameState) -> Self {
        use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
        let mut copies = Self {
            applied: BTreeMap::new(),
            metamorph: BTreeMap::new(),
        };
        for (at, event) in state.engine.event_history.of_kinds_v2(&[
            EventKindV1::CopyEntryProvenanceV1,
            EventKindV1::MeddlingMageEntryV1,
        ]) {
            match event {
                event::CommittedEvent::CopyEntryProvenanceV1 { journal } => {
                    if let ProvenanceV1::EntryCopyApplied { host, .. } = journal.as_ref() {
                        copies
                            .applied
                            .entry((host.object, host.zone_change_count))
                            .or_default()
                            .push(at);
                    }
                }
                event::CommittedEvent::MeddlingMageEntryV1 { journal } => {
                    if let JournalV1::MetamorphCopied {
                        entry_history_index,
                        ..
                    } = journal.as_ref()
                    {
                        copies.metamorph.insert(*entry_history_index, at);
                    }
                }
                _ => {}
            }
        }
        copies
    }

    /// The definition, with its face where recorded, that `object` entered
    /// the battlefield as by the entry at `at` (a move onto the battlefield,
    /// or a token creation of `created`), from that incarnation's own
    /// records: the Phyrexian Metamorph copy recorded with that entry
    /// (checked on every advance by `validate_retained`), or its as-enters
    /// copy (`EntryCopyApplied`, unique and passing
    /// `entry_application_direct_v1`; a contradictory one gives None); else
    /// the token's creation, or the card's physical printing
    /// (`physical_printing_v1`) on either face, since the face a card enters
    /// on is not recorded. Never a definition a later incarnation or a later
    /// copy effect gave it.
    fn entered_as(
        &self,
        state: &GameState,
        object: ObjectId,
        at: usize,
        created: Option<u16>,
    ) -> Option<(u16, Option<u8>)> {
        use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
        let history = &state.engine.event_history;
        if let Some(event::CommittedEvent::MeddlingMageEntryV1 { journal }) = self
            .metamorph
            .get(&at)
            .and_then(|&position| history.get(position))
        {
            if let JournalV1::MetamorphCopied { entrant, copy, .. } = journal.as_ref() {
                if entrant.source == object {
                    return Some(
                        copy.values
                            .as_ref()
                            .map_or((copy.copied.card_def, None), |values| {
                                (values.card_def, Some(values.face_index))
                            }),
                    );
                }
            }
        }
        // Only an object with some as-enters copy has its entry's
        // generation rewound.
        if self
            .applied
            .range((object, 0)..=(object, u32::MAX))
            .next()
            .is_some()
        {
            let generation = match created {
                Some(_) => Some(0),
                None => match zone_and_zcc_at(state, object, at) {
                    Some((Zone::Battlefield, generation)) => Some(generation),
                    _ => None,
                },
            };
            if let Some(positions) =
                generation.and_then(|generation| self.applied.get(&(object, generation)))
            {
                let [position] = positions.as_slice() else {
                    return None;
                };
                let Some(event::CommittedEvent::CopyEntryProvenanceV1 { journal }) =
                    history.get(*position)
                else {
                    return None;
                };
                let ProvenanceV1::EntryCopyApplied {
                    host,
                    donor,
                    values,
                } = journal.as_ref()
                else {
                    return None;
                };
                return entry_application_direct_v1(state, *position, *host, *donor, values)
                    .map(|_| (values.card_def, Some(values.face_index)));
            }
        }
        match created {
            Some(token_def) => Some((token_def, Some(0))),
            None => physical_printing_v1(state, object).map(|card_def| (card_def, None)),
        }
    }
}

/// The checks of an `EntryCopyApplied` record at `at` that read the record
/// and its own history only, never the donor's provenance (round 7 of PR
/// #1173, rulings of 21:19Z and 22:12Z): the record unique for its host,
/// host and donor different, the host on the battlefield there and having
/// had the copied definition, structurally possible values
/// (`token_copy_values_structurally_valid_v1`), the live saved copy while
/// that incarnation lasts and, while no other copy covers it, the installed
/// definition and modifications the record's, and the origin the entering
/// card itself allows
/// (`entering_definition_v1`): Phantasmal Image copies a creature on the
/// battlefield, possibly of the copied definition, as an Illusion that is
/// sacrificed when targeted; Superior Spider-Man copies a creature card in a
/// graveyard whose physical printing (`physical_printing_v1`) is that
/// definition, on face 0 with exactly his modifications.
/// A mana-bounded creature copy also keeps the grant from its entry rule.
/// The caller authenticates inherited modifiers for battlefield donors.
fn entry_application_direct_v1(
    state: &GameState,
    at: usize,
    host: ObjectLinkV4,
    donor: ObjectLinkV4,
    values: &CopiableValuesV1,
) -> Option<EntryCopyKindV1> {
    let kind = match crate::card_def::CARD_DEFS
        .get(usize::from(entering_definition_v1(state, host)?))?
        .name
    {
        crate::eternal_cube_c8b_v1::PHANTASMAL_IMAGE => EntryCopyKindV1::PhantasmalImage,
        crate::eternal_cube_c8b_v1::SUPERIOR_SPIDER_MAN => EntryCopyKindV1::SuperiorSpiderMan,
        #[cfg(feature = "popular-202612-fixtures")]
        name => {
            let rule = crate::popular_w08_v1::copy_entry_rule(name)?;
            if entry_rule_for_link(state, host) != Some(rule) {
                return None;
            }
            EntryCopyKindV1::Creature(rule)
        }
        #[cfg(not(feature = "popular-202612-fixtures"))]
        _ => return None,
    };
    let copied_def = crate::card_def::CARD_DEFS.get(usize::from(values.card_def))?;
    let history = &state.engine.event_history;
    let duplicate = history.iter().enumerate().any(|(i, other)| {
        i != at
            && matches!(
                other,
                event::CommittedEvent::CopyEntryProvenanceV1 { journal }
                    if matches!(
                        journal.as_ref(),
                        ProvenanceV1::EntryCopyApplied { host: h, .. } if *h == host
                    )
            )
    });
    let host_still_same = state.objects.try_get(host.object).is_some_and(|live| {
        live.zone == crate::state::Zone::Battlefield
            && live.zone_change_count == host.zone_change_count
    });
    // A token's receipt, where the writer made one, is unique, written
    // before this application, and owns the token's creation and generation
    // with its identity and batch checks (`token_copy_receipt_admissible_v1`;
    // ruling of 22:21Z, item 2). A token the writer gave no receipt needs none.
    let receipt_contradicts = state
        .objects
        .try_get(host.object)
        .is_some_and(|live| live.v4.is_token)
        && match token_copy_receipt_of_v1(state, host.object, at) {
            None => true,
            Some(None) => false,
            Some(Some(receipt_at)) => token_copy_receipt_admissible_v1(state, receipt_at).is_none(),
        };
    // A token's recorded ability values are the ones its native histories
    // give that incarnation at its creation, live or departed, never read
    // from the application itself (round 9 of PR #1173, finding 8).
    let token_abilities_contradict = state
        .objects
        .try_get(host.object)
        .is_some_and(|live| live.v4.is_token)
        && native_token_abilities_v1(state, host)
            != Some((
                values.copied_end_step_sacrifices_v1,
                values.copied_nightmare_v1,
            ));
    if duplicate
        || receipt_contradicts
        || token_abilities_contradict
        || host.object == donor.object
        || zone_and_zcc_at(state, host.object, at)
            != Some((crate::state::Zone::Battlefield, host.zone_change_count))
        || !crate::standard_cards_v1::had_card_def(
            state,
            host.object,
            host.zone_change_count,
            values.card_def,
        )
        || !token_copy_values_structurally_valid_v1(values)
        || !saved_saheeli_values_match_v1(state, host, Some(at), values.card_def, Some(values))
        || (host_still_same
            && !read_state(state)
                .is_some_and(|c8b| c8b.permanent_copies.iter().any(|saved| saved.host == host)))
    {
        return None;
    }
    // The entry writer installs the prototype marker on this incarnation.
    // A parked copy retains that evidence while the play query hides it.
    if !host_still_same
        && installed_values_since_v1(state, host, at, CopyRoleV1::Host)
            .is_some_and(|installed| installed.prototyped != values.prototyped)
    {
        return None;
    }
    // While the entry copy is the visible layer of that live incarnation (no
    // temporary or other copy over it), it installed exactly the recorded
    // definition and modifications (ruling of 22:28Z), and the recorded
    // copied end-step sacrifice count and Nightmare flag, which the copied
    // token ability and Harvester validators check against their native
    // receipts (review of PR #1173 at c1bcc9281, finding 7). A later layer's
    // own record, its expiry and a departure are left to their own checks.
    if host_still_same
        && !copy_layer_over_v1(state, host.object)
        && state.objects.try_get(host.object).is_some_and(|live| {
            live.card_def != values.card_def
                || crate::eternal_pauper_pf2c_v1::is_prototyped_permanent(state, host.object)
                    != values.prototyped
                || current_copy_mods(state, host).unwrap_or_default() != values.mods
                || live.v4.copied_end_step_sacrifices_v1 != values.copied_end_step_sacrifices_v1
                || live.v4.copied_nightmare_v1 != values.copied_nightmare_v1
        })
    {
        return None;
    }
    let origin = match kind {
        #[cfg(feature = "popular-202612-fixtures")]
        EntryCopyKindV1::Creature(rule) => {
            zone_and_zcc_before(state, donor.object, at)
                == Some((Zone::Battlefield, donor.zone_change_count))
                && values.mods.creature_grant_v1 == rule.grant()
                && link_could_have_card_def(state, donor, values.card_def)
        }
        EntryCopyKindV1::PhantasmalImage => {
            zone_and_zcc_at(state, donor.object, at)
                == Some((crate::state::Zone::Battlefield, donor.zone_change_count))
                && values.mods.illusion_sacrifice
                && link_could_have_card_def(state, donor, values.card_def)
        }
        // The graveyard card's own printing, which a later copy layer of a
        // later incarnation does not change (review of PR #1173 at
        // c1bcc9281, finding 2).
        EntryCopyKindV1::SuperiorSpiderMan => {
            values.face_index == 0
                && zone_and_zcc_at(state, donor.object, at)
                    == Some((crate::state::Zone::Graveyard, donor.zone_change_count))
                && physical_printing_v1(state, donor.object) == Some(values.card_def)
                && crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def(copied_def)
                && values.mods == spider_man_mods()
        }
    };
    origin.then_some(kind)
}

/// Whether recorded evidence leaves `controller` possibly in control of the
/// permanent `object` at `generation` at history index `at` (the lead's
/// ruling on finding 1; neither the live controller nor the creation
/// controller alone proves control then). A recorded control change
/// (`OrderedGraveyardControlGainedV1`, kept when graveyard order is
/// enabled) at or before `at` names the controller then; the first one
/// after `at` naming `controller` shows it was someone else's then. Where
/// every control change is recorded, a token with none before `at` keeps
/// its creator (`created_for`). Otherwise nothing recorded rules it out
/// (#1166).
fn may_control_at_v1(
    state: &GameState,
    (object, generation): (ObjectId, u32),
    at: usize,
    controller: PlayerId,
    created_for: Option<PlayerId>,
) -> bool {
    let changes: Vec<(usize, PlayerId)> = state
        .engine
        .event_history
        .iter()
        .enumerate()
        .filter_map(|(index, event)| match event {
            event::CommittedEvent::OrderedGraveyardControlGainedV1 {
                permanent,
                controller: gained,
            } if permanent.object == object && permanent.zone_change_count == generation => {
                Some((index, *gained))
            }
            _ => None,
        })
        .collect();
    if let Some(&(_, then)) = changes.iter().rev().find(|(index, _)| *index <= at) {
        return then == controller;
    }
    if changes
        .iter()
        .find(|(index, _)| *index > at)
        .is_some_and(|&(_, next)| next == controller)
    {
        return false;
    }
    !(crate::graveyard_order_v1::enabled(state)
        && created_for.is_some_and(|creator| creator != controller))
}

/// The creation that the Springheart Nantuko receipt at `at` authenticates
/// as its trigger's paid outcome, if it does; never a creation the receipt
/// merely names. The receipt must pass the same identity and chronology
/// checks its own copy would (`token_copy_receipt_admissible_v1`), and the
/// same non-recursive producer evidence: the producer, a different object
/// from the donor, was a Springheart Nantuko on the battlefield at the
/// creation, with the donor on the battlefield there, the donor could have
/// had the copied definition, and the producer is shown attached to it
/// (`springheart_attached_v1`). Provenance is never re-entered.
fn springheart_paid_insect_claim_v1(state: &GameState, at: usize) -> Option<usize> {
    let Some(event::CommittedEvent::CopyEntryProvenanceV1 { journal }) =
        state.engine.event_history.get(at)
    else {
        return None;
    };
    let ProvenanceV1::TokenCopyCreated {
        create_at,
        donor,
        values,
        ..
    } = journal.as_ref()
    else {
        return None;
    };
    let authenticated = springheart_receipt_direct_v1(state, at)
        && link_could_have_card_def(state, *donor, values.card_def);
    authenticated.then_some(*create_at)
}

/// The direct checks every Springheart Nantuko `TokenCopyCreated` receipt at
/// `at` faces, whether or not its token is the one copied (round 7 of PR
/// #1173, finding 3, and the lead's corrections of 20:58Z): its structure
/// (`token_copy_receipt_admissible_v1`), and its recorded trigger contract
/// as the writer records it, a landfall trigger of a Springheart Nantuko on
/// the battlefield whose owner is the card's and whose recorded host is the
/// donor, another object; the producer that incarnation and a Springheart
/// Nantuko at the creation, the donor on the battlefield there. The paid
/// copy takes the values the writer captures from its donor
/// (`eternal_cube_c8b_v1::try_execute`), so where the donor's installed
/// values are visible with the recorded definition and face and nothing
/// can have rewritten them since the creation
/// (`installed_values_since_v1`), its modifications are the recorded ones:
/// evidence independent of the token that survives its departure (round
/// 11a of PR #1173, finding 5 of the review at dec9bec72, rulings
/// 1455-1462). The same holds for prototype status. Every counted payment
/// also needs its own live attachment or exact historical Bestow target,
/// even when a different copy was selected. No recursive authentication
/// or later receipt is required.
fn springheart_receipt_direct_v1(state: &GameState, at: usize) -> bool {
    let Some(event::CommittedEvent::CopyEntryProvenanceV1 { journal }) =
        state.engine.event_history.get(at)
    else {
        return false;
    };
    let ProvenanceV1::TokenCopyCreated {
        create_at,
        producer,
        donor,
        values,
        ..
    } = journal.as_ref()
    else {
        return false;
    };
    let battlefield = crate::state::Zone::Battlefield;
    token_copy_receipt_admissible_v1(state, at).is_some()
        && card_id_by_name(crate::eternal_cube_c8b_v1::SPRINGHEART_NANTUKO)
            == Some(producer.card_def)
        && producer.zone == battlefield
        && producer.attached_to == Some(*donor)
        && producer.source != donor.object
        && state
            .objects
            .try_get(producer.source)
            .is_some_and(|live| live.owner == producer.owner)
        && zone_and_zcc_at(state, producer.source, *create_at)
            == Some((battlefield, producer.zone_change_count))
        && object_was_named_on_battlefield_at(
            state,
            producer.source,
            crate::eternal_cube_c8b_v1::SPRINGHEART_NANTUKO,
            *create_at,
        )
        && zone_and_zcc_at(state, donor.object, *create_at)
            == Some((battlefield, donor.zone_change_count))
        && springheart_attached_v1(state, producer, donor, *create_at) == Some(true)
        && installed_values_since_v1(state, *donor, *create_at, CopyRoleV1::Donor).is_none_or(
            |installed| {
                // The link still has its raw marker even if a normal copy
                // of the same printing was on top at the landfall.
                (installed.card_def, installed.face_index) != (values.card_def, values.face_index)
                    || (captured_mods_match_v1(
                        state,
                        *donor,
                        *create_at,
                        (values.card_def, values.face_index, values.prototyped),
                        &installed.mods,
                        |visible| *visible == values.mods,
                    ) && prototype_capture_matches_v1(
                        state,
                        *donor,
                        *create_at,
                        values.card_def,
                        values.face_index,
                        installed.prototyped,
                        values.prototyped,
                    ))
            },
        )
}

/// Whether a cast, an upkeep or an end step lies between a token's creation
/// at `create_at` and its receipt at `at` (`create_at < at`), which no
/// single resolution allows.
fn token_copy_window_broken_v1(state: &GameState, create_at: usize, at: usize) -> bool {
    (create_at + 1..at).any(|idx| {
        matches!(
            state.engine.event_history.get(idx),
            Some(
                event::CommittedEvent::PublishedCastIdentityV1 { .. }
                    | event::CommittedEvent::SpellCast { .. }
                    | event::CommittedEvent::UpkeepBegan { .. }
                    | event::CommittedEvent::BeginningEndStep { .. }
            )
        )
    })
}

/// Whether Springheart Nantuko `producer` is shown attached to `donor` for a
/// copy created at `create_at`. A live attachment of the same incarnation
/// shows it. Every other case is historical and needs two independent
/// records to agree with `donor` exactly (object and generation): the
/// trigger's recorded host (`producer.attached_to`, the trigger's link at
/// its creation) and the Bestow cast's resolved target
/// (`springheart_bestow_target_v1`). With the host departed or no longer a
/// creature, or the producer gone, that suffices. With producer and host
/// both still the same live incarnations and the host a creature, the
/// producer must also be detached, both links cleared: a Bestow Aura whose
/// host gains protection from it, or otherwise stops being a legal host,
/// detaches with no history row and no change of generation
/// (`eternal_cube_c8b_v1::unattach_illegal_bestow`, CR 702.103e); a
/// producer attached elsewhere is refused (rulings of 2026-12-11 on PR
/// #1173). None when either object is unknown.
fn springheart_attached_v1(
    state: &GameState,
    producer: &AbilitySourceContractV4,
    donor: &ObjectLinkV4,
    create_at: usize,
) -> Option<bool> {
    let producer_live = state.objects.try_get(producer.source)?;
    let donor_live = state.objects.try_get(donor.object)?;
    // The recorded trigger contract itself, on either route: a landfall
    // trigger of a Springheart Nantuko on the battlefield, its owner the
    // card's (not necessarily the controller), and its recorded host exactly
    // the donor (review of PR #1173 at edfd38332, finding 4).
    if producer.zone != crate::state::Zone::Battlefield
        || producer.owner != producer_live.owner
        || producer.attached_to != Some(*donor)
    {
        return Some(false);
    }
    let producer_same = producer_live.zone == crate::state::Zone::Battlefield
        && producer_live.zone_change_count == producer.zone_change_count;
    let donor_same = donor_live.zone == crate::state::Zone::Battlefield
        && donor_live.zone_change_count == donor.zone_change_count;
    if producer_same && producer_live.v4.attached_to == Some(*donor) {
        return Some(true);
    }
    if producer_same
        && donor_same
        && crate::engine::object_has_type(state, donor.object, crate::card_def::CardType::Creature)
        && (producer_live.v4.attached_to.is_some()
            || donor_live.attachments.contains(&producer.source))
    {
        return Some(false);
    }
    Some(springheart_bestow_target_v1(
        state, producer, donor, create_at,
    ))
}

/// Whether the producer's recorded Bestow cast resolved targeting exactly
/// `donor` before `create_at`, read in the order the engine writes it
/// (lead's ruling on 0d61d37a4, PR #1173). The cast is the publication of
/// the stack incarnation the producer resolved from
/// (`stack_zone_change_count + 1`). `engine::finalize_cast` logs its
/// original targets (`log_final_targeting_events`) before that publication
/// and after any earlier cast's markers; a legal retarget
/// (`retarget_spell_targets_v1`) logs the same identity again while the
/// spell is on the stack. The spell's actual entry is the producer's first
/// zone change after the publication, which must be from the stack to the
/// battlefield, before the creation (Bestow's entry is a committed
/// `ZoneChange`; the cast onto the stack is not). The original target must
/// exist; the latest target of that identity up to the entry controls. A
/// row after the entry, or of another identity, never stands in.
fn springheart_bestow_target_v1(
    state: &GameState,
    producer: &AbilitySourceContractV4,
    donor: &ObjectLinkV4,
    create_at: usize,
) -> bool {
    let history = &state.engine.event_history;
    // A marker of the cast's identity: its target, generation and targeting
    // controller, refused (Some(None)) unless that incarnation was on the
    // battlefield at the marker (review of PR #1173 at edfd38332, finding
    // 6).
    let target_of = |at: usize, cast: crate::ids::StackItemId| match history.get(at) {
        Some(event::CommittedEvent::Targeted {
            target,
            target_zone_change_count,
            targeting_stack_item,
            targeting_controller,
        }) if *targeting_stack_item == cast => Some(
            (zone_and_zcc_at(state, *target, at)
                == Some((crate::state::Zone::Battlefield, *target_zone_change_count)))
            .then_some((*target, *target_zone_change_count, *targeting_controller)),
        ),
        _ => None,
    };
    history[..create_at]
        .iter()
        .enumerate()
        .any(|(cast_at, ev)| {
            let event::CommittedEvent::PublishedCastIdentityV1 { receipt } = ev else {
                return false;
            };
            if receipt.spell != producer.source
                || receipt.stack_zone_change_count.checked_add(1)
                    != Some(producer.zone_change_count)
            {
                return false;
            }
            let cast = receipt.stack_item_id;
            let start = history[..cast_at]
                .iter()
                .rposition(|row| {
                    matches!(
                        row,
                        event::CommittedEvent::SpellCast { .. }
                            | event::CommittedEvent::PublishedCastIdentityV1 { .. }
                    )
                })
                .map_or(0, |at| at + 1);
            // The original marker, logged before the publication: exactly one
            // for this single-target spell (round 7 of PR #1173, finding 6),
            // a possible incarnation, by the casting controller.
            let original: Vec<_> = (start..cast_at)
                .filter_map(|at| target_of(at, cast))
                .collect();
            if original.len() != 1
                || original.iter().any(|marker| {
                    marker.is_none_or(|(_, _, controller)| controller != receipt.controller)
                })
            {
                return false;
            }
            let Some(entry) = (cast_at + 1..create_at).find(|&at| {
                matches!(
                    history.get(at),
                    Some(event::CommittedEvent::ZoneChange { object, .. })
                        if *object == producer.source
                )
            }) else {
                return false;
            };
            if !matches!(
                history.get(entry),
                Some(event::CommittedEvent::ZoneChange {
                    from: crate::state::Zone::Stack,
                    to: crate::state::Zone::Battlefield,
                    ..
                })
            ) {
                return false;
            }
            // Every later same-identity marker before the entry (a legal
            // retarget, possibly by another controller) is a possible
            // incarnation too; the last marker before the entry decides.
            let retargets: Vec<_> = (cast_at + 1..entry)
                .filter_map(|at| target_of(at, cast))
                .collect();
            if retargets.iter().any(Option::is_none) {
                return false;
            }
            // `retarget_spell_targets_v1` logs a redirect only when the
            // target changed, compared by object (engine.rs), so each marker
            // names another object than the one before it; a return to an
            // earlier target through a different one stays possible.
            let objects: Vec<_> = original
                .iter()
                .chain(&retargets)
                .map(|marker| marker.map(|(target, _, _)| target))
                .collect();
            if objects.windows(2).any(|pair| pair[0] == pair[1]) {
                return false;
            }
            retargets
                .last()
                .or(original.last())
                .copied()
                .flatten()
                .is_some_and(|(target, generation, _)| {
                    (target, generation) == (donor.object, donor.zone_change_count)
                })
        })
}

/// The creature grant a receipt-free token took from a Fractured Identity
/// resolution (review of PR #1173 at c1bcc9281, finding 3, and rulings
/// 905-917), from recorded evidence only, never the token's live
/// modifications. The resolution is shown by: the token's creation before
/// `before`; just before it (no other move, other creation, cast, upkeep or
/// end step between; the batch's own creations excepted) the exile of a
/// battlefield permanent controlled by the creating player's opponent
/// ("each player other than its controller"); and a published cast whose
/// checked printing (`cast_identity_v1::checked_printing`) is Fractured
/// Identity, still on the stack at its cast generation at the exile and at
/// the creation (no earlier exit), whose last `Targeted` row before the
/// exile (its final target, a retarget included; the original target row
/// may precede the publication) names that incarnation. None when no such
/// resolution is shown: the token is not Fractured Identity's. Once it is,
/// the token's definition must be one that permanent possibly had there
/// (`donor_def_and_face_match`) and its grant is the one in that
/// permanent's modifications as authenticated at the exile
/// (`authenticated_mods_for_link`, which checks its entry application), as
/// Fractured Identity's copy template captures it: `Some(Some(grant))`,
/// possibly empty, or `Some(None)` when that contradicts the evidence (the
/// token is then refused, never given the default).
#[cfg(feature = "popular-202612-fixtures")]
fn fractured_identity_grant_v1(
    state: &GameState,
    token: ObjectLinkV4,
    before: usize,
    depth: u8,
) -> Option<Option<CreatureGrantV1>> {
    let history = &state.engine.event_history;
    let fractured = card_id_by_name("Fractured Identity")?;
    let (created, definition, controller) =
        (0..before.min(history.len())).find_map(|at| match history.get(at) {
            Some(event::CommittedEvent::CreateToken {
                object,
                token_def,
                controller,
                ..
            }) if *object == token.object => Some((at, *token_def, *controller)),
            _ => None,
        })?;
    let mut exiled_at = None;
    for at in (0..created).rev() {
        match history.get(at) {
            Some(event::CommittedEvent::ZoneChange {
                from: Zone::Battlefield,
                to: Zone::Exile,
                ..
            }) => {
                exiled_at = Some(at);
                break;
            }
            Some(event::CommittedEvent::CreateToken {
                token_def,
                controller: created_for,
                ..
            }) if *token_def == definition && *created_for == controller => {}
            Some(
                event::CommittedEvent::ZoneChange { .. }
                | event::CommittedEvent::CreateToken { .. }
                | event::CommittedEvent::PublishedCastIdentityV1 { .. }
                | event::CommittedEvent::SpellCast { .. }
                | event::CommittedEvent::UpkeepBegan { .. }
                | event::CommittedEvent::BeginningEndStep { .. },
            ) => return None,
            _ => {}
        }
    }
    let exiled_at = exiled_at?;
    let Some(event::CommittedEvent::ZoneChange {
        object: exiled,
        controller_before,
        ..
    }) = history.get(exiled_at)
    else {
        return None;
    };
    let Some((Zone::Battlefield, generation)) = zone_and_zcc_before(state, *exiled, exiled_at)
    else {
        return None;
    };
    if *exiled == token.object || controller != controller_before.opponent() {
        return None;
    }
    let resolving = history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .take_while(|(at, _)| *at < exiled_at)
        .any(|(at, event)| {
            let event::CommittedEvent::PublishedCastIdentityV1 { receipt } = event else {
                return false;
            };
            let on_stack = |position: usize| {
                zone_and_zcc_before(state, receipt.spell, position)
                    == Some((Zone::Stack, receipt.stack_zone_change_count))
            };
            state.objects.try_get(receipt.spell).is_some_and(|spell| {
                crate::cast_identity_v1::checked_printing(state, at, receipt, spell.owner)
                    == Ok(Some(fractured))
            }) && on_stack(exiled_at)
                && on_stack(created)
                // The original target row, before the publication, is the
                // caster's (round 9, finding 9); a redirect after it may be
                // anyone's, and the final target decides.
                && original_marker_controller_v1(state, at, receipt.stack_item_id)
                    == Some(receipt.controller)
                && last_target_before_v1(state, receipt.stack_item_id, exiled_at)
                    == Some((*exiled, generation))
        });
    if !resolving {
        return None;
    }
    let link = ObjectLinkV4 {
        object: *exiled,
        zone_change_count: generation,
    };
    if ![0, 1].into_iter().any(|face| {
        donor_def_and_face_match(state, link, exiled_at, definition, face, None, depth + 1)
    }) {
        return Some(None);
    }
    let evidenced = authenticated_mods_for_link(state, link, exiled_at, depth + 1)
        .map(|mods| mods.creature_grant_v1);
    // Fractured Identity snapshots the exiled permanent's grant. An exiled
    // receipt-free token nothing observed has no evidenced grant of its own
    // (the default), so the grant observed on the new token is a demand,
    // accepted only when that intermediate possibly had it by strictly
    // earlier evidence (`source_grant_possible_v1`: no application, no
    // observation, a recorded origin and a possible earlier copy source with
    // it); a contradiction refuses (round 9 of PR #1173, finding 3).
    if let Ok(Some(demand)) = observed_token_grant_v1(state, token, created, definition) {
        if depth < 8
            && Some(demand) != evidenced
            && !demand.is_empty()
            && source_grant_possible_v1(state, link, exiled_at, demand, depth + 1)
        {
            return Some(Some(demand));
        }
    }
    Some(evidenced)
}

/// The target and its generation named by the last `Targeted` row of
/// `identity` before `before`: the final target a spell or ability with one
/// target resolves with, after any retarget. The engine logs battlefield
/// and stack objects, but only Zul Ashur's graveyard targets, so the
/// graveyard returns below never use it (rulings 1229-1241).
fn last_target_before_v1(
    state: &GameState,
    identity: StackItemId,
    before: usize,
) -> Option<(ObjectId, u32)> {
    last_target_in_v1(state, identity, 0..before)
}

fn last_target_in_v1(
    state: &GameState,
    identity: StackItemId,
    range: std::ops::Range<usize>,
) -> Option<(ObjectId, u32)> {
    state.engine.event_history[range]
        .iter()
        .rev()
        .find_map(|event| match event {
            event::CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item,
                ..
            } if *targeting_stack_item == identity => Some((*target, *target_zone_change_count)),
            _ => None,
        })
}

/// The controller a supported noncast return put `object` onto the
/// battlefield under at its entry row `entry` (round 9 of PR #1173, finding
/// 1, as corrected by rulings 1229-1241): the entry lies within the
/// resolution of a published spell whose registered route returns its
/// targeted card from a graveyard under its caster's control (Reanimate),
/// as `spell_resolved_return_v1` shows it. A zero-value return can also
/// fit the response of an opposing Necromancy. Its exact pair decides
/// the return while retained. An earlier trigger that made a token
/// while the spell waited is handled outside the spell path.
/// Otherwise Animate Dead's return (`animate_dead_return_controller_v1`,
/// round 9b, item 4): its trigger's controller, with every controller the
/// evidence leaves possible (rulings 1353-1367). None when no such return is
/// shown, and the entry row's own `controller_before` stands.
fn resolving_return_controllers_v1(
    state: &GameState,
    object: ObjectId,
    entry: usize,
    copies: &EntryCopiesV1,
) -> Option<Vec<PlayerId>> {
    let (Zone::Graveyard, generation) = zone_and_zcc_before(state, object, entry)? else {
        return None;
    };
    let card = (object, generation);
    reanimate_controller_v1(state, card, entry, copies)
        .map(|controller| vec![controller])
        .or_else(|| animate_dead_return_controller_v1(state, card, entry, copies))
}

fn reanimate_controller_v1(
    state: &GameState,
    card: (ObjectId, u32),
    entry: usize,
    copies: &EntryCopiesV1,
) -> Option<PlayerId> {
    state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .take_while(|(at, _)| *at < entry)
        .find_map(|(at, event)| {
            let event::CommittedEvent::PublishedCastIdentityV1 { receipt } = event else {
                return None;
            };
            let owner = state.objects.try_get(receipt.spell)?.owner;
            let printing =
                crate::cast_identity_v1::checked_printing(state, at, receipt, owner).ok()??;
            let returns = matches!(
                registered_route(printing),
                Some(Route::ResolvingSpell {
                    from: Zone::Graveyard,
                    targeted: true,
                    under_owner: false,
                })
            );
            if !returns {
                return None;
            }
            // Round 19d of PR #1173 (rulings 1938-1947): under the player it
            // resolved under. Round 20c (rulings 2005-2017): as its departure
            // records it (`resolved_under_v1`).
            match spell_resolved_return_v1(state, at, receipt, card, entry, Some(copies))? {
                ReturnEvidenceV1::Resolved(player) => Some(player),
                ReturnEvidenceV1::ConflictingLoss(_) => None,
            }
        })
}

/// Whether a row between a return's evidence and the entry it explains
/// could stand for another return, cast or resolution (rulings 1229-1241):
/// a move onto the battlefield or off the stack, a published or bare cast,
/// or a copy-producer publication.
fn return_interval_crossed_v1(event: Option<&CommittedEvent>) -> bool {
    matches!(
        event,
        Some(
            CommittedEvent::ZoneChange {
                to: Zone::Battlefield,
                ..
            } | CommittedEvent::ZoneChange {
                from: Zone::Stack,
                ..
            } | CommittedEvent::PublishedCastIdentityV1 { .. }
                | CommittedEvent::SpellCast { .. }
                | CommittedEvent::CopyProducerAbilityPublishedV1 { .. }
        )
    )
}

/// A loss by the wrong player or for the wrong amount contradicts the resolution.
/// Keep it distinct from the absence of a matching return.
enum ReturnEvidenceV1 {
    Resolved(PlayerId),
    ConflictingLoss(PlayerId),
}

/// Whether the published cast `receipt` (at `cast_at`) of a graveyard
/// return spell (Reanimate) resolved the return of `card` (its graveyard
/// incarnation) at the entry row `entry` (rulings 1229-1241). An ordinary
/// graveyard target writes no `Targeted` row, so the target is unrecorded;
/// the resolution is shown instead. The card is in that graveyard
/// incarnation from the cast to the entry (no move between) or, round 19d
/// of PR #1173 (rulings 1938-1947), from the last completed Misdirection
/// (round 21a, rulings 2054-2063: or Commandeer) aimed at the spell
/// (`aimed_under_v1`), and the spell on the stack at
/// its cast generation at the entry. The spell's own next
/// move off the stack ends that resolution. Flashback and replacement
/// effects can send the spell to exile instead of the graveyard. Between
/// the entry and that move, nothing else enters the battlefield, leaves the
/// stack, is cast or is published (`return_interval_crossed_v1`), and there
/// is exactly one life loss of the caster, of the card's printed mana value
/// (Reanimate's own, `ReanimateV1`), when that value is positive. Round 19d
/// of PR #1173 (rulings 1938-1947): as the writer replaces that value at
/// the loss (`replaced_loss_matches_v1`, Bloodletter of Aclazotz), and no other
/// amount; the caster there is the player the spell resolved under (a
/// completed Commandeer). Round 20c of PR #1173 (rulings 2005-2017, review
/// of 504207bea, finding 3): that player as the spell's move off the stack
/// records it, bound to its caster or a completed Commandeer
/// (`resolved_under_v1`; round 21b, rulings 2054-2063: one that could have
/// resolved, under its controller as its own departure records it), and
/// returned. A single incompatible loss is distinguished only when the
/// cast, target incarnation, resolving controller and interval all match.
/// A spell merely waiting on the stack
/// (another resolution first), a fizzle (no loss) or an unrelated loss
/// shows nothing, and the entry row's own controller stands. Round 22c of
/// PR #1173 (rulings 2190-2199, review of 51c712437, finding 3): the card's
/// targeting and that player come from one possible history
/// (`aimed_under_v1`): a Commandeer that chose the card took the spell first.
///
/// `ReanimateV1` loses life only for a positive value (rulings 1426-1436),
/// so a card of mana value zero leaves no loss to show the resolution. Its
/// return counts only when its printing is a creature card (Reanimate's
/// legal target), the caster loses no life between the entry and that move,
/// and the responses above it have finished by the entry: read here
/// (`completed_responses_v1`) with `responses`, or, with None, by the
/// caller's own scan of those rows (`unspent_entry_trigger_v1`, the spell
/// its top open response, round 15h of PR #1173, rulings 1705-1712), so
/// nothing reads them twice or recursively. A positive mana value requires
/// the identifying loss in that resolution and never reads the responses.
/// A landfall that already made a token while Reanimate waited is a
/// separate resolution. Reanimate itself never creates tokens, and its
/// own landfall can resolve only after the spell leaves the stack.
fn spell_resolved_return_v1(
    state: &GameState,
    cast_at: usize,
    receipt: &crate::cast_identity_v1::ReceiptV1,
    card: (ObjectId, u32),
    entry: usize,
    responses: Option<&EntryCopiesV1>,
) -> Option<ReturnEvidenceV1> {
    let history = &state.engine.event_history;
    // Round 19d of PR #1173 (rulings 1938-1947): or in that incarnation when
    // a completed Misdirection chose it as the new target. Round 20b: none
    // when that is contradicted. Round 21a (rulings 2054-2063): or a
    // completed Commandeer. Round 22c (rulings 2190-2199): in a possible
    // history, bound below to the player it leaves under (`aimed_under_v1`).
    let aimed_under = aimed_under_v1(state, (cast_at, receipt), card, entry)?;
    if aimed_under.is_empty()
        || zone_and_zcc_before(state, receipt.spell, entry)
            != Some((Zone::Stack, receipt.stack_zone_change_count))
    {
        return None;
    }
    let resolved = (entry + 1..history.len()).find(|&i| {
        matches!(history.get(i), Some(CommittedEvent::ZoneChange { object, .. })
            if *object == receipt.spell)
    })?;
    if !matches!(
        history.get(resolved),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Stack,
            to: Zone::Graveyard | Zone::Exile,
            ..
        })
    ) || (entry + 1..resolved).any(|i| return_interval_crossed_v1(history.get(i)))
    {
        return None;
    }
    let definition = CARD_DEFS.get(usize::from(physical_printing_v1(state, card.0)?))?;
    let value = i32::from(definition.mana_value);
    // Round 19d of PR #1173 (rulings 1938-1947): the player it resolved
    // under loses the life. Round 20c (rulings 2005-2017): as its departure
    // records it (`resolved_under_v1`).
    let loser = resolved_under_v1(state, (cast_at, receipt), entry, resolved)?;
    // Round 22c (rulings 2190-2199, review of 51c712437, finding 3): the
    // card its target in a history that leaves it under that player.
    if !aimed_under.contains(&loser) {
        return None;
    }
    let mut loss = None;
    let mut other_losses = 0_usize;
    for i in entry + 1..resolved {
        let Some(CommittedEvent::LifeLoss { player, amount }) = history.get(i) else {
            continue;
        };
        if *player != loser {
            other_losses += 1;
        } else if loss.replace((i, *amount)).is_some() {
            // More than one loss by the controller does not identify a return.
            return None;
        }
    }
    if value > 0 {
        // A single loss in this interval must be the resolving player's.
        // No loss, or several other losses, cannot identify this return.
        if loss.is_none() && other_losses == 1 {
            return Some(ReturnEvidenceV1::ConflictingLoss(loser));
        }
        // Round 19d: that loss as the writer replaces it
        // (`replaced_loss_matches_v1`).
        let (at, amount) = loss?;
        return Some(
            if replaced_loss_matches_v1(state, loser, value, at, amount, card) {
                ReturnEvidenceV1::Resolved(loser)
            } else {
                ReturnEvidenceV1::ConflictingLoss(loser)
            },
        );
    }
    // checked_printing already bound the next row to this cast.
    if loss.is_some()
        || !definition.has_type(crate::card_def::CardType::Creature)
        || cast_at + 1 >= entry
        || history[entry + 1..resolved]
            .iter()
            .any(|row| matches!(row, CommittedEvent::CreateToken { .. }) || is_step_boundary(row))
    {
        return None;
    }
    let Some(copies) = responses else {
        return Some(ReturnEvidenceV1::Resolved(loser));
    };
    completed_responses_v1(
        state,
        cast_at + 1,
        card.0,
        receipt.controller,
        entry,
        copies,
    )
    .map(|_| ReturnEvidenceV1::Resolved(loser))
}

/// Attaching a permanent gives it a new layer timestamp. Detaching does
/// not restore the old one. For an incarnation that can attach, an effect
/// newer than this timestamp must follow entry. An older effect can fall
/// on either side of entry.
#[derive(Clone, Copy)]
struct ReturnEntryTimeV1 {
    latest: u64,
    exact: bool,
}

fn return_entry_time_v1(
    state: &GameState,
    (object, prior): (ObjectId, u32),
) -> Option<ReturnEntryTimeV1> {
    let live = state.objects.try_get(object)?;
    let generation = prior.checked_add(1)?;
    if generation != live.zone_change_count {
        return None;
    }
    let can_attach = |id: u16| {
        CARD_DEFS.get(usize::from(id)).is_none_or(|def| {
            def.equipment.is_some()
                || def.attachment.is_some()
                || [0, 1].into_iter().any(|face| {
                    let subtypes = def.subtypes_for_face(face);
                    subtypes.contains(&Subtype::Equipment) || subtypes.contains(&Subtype::Aura)
                })
        })
    };
    Some(ReturnEntryTimeV1 {
        latest: live.v4.layer_timestamp?,
        exact: live.v4.attached_to.is_none()
            && !can_attach(live.card_def)
            && !crate::standard_cards_v1::had_card_def_matching(
                state, object, generation, can_attach,
            ),
    })
}

/// The target is announced before resolution. Oko can still be waiting
/// underneath the entire return. Both the Elk effect and an unattached
/// creature entering use next_timestamp, and nobody receives priority
/// between Reanimate's entry and loss. The exact Elk record survives even
/// when the host leaves. A later +1 on that link replaces its timestamp.
///
/// Some(true) proves suppression. With the entrant gone, an intervening
/// step boundary clears the stack. Same-step timing can remain unknown.
fn bloodletter_elk_window_v1(
    state: &GameState,
    host: ObjectLinkV4,
    at: usize,
    entered: Option<ReturnEntryTimeV1>,
) -> Option<bool> {
    let Some(&(_, elk)) = crate::eternal_e5a_v1::read_state(state)
        .and_then(|data| data.elks.iter().find(|(link, _)| *link == host))
    else {
        return Some(false);
    };
    let history = &state.engine.event_history;
    let mut earlier = None;
    let mut candidates = 0_usize;
    let mut later = false;
    for (i, row) in history.of_kinds_v2(&[EventKindV1::Targeted]) {
        let CommittedEvent::Targeted {
            target,
            target_zone_change_count,
            targeting_stack_item,
            ..
        } = row
        else {
            continue;
        };
        if *target != host.object
            || *target_zone_change_count != host.zone_change_count
            || history
                .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
                .any(|(_, row)| {
                    matches!(row, CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.stack_item_id == *targeting_stack_item)
                })
            || !any_permanent_named_on_battlefield_at(
                state,
                "Oko, Thief of Crowns",
                Some(host.object),
                i,
            )
        {
            continue;
        }
        candidates += 1;
        if i < at {
            earlier = Some(i);
        } else {
            later = true;
        }
    }
    let Some(last) = earlier else {
        return Some(false);
    };
    if let Some(entry) = entered {
        if elk >= entry.latest {
            // More than one possible activation may hide a previous +1.
            return (candidates == 1).then_some(false);
        }
        if entry.exact {
            return Some(true);
        }
    }
    (!later && history[last + 1..at].iter().any(is_step_boundary)).then_some(true)
}

/// A returning Aura enters attached, without announcing its host as
/// a target. Once the attachment is lost it could have enchanted this
/// incarnation only if the host already existed when the Aura arrived.
fn aura_enchanted_v1(
    state: &GameState,
    host: ObjectLinkV4,
    source: ObjectLinkV4,
    printing: u16,
    at: usize,
) -> Option<bool> {
    let aura = state.objects.get(source.object);
    if aura.zone_change_count == source.zone_change_count {
        if let Some(enchanted) = aura.v4.attached_to {
            return Some(enchanted == host);
        }
    }
    let history = &state.engine.event_history;
    let entry = latest_battlefield_entry(state, source.object, at);
    if let Some(entry) = entry.filter(|&i| {
        matches!(
            history.get(i),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Stack,
                ..
            })
        )
    }) {
        // A cast Aura has a final target, even if the spell was redirected.
        return Some(
            history
                .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
                .take_while(|(i, _)| *i < entry)
                .any(|(i, row)| {
                    let CommittedEvent::PublishedCastIdentityV1 { receipt } = row else {
                        return false;
                    };
                    receipt.spell == source.object
                        && receipt.stack_zone_change_count.checked_add(1)
                            == Some(source.zone_change_count)
                        && crate::cast_identity_v1::checked_printing(state, i, receipt, aura.owner)
                            == Ok(Some(printing))
                        && last_target_before_v1(state, receipt.stack_item_id, entry)
                            == Some((host.object, host.zone_change_count))
                }),
        );
    }
    let appeared = entry
        .or_else(|| {
            history[..at].iter().rposition(|row| {
                matches!(row, CommittedEvent::CreateToken {
            object, ..
        } if *object == source.object)
            })
        })
        .unwrap_or(0);
    (zone_and_zcc_before(state, host.object, appeared)
        != Some((Zone::Battlefield, host.zone_change_count)))
    .then_some(false)
}

fn spell_copy_creation_v1(state: &GameState, identity: StackItemId) -> Option<usize> {
    state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::SpellCopyCreatedV1])
        .find_map(|(created, row)| match row {
            CommittedEvent::SpellCopyCreatedV1 { stack_item_id, .. }
                if *stack_item_id == identity =>
            {
                Some(created)
            }
            _ => None,
        })
}

/// A spell copy announces targets after its own creation. Its object
/// retains the source snapshot even after it ceases to exist.
fn ended_spell_copy_v1(state: &GameState, created: usize, before: usize) -> Option<(u16, usize)> {
    let history = &state.engine.event_history;
    let announcement = timely_copy_v1(state, created, before)?;
    for i in created + 1..before {
        let Some(CommittedEvent::SpellCopyCeasedV1 {
            copy: object,
            stack_item_id: id,
        }) = history.get(i)
        else {
            continue;
        };
        if *object == announcement.copy || *id == announcement.identity {
            return (*object == announcement.copy && *id == announcement.identity)
                .then_some((announcement.printing, i));
        }
    }
    None
}

/// The zone rewind preserves incarnations through phasing. Presence
/// during the loss is a separate question. A target can identify a
/// possible phase-out, but the history has no row for its resolution.
fn phase_possible_at_loss_v1(state: &GameState, link: ObjectLinkV4, at: usize) -> bool {
    let history = &state.engine.event_history;
    for (i, row) in history
        .of_kinds_v2(&[EventKindV1::Targeted])
        .take_while(|(i, _)| *i < at)
    {
        let CommittedEvent::Targeted {
            target,
            target_zone_change_count,
            targeting_stack_item,
            ..
        } = row
        else {
            continue;
        };
        if *target != link.object || *target_zone_change_count != link.zone_change_count {
            continue;
        }
        // Either player could have controlled the permanent. Each
        // untap phases in that player's group before their upkeep.
        if [PlayerId::P0, PlayerId::P1]
            .into_iter()
            .all(|p| has_player_upkeep_between(state, p, i + 1, at))
        {
            continue;
        }
        if let Some((cast, receipt)) = history
            .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
            .find_map(|(cast, row)| match row {
                CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.stack_item_id == *targeting_stack_item =>
                {
                    Some((cast, receipt))
                }
                _ => None,
            })
        {
            // Vision Charm can phase out an artifact. The final target
            // must precede this cast's departure, itself before the loss.
            let Some(spell) = state.objects.try_get(receipt.spell) else {
                continue;
            };
            if !card_id_by_name("Vision Charm").is_some_and(|charm| {
                crate::cast_identity_v1::checked_printing(state, cast, receipt, spell.owner)
                    == Ok(Some(charm))
            }) {
                continue;
            }
            let Some(left) = (cast + 1..at).find(|&j| {
                matches!(history[j], CommittedEvent::ZoneChange {
                    object, from: Zone::Stack, ..
                } if object == receipt.spell)
            }) else {
                continue;
            };
            if i < left
                && zone_and_zcc_before(state, receipt.spell, left)
                    == Some((Zone::Stack, receipt.stack_zone_change_count))
                && last_target_before_v1(state, *targeting_stack_item, left)
                    == Some((link.object, link.zone_change_count))
            {
                return true;
            }
            continue;
        }
        if let Some(created) = spell_copy_creation_v1(state, *targeting_stack_item) {
            if created < i
                && ended_spell_copy_v1(state, created, at).is_some_and(|(def, left)| {
                    Some(def) == card_id_by_name("Vision Charm")
                        && i < left
                        && last_target_before_v1(state, *targeting_stack_item, left)
                            == Some((link.object, link.zone_change_count))
                })
            {
                return true;
            }
            continue;
        }
        // Talon Gates targets when its entry trigger joins the stack.
        let start = history[..i]
            .iter()
            .rposition(is_step_boundary)
            .map_or(0, |j| j + 1);
        if (start..i).any(|j| {
            crate::trigger::battlefield_entry_object(&history[j]).is_some_and(|land| {
                object_was_named_on_battlefield_at(state, land, "Talon Gates of Madara", j)
            })
        }) {
            return true;
        }
    }
    false
}

/// Tidebinder writes the suppression on the source of the countered
/// ability, including an ability granted by equipment. That list lasts
/// for the host incarnation, even when the Tidebinder has since left.
fn tidebinder_at_loss_v1(
    state: &GameState,
    host: ObjectLinkV4,
    at: usize,
    entered: Option<ReturnEntryTimeV1>,
) -> Option<bool> {
    let live = state.objects.get(host.object);
    if live.zone_change_count != host.zone_change_count {
        // The host lost its list. The entrance trigger needed an ability
        // from that incarnation already on the stack. Its target is not
        // recorded as an ordinary object target.
        let possible = state.objects.iter().any(|(object, _)| {
            object != host.object
                && object_was_named_on_battlefield_at(state, object, "Tishana's Tidebinder", at)
                && latest_battlefield_entry(state, object, at).is_none_or(|entry| {
                    zone_and_zcc_before(state, host.object, entry)
                        == Some((Zone::Battlefield, host.zone_change_count))
                })
        });
        return (!possible).then_some(false);
    }
    let Some(upgrade) = &live.v4.creature_upgrade else {
        return Some(false);
    };
    let mut uncertain = false;
    for effect in &upgrade.suppressed_by {
        let source = effect.source;
        if zone_and_zcc_at(state, source.object, at)
            != Some((Zone::Battlefield, source.zone_change_count))
            || entered.is_some_and(|entry| effect.timestamp >= entry.latest)
        {
            continue;
        }
        if entered.is_some_and(|entry| entry.exact) && !phase_possible_at_loss_v1(state, source, at)
        {
            return Some(true);
        }
        uncertain = true;
    }
    (!uncertain).then_some(false)
}

/// Unable to Scream applies only while its own printed abilities work.
/// Lattice, for example, lets Beastbinder target the Aura itself. These
/// checks never follow an attachment back to its host.
fn suppression_without_auras_v1(
    state: &GameState,
    host: ObjectLinkV4,
    at: usize,
    entered: Option<ReturnEntryTimeV1>,
) -> Option<bool> {
    let effects = [
        bloodletter_elk_window_v1(state, host, at, entered),
        bloodletter_sting_at_v1(state, host, at, entered),
        bloodletter_binding_at_v1(state, host, at, entered),
        tidebinder_at_loss_v1(state, host, at, entered),
    ];
    if effects.contains(&Some(true)) {
        Some(true)
    } else {
        (!effects.contains(&None)).then_some(false)
    }
}

fn bloodletter_aura_at_v1(
    state: &GameState,
    host: ObjectLinkV4,
    at: usize,
    entered: Option<ReturnEntryTimeV1>,
) -> Option<bool> {
    use crate::card_def::AttachmentDef;
    let mut uncertain = false;
    for (object, aura) in state.objects.iter() {
        let Some(def) = CARD_DEFS.get(usize::from(aura.card_def)) else {
            continue;
        };
        let scream = def.name == crate::eternal_sideboard_s1e_v1::UNABLE_TO_SCREAM;
        let moon = def.attachment == Some(AttachmentDef::AuraLandOverride);
        let removes = matches!(
            def.attachment,
            Some(AttachmentDef::AuraCreatureOverride(effect)) if effect.loses_abilities
        );
        if object == host.object || !def.is_executable() || !(scream || moon || removes) {
            continue;
        }
        let Some((Zone::Battlefield, generation)) = zone_and_zcc_at(state, object, at) else {
            continue;
        };
        let source = ObjectLinkV4 {
            object,
            zone_change_count: generation,
        };
        let enchanted = aura_enchanted_v1(state, host, source, aura.card_def, at);
        if enchanted == Some(false) {
            continue;
        }
        if phase_possible_at_loss_v1(state, source, at) {
            uncertain = true;
            continue;
        }
        // Moon checks the source for Tidebinder suppression. Scream
        // checks the broader set of effects on its own printed ability.
        let disabled = if scream {
            suppression_without_auras_v1(state, source, at, entered)
        } else if moon {
            tidebinder_at_loss_v1(state, source, at, entered)
        } else {
            Some(false)
        };
        match disabled {
            Some(true) => continue,
            None => {
                uncertain = true;
                continue;
            }
            Some(false) => {}
        }
        if enchanted == Some(true) {
            return Some(true);
        }
        uncertain = true;
    }
    (!uncertain).then_some(false)
}

/// Outside owner ordering a transfer can leave only the targeting rows.
/// Require the right incarnation, a possible source and, for the exchange,
/// the other target on the same ability. A single Oko target is not -5.
fn bloodletter_transfer_possible_v1(state: &GameState, host: ObjectLinkV4, at: usize) -> bool {
    use crate::cast_identity_v1::PublicIdentityV1;
    let history = &state.engine.event_history;
    let transfers = |def: u16| {
        CARD_DEFS
            .get(usize::from(def))
            .is_some_and(|card| matches!(card.name, "Dominate" | "Blue Sun's Twilight"))
    };
    let start = history[..at]
        .iter()
        .rposition(is_step_boundary)
        .map_or(0, |i| i + 1);
    history
        .of_kinds_v2(&[EventKindV1::Targeted])
        .any(|(i, row)| {
            let CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item: id,
                targeting_controller,
            } = row
            else {
                return false;
            };
            if i < start
                || *target != host.object
                || *target_zone_change_count != host.zone_change_count
            {
                return false;
            }
            if let Some(receipt) = history
                .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
                .find_map(|(_, row)| match row {
                    CommittedEvent::PublishedCastIdentityV1 { receipt }
                        if receipt.stack_item_id == *id =>
                    {
                        Some(receipt)
                    }
                    _ => None,
                })
            {
                if crate::eternal_vintage_e7b_v1::read_state(state).is_some_and(|data| {
                    data.dack_emblems
                        .iter()
                        .any(|(owner, _)| owner == targeting_controller)
                }) {
                    return true;
                }
                return matches!(receipt.public_identity, PublicIdentityV1::Known { card_def }
                    if transfers(card_def));
            }
            if let Some(created) = spell_copy_creation_v1(state, *id) {
                return created < i
                    && ended_spell_copy_v1(state, created, history.len()).is_some_and(
                        |(def, left)| {
                            transfers(def)
                                && left > at
                                && left > i
                                && last_target_before_v1(state, *id, left)
                                    == Some((host.object, host.zone_change_count))
                        },
                    );
            }
            // Saheeli's resolved -2 identifies both of its targets. Neither
            // is a possible Dack, Skydiver, Allure or Oko activation, even
            // when one of those sources was also on the battlefield.
            if history
                .of_kinds_v2(&[EventKindV1::CopyEntryProvenanceV1])
                .any(|(_, row)| {
                    matches!(row, CommittedEvent::CopyEntryProvenanceV1 { journal }
                    if matches!(journal.as_ref(), ProvenanceV1::SaheeliApplied {
                        stack_item, host: recipient, model, ..
                    } if stack_item == id && (*recipient == host || *model == host)))
                })
            {
                return false;
            }
            let paired = history.of_kinds_v2(&[EventKindV1::Targeted]).any(|(_, row)| {
                matches!(row, CommittedEvent::Targeted { target: other, targeting_stack_item, .. }
                    if *targeting_stack_item == *id && *other != host.object)
            });
            (paired
                && any_permanent_named_on_battlefield_at(
                    state,
                    "Oko, Thief of Crowns",
                    Some(host.object),
                    i,
                ))
                || ["Dack Fayden", "Thieving Skydiver", "Legacy's Allure"]
                    .iter()
                    .any(|name| any_object_named_on_battlefield_prior_to(state, name, i))
        })
}

/// Under owner ordering, control gains are exhaustive and never redundant.
/// In a two-player game the next gain therefore also binds the earlier seat.
/// Otherwise use a later observation only across an interval without a
/// possible transfer. Temporary control has its own exact installation.
fn controller_at_history_v1(state: &GameState, host: ObjectLinkV4, at: usize) -> Option<PlayerId> {
    controller_before_history_v1(state, host, at.checked_add(1)?)
}

// This also covers the boundary before the first recorded event, when
// a graveyard model can already be available to a Woodland in play.
fn controller_before_history_v1(
    state: &GameState,
    host: ObjectLinkV4,
    before: usize,
) -> Option<PlayerId> {
    let history = &state.engine.event_history;
    if crate::graveyard_order_v1::enabled(state) {
        let mut previous = None;
        for (i, row) in history.of_kinds_v2(&[EventKindV1::OrderedGraveyardControlGainedV1]) {
            if let CommittedEvent::OrderedGraveyardControlGainedV1 {
                permanent,
                controller,
            } = row
            {
                if *permanent == host {
                    if i >= before {
                        return previous.or(Some(controller.opponent()));
                    }
                    previous = Some(*controller);
                }
            }
        }
        if previous.is_some() {
            return previous;
        }
    } else if bloodletter_transfer_possible_v1(state, host, before.saturating_sub(1)) {
        return None;
    }
    for row in history.get_range_v2(before..)?.iter() {
        match row {
            CommittedEvent::TemporaryControlInstalledV1 { installation }
                if temporary_control_of_v1(installation, host) =>
            {
                return Some(installation.previous_controller)
            }
            CommittedEvent::TemporaryControlExpiredV1 {
                installation_history_index,
                ..
            } => {
                if let Some(CommittedEvent::TemporaryControlInstalledV1 { installation }) =
                    history.get(*installation_history_index)
                {
                    if temporary_control_of_v1(installation, host) {
                        return Some(installation.controller);
                    }
                }
            }
            CommittedEvent::ZoneChange {
                object,
                controller_before,
                ..
            } if *object == host.object => return Some(*controller_before),
            _ => {}
        }
    }
    let live = state.objects.get(host.object);
    (live.zone_change_count == host.zone_change_count).then_some(live.controller)
}

/// The Wasp's ETB suppresses only its target, only while the source
/// remains. A retained sting timestamps its resolution. Pruning after
/// either permanent leaves can lose that record. An earlier target and
/// the same Wasp present both then and at the loss still allow the sting,
/// but the targeting row names no source and cannot prove resolution.
fn bloodletter_sting_at_v1(
    state: &GameState,
    host: ObjectLinkV4,
    at: usize,
    entered: Option<ReturnEntryTimeV1>,
) -> Option<bool> {
    use crate::eternal_cube_c7c_v1::THE_WONDROUS_WASP;
    let Some(wasp) = card_id_by_name(THE_WONDROUS_WASP) else {
        return Some(false);
    };
    let history = &state.engine.event_history;
    let mut uncertain = false;
    for (object, _) in state.objects.iter() {
        let Some((Zone::Battlefield, generation)) = zone_and_zcc_at(state, object, at) else {
            continue;
        };
        let link = ObjectLinkV4 {
            object,
            zone_change_count: generation,
        };
        if object == host.object || !link_could_have_card_def(state, link, wasp) {
            continue;
        }
        let sting = state.eternal_v1.as_ref().and_then(|data| {
            data.c7c
                .wasp_stings
                .iter()
                .find(|record| record.wasp == link && record.target == host)
        });
        if let (Some(record), Some(entry)) = (sting, entered) {
            if record.timestamp >= entry.latest {
                continue;
            }
            if entry.exact {
                return Some(true);
            }
        }
        // Even an unchanged source link may have phased out and back,
        // pruning its stings. Its ETB cannot wait across a step boundary.
        // Use the same entry as the ETB trigger. A token starts at
        // CreateToken, even after the live sting has been pruned.
        let entry = history[..at]
            .iter()
            .rposition(|row| crate::trigger::battlefield_entry_object(row) == Some(object))
            .unwrap_or(0);
        uncertain |= history
            .of_kinds_v2(&[EventKindV1::Targeted])
            .take_while(|(i, _)| *i < at)
            .any(|(i, row)| {
                i >= entry
                    && !history[entry..i].iter().any(is_step_boundary)
                    && matches!(row, CommittedEvent::Targeted {
                    target, target_zone_change_count, targeting_stack_item, ..
                } if *target == host.object && *target_zone_change_count == host.zone_change_count
                    && zone_and_zcc_at(state, object, i) == Some((Zone::Battlefield, generation))
                    && !history.of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1]).any(|(_, ev)|
                        matches!(ev, CommittedEvent::PublishedCastIdentityV1 { receipt }
                            if receipt.stack_item_id == *targeting_stack_item)))
            });
    }
    (!uncertain).then_some(false)
}

/// Beastbinder's effect outlasts the attacker, but not the start of its
/// controller's next turn. An active record timestamps the resolution.
/// After expiry the attack and the ability's targeting survive, but the
/// targeting row does not identify its source or guarantee resolution.
fn bloodletter_binding_at_v1(
    state: &GameState,
    host: ObjectLinkV4,
    at: usize,
    entered: Option<ReturnEntryTimeV1>,
) -> Option<bool> {
    use crate::eternal_sideboard_s1e_v1::{read_state, AZURE_BEASTBINDER};
    let Some(binder) = card_id_by_name(AZURE_BEASTBINDER) else {
        return Some(false);
    };
    if entered.filter(|entry| entry.exact).is_some_and(|entry| {
        read_state(state).is_some_and(|data| {
            data.bound
                .iter()
                .any(|effect| effect.host == host && effect.timestamp < entry.latest)
        })
    }) {
        return Some(true);
    }
    let history = &state.engine.event_history;
    if entered.is_some_and(|entry| entry.exact)
        && state.step != crate::state::Step::Untap
        && !history[at + 1..]
            .iter()
            .any(|row| matches!(row, CommittedEvent::UpkeepBegan { .. }))
    {
        return Some(false);
    }
    for (attack, row) in history
        .of_kinds_v2(&[EventKindV1::DeclaredAttacker])
        .take_while(|(i, _)| *i < at)
    {
        let CommittedEvent::DeclaredAttacker {
            source,
            source_zone_change_count,
            controller,
        } = row
        else {
            continue;
        };
        if !incarnation_had_card_def_v1(state, *source, *source_zone_change_count, binder) {
            continue;
        }
        let window = &history[attack + 1..at];
        if window.iter().any(|row| {
            matches!(row, CommittedEvent::UpkeepBegan { player }
            if player == controller)
        }) {
            continue;
        }
        if window
            .iter()
            .take_while(|row| !is_step_boundary(row))
            .any(|row| {
                matches!(row, CommittedEvent::Targeted {
                target, target_zone_change_count, targeting_stack_item, targeting_controller
            } if *target == host.object && *target_zone_change_count == host.zone_change_count
                && targeting_controller == controller
                && !history.of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1]).any(|(_, ev)|
                    matches!(ev, CommittedEvent::PublishedCastIdentityV1 { receipt }
                        if receipt.stack_item_id == *targeting_stack_item)))
            })
        {
            return None;
        }
    }
    Some(false)
}

/// Dress Down is tracked as it enters. Its live entry is pruned when
/// it leaves. A face-up cast still identifies the historical effect
/// even if it was destroyed before the waiting Aura returned its card.
/// A copied definition or an unrecorded face alone cannot do that.
fn dress_down_at_loss_v1(state: &GameState, host: ObjectLinkV4, at: usize) -> Option<bool> {
    let Some(dress) = card_id_by_name("Dress Down").filter(|_| cfg!(feature = "eternal-fixtures"))
    else {
        return Some(false);
    };
    let history = &state.engine.event_history;
    let mut uncertain = false;
    for (object, live) in state.objects.iter() {
        if object == host.object {
            continue;
        }
        let Some((Zone::Battlefield, generation)) = zone_and_zcc_at(state, object, at) else {
            continue;
        };
        if !incarnation_had_card_def_v1(state, object, generation, dress) {
            continue;
        }
        uncertain = true;
        let source = ObjectLinkV4 {
            object,
            zone_change_count: generation,
        };
        if phase_possible_at_loss_v1(state, source, at) {
            continue;
        }
        if crate::standard_cards_v1::had_card_def_matching(
            state,
            object,
            generation,
            |definition| definition != dress,
        ) {
            continue;
        }
        if live.zone_change_count == generation
            && live.v4.face_down_v1.is_none()
            && state.eternal_v1.as_ref().is_some_and(|eternal| {
                eternal
                    .e7a
                    .dress_downs
                    .iter()
                    .any(|(link, _)| link.object == object && link.zone_change_count == generation)
            })
        {
            return Some(true);
        }
        let Some(entry) = latest_battlefield_entry(state, object, at) else {
            continue;
        };
        if matches!(history.get(entry), Some(CommittedEvent::ZoneChange {
            from: Zone::Stack, ..
        })) && history.of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
            .take_while(|(i, _)| *i < entry)
            .any(|(i, row)| matches!(
                row,
                CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.spell == object
                        && receipt.stack_zone_change_count.checked_add(1) == Some(generation)
                        && crate::cast_identity_v1::checked_printing(state, i, receipt, live.owner)
                            == Ok(Some(dress))
            ))
        {
            return Some(true);
        }
    }
    (!uncertain).then_some(false)
}

/// A regenerated creature still loses its abilities. The live removal
/// is keyed to the turn and incarnation. After it expires, neither the
/// value of X nor the set of survivors is in the cast receipt.
#[cfg(feature = "popular-202612-fixtures")]
fn black_sun_at_loss_v1(
    state: &GameState,
    host: ObjectLinkV4,
    at: usize,
    entered: Option<ReturnEntryTimeV1>,
) -> Option<bool> {
    let history = &state.engine.event_history;
    let live = state.objects.get(host.object);
    if live.zone == Zone::Battlefield && live.zone_change_count == host.zone_change_count {
        match crate::popular_w07_v1::removal_timestamp(state, host.object) {
            Some(stamp) if entered.is_some_and(|e| e.exact && stamp < e.latest) => {
                return Some(true);
            }
            None if state.step != crate::state::Step::Untap
                && !history[at + 1..].iter().any(|row| {
                    matches!(
                        row,
                        CommittedEvent::UpkeepBegan { .. }
                            | CommittedEvent::ExtraTurnBeganV1 { .. }
                    )
                }) =>
            {
                return Some(false);
            }
            _ => {}
        }
    }
    let Some(sun) = card_id_by_name("Day of Black Sun") else {
        return Some(false);
    };
    // A normal round advances on the starting player's turn. Extra
    // turns use an explicit occurrence. A later Day or an earlier
    // incarnation of the creature cannot explain this loss.
    let begin = history[..at]
        .iter()
        .rposition(|row| match row {
            CommittedEvent::UpkeepBegan { player } => *player == state.starting_player,
            CommittedEvent::ExtraTurnBeganV1 { .. } => true,
            _ => false,
        })
        .unwrap_or(0);
    let present = |departure| {
        zone_and_zcc_before(state, host.object, departure)
            == Some((Zone::Battlefield, host.zone_change_count))
    };
    let possible = history
        .of_kinds_v2(&[
            EventKindV1::PublishedCastIdentityV1,
            EventKindV1::SpellCopyCreatedV1,
        ])
        .skip_while(|(i, _)| *i < begin)
        .take_while(|(i, _)| *i < at)
        .any(|(i, row)| {
            let receipt = match row {
                CommittedEvent::PublishedCastIdentityV1 { receipt } => receipt,
                CommittedEvent::SpellCopyCreatedV1 { origin, .. }
                    if origin.parent_card_def == sun =>
                {
                    return ended_spell_copy_v1(state, i, at)
                        .is_some_and(|(_, left)| present(left));
                }
                _ => return false,
            };
            if !state.objects.try_get(receipt.spell).is_some_and(|live| {
                crate::cast_identity_v1::checked_printing(state, i, receipt, live.owner)
                    == Ok(Some(sun))
            }) {
                return false;
            }
            let left = history[i + 1..at].iter().position(|event| match event {
                CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Stack,
                    ..
                } => *object == receipt.spell,
                CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => {
                    *stack_item_id == receipt.stack_item_id
                }
                _ => false,
            });
            left.is_some_and(|offset| present(i + 1 + offset))
        });
    (!possible).then_some(false)
}

/// Manifest dread moves a library card directly into play. A reveal
/// orders the two faces even after departure. Without one the departure
/// marker only establishes lost abilities, not the cause of that loss.
/// A single incarnation cannot turn face up and still be face down.
fn bloodletter_face_down_at_v1(
    state: &GameState,
    host: ObjectLinkV4,
    at: usize,
) -> Result<Option<bool>, ()> {
    let current = state.objects.get(host.object);
    let live = current.zone_change_count == host.zone_change_count;
    let history = &state.engine.event_history;
    for (revealed, row) in history.of_kinds_v2(&[EventKindV1::TurnedFaceUp]) {
        if matches!(row, CommittedEvent::TurnedFaceUp { object, zone_change_count }
            if *object == host.object && *zone_change_count == host.zone_change_count)
        {
            if live && current.v4.face_down_v1.is_some() {
                return Err(());
            }
            return Ok(Some(revealed > at));
        }
    }
    if live {
        return Ok(Some(current.v4.face_down_v1.is_some()));
    }
    let from_library = latest_battlefield_entry(state, host.object, at).is_some_and(|entry| {
        matches!(
            history[entry],
            CommittedEvent::ZoneChange {
                from: Zone::Library,
                ..
            }
        )
    });
    if from_library {
        for (i, row) in history.of_kinds_v2(&[EventKindV1::PrintedAbilitiesRemovedBeforeZoneChange])
        {
            if i > at
                && matches!(row, CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange {
                object, zone_change_count
            } if *object == host.object && *zone_change_count == host.zone_change_count)
            {
                return Ok(None);
            }
        }
    }
    Ok(Some(false))
}

/// Reanimate records one loss. Each active Bloodletter controlled by the
/// opponent on their turn doubles it once. Keep only those discrete amounts.
/// A fixture can start in the first main phase, before any recorded upkeep.
fn replaced_loss_matches_v1(
    state: &GameState,
    player: PlayerId,
    amount: i32,
    at: usize,
    recorded: i32,
    returned: (ObjectId, u32),
) -> bool {
    let history = &state.engine.event_history;
    let active = history[..at]
        .iter()
        .rev()
        .find_map(|row| match row {
            CommittedEvent::UpkeepBegan { player } => Some(*player),
            _ => None,
        })
        .unwrap_or(state.starting_player);
    if active == player {
        return amount == recorded;
    }
    let entered = return_entry_time_v1(state, returned);
    let mut required = amount;
    let mut ambiguous = 0;
    for (object, _) in state.objects.iter() {
        if !object_was_named_on_battlefield_at(state, object, "Bloodletter of Aclazotz", at) {
            continue;
        }
        let Some((Zone::Battlefield, generation)) = zone_and_zcc_at(state, object, at) else {
            return false;
        };
        let host = ObjectLinkV4 {
            object,
            zone_change_count: generation,
        };
        let Ok(face_down) = bloodletter_face_down_at_v1(state, host, at) else {
            return false;
        };
        let controller = controller_at_history_v1(state, host, at);
        if controller == Some(player) {
            continue;
        }
        let suppressed = [
            #[cfg(feature = "popular-202612-fixtures")]
            black_sun_at_loss_v1(state, host, at, entered),
            face_down,
            dress_down_at_loss_v1(state, host, at),
            bloodletter_aura_at_v1(state, host, at, entered),
            suppression_without_auras_v1(state, host, at, entered),
        ];
        if suppressed.contains(&Some(true)) {
            continue;
        }
        if controller == Some(active)
            && !suppressed.contains(&None)
            && !phase_possible_at_loss_v1(state, host, at)
        {
            required = required.saturating_mul(2);
        } else {
            ambiguous += 1;
        }
    }
    (0..=ambiguous).any(|_| {
        let matches = required == recorded;
        required = required.saturating_mul(2);
        matches
    })
}

/// The same entry and controller evidence supplies the global pool
/// and each named trigger. Keep history order even under B21.
fn controlled_landfalls_v1(
    state: &GameState,
    player: PlayerId,
    recorded_control: Option<&ControlFactsV1>,
) -> Vec<usize> {
    let entry_copies = EntryCopiesV1::read(state);
    // The controller an entry put the permanent under, from that
    // incarnation's evidence (round 9 of PR #1173, finding 1): a
    // supported noncast return names it
    // (`resolving_return_controllers_v1`: Reanimate's caster,
    // whatever the card's graveyard, or Animate Dead's with every
    // controller its responses leave possible, rulings
    // 1353-1367); otherwise a Necromancy trigger that must have
    // made the return names its controller in place of the
    // graveyard's (`entry_trigger_return_controllers_v1`, rulings
    // 1369-1381), or, where a lost possible target or a
    // completed ability counter leaves the return of an entrant
    // that entered as a creature unattributed, with it (rulings
    // 1383-1393 and 1394-1405), or else the
    // entry kept the controller before it; or, unless the
    // engine's own Necromancy record binds the return (rulings
    // 1406-1415), where every control change is
    // recorded, its observed control in that interval
    // (`ControlFactsV1`, the live controller among the
    // observations); elsewhere the live controller of that same
    // incarnation shows it possible (`live_entrant_controller_v1`,
    // rulings 1255-1268). A departed card's or a later
    // incarnation's present controller never stands in for the
    // entering player.
    let entry_controlled = |land: ObjectId, lf_idx: usize, controller_before: PlayerId| {
        // An exact surviving pair records who made this return.
        // Check it before assigning any other return to a
        // response or crediting a waiting spell or Aura.
        let returned = entry_trigger_return_controllers_v1(state, land, lf_idx, &entry_copies);
        if let Some(TriggerReturnV1::Bound(bound)) = &returned {
            return *bound == player;
        }
        if let Some(possible) = resolving_return_controllers_v1(state, land, lf_idx, &entry_copies)
        {
            return possible.contains(&player);
        }
        match returned {
            Some(TriggerReturnV1::ConflictingLoss) => return false,
            Some(TriggerReturnV1::Possible(players)) if players.contains(&player) => return true,
            None if controller_before == player => return true,
            _ => {}
        }
        match recorded_control {
            Some(facts) => zone_and_zcc_at(state, land, lf_idx)
                .is_some_and(|(_, generation)| facts.possible((land, generation), lf_idx, player)),
            None => live_entrant_controller_v1(state, land, lf_idx) == Some(player),
        }
    };
    let is_controller_landfall = |lf_idx: usize, ev: &event::CommittedEvent| -> bool {
        let ((entrant, created), controlled) = match ev {
            event::CommittedEvent::ZoneChange {
                object: land,
                to: crate::state::Zone::Battlefield,
                controller_before,
                ..
            } => (
                (*land, None),
                entry_controlled(*land, lf_idx, *controller_before),
            ),
            event::CommittedEvent::CreateToken {
                object,
                token_def,
                controller,
                ..
            } => ((*object, Some(*token_def)), *controller == player),
            _ => return false,
        };
        controlled
            && entry_copies
                .entered_as(state, entrant, lf_idx, created)
                .is_some_and(|(card_def, face)| definition_is_land_v1(card_def, face))
    };
    state
        .engine
        .event_history
        .iter()
        .enumerate()
        .filter_map(|(i, event)| is_controller_landfall(i, event).then_some(i))
        .collect()
}

fn springheart_counter_witnessed_v1(
    state: &GameState,
    at: usize,
    producer: &AbilitySourceContractV4,
) -> bool {
    // Counter receipts are validated in order. The first for this
    // controller already accounts for all sources and outcomes.
    if state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::CopyEntryProvenanceV1])
        .take_while(|(i, _)| *i < at)
        .any(|(_, event)| countered_landfall_v1(event, producer.controller).is_some())
    {
        return true;
    }
    let control = crate::graveyard_order_v1::enabled(state).then(|| ControlFactsV1::read(state));
    let landfalls = controlled_landfalls_v1(state, producer.controller, control.as_ref());
    springheart_outcomes_witnessed_v1(state, producer, &landfalls, control.as_ref())
}

/// A counter or paid copy names its Nantuko. An Insect usually does not.
/// Reserve each named outcome's latest available earlier trigger on its
/// own incarnation, in reverse deadline order. A Bestow host was present
/// when that Nantuko entered and can leave before a counter resolves.
/// Its departure shortens the window for that outcome. Reserving as late
/// as possible leaves the most early triggers for unattributed Insects.
fn springheart_outcomes_witnessed_v1(
    state: &GameState,
    producer: &AbilitySourceContractV4,
    landfalls: &[usize],
    control: Option<&ControlFactsV1>,
) -> bool {
    let history = &state.engine.event_history;
    let controller = producer.controller;
    let mut items = std::collections::BTreeSet::new();
    let mut named: std::collections::BTreeMap<_, Vec<_>> = std::collections::BTreeMap::new();
    for (i, event) in history.of_kinds_v2(&[EventKindV1::CopyEntryProvenanceV1]) {
        let CommittedEvent::CopyEntryProvenanceV1 { journal } = event else {
            continue;
        };
        let (source, end) = match journal.as_ref() {
            ProvenanceV1::AbilityCountered {
                kind: CounteredAbilityKindV1::SpringheartLandfall { producer: p },
                ..
            } if p.controller == controller => (p, i),
            ProvenanceV1::TokenCopyCreated {
                producer: p,
                stack_item,
                create_at,
                ..
            } if p.controller == controller
                && p.card_def == producer.card_def
                && items.insert(*stack_item) =>
            {
                (p, *create_at)
            }
            _ => continue,
        };
        let deadline = if let Some(host) = source.attached_to {
            let Some(until) = battlefield_until_v1(state, host, end) else {
                return false;
            };
            until
        } else {
            end
        };
        named
            .entry((source.source, source.zone_change_count))
            .or_default()
            .push((deadline, source.attached_to));
    }
    let mut reserved = vec![0usize; landfalls.len()];
    let possible = |link, i| control.is_none_or(|facts| facts.possible(link, i, controller));
    for (link, mut ends) in named {
        ends.sort_unstable_by_key(|&(deadline, _)| deadline);
        let mut available = landfalls.iter().enumerate().rev().filter(|&(_, &i)| {
            zone_and_zcc_at(state, link.0, i) == Some((Zone::Battlefield, link.1))
                && possible(link, i)
        });
        for (end, host) in ends.into_iter().rev() {
            let Some((index, &at)) = available.find(|&(_, &i)| i < end) else {
                return false;
            };
            if host.is_some_and(|h| {
                zone_and_zcc_at(state, h.object, at)
                    != Some((Zone::Battlefield, h.zone_change_count))
            }) {
                return false;
            }
            reserved[index] += 1;
        }
    }

    // A later land cannot account for an earlier fallback. Check the
    // prefixes before each new opportunity, crediting external copies
    // exactly as in the aggregate check. No source is guessed for a run.
    let Some(insect) = card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN) else {
        return true;
    };
    let paid = springheart_paid_insects_v1(state, history.len(), controller);
    let runs = springheart_insect_runs_v1(state, history.len(), controller, &paid, insect);
    let mut opportunities = landfalls.iter().copied().zip(reserved).peekable();
    let mut spare = 0usize;
    for (index, run) in runs.iter().enumerate() {
        while let Some((i, used)) = opportunities.next_if(|&(i, _)| i < run[0]) {
            let sources = state
                .objects
                .iter()
                .filter(|&(id, _)| {
                    object_was_named_on_battlefield_at(
                        state,
                        id,
                        crate::eternal_cube_c8b_v1::SPRINGHEART_NANTUKO,
                        i,
                    ) && zone_and_zcc_at(state, id, i)
                        .is_some_and(|(_, generation)| possible((id, generation), i))
                })
                .count();
            spare = spare.saturating_add(sources.saturating_sub(used));
        }
        let count = index + 1;
        if spare >= count
            || runs
                .get(count)
                .is_some_and(|next| opportunities.peek().is_none_or(|&(i, _)| next[0] < i))
        {
            continue;
        }
        let external = springheart_external_insect_credits_v1(
            state,
            history.len(),
            controller,
            insect,
            &runs[..count],
        );
        if count.saturating_sub(external) > spare {
            return false;
        }
    }
    true
}

/// Countered landfalls spend a trigger too. Use the same evidence when
/// finding an entry's controller and counting that controller's outcomes.
fn countered_landfall_v1(row: &CommittedEvent, controller: PlayerId) -> Option<StackItemId> {
    let CommittedEvent::CopyEntryProvenanceV1 { journal } = row else {
        return None;
    };
    let ProvenanceV1::AbilityCountered {
        stack_item,
        kind: CounteredAbilityKindV1::SpringheartLandfall { producer },
    } = journal.as_ref()
    else {
        return None;
    };
    (producer.controller == controller
        && Some(producer.card_def)
            == card_id_by_name(crate::eternal_cube_c8b_v1::SPRINGHEART_NANTUKO))
    .then_some(*stack_item)
}

/// Animate Dead's return of `card` (its graveyard incarnation) at the entry
/// row `entry` (round 9b of PR #1173, item 4, as corrected by rulings
/// 1229-1241): its trigger puts the card onto the battlefield under the
/// trigger's controller (`eternal_legacy_e7a_v1`, `AnimateDeadReturnV1`).
/// The Aura's graveyard target writes no `Targeted` row, so the return is
/// bound instead: a published cast whose checked printing is Animate Dead,
/// the card in that graveyard incarnation from that cast to the entry; the
/// Aura's first move after the cast, from the stack to the battlefield; its
/// trigger's copy-producer publication after that entry, with that entry as
/// its evidence, that Aura incarnation as its source and the caster as its
/// controller, before the card's entry; that Aura incarnation still on the
/// battlefield at the entry (the trigger resolves only while it is); and,
/// between the publication and the entry, only completed responses
/// (`completed_responses_v1`, rulings 1242-1254): the trigger waits on the
/// stack, so a response may resolve first without disturbing the Aura, the
/// trigger or the card. That trigger's controller, followed by the
/// controller of each returning permanent whose trigger the responses leave
/// possibly unspent and whose unrecorded target could be this card (rulings
/// 1353-1367): a possible controller never displaces another evidenced one.
/// None otherwise (a stale trigger, the Aura gone, another controller, an
/// unfinished response or a return outside any response shows nothing), or
/// when its single return went to another card, by the retained pair or,
/// once pruned, by the records (`animate_dead_spent_elsewhere_v1`).
fn animate_dead_return_controller_v1(
    state: &GameState,
    card: (ObjectId, u32),
    entry: usize,
    copies: &EntryCopiesV1,
) -> Option<Vec<PlayerId>> {
    let animate = card_id_by_name("Animate Dead")?;
    let history = &state.engine.event_history;
    history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .take_while(|(at, _)| *at < entry)
        .find_map(|(at, event)| {
            let event::CommittedEvent::PublishedCastIdentityV1 { receipt } = event else {
                return None;
            };
            let owner = state.objects.try_get(receipt.spell)?.owner;
            if crate::cast_identity_v1::checked_printing(state, at, receipt, owner)
                != Ok(Some(animate))
                || zone_and_zcc_at(state, card.0, at) != Some((Zone::Graveyard, card.1))
            {
                return None;
            }
            let aura_entry = (at + 1..entry).find(|&i| {
                matches!(history.get(i), Some(event::CommittedEvent::ZoneChange { object, .. })
                    if *object == receipt.spell)
            })?;
            if !matches!(
                history.get(aura_entry),
                Some(event::CommittedEvent::ZoneChange {
                    from: Zone::Stack,
                    to: Zone::Battlefield,
                    ..
                })
            ) {
                return None;
            }
            let (_, aura_generation) = zone_and_zcc_at(state, receipt.spell, aura_entry)?;
            if zone_and_zcc_before(state, receipt.spell, entry)
                != Some((Zone::Battlefield, aura_generation))
            {
                return None;
            }
            let (published, controller) = history
                .of_kinds_v2(&[EventKindV1::CopyProducerAbilityPublishedV1])
                .take_while(|(position, _)| *position < entry)
                .find_map(|(position, published)| match published {
                    event::CommittedEvent::CopyProducerAbilityPublishedV1 { publication }
                        if position > aura_entry
                            && publication.kind == StackItemKind::TriggeredAbility
                            && publication.evidence_at == aura_entry
                            && publication.source.source == receipt.spell
                            && publication.source.zone_change_count == aura_generation
                            && ability_publication_evidence_matches(
                                state,
                                position,
                                publication,
                            ) =>
                    {
                        Some((position, publication.source.controller))
                    }
                    _ => None,
                })?;
            if controller != receipt.controller {
                return None;
            }
            let mut possible = vec![controller];
            let responses =
                completed_responses_v1(state, published, card.0, controller, entry, copies)?;
            // The exact pair recorded when Animate Dead attached after
            // returning this incarnation settles the competing triggers.
            // A later attachment by itself says nothing about the return.
            let aura = ObjectLinkV4 {
                object: receipt.spell,
                zone_change_count: aura_generation,
            };
            if let Some((Zone::Battlefield, generation)) = zone_and_zcc_at(state, card.0, entry) {
                let entrant = ObjectLinkV4 {
                    object: card.0,
                    zone_change_count: generation,
                };
                let returned = state.eternal_v1.as_ref().and_then(|eternal| {
                    eternal.e7a.animated.iter().find_map(|(source, host)| {
                        (*source == aura).then_some(*host)
                    })
                });
                if let Some(host) = returned {
                    // The single return is spent on that exact incarnation.
                    // A different entry must stand on its own evidence.
                    return (host == entrant).then_some(possible);
                }
                // Pruning cannot erase the pair while these two
                // incarnations are still attached. The attachment alone
                // cannot stand in for the missing return record.
                if crate::state::battlefield_incarnation_holds(state, aura)
                    && crate::state::battlefield_incarnation_holds(state, entrant)
                    && state.objects.try_get(aura.object)?.v4.attached_to == Some(entrant)
                    && state.eternal_v1.is_some()
                {
                    return Some(Vec::new());
                }
            }
            // With the pair pruned, the records can still show the single
            // return spent on another card (round 13a). This entry then
            // stands on its own evidence, as with a retained pair.
            if animate_dead_spent_elsewhere_v1(state, at, receipt.spell, card.0, entry) {
                return None;
            }
            // A response can spend a landfall by making a token or by
            // having the trigger countered in the same step. The Aura
            // can fall off before either outcome.
            let mut unattached = None;
            for rival in responses.necromancies.into_iter().chain(responses.guide) {
                if !possible.contains(&rival)
                    && history[entry + 1..history.len()].iter()
                        .take_while(|row| !is_step_boundary(row))
                        .any(|row| {
                            matches!(
                                row,
                                CommittedEvent::CreateToken { controller, .. } if *controller == rival
                            ) || countered_landfall_v1(row, rival).is_some()
                        })
                    && *unattached.get_or_insert_with(|| {
                        response_return_left_aura_v1(state, at, receipt.spell, card.0, entry, copies)
                    })
                {
                    possible.push(rival);
                }
            }
            Some(possible)
        })
}

/// Whether Animate Dead's Aura `aura`, cast at `cast_at`, can have been
/// left unattached by a response's return of `card` at `entry` (round 11e
/// of PR #1173). The Aura's graveyard target goes unrecorded, so its own
/// later moves decide.
/// - Enchanting `card`, it stops waiting once `card` leaves the graveyard
///   and falls at the check right after the entry: before anything is
///   cast, published, leaves the stack or enters, and before the step
///   ends. The entrant may fall in that same check, before or after it.
/// - Enchanting another creature card, that card stayed in a graveyard
///   from the cast to the entry. The Aura's trigger cannot wait across a
///   step boundary, so the Aura stays past the next one only on such a
///   card that left that graveyard incarnation for the battlefield first.
///   A spell cast above the waiting trigger must leave the stack
///   before that trigger can return the other card. A cast requiring an
///   empty stack puts all later returns outside the trigger's window.
///
/// An Aura still on the battlefield at the next step boundary with no
/// such return was attached by its own trigger's return of `card`.
fn response_return_left_aura_v1(
    state: &GameState,
    cast_at: usize,
    aura: ObjectId,
    card: ObjectId,
    entry: usize,
    copies: &EntryCopiesV1,
) -> bool {
    let history = &state.engine.event_history;
    let after = entry + 1..history.len();
    let left = after.clone().find(|&i| {
        matches!(history.get(i), Some(CommittedEvent::ZoneChange { object, .. }) if *object == aura)
    });
    let crossed = |i: usize| {
        history.get(i).is_some_and(is_step_boundary) || return_interval_crossed_v1(history.get(i))
    };
    if left.is_some_and(|left| !(entry + 1..left).any(crossed)) {
        return true;
    }
    // Another creature card in a graveyard from the cast to `at`, at one
    // generation.
    let held = |object: ObjectId, at: usize| {
        object != card
            && creature_card_v1(state, object)
            && matches!(
                zone_and_zcc_at(state, object, cast_at),
                Some((Zone::Graveyard, _))
            )
            && zone_and_zcc_before(state, object, at) == zone_and_zcc_at(state, object, cast_at)
    };
    // The return can also be attributed directly, for instance when a
    // Necromancy pair survives, Reanimate recorded its life loss, or a
    // later ability's published target binds it (Recurring Nightmare).
    let independent = |object: ObjectId, at: usize| {
        if matches!(
            entry_trigger_return_controllers_v1(state, object, at, copies),
            Some(TriggerReturnV1::Bound(_))
        ) {
            return true;
        }
        let Some((Zone::Graveyard, generation)) = zone_and_zcc_before(state, object, at) else {
            return false;
        };
        if ability_bound_return_v1(state, (object, generation), entry, at) {
            return true;
        }
        physical_printing_v1(state, object)
            .and_then(|id| CARD_DEFS.get(usize::from(id)))
            .is_some_and(|def| def.mana_value > 0)
            && reanimate_controller_v1(state, (object, generation), at, copies).is_some()
    };
    let boundary = after
        .clone()
        .find(|&i| history.get(i).is_some_and(is_step_boundary));
    match boundary {
        Some(boundary) if left.is_none_or(|left| boundary < left) => {
            // Track only casts since the entry. Every response cast before
            // it sat above the trigger and had left the stack by then
            // (`completed_responses_v1`). A later spell must finish first
            // even if it costs no life or has no target. A Prepare copy
            // leaves by its own cast identity, with no move of its card.
            let mut open = std::collections::BTreeSet::new();
            for i in entry + 1..boundary {
                match history.get(i) {
                    Some(CommittedEvent::PublishedCastIdentityV1 { receipt }) => {
                        if held_guide_needs_empty_stack_v1(state, cast_at, i, receipt) {
                            return false;
                        }
                        open.insert(receipt.spell);
                    }
                    Some(CommittedEvent::SpellCast { spell, .. }) => {
                        open.insert(*spell);
                    }
                    Some(CommittedEvent::PrepareCopyCeasedV1 { stack_item_id }) => {
                        if let Some(copy) = prepare_copy_cast_v1(state, i, *stack_item_id) {
                            open.remove(&copy);
                        }
                    }
                    Some(CommittedEvent::ZoneChange {
                        object,
                        from: Zone::Stack,
                        ..
                    }) => {
                        open.remove(object);
                    }
                    Some(CommittedEvent::ZoneChange {
                        object,
                        from: Zone::Graveyard,
                        to: Zone::Battlefield,
                        ..
                    }) if open.is_empty() && held(*object, i) && !independent(*object, i) => {
                        return true;
                    }
                    _ => {}
                }
            }
            false
        }
        _ => state.objects.iter().any(|(object, _)| held(object, entry)),
    }
}

/// Whether a cast of Karmic Guide proves that Animate Dead's trigger had
/// left the stack (round 13c). Check the cast independently
/// of whether the Guide triggered or what its trigger targeted. Flash
/// putting a Guide onto the battlefield produces no such cast.
///
/// A Guide held in hand since the Aura was cast cannot be a card drawn
/// by Mad Wizard or found by Beseech. It has no miracle, sneak or flash,
/// is too expensive for Aluren, and Omniscience still needs normal
/// timing. Keep a possible High Fae Trickster flash permission.
fn held_guide_needs_empty_stack_v1(
    state: &GameState,
    aura_cast: usize,
    at: usize,
    receipt: &crate::cast_identity_v1::ReceiptV1,
) -> bool {
    let Some(guide) = card_id_by_name(crate::eternal_premodern_p2c_v1::KARMIC_GUIDE) else {
        return false;
    };
    receipt.origin_zone == Zone::Hand
        && matches!(receipt.public_identity,
            crate::cast_identity_v1::PublicIdentityV1::Known { card_def } if card_def == guide)
        && state.objects.try_get(receipt.spell).is_some_and(|live| {
            crate::cast_identity_v1::checked_printing(state, at, receipt, live.owner)
                == Ok(Some(guide))
        })
        && zone_and_zcc_at(state, receipt.spell, aura_cast)
            == Some((Zone::Hand, receipt.origin_zone_change_count))
        && !any_permanent_named_on_battlefield_at(state, "High Fae Trickster", None, at)
}

/// Whether Animate Dead's single return, its Aura `aura` cast at `cast_at`,
/// went to another card after `card`'s entry at `entry`, once the exact
/// pair is gone (round 13a of PR #1173). The first row after the entry that
/// could stand for another return, cast or resolution
/// (`return_interval_crossed_v1`), before any step boundary, is the return
/// of a nonland creature card from the graveyard incarnation it lay in
/// since the cast, so nothing recorded after the entry could have made it
/// but a trigger still waiting there. Then the Aura's next move follows
/// that card's departure, with no step boundary, cast or publication
/// between, while `card`'s incarnation from the entry is still on the
/// battlefield, as an Aura on that card and not on `card` falls. So
/// `card`'s return was not Animate Dead's.
fn animate_dead_spent_elsewhere_v1(
    state: &GameState,
    cast_at: usize,
    aura: ObjectId,
    card: ObjectId,
    entry: usize,
) -> bool {
    let history = &state.engine.event_history;
    let Some((Zone::Battlefield, entered)) = zone_and_zcc_at(state, card, entry) else {
        return false;
    };
    let Some(left) = (entry + 1..history.len()).find(|&i| {
        matches!(history.get(i), Some(CommittedEvent::ZoneChange { object, .. }) if *object == aura)
    }) else {
        return false;
    };
    let Some(returned) = (entry + 1..left).find(|&i| {
        history.get(i).is_some_and(is_step_boundary) || return_interval_crossed_v1(history.get(i))
    }) else {
        return false;
    };
    let Some(CommittedEvent::ZoneChange {
        object,
        from: Zone::Graveyard,
        to: Zone::Battlefield,
        ..
    }) = history.get(returned)
    else {
        return false;
    };
    let other = *object;
    let lay = zone_and_zcc_at(state, other, cast_at);
    if other == card
        || !creature_card_v1(state, other)
        || physical_printing_v1(state, other)
            .is_none_or(|printing| definition_is_land_v1(printing, None))
        || !matches!(lay, Some((Zone::Graveyard, _)))
        || zone_and_zcc_before(state, other, returned) != lay
    {
        return false;
    }
    let Some((Zone::Battlefield, generation)) = zone_and_zcc_at(state, other, returned) else {
        return false;
    };
    let Some(departed) = (returned + 1..left).find(|&i| {
        matches!(history.get(i), Some(CommittedEvent::ZoneChange { object, .. }) if *object == other)
    }) else {
        return false;
    };
    zone_and_zcc_before(state, other, departed) == Some((Zone::Battlefield, generation))
        && !(departed + 1..left).any(|i| {
            history.get(i).is_some_and(|row| {
                is_step_boundary(row)
                    || matches!(
                        row,
                        CommittedEvent::PublishedCastIdentityV1 { .. }
                            | CommittedEvent::SpellCast { .. }
                            | CommittedEvent::CopyProducerAbilityPublishedV1 { .. }
                    )
            })
        })
        && zone_and_zcc_before(state, card, left) == Some((Zone::Battlefield, entered))
}

/// Whether the return of `card` (that graveyard incarnation) at `at` is
/// bound to a registered graveyard-return ability published after `entry`
/// (round 13a of PR #1173): the publication's return slot names that
/// incarnation (`graveyard_target_slot_v1`), its route returns under the
/// activator (Recurring Nightmare), its paid evidence matches, and nothing
/// is cast between it and the return. That ability sits above anything
/// still waiting and resolves first, and only a countering spell keeps it
/// from returning a target still legal, so the return is that ability's.
/// This reads the writer's binding, never the ability's timing.
fn ability_bound_return_v1(
    state: &GameState,
    (card, generation): (ObjectId, u32),
    entry: usize,
    at: usize,
) -> bool {
    let history = &state.engine.event_history;
    history
        .of_kinds_v2(&[EventKindV1::CopyProducerAbilityPublishedV1])
        .take_while(|(position, _)| *position < at)
        .any(|(position, event)| {
            let CommittedEvent::CopyProducerAbilityPublishedV1 { publication } = event else {
                return false;
            };
            position > entry
                && matches!(
                    registered_route(publication.source.card_def),
                    Some(Route::ResolvingAbility {
                        from: Zone::Graveyard,
                        targeted: true,
                        under_owner: false,
                        ..
                    })
                )
                && graveyard_target_slot_v1(publication.source.card_def)
                    .and_then(|slot| publication.targets.get(slot))
                    == Some(&Target::Object(card))
                && zone_and_zcc_at(state, card, position) == Some((Zone::Graveyard, generation))
                && ability_publication_evidence_matches(state, position, publication)
                && !history[position + 1..at].iter().any(|row| {
                    matches!(
                        row,
                        CommittedEvent::PublishedCastIdentityV1 { .. }
                            | CommittedEvent::SpellCast { .. }
                    )
                })
        })
}

/// The spell whose cast the `PrepareCopyCeasedV1 { stack_item_id }` row at
/// `at` names: the latest cast receipt before it with that identity (round
/// 13a of PR #1173). A Prepare copy, cast from exile, leaves the stack with
/// no move of its card and records that departure by its own cast
/// identity, never by the order of its number.
fn prepare_copy_cast_v1(
    state: &GameState,
    at: usize,
    stack_item_id: StackItemId,
) -> Option<ObjectId> {
    state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .take_while(|(position, _)| *position < at)
        .filter_map(|(_, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt }
                if receipt.stack_item_id == stack_item_id =>
            {
                Some(receipt.spell)
            }
            _ => None,
        })
        .last()
}

/// Whether the row `at`, the departure from the stack of `spell`, cast
/// before the row that began a waiting return, is explained by a counter
/// from Spellstutter Sprite or a cycled Decree of Silence. Neither trigger
/// writes a resolution row. Match the target by history position and
/// exact incarnation, without ordering stack identities by number.
/// - `spell`'s latest published cast before `at` lies before `after`, and
///   `at` is that incarnation's departure: its move off the stack at that
///   cast's stack generation, or a Prepare copy's cessation naming that
///   cast's identity (`PrepareCopyCeasedV1`). Round 17a (rulings
///   1829-1838): every target row between naming `spell` names that
///   generation (`lower_departure_v1`).
/// - Use the latest targeting ability with evidence of a counter source,
///   even if another trigger subsequently chose the same spell. Require
///   the cycling discard of a Decree of Silence or a Spellstutter Sprite
///   entry after the return began waiting. For the latter, bind the
///   entry with sprite_entry_row_v1. From
///   the stack, the entry is of the printing of its published cast after
///   `after`, at the stack generation it entered from, by the target row's
///   controller. With no cast (round 14a, rulings 1630-1639: Aether Vial,
///   Flash), it is of an incarnation with that printing, its controller
///   before the move the target row's. A return from a graveyard (round
///   14j, rulings 1659-1668) is under the player its own independent
///   evidence names instead, where it names one
///   (`sprite_returned_under_v1`): the graveyard's controller, before the
///   move, need not be the trigger's. The trigger is captured as the
///   Sprite enters and survives its leaving before the trigger targets
///   (Engineered Plague, Flash's sacrifice), so only the entry binds it.
///   The target row's identity can be that trigger's
///   (counter_trigger_identity_v1).
/// - Responses to the trigger complete first (round 13e, rulings
///   1610-1619): every spell cast after the target row leaves the stack
///   before `at`, by a move at its own cast generation or a cessation naming
///   its identity, and nothing else leaves the stack there. A response's
///   own target row names something else. Round 16a (rulings 1770-1779):
///   except a spell from below the trigger, removed, never onto the
///   battlefield, by its exact cast before the target row and departure:
///   with a response still open, or with none, under its own cycled Decree
///   of Silence's counter after the target row, or, round 17a (rulings
///   1829-1838), a Spellstutter Sprite's, cast or put from a hand
///   (`completed_counter_responses_v1`, `removed_from_below_v1`).
/// - A later departure shows nothing by itself (round 13g, rulings
///   1620-1629). The trigger stays on the stack and can still counter after
///   a permanent leaves, the Sprite included: on resolution the engine
///   counts its controller's Faeries on the battlefield, and another one can
///   keep its target legal. The rows record neither that count nor the
///   continuous effects on it, so it is not reconstructed. A target row
///   there naming the Sprite must name the incarnation it then had (its
///   generation at that row); any other contradicts the history.
///
/// Anything else, a spell from below that resolved, a departure with no
/// such target row, or another ability or card, shows nothing.
fn countered_below_v1(
    state: &GameState,
    after: usize,
    at: usize,
    spell: ObjectId,
    copies: &EntryCopiesV1,
) -> bool {
    countered_below_evidence_v1(state, after, at, spell, copies).is_some()
}

fn countered_below_evidence_v1(
    state: &GameState,
    after: usize,
    at: usize,
    spell: ObjectId,
    copies: &EntryCopiesV1,
) -> Option<()> {
    // Round 15l (rulings 1750-1761): the departure and the counter's target
    // row, shared with the removal step both response windows read
    // (`removed_from_below_v1`).
    let counter = match lower_counter_target_v1(state, after, at, spell)? {
        LowerCounterV1::CycledDecree(targeted) => {
            return completed_counter_responses_v1(state, copies, targeted, at, None);
        }
        LowerCounterV1::Sprite(counter) => counter,
    };
    let SpriteCounterV1 {
        targeted,
        controller,
        entered,
        sprite,
        from,
        controller_before,
    } = counter;
    completed_counter_responses_v1(state, copies, targeted, at, Some(sprite))?;
    let entering = if from == Zone::Stack {
        controller_before
    } else {
        // A return can put an opponent's card under the caster's control.
        sprite_returned_under_v1(state, after, entered, sprite, copies).unwrap_or(controller_before)
    };
    (entering == controller).then_some(())
}

enum LowerCounterV1 {
    CycledDecree(usize),
    Sprite(SpriteCounterV1),
}

struct SpriteCounterV1 {
    targeted: usize,
    controller: PlayerId,
    entered: usize,
    sprite: ObjectId,
    from: Zone,
    controller_before: PlayerId,
}

/// Bind the entry and its printing before selecting a trigger. Both the
/// outer return and a removal inside a response need the same evidence.
/// The two callers check delivery and responses separately to avoid
/// re-entering the outer scan.
fn sprite_counter_entry_v1(
    state: &GameState,
    (after, at): (usize, usize),
    targeted: usize,
    controller: PlayerId,
    spell: ObjectId,
) -> Option<SpriteCounterV1> {
    let history = &state.engine.event_history;
    let entered = sprite_entry_row_v1(state, after, targeted, spell, controller)?;
    let Some(CommittedEvent::ZoneChange {
        object: sprite,
        from,
        to: Zone::Battlefield,
        controller_before,
    }) = history.get(entered)
    else {
        return None;
    };
    let (Zone::Battlefield, _) = zone_and_zcc_at(state, *sprite, entered)? else {
        return None;
    };
    // The Sprite may have left before its trigger chose a target.
    if history[entered..targeted].iter().any(is_step_boundary) {
        return None;
    }
    if *from == Zone::Stack {
        sprite_cast_entry_v1(state, (after, at), entered, *sprite, controller)?;
    } else if !object_was_named_on_battlefield_at(state, *sprite, "Spellstutter Sprite", entered) {
        return None;
    }
    Some(SpriteCounterV1 {
        targeted,
        controller,
        entered,
        sprite: *sprite,
        from: *from,
        controller_before: *controller_before,
    })
}

/// The cast branch of `countered_below_v1`'s Spellstutter Sprite route: the
/// Sprite entering from the stack at the row `entered` has its latest
/// published cast before that entry (and before the departure at `at`)
/// after the row `after`, by `targeting_controller`, to the stack
/// generation it entered from, of the checked printing Spellstutter Sprite.
/// Shared with `removing_sprite_entry_v1` (rounds 16j and 17a of PR #1173,
/// rulings 1780-1787 and 1829-1838).
fn sprite_cast_entry_v1(
    state: &GameState,
    (after, at): (usize, usize),
    entered: usize,
    sprite: ObjectId,
    targeting_controller: PlayerId,
) -> Option<()> {
    let (sprite_cast, sprite_receipt) = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .take_while(|(position, _)| *position < at)
        .filter_map(|(position, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } => Some((position, receipt)),
            _ => None,
        })
        .filter(|(position, cast)| cast.spell == sprite && *position < entered)
        .last()?;
    let owner = state.objects.try_get(sprite)?.owner;
    let printing = card_id_by_name("Spellstutter Sprite")?;
    (sprite_cast > after
        && sprite_receipt.controller == targeting_controller
        && zone_and_zcc_before(state, sprite, entered)
            == Some((Zone::Stack, sprite_receipt.stack_zone_change_count))
        && crate::cast_identity_v1::checked_printing(state, sprite_cast, sprite_receipt, owner)
            == Ok(Some(printing)))
    .then_some(())
}

/// The stack generation of `spell`'s incarnation departing at the row `at`,
/// where `spell`'s latest published cast before `at` lies before the row
/// `after` and `at` is that incarnation's departure: its move off the stack
/// at that cast's stack generation, or a Prepare copy's cessation naming
/// that cast's identity (`PrepareCopyCeasedV1`). Read by history position
/// and exact incarnation, never by identity number. The first check of
/// `countered_below_v1`, shared with `removed_from_below_v1` (round 15l of
/// PR #1173, rulings 1750-1761).
///
/// Round 17a (rulings 1829-1838): from `after` to `at` that incarnation is
/// on the stack at that generation, so every `Targeted` row there naming
/// `spell` names that generation, an open response's included (Force of
/// Will's). Any other contradicts the history. Only rows naming `spell`
/// are read.
///
/// Round 18c (rulings 1902-1909): each such row is also bound to its own
/// announcement. With no publication of its item's identity before it and
/// one after it before `at`, it is a spell's initial announcement: the
/// engine logs the target rows and the crime under the item's controller,
/// then the publication. That first publication's controller, and the
/// player of any crime naming that identity between, must be the row's
/// controller. After publication, a retarget can have another controller,
/// but only while that spell remains on the stack. The announcement's
/// own crime still names the targeting player. An ability can have no
/// cast publication. Identities are compared for equality only.
fn lower_departure_v1(state: &GameState, after: usize, at: usize, spell: ObjectId) -> Option<u32> {
    let history = &state.engine.event_history;
    let (cast_at, receipt) = history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .take_while(|(position, _)| *position < at)
        .filter_map(|(position, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == spell => {
                Some((position, receipt))
            }
            _ => None,
        })
        .last()?;
    let departs = match history.get(at)? {
        CommittedEvent::ZoneChange {
            object,
            from: Zone::Stack,
            ..
        } => {
            *object == spell
                && zone_and_zcc_before(state, spell, at)
                    == Some((Zone::Stack, receipt.stack_zone_change_count))
        }
        CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => {
            *stack_item_id == receipt.stack_item_id
        }
        _ => false,
    };
    let generation = receipt.stack_zone_change_count;
    // Round 18c (rulings 1902-1909): the target row `i` of the item
    // `identity` under `controller`, against that item's own published
    // cast identity before `at`.
    let announced = |i: usize, identity: StackItemId, controller: PlayerId| {
        let first = history
            .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
            .take_while(|(position, _)| *position < at)
            .find_map(|(position, event)| match event {
                CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.stack_item_id == identity =>
                {
                    Some((position, receipt))
                }
                _ => None,
            });
        match first {
            // Control can change before a retarget. The writer logs that
            // announcement's object targets together, followed by its crime
            // if any. Do not borrow a later announcement's controller.
            Some((published, cast)) if published < i => {
                if history[published + 1..i].iter().any(|row| match row {
                    CommittedEvent::ZoneChange {
                        object,
                        from: Zone::Stack,
                        ..
                    } => *object == cast.spell,
                    CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => {
                        *stack_item_id == identity
                    }
                    _ => false,
                }) {
                    return false;
                }
                for event in &history[i + 1..at] {
                    match event {
                        CommittedEvent::Targeted {
                            targeting_stack_item,
                            ..
                        } if *targeting_stack_item == identity => continue,
                        CommittedEvent::CrimeCommitted {
                            player,
                            targeting_stack_item,
                        } if *targeting_stack_item == identity => return *player == controller,
                        _ => break,
                    }
                }
                true
            }
            // Its initial announcement: the spell's first publication and
            // any crime of that targeting between name the row's controller.
            Some((published, cast)) => {
                cast.controller == controller
                    && history[i + 1..published].iter().all(|event| match event {
                        CommittedEvent::CrimeCommitted {
                            player,
                            targeting_stack_item,
                        } if *targeting_stack_item == identity => *player == controller,
                        _ => true,
                    })
            }
            // No published cast: an ability's, read elsewhere.
            None => true,
        }
    };
    let bound = (after + 1..at).all(|i| match history.get(i) {
        Some(CommittedEvent::Targeted {
            target,
            target_zone_change_count,
            targeting_stack_item,
            targeting_controller,
        }) if *target == spell => {
            *target_zone_change_count == generation
                && targeting_stack_item.0 > 0
                && targeting_stack_item.0 <= state.engine.next_stack_item_id
                && *targeting_stack_item != receipt.stack_item_id
                && announced(i, *targeting_stack_item, *targeting_controller)
        }
        _ => true,
    });
    (cast_at < after && departs && bound).then_some(generation)
}

/// Round 23c of PR #1173 (rulings 2257-2266, review of dc0c75a3b, finding
/// 3): whether `identity` is a spell's, a cast's as its publication records
/// it or a copy's as its creation does (`SpellCopyCreatedV1`), before the
/// row `at`, rather than an ability's, which has neither.
fn spell_identity_before_v1(state: &GameState, identity: StackItemId, at: usize) -> bool {
    state
        .engine
        .event_history
        .of_kinds_v2(&[
            EventKindV1::PublishedCastIdentityV1,
            EventKindV1::SpellCopyCreatedV1,
        ])
        .take_while(|(position, _)| *position < at)
        .any(|(_, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } => {
                receipt.stack_item_id == identity
            }
            CommittedEvent::SpellCopyCreatedV1 { stack_item_id, .. } => *stack_item_id == identity,
            _ => false,
        })
}

/// Round 24h of PR #1173 (rulings 2291-2304, review of 9d93f1059, finding
/// 8): whether `identity`, which wrote a target row before the row `at`,
/// is a spell's that could take control of the spell that row names. Only a
/// Commandeer's resolution does (`E7bOpV1::CommandeerV1`, the one caller of
/// `engine::gain_control_of_spell_v1`, which passes control first and then
/// offers new targets): a published cast whose checked printing is
/// Commandeer or cannot be read, or a copy whose creation records a
/// Commandeer parent (`SpellCopyCreatedV1`), whoever has controlled it
/// since. Any other spell, such as a Counterspell or a Misdirection, is a
/// known nontaker; an ability's identity has neither record. Round 25e,f
/// (rulings 2365-2376, review of bc55c9bc2, findings 5 and 6): read for a
/// departure aimed at an unread target (`spell_takers_v1`), which adds a
/// possible controller only when such a spell could have resolved.
///
/// Round 32a (rulings 3212-3227, review of 973fa2c76, finding 1): a
/// concealed publication (`PublicIdentityV1::Concealed`) is affirmative
/// evidence, not absent evidence: it is published exactly when the cast
/// spell is face down (`cast_identity_v1::publish`), and a face-down spell
/// is no Commandeer, which has no face-down cast, so it takes nothing. Only
/// a missing object or a publication that fails its check leaves the
/// printing unread, as round 31a reads a retarget's writer
/// (`uncollected_writer_exit_v1`).
fn control_taker_identity_before_v1(
    state: &GameState,
    identity: StackItemId,
    target: (ObjectId, u32),
    at: usize,
) -> bool {
    let commandeer = card_id_by_name("Commandeer");
    state
        .engine
        .event_history
        .of_kinds_v2(&[
            EventKindV1::PublishedCastIdentityV1,
            EventKindV1::SpellCopyCreatedV1,
        ])
        .take_while(|(position, _)| *position < at)
        .any(|(position, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt }
                if receipt.stack_item_id == identity =>
            {
                let printing = state
                    .objects
                    .try_get(receipt.spell)
                    .ok_or(())
                    .and_then(|card| {
                        crate::cast_identity_v1::checked_printing(
                            state, position, receipt, card.owner,
                        )
                    });
                match printing {
                    Ok(Some(printing)) => Some(printing) == commandeer,
                    Ok(None) => false,
                    Err(()) => true,
                }
            }
            CommittedEvent::SpellCopyCreatedV1 {
                stack_item_id,
                origin,
                ..
            } if *stack_item_id == identity => {
                Some(origin.parent_card_def) == commandeer
                    && ended_spell_copy_v1(state, position, at + 1)
                        .is_some_and(|(_, left)| left == at)
                    && last_target_in_v1(state, identity, position + 1..at) == Some(target)
            }
            _ => false,
        })
}

/// Round 23f of PR #1173 (rulings 2257-2266, review of dc0c75a3b, finding
/// 6): whether `object` is on the stack at the incarnation `generation`
/// just before the row `at`, alive there: its zone as the history rebuilds
/// it, and within its lifetime when it is a virtual spell, which keeps its
/// stack marker once gone. A Prepare copy, a virtual spell cast from exile
/// (`prepare_copy_cast_v1`), lives from its published cast at that
/// incarnation to its cessation naming that cast's identity
/// (`PrepareCopyCeasedV1`); a copy from its creation (`SpellCopyCreatedV1`)
/// to its cessation naming it and its identity (`SpellCopyCeasedV1`). Read
/// for any spell, whoever cast it. Round 24f (rulings 2291-2304, review of
/// 9d93f1059, finding 6): a copy with no creation recorded, until any
/// cessation naming it. A copy's move off the stack changes its zone.
fn stack_incarnation_live_v1(
    state: &GameState,
    (object, generation): (ObjectId, u32),
    at: usize,
) -> bool {
    if zone_and_zcc_before(state, object, at) != Some((Zone::Stack, generation)) {
        return false;
    }
    let history = &state.engine.event_history;
    let cast = history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .take_while(|(position, _)| *position < at)
        .filter_map(|(position, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt }
                if receipt.spell == object && receipt.stack_zone_change_count == generation =>
            {
                Some((position, receipt.stack_item_id))
            }
            _ => None,
        })
        .last();
    let prepared_gone = cast.is_some_and(|(cast_at, identity)| {
        history
            .of_kinds_v2(&[EventKindV1::PrepareCopyCeasedV1])
            .skip_while(|(position, _)| *position <= cast_at)
            .take_while(|(position, _)| *position < at)
            .any(|(_, event)| {
                matches!(
                    event,
                    CommittedEvent::PrepareCopyCeasedV1 { stack_item_id }
                        if *stack_item_id == identity
                )
            })
    });
    let created = history
        .of_kinds_v2(&[EventKindV1::SpellCopyCreatedV1])
        .find_map(|(position, event)| match event {
            CommittedEvent::SpellCopyCreatedV1 {
                copy,
                stack_item_id,
                ..
            } if *copy == object => Some((position, *stack_item_id)),
            _ => None,
        });
    // Round 24f (rulings 2291-2304, review of 9d93f1059, finding 6): with no
    // creation, a cessation naming the copy before `at` still ends it, as
    // the engine accepts a copy made before the records with its departure
    // alone (`engine::validate_ceased_spell_copy_v1`).
    let ceased = |after: Option<(usize, StackItemId)>| {
        history
            .of_kinds_v2(&[EventKindV1::SpellCopyCeasedV1])
            .skip_while(|(position, _)| {
                after.is_some_and(|(created_at, _)| *position <= created_at)
            })
            .take_while(|(position, _)| *position < at)
            .any(|(_, event)| {
                matches!(
                    event,
                    CommittedEvent::SpellCopyCeasedV1 { copy, stack_item_id }
                        if *copy == object
                            && after.is_none_or(|(_, identity)| *stack_item_id == identity)
                )
            })
    };
    let copy_gone = created.is_some_and(|(created_at, _)| created_at >= at) || ceased(created);
    !(prepared_gone || copy_gone)
}

/// The latest ability targeting this spell incarnation with evidence of
/// either counter source. Another ability can also target the spell, for
/// example Lutri copying a Ritual above a waiting counter. Its entry
/// cannot supply a Sprite trigger or a cycling discard. Check every
/// announcement's generation in lower_departure_v1, and require a unique
/// trigger identity and an uninterrupted step for the selected source.
fn lower_counter_target_v1(
    state: &GameState,
    after: usize,
    at: usize,
    spell: ObjectId,
) -> Option<LowerCounterV1> {
    let history = &state.engine.event_history;
    let generation = lower_departure_v1(state, after, at, spell)?;
    for targeted in (after + 1..at).rev() {
        let CommittedEvent::Targeted {
            target,
            target_zone_change_count,
            targeting_stack_item,
            targeting_controller,
        } = history.get(targeted)?
        else {
            continue;
        };
        let ability = *targeting_stack_item;
        if *target != spell
            || *target_zone_change_count != generation
            || spell_identity_before_v1(state, ability, at)
        {
            continue;
        }
        let controller = *targeting_controller;
        let source = if cycled_decree_before_v1(state, after, targeted, controller) {
            LowerCounterV1::CycledDecree(targeted)
        } else if let Some(counter) =
            sprite_counter_entry_v1(state, (after, at), targeted, controller, spell)
        {
            LowerCounterV1::Sprite(counter)
        } else {
            continue;
        };
        return (counter_trigger_identity_v1(state, ability, targeted, controller, at)
            && !history[targeted..at].iter().any(is_step_boundary))
        .then_some(source);
    }
    None
}

/// Whether the row `at`, the departure from the stack of `spell`, cast
/// before the row `start` that opened a response window, is explained as a
/// removal from below (rounds 15l, 16a, 16j and 17a of PR #1173, rulings
/// 1750-1761, 1770-1779, 1780-1787 and 1829-1838). From below, `spell`
/// cannot have resolved, so something removed it. One step shared by both
/// waiting intervals, each a single history-ordered scan that calls it at
/// each such departure: the counter trigger's window
/// (`completed_counter_responses_v1`) and the responding Aura's
/// (`completed_spells_between_v1`).
/// - Always its exact cast before `start` and its departure at that
///   generation, every target row between naming that incarnation
///   (`lower_departure_v1`).
/// - With a spell cast after `start` still on the stack (`responding`),
///   that is enough: the caller's scan still requires that spell to finish.
/// - With none, its own counter trigger's target row after `start`
///   (`lower_counter_target_v1`: exact incarnation, the trigger's identity,
///   no step boundary), after either the cycling discard of a Decree of
///   Silence (`cycled_decree_before_v1`, read exclusively as
///   `countered_below_v1` reads it) or a Spellstutter Sprite's entry
///   (`removing_sprite_entry_v1`).
///
/// Every response to that counter is a spell cast after `start`, and none
/// is open at `at`, so the caller's scan has already seen each finish. No
/// scan is re-entered and no return is inferred, so nothing recurses and
/// the work per departure is bounded by the window.
fn removed_from_below_v1(
    state: &GameState,
    copies: &EntryCopiesV1,
    start: usize,
    at: usize,
    spell: ObjectId,
    responding: bool,
) -> bool {
    if responding {
        return lower_departure_v1(state, start, at, spell).is_some();
    }
    match lower_counter_target_v1(state, start, at, spell) {
        Some(LowerCounterV1::CycledDecree(_)) => true,
        Some(LowerCounterV1::Sprite(counter)) => {
            removing_sprite_entry_v1(state, copies, start, counter, at).is_some()
        }
        None => false,
    }
}

/// Whether a Spellstutter Sprite's entry after the row `start` supplies the
/// counter trigger whose target row `targeted`, under `controller`, names
/// `spell`, from below, departing at the row `at` (`removed_from_below_v1`;
/// rounds 16j and 17a of PR #1173, rulings 1780-1787 and 1829-1838):
/// - Its entry (`sprite_entry_row_v1`), on the battlefield there, with no
///   step boundary from it to the target row.
/// - Delivered from the stack by its own checked cast after `start`, by
///   that controller, at the generation it entered from
///   (`sprite_cast_entry_v1`); or from that controller's own hand with no
///   cast (Aether Vial, Flash, Show and Tell), not a token, an incarnation
///   named Spellstutter Sprite there. Either way under the target row's
///   controller before the move. Both settle its controller: a spell
///   resolves under its caster, and a card put from a hand enters under
///   that hand's player.
/// - Round 18a (rulings 1894-1901): or returned from a graveyard, an
///   incarnation named Spellstutter Sprite, by a responding Necromancy of
///   that controller cast after `start`, read from the Aura's own rows and,
///   round 19c (rulings 1938-1947), the completed answers to its trigger
///   (`necromancy_returned_sprite_v1`). Round 18b (rulings 1902-1909): or
///   by the resolution of that controller's Shallow Grave, Corpse Dance or
///   Reanimate cast after `start`, read from the spell's own rows
///   (`spell_returned_sprite_v1`). Any other origin or return refuses: its
///   controller needs the return inference (`sprite_returned_under_v1`),
///   which is never invoked here.
/// - Every target row naming that Sprite from its target row to `at`
///   names the incarnation it then had, as `completed_counter_responses_v1`
///   reads the outer Sprite.
///
/// Returns the Sprite's entry row and, for a return by a responding
/// Necromancy, that Aura's entry row (round 19a of PR #1173, rulings
/// 1922-1931; `inner_sprite_returns_v1` binds both to this counter).
fn removing_sprite_entry_v1(
    state: &GameState,
    copies: &EntryCopiesV1,
    start: usize,
    counter: SpriteCounterV1,
    at: usize,
) -> Option<(usize, Option<usize>)> {
    let history = &state.engine.event_history;
    let SpriteCounterV1 {
        targeted,
        controller,
        entered,
        sprite,
        from,
        controller_before,
    } = counter;
    // The Aura's entry row for a Necromancy's return, none for another.
    let delivered: Option<Option<usize>> = match from {
        Zone::Stack => (controller_before == controller).then_some(None),
        Zone::Hand => (controller_before == controller
            && state
                .objects
                .try_get(sprite)
                .is_some_and(|card| !card.v4.is_token && card.owner == controller))
        .then_some(None),
        // Round 18a (rulings 1894-1901): a return from a graveyard, whose
        // `controller_before` is that graveyard's, by a responding
        // Necromancy of the target row's controller. Round 18b (rulings
        // 1902-1909): or by that controller's resolving return spell.
        Zone::Graveyard => {
            if let Some(aura_entry) =
                necromancy_returned_sprite_v1(state, copies, start, entered, sprite, controller)
            {
                Some(Some(aura_entry))
            } else {
                spell_returned_sprite_v1(
                    state,
                    start,
                    entered,
                    (sprite, controller_before),
                    controller,
                )
                .then_some(None)
            }
        }
        _ => None,
    };
    let aura_entry = delivered?;
    (targeted + 1..at)
        .all(|i| match history.get(i) {
            Some(CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                ..
            }) if *target == sprite => zone_and_zcc_before(state, sprite, i)
                .is_some_and(|(_, generation)| generation == *target_zone_change_count),
            _ => true,
        })
        .then_some((entered, aura_entry))
}

/// Whether the Spellstutter Sprite `sprite`, entering from a graveyard at
/// the row `entered` after the row `start`, was returned under
/// `controller` by a responding Necromancy's trigger (round 18a of PR
/// #1173, rulings 1894-1901; `removing_sprite_entry_v1`). Read from that
/// Aura's own rows, never through the return inference
/// (`sprite_returned_under_v1`), so nothing recurses:
/// - The latest entry onto the battlefield after `start` and before the
///   return, other than an unrelated creature's
///   (`unrelated_creature_entry_v1`), is the Aura's own entry from the
///   stack, with no step boundary from it to the return.
/// - Round 19c of PR #1173 (rulings 1938-1947, review of 80d283b77, finding
///   2): every row from that entry to the return that could stand for
///   another return, cast or resolution (`return_interval_crossed_v1`)
///   belongs to a spell cast after the entry that completed before the
///   return, at its cast's stack generation (`completed_answers_v1`): an
///   answer to the waiting trigger, which resolves first. Then the trigger,
///   the top item again, resolved next. With none, as before, it resolved
///   right after the entry.
/// - Its latest published cast before that entry, after `start`, by
///   `controller`, checked as Necromancy at the generation it entered from,
///   under that caster (`necromancy_response_v1`).
/// - That Aura explains the return (`necromancy_can_explain_v1`): on the
///   battlefield at that incarnation at the return, the card in that
///   graveyard incarnation at its entry, and its retained pair naming the
///   Sprite's entering incarnation or, the pair gone with it, a later
///   departure.
///
/// The entry row's `controller_before` is the graveyard's controller, which
/// need not be the entering player, so it is not read. An unfinished
/// answer, any other crossing there (a spell removed from below, another
/// return or entry, a published activation), a Sprite returned by any other
/// route, or one returned before the window refuses. Returns that Aura's
/// entry row (round 19a of PR #1173, rulings 1922-1931).
fn necromancy_returned_sprite_v1(
    state: &GameState,
    copies: &EntryCopiesV1,
    start: usize,
    entered: usize,
    sprite: ObjectId,
    controller: PlayerId,
) -> Option<usize> {
    let history = &state.engine.event_history;
    let (Zone::Graveyard, generation) = zone_and_zcc_before(state, sprite, entered)? else {
        return None;
    };
    // Round 19c (rulings 1938-1947): look through completed answers and
    // unrelated creatures, as `sprite_returned_under_v1` does, read by
    // `completed_answers_v1`, which re-enters no scan.
    let aura_entry = (start + 1..entered).rev().find(|&i| {
        matches!(
            history.get(i),
            Some(CommittedEvent::ZoneChange {
                to: Zone::Battlefield,
                ..
            })
        ) && !unrelated_creature_entry_v1(state, copies, i)
    })?;
    let Some(CommittedEvent::ZoneChange {
        object: aura,
        from: Zone::Stack,
        to: Zone::Battlefield,
        ..
    }) = history.get(aura_entry)
    else {
        return None;
    };
    if !completed_answers_v1(state, copies, aura_entry, entered) {
        return None;
    }
    let (cast_at, receipt) = history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .take_while(|(position, _)| *position < aura_entry)
        .filter_map(|(position, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == *aura => {
                Some((position, receipt))
            }
            _ => None,
        })
        .last()?;
    (cast_at > start
        && receipt.controller == controller
        && !history[aura_entry..entered].iter().any(is_step_boundary)
        && necromancy_response_v1(state, cast_at, aura_entry).is_some_and(|link| {
            necromancy_can_explain_v1(state, link, aura_entry, (sprite, generation), entered)
        }))
    .then_some(aura_entry)
}

/// A response to Sage's cast trigger must finish before the copy is
/// created, even when that copy is countered later. An older history
/// without a parent publication supplies no start for this check.
fn sage_trigger_order_v1(
    state: &GameState,
    origin: crate::state::SpellCopyOriginV4,
    created: usize,
) -> bool {
    let history = &state.engine.event_history;
    let Some((cast, parent)) = history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .find_map(|(i, row)| match row {
            CommittedEvent::PublishedCastIdentityV1 { receipt }
                if receipt.spell == origin.parent
                    && receipt.stack_zone_change_count == origin.parent_stack_zone_change_count =>
            {
                Some((i, receipt))
            }
            _ => None,
        })
    else {
        return true;
    };
    if cast >= created {
        return false;
    }

    // Etali, Primal Conqueror can cast one spell from each library's
    // exile before either trigger goes on the stack. The second spell
    // can still be waiting beneath the first spell's trigger.
    let mut first = true;
    for i in cast + 1..created {
        if matches!(history.get(i), Some(CommittedEvent::ZoneChange {
            object, from: Zone::Stack, ..
        }) if *object == parent.spell)
        {
            return false;
        }
        let Some(waiting) = spell_waiting_v1(state, i, created) else {
            continue;
        };
        if waiting {
            let Some(CommittedEvent::PublishedCastIdentityV1 { receipt }) = history.get(i) else {
                return false;
            };
            if !first || !second_etali_cast_possible_v1(state, cast, parent, receipt) {
                return false;
            }
        }
        first = false;
    }
    true
}

/// Round 25a. The only supported permanent spell copy comes from the
/// spell's own cast trigger. It has no cast of its own. Check the original
/// cast, creation order and first move even if another copy now covers it.
/// Its owner is the trigger's controller. No spell can take this creature
/// spell, but the original can be countered after the copy was made.
fn permanent_response_entry_v1(state: &GameState, at: usize) -> Option<usize> {
    let history = &state.engine.event_history;
    let CommittedEvent::ZoneChange {
        object,
        from: Zone::Stack,
        to: Zone::Battlefield,
        controller_before,
    } = history.get(at)?
    else {
        return None;
    };
    let card = state.objects.try_get(*object)?;
    let origin = card.spell_copy_origin?;
    let printing = origin.parent_card_def;
    if !self_copying_permanent_v1(printing)
        || card.owner != *controller_before
        || *controller_before != origin.parent_controller
        || zone_and_zcc_before(state, *object, at) != Some((Zone::Stack, 0))
        || zone_and_zcc_at(state, *object, at) != Some((Zone::Battlefield, 1))
        || !incarnation_had_card_def_v1(state, *object, 1, printing)
    {
        return None;
    }
    let cast =
        crate::engine::resolved_permanent_copy_cast_v1(state, *object, origin, printing).ok()?;
    // Older histories need not have a creation row. If present its
    // identity belongs only to this spell. A resolved permanent has
    // neither a cast publication nor a cessation as a virtual spell.
    for (i, row) in history.of_kinds_v2(&[
        EventKindV1::SpellCopyCreatedV1,
        EventKindV1::SpellCopyCeasedV1,
        EventKindV1::PublishedCastIdentityV1,
        EventKindV1::SpellCast,
    ]) {
        match row {
            CommittedEvent::SpellCopyCreatedV1 {
                copy,
                stack_item_id,
                ..
            } if copy == object => {
                if !stack_item_in_bounds(state, *stack_item_id, None)
                    || timely_copy_v1(state, i, at).is_none()
                    || !sage_trigger_order_v1(state, origin, i)
                    || later_spell_outstanding_v1(state, i, at)
                    || history.iter().enumerate().any(|(j, event)| {
                        i != j && event_uses_stack_item(event, *stack_item_id, false)
                    })
                {
                    return None;
                }
            }
            CommittedEvent::SpellCopyCeasedV1 { copy, .. } if copy == object => return None,
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == *object => {
                return None
            }
            CommittedEvent::SpellCast { spell, .. } if spell == object => return None,
            _ => {}
        }
    }
    Some(cast)
}

fn self_copying_permanent_v1(printing: u16) -> bool {
    CARD_DEFS.get(usize::from(printing)).is_some_and(|def| {
        def.has_type(crate::card_def::CardType::Creature)
            && crate::eternal_cube_c4b_v1::copies_itself_on_the_stack(crate::trigger::triggers_for(
                printing,
            ))
    })
}

/// An intervening permanent copy either ceases on the stack or enters
/// as a token within this same window. Check the actual entry separately
/// so a missing creation record cannot hide a contradictory movement.
/// Only a checked copy row is consumed. Other spells keep their own scans.
fn permanent_response_row_v1(
    state: &GameState,
    after: usize,
    before: usize,
    at: usize,
    row: &CommittedEvent,
) -> Option<bool> {
    match row {
        CommittedEvent::SpellCopyCreatedV1 { copy, origin, .. }
            if self_copying_permanent_v1(origin.parent_card_def) =>
        {
            let card = state.objects.try_get(*copy)?;
            if card.spell_copy_origin != Some(*origin) {
                return None;
            }
            if !card.v4.is_token {
                if !sage_trigger_order_v1(state, *origin, at) {
                    return None;
                }
                ended_spell_copy_v1(state, at, before)?;
            } else if !state.engine.event_history[at + 1..before]
                .iter()
                .any(|event| {
                    matches!(event, CommittedEvent::ZoneChange {
                    object, from: Zone::Stack, to: Zone::Battlefield, ..
                } if object == copy)
                })
            {
                return None;
            }
            Some(true)
        }
        CommittedEvent::ZoneChange {
            object,
            from: Zone::Stack,
            to: Zone::Battlefield,
            ..
        } if state.objects.try_get(*object)?.spell_copy_origin.is_some() => {
            (permanent_response_entry_v1(state, at)? > after).then_some(true)
        }
        _ => Some(false),
    }
}

/// All three response windows read the same physical cast record. A
/// retarget adds target rows to the same cast. A concealed printing
/// still has an owner, one stack incarnation and an adjacent cast marker.
fn response_cast_row_v1(
    state: &GameState,
    at: usize,
    row: &CommittedEvent,
    open: &mut Vec<(ObjectId, StackItemId, u32)>,
) -> bool {
    match row {
        CommittedEvent::PublishedCastIdentityV1 { receipt } => {
            let Some(card) = state.objects.try_get(receipt.spell) else {
                return false;
            };
            if open.iter().any(|(spell, ..)| *spell == receipt.spell)
                || crate::cast_identity_v1::checked_printing(state, at, receipt, card.owner)
                    .is_err()
            {
                return false;
            }
            open.push((
                receipt.spell,
                receipt.stack_item_id,
                receipt.stack_zone_change_count,
            ));
            true
        }
        CommittedEvent::SpellCast { spell, controller } => {
            matches!(at.checked_sub(1).and_then(|prev| state.engine.event_history.get(prev)),
                Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                    if receipt.spell == *spell && receipt.controller == *controller
                    && open.contains(&(*spell, receipt.stack_item_id, receipt.stack_zone_change_count)))
        }
        _ => false,
    }
}

/// Whether every row after a responding Necromancy's entry `from` and
/// before its trigger's return at `to` that could stand for another return,
/// cast or resolution (`return_interval_crossed_v1`) belongs to a spell
/// cast after `from` that completed before `to` (round 19c of PR #1173,
/// rulings 1938-1947, review of 80d283b77, finding 2;
/// `necromancy_returned_sprite_v1`): an answer to the waiting trigger, such
/// as a second Dark Ritual, which resolves first. The checks of
/// `completed_spells_between_v1`, by cast identity and stack generation:
/// - One checked publication followed immediately by its SpellCast marker.
///   Retargets keep the original cast and identity.
/// - Its departure before `to`: its move off the stack at its cast's stack
///   generation, not onto the battlefield unless it is an unrelated
///   creature's checked entry (`unrelated_creature_entry_v1`, Faerie
///   Mastermind), or a Prepare copy's cessation naming its cast identity.
/// - An unrelated creature from hand contributes no cast or return.
///
/// An open answer can remove a spell already below the waiting trigger.
/// Only its checked departure counts. Every answer still has to close by
/// the return. Requiring an open answer here keeps the inner check out of
/// Sprite return inference and prevents another pass through this scan.
fn completed_answers_v1(state: &GameState, copies: &EntryCopiesV1, from: usize, to: usize) -> bool {
    let history = &state.engine.event_history;
    // Answers cast after `from` still on the stack: the spell, its cast
    // identity and its stack generation.
    let mut open: Vec<(ObjectId, StackItemId, u32)> = Vec::new();
    for i in from + 1..to {
        let Some(event) = history.get(i) else {
            return false;
        };
        match permanent_response_row_v1(state, from, to, i, event) {
            Some(true) => continue,
            Some(false) => {}
            None => return false,
        }
        match event {
            row @ (CommittedEvent::PublishedCastIdentityV1 { .. }
            | CommittedEvent::SpellCast { .. }) => {
                if !response_cast_row_v1(state, i, row, &mut open) {
                    return false;
                }
            }
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Stack,
                to: left_for,
                ..
            } => {
                let Some(at) = open.iter().position(|&(spell, ..)| spell == *object) else {
                    if *left_for == Zone::Battlefield
                        || open.is_empty()
                        || lower_departure_v1(state, from, i, *object).is_none()
                    {
                        return false;
                    }
                    continue;
                };
                if (*left_for == Zone::Battlefield
                    && !unrelated_creature_entry_v1(state, copies, i))
                    || zone_and_zcc_before(state, *object, i) != Some((Zone::Stack, open[at].2))
                {
                    return false;
                }
                open.remove(at);
            }
            CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => {
                let Some(at) = open
                    .iter()
                    .position(|&(_, identity, _)| identity == *stack_item_id)
                else {
                    if open.is_empty()
                        || !prepare_copy_cast_v1(state, i, *stack_item_id).is_some_and(|spell| {
                            lower_departure_v1(state, from, i, spell).is_some()
                        })
                    {
                        return false;
                    }
                    continue;
                };
                open.remove(at);
            }
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Hand,
                to: Zone::Battlefield,
                ..
            } if !open.iter().any(|&(spell, ..)| spell == *object)
                && unrelated_creature_entry_v1(state, copies, i) => {}
            event if return_interval_crossed_v1(Some(event)) => return false,
            _ => {}
        }
    }
    open.is_empty()
}

/// The rows that completed counters by Spellstutter Sprites returned from a
/// graveyard account for between the rows `start` and `end` (round 19a of
/// PR #1173, rulings 1922-1931, review of 80d283b77, finding 1): a Sprite
/// returned while a responding Aura's trigger waits, whose counter removed a
/// spell from below. For each move off the stack, not onto the battlefield,
/// in that window:
/// - The counter trigger's target row after `start` naming exactly the
///   departing incarnation of a spell cast before `start`
///   (`lower_counter_target_v1`: exact cast and departure, the trigger's
///   identity, no step boundary), not a cycled Decree of Silence's
///   (`cycled_decree_before_v1`).
/// - The Sprite's checked entry for that counter (`removing_sprite_entry_v1`),
///   from a graveyard: by a responding Necromancy of the target row's
///   controller cast after `start`, the latest entry before the return but
///   unrelated creatures', with only completed answers to its trigger
///   between (`necromancy_returned_sprite_v1`, round 19c of PR #1173,
///   rulings 1938-1947), or by that controller's resolving
///   Shallow Grave, Corpse Dance or Reanimate cast after `start`
///   (`spell_returned_sprite_v1`).
///
/// Returns each such Sprite's entry and Necromancy's entry. A Sprite cast or
/// put from a hand, a Prepare copy's departure and any other counter add
/// nothing. A row accounted for twice, the same return or Aura for two
/// counters, returns nothing, so every crossing stands. No return is
/// inferred and no scan is re-entered (`sprite_returned_under_v1` and
/// `completed_spells_between_v1` are never called), so nothing recurses and
/// the work is bounded by the rows of the window read per departure.
fn inner_sprite_returns_v1(
    state: &GameState,
    copies: &EntryCopiesV1,
    start: usize,
    end: usize,
) -> Vec<usize> {
    let history = &state.engine.event_history;
    let mut rows = Vec::new();
    for i in start + 1..end {
        let Some(CommittedEvent::ZoneChange {
            object,
            from: Zone::Stack,
            to,
            ..
        }) = history.get(i)
        else {
            continue;
        };
        if *to == Zone::Battlefield {
            continue;
        }
        let Some(LowerCounterV1::Sprite(counter)) =
            lower_counter_target_v1(state, start, i, *object)
        else {
            continue;
        };
        let Some((entered, aura_entry)) =
            removing_sprite_entry_v1(state, copies, start, counter, i)
        else {
            continue;
        };
        if !matches!(
            history.get(entered),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Graveyard,
                ..
            })
        ) {
            continue;
        }
        for row in std::iter::once(entered).chain(aura_entry) {
            if rows.contains(&row) {
                return Vec::new();
            }
            rows.push(row);
        }
    }
    rows
}

/// Whether the Spellstutter Sprite `sprite`, entering from the graveyard of
/// `graveyard` (the entry row's `controller_before`) at the row `entered`
/// after the row `start`, was returned under `controller` by the
/// resolution of a return spell that `controller` cast after `start`
/// (round 18b of PR #1173, rulings 1902-1909; `removing_sprite_entry_v1`).
/// Read from that spell's own rows, never through the return inference
/// (`sprite_returned_under_v1`):
/// - The first row after the return that could stand for another return,
///   cast or resolution (`return_interval_crossed_v1`), or a step boundary,
///   is that spell's move off the stack, and its latest published cast
///   before the return is after `start`, resolving under `controller`: its
///   caster or, round 19d of PR #1173 (rulings 1938-1947), the caster of a
///   completed Commandeer aimed at it; round 20c (rulings 2005-2017), as
///   that move records it (`resolved_under_v1`); round 21b (rulings
///   2054-2063), a taken Commandeer under its taker's controller, and one
///   removed with a later spell above it for nothing.
/// - Shallow Grave or Corpse Dance (`graveyard_spell_response_v1`): the
///   checked printing, on the stack at its cast generation at the return,
///   the Sprite a card its caster owns and not a token, and that departure
///   next. It returns from its caster's own graveyard, so `graveyard` is
///   `controller` too.
/// - Reanimate, cast as though it had flash
///   (`targeted_spell_response_v1`): the checked printing, the Sprite in
///   that graveyard incarnation from the cast (round 19d, rulings
///   1938-1947: or from a completed Misdirection's or, round 21a, a
///   Commandeer's new choice) to the
///   return, the spell on the stack at its cast generation, its caster's
///   one loss of the Sprite's mana value, as the writer replaces it, and
///   then that departure, with nothing crossing between. Its unrecorded
///   target can be in either graveyard.
///
/// Neither reads a response or another return, so nothing recurses and the
/// work is bounded by the rows read. Any other spell, an unresolved or
/// answered one, or one cast before `start` refuses.
fn spell_returned_sprite_v1(
    state: &GameState,
    start: usize,
    entered: usize,
    (sprite, graveyard): (ObjectId, PlayerId),
    controller: PlayerId,
) -> bool {
    let Some((Zone::Graveyard, generation)) = zone_and_zcc_before(state, sprite, entered) else {
        return false;
    };
    let Some((cast_at, receipt, left)) = sprite_return_spell_v1(state, entered) else {
        return false;
    };
    // Round 19d (rulings 1938-1947): the player it resolved under, its
    // caster unless a completed Commandeer took it. Round 20c (rulings
    // 2005-2017): as that departure records it (`resolved_under_v1`).
    cast_at > start
        && resolved_under_v1(state, (cast_at, receipt), entered, left) == Some(controller)
        && ((graveyard == controller
            && graveyard_spell_response_v1(state, cast_at, sprite, entered))
            || targeted_spell_response_v1(state, cast_at, (sprite, generation), entered))
}

/// First spell to leave after the Sprite entered and its matching cast.
/// Another entry, cast or step in between rules out this resolution.
fn sprite_return_spell_v1(
    state: &GameState,
    entered: usize,
) -> Option<(usize, &crate::cast_identity_v1::ReceiptV1, usize)> {
    let history = &state.engine.event_history;
    let left = (entered + 1..history.len()).find(|&i| {
        history
            .get(i)
            .is_some_and(|row| is_step_boundary(row) || return_interval_crossed_v1(Some(row)))
    })?;
    let Some(CommittedEvent::ZoneChange {
        object: spell,
        from: Zone::Stack,
        ..
    }) = history.get(left)
    else {
        return None;
    };
    let (cast_at, receipt) = history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .take_while(|(position, _)| *position < entered)
        .filter_map(|(position, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == *spell => {
                Some((position, receipt))
            }
            _ => None,
        })
        .last()?;
    Some((cast_at, receipt, left))
}

/// A control observation can corroborate a landfall. It cannot change the
/// life loss from the Reanimate that delivered a Sprite above the waiting Aura.
/// Require the lower spell's exact counter, a graveyard entry, and the
/// matching return spell leaving before that trigger chose its target.
/// An unrelated loss or no record of the return is not a contradiction.
fn conflicting_sprite_loss_v1(state: &GameState, after: usize, end: usize) -> bool {
    let history = &state.engine.event_history;
    for at in after + 1..end {
        let Some(CommittedEvent::ZoneChange {
            object,
            from: Zone::Stack,
            ..
        }) = history.get(at)
        else {
            continue;
        };
        let Some(LowerCounterV1::Sprite(counter)) =
            lower_counter_target_v1(state, after, at, *object)
        else {
            continue;
        };
        if counter.from != Zone::Graveyard {
            continue;
        }
        let Some((cast_at, _, left)) = sprite_return_spell_v1(state, counter.entered) else {
            continue;
        };
        if cast_at <= after || left >= counter.targeted {
            continue;
        }
        let Some((Zone::Graveyard, generation)) =
            zone_and_zcc_before(state, counter.sprite, counter.entered)
        else {
            continue;
        };
        let card = (counter.sprite, generation);
        if matches!(
            targeted_spell_evidence_v1(state, cast_at, card, counter.entered),
            Some(ReturnEvidenceV1::ConflictingLoss(player)) if player == counter.controller
        ) {
            return true;
        }
    }
    false
}

/// Cycling Decree of Silence discards the card as a cost and queues
/// its owner's optional counter. The target row has no source field.
/// Require the actual printing leaving that owner's hand, a target
/// chosen before another cast or resolution and the exact lower spell.
/// The discard list is cleared each turn, so use the permanent history.
fn cycled_decree_before_v1(
    state: &GameState,
    after: usize,
    targeted: usize,
    controller: PlayerId,
) -> bool {
    let history = &state.engine.event_history;
    for i in (after + 1..targeted).rev() {
        let Some(event) = history.get(i) else {
            return false;
        };
        if return_interval_crossed_v1(Some(event))
            || is_step_boundary(event)
            || matches!(event, CommittedEvent::PrepareCopyCeasedV1 { .. })
        {
            return false;
        }
        if let CommittedEvent::ZoneChange {
            object,
            from: Zone::Hand,
            to: Zone::Graveyard | Zone::Exile,
            controller_before,
        } = event
        {
            return *controller_before == controller
                && state
                    .objects
                    .try_get(*object)
                    .is_some_and(|card| !card.v4.is_token && card.owner == controller)
                && physical_printing_v1(state, *object).is_some_and(|printing| {
                    Some(printing) == card_id_by_name("Decree of Silence")
                });
        }
    }
    false
}

fn completed_counter_responses_v1(
    state: &GameState,
    copies: &EntryCopiesV1,
    targeted: usize,
    at: usize,
    sprite: Option<ObjectId>,
) -> Option<()> {
    let history = &state.engine.event_history;
    // Round 16a (rulings 1770-1779): a spell from below the trigger leaving
    // the stack at `i` before it resolves. It cannot have resolved, so it was
    // removed (`removed_from_below_v1`): its latest published cast lies
    // before the target row and `i` is that incarnation's departure. With a
    // response still open that is enough; the response must still finish.
    // With none open it needs its own counter aimed at exactly that
    // incarnation after the target row: a cycled Decree of Silence's
    // trigger or, round 17a (rulings 1829-1838), a Spellstutter Sprite's,
    // cast or put from a hand, or, round 18a (rulings 1894-1901), returned
    // by a responding Necromancy (round 19c, rulings 1938-1947: after any
    // completed answers to its trigger) or, round 18b (rulings 1902-1909),
    // by its controller's resolving return spell. Every response to that
    // counter is cast after the target row too, so this scan has already
    // seen them finish; no proof or scan is re-entered. Round 38 of PR #1173
    // (rulings 3594-3620): with none open, or a spell copy created after the
    // target row, above the waiting counter, that removed exactly that
    // incarnation and ceased before the counter's own departure at `at`
    // (`copy_removed_v1`), not merely before a later return, its exact cast
    // and departure still read (`lower_departure_v1`). This window only:
    // the responding Aura's (`completed_spells_between_v1`) is unchanged.
    let removed_below = |i: usize, spell: ObjectId, responding: bool| {
        removed_from_below_v1(state, copies, targeted, i, spell, responding)
            || (!responding
                && lower_departure_v1(state, targeted, i, spell).is_some()
                && copy_removed_v1(state, targeted, (i, at), spell))
    };
    // Every outstanding response has its own cast identity and generation.
    let mut responses = Vec::new();
    for i in targeted + 1..at {
        let event = history.get(i)?;
        if permanent_response_row_v1(state, targeted, at, i, event)? {
            continue;
        }
        match event {
            row @ (CommittedEvent::PublishedCastIdentityV1 { .. }
            | CommittedEvent::SpellCast { .. }) => {
                if !response_cast_row_v1(state, i, row, &mut responses) {
                    return None;
                }
            }
            // A response leaves the stack at its own cast generation. Round
            // 16a: or a spell from below, removed, never onto the battlefield.
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Stack,
                to: left_for,
                ..
            } => {
                let Some(index) = responses
                    .iter()
                    .position(|(response, ..)| response == object)
                else {
                    if *left_for == Zone::Battlefield
                        || !removed_below(i, *object, !responses.is_empty())
                    {
                        return None;
                    }
                    continue;
                };
                if zone_and_zcc_before(state, *object, i) != Some((Zone::Stack, responses[index].2))
                {
                    return None;
                }
                responses.remove(index);
            }
            CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => {
                let Some(index) = responses
                    .iter()
                    .position(|(_, identity, _)| identity == stack_item_id)
                else {
                    // Round 16a: a Prepare copy from below, by its own cast
                    // identity.
                    let responding = !responses.is_empty();
                    if !prepare_copy_cast_v1(state, i, *stack_item_id)
                        .is_some_and(|copy| removed_below(i, copy, responding))
                    {
                        return None;
                    }
                    continue;
                };
                responses.remove(index);
            }
            // A copy can remain above this trigger without having removed
            // a spell yet. Check it even when no departure needed it as proof.
            CommittedEvent::SpellCopyCreatedV1 { .. }
                if spell_copy_outstanding_v1(state, i, at) =>
            {
                return None;
            }
            // A permanent leaving the battlefield, the Sprite included, shows
            // nothing by itself: the count on resolution is of Faeries the
            // rows do not record. A target row naming the Sprite names the
            // incarnation it then had.
            CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                ..
            } if Some(*target) == sprite => {
                if zone_and_zcc_before(state, *target, i)
                    .is_none_or(|(_, generation)| generation != *target_zone_change_count)
                {
                    return None;
                }
            }
            _ => {}
        }
    }
    if !responses.is_empty() {
        return None;
    }
    Some(())
}

/// The row where the Spellstutter Sprite whose trigger targets at the row
/// `targeted` entered, after the row `after` (round 14a of PR #1173,
/// rulings 1630-1639): the latest row between them that could stand for
/// another return, cast or resolution (`return_interval_crossed_v1`), if it
/// is an entry onto the battlefield. A move off the battlefield is no such
/// row, so the Sprite may leave before its trigger targets (Engineered
/// Plague, Flash's sacrifice).
///
/// A spell can put a Sprite onto the battlefield before leaving the stack
/// itself. Look past that spell's departure only at its published stack
/// generation. Flash puts one creature in. Show and Tell moves one card
/// at most from each player's hand in active-player order. Its first entrant
/// can supply the trigger even when the other player's card entered last.
fn sprite_entry_row_v1(
    state: &GameState,
    after: usize,
    targeted: usize,
    spell: ObjectId,
    targeting_controller: PlayerId,
) -> Option<usize> {
    let history = &state.engine.event_history;
    // The engine assigns a graveyard card to its owner before the move.
    // The return effect determines who controls it after the move.
    let checked_entry = |i: usize| match history.get(i)? {
        CommittedEvent::ZoneChange {
            object,
            from: Zone::Graveyard,
            controller_before,
            ..
        } => (state.objects.try_get(*object)?.owner == *controller_before).then_some(i),
        _ => Some(i),
    };
    let mut crossed = (after + 1..targeted)
        .rev()
        .filter(|&i| return_interval_crossed_v1(history.get(i)));
    let latest = crossed.next()?;
    let resolving = match history.get(latest)? {
        CommittedEvent::ZoneChange {
            to: Zone::Battlefield,
            ..
        } => return checked_entry(latest),
        CommittedEvent::ZoneChange {
            object,
            from: Zone::Stack,
            ..
        } if *object != spell => *object,
        _ => return None,
    };
    let entered = crossed.next()?;
    let uncast = matches!(
        history.get(entered),
        Some(CommittedEvent::ZoneChange {
            from,
            to: Zone::Battlefield,
            ..
        }) if *from != Zone::Stack
    );
    let (cast_at, receipt) = history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .take_while(|(position, _)| *position < entered)
        .filter_map(|(position, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == resolving => {
                Some((position, receipt))
            }
            _ => None,
        })
        .last()?;
    let on_stack = |at| {
        zone_and_zcc_before(state, resolving, at)
            == Some((Zone::Stack, receipt.stack_zone_change_count))
    };
    if !uncast || cast_at <= after || !on_stack(entered) || !on_stack(latest) {
        return None;
    }
    let Some(CommittedEvent::ZoneChange {
        from: Zone::Hand,
        controller_before,
        ..
    }) = history.get(entered)
    else {
        return checked_entry(entered);
    };
    if *controller_before == targeting_controller {
        return Some(entered);
    }

    // Two opposing hand entries are evidence for the earlier one only
    // within that same Show and Tell. The caller binds the Sprite itself.
    let owner = state.objects.try_get(resolving)?.owner;
    let printing =
        crate::cast_identity_v1::checked_printing(state, cast_at, receipt, owner).ok()??;
    if !matches!(registered_route(printing), Some(Route::ShowAndTell)) {
        return None;
    }
    let first = crossed.next()?;
    (first > cast_at
        && on_stack(first)
        && matches!(history.get(first),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Hand, to: Zone::Battlefield, controller_before, ..
            }) if *controller_before == targeting_controller
        ))
    .then_some(first)
}

/// A resolved counter trigger owns its one target marker and may also
/// commit a crime when aimed at the opponent's spell. The crime is
/// logged after targeting and before the counter, under the same player.
/// No other use can share this identity, including a later activation
/// whose only trace is its own target marker. B21 preserves row order.
fn counter_trigger_identity_v1(
    state: &GameState,
    ability: StackItemId,
    targeted: usize,
    controller: PlayerId,
    countered: usize,
) -> bool {
    if !stack_item_in_bounds(state, ability, None) {
        return false;
    }
    let mut crime = false;
    for (i, event) in state.engine.event_history.iter().enumerate() {
        if i == targeted {
            continue;
        }
        match event {
            CommittedEvent::CrimeCommitted {
                player,
                targeting_stack_item,
            } if *targeting_stack_item == ability => {
                if crime || *player != controller || i <= targeted || i >= countered {
                    return false;
                }
                crime = true;
            }
            _ if event_uses_stack_item(event, ability, false) => return false,
            _ => {}
        }
    }
    true
}

/// The player that a return from a graveyard put the Spellstutter Sprite
/// `sprite` onto the battlefield under at its entry row `entered`, after
/// the row `after`, where its own independent evidence names one (round
/// 14j of PR #1173, rulings 1659-1668). The entry row's `controller_before`
/// is the graveyard's controller, which need not be the entering player:
/// - Necromancy: the latest entry onto the battlefield from `after` to the
///   entry, past any creature spell's own checked entry of a card that
///   makes no return (`unrelated_creature_entry_v1`, round 15j, rulings
///   1725-1732), is the Aura's own entry from the stack, and every row
///   between them that could stand for another return, cast or resolution
///   (`return_interval_crossed_v1`) belongs to a spell cast after that entry
///   that completed before the return (`completed_spells_between_v1`, round
///   15a of PR #1173, rulings 1689-1696: a response to the Aura's trigger;
///   round 15j: such a creature's entry completes it; round 15l, rulings
///   1750-1761: or is a spell from below removed there,
///   `removed_from_below_v1`, which never reads this proof). A later Aura's
///   entry is never passed, so an earlier Aura is never read past it.
///   Round 19a (rulings 1922-1931): except the rows that completed counters
///   by Sprites returned from a graveyard account for
///   (`inner_sprite_returns_v1`), each such Sprite's entry and its
///   responding Necromancy's, exempt both here and in
///   `completed_spells_between_v1` and never this Aura's: that Necromancy's
///   cast must still open and its entry close there, after this Aura's
///   entry, and each row is spent once.
///   The Aura's checked published cast is after `after`
///   (`necromancy_response_v1`), with no step boundary from it to the entry,
///   and that Aura can explain this return
///   (`necromancy_can_explain_v1`: on the battlefield at the return, the
///   card in that graveyard incarnation at its entry, and its retained pair
///   naming exactly the Sprite's entering incarnation, or, its pair gone
///   with it, a later departure). Its caster, the trigger's controller.
/// - Reanimate: the printing's mana value is positive, so the resolution
///   shows its identifying life loss (`reanimate_controller_v1`,
///   `spell_resolved_return_v1`) and never reads the responses
///   (`completed_responses_v1`, which a zero value would recurse into).
///   Its caster.
///
/// None otherwise, and the entry row's controller stands. No controller is
/// inferred from other returns (`entry_trigger_return_controllers_v1`).
fn sprite_returned_under_v1(
    state: &GameState,
    after: usize,
    entered: usize,
    sprite: ObjectId,
    copies: &EntryCopiesV1,
) -> Option<PlayerId> {
    let history = &state.engine.event_history;
    let (Zone::Graveyard, generation) = zone_and_zcc_before(state, sprite, entered)? else {
        return None;
    };
    let card = (sprite, generation);
    // Round 19a (rulings 1922-1931): the entries that completed counters by
    // Sprites returned from a graveyard account for, never this Aura's.
    let inner = inner_sprite_returns_v1(state, copies, after, entered);
    // Look through completed responses and unrelated creatures, whether
    // cast or put straight onto the battlefield from hand.
    let aura = (after + 1..entered)
        .rev()
        .find(|&i| {
            !inner.contains(&i)
                && matches!(
                    history.get(i),
                    Some(CommittedEvent::ZoneChange {
                        to: Zone::Battlefield,
                        ..
                    })
                )
                && !unrelated_creature_entry_v1(state, copies, i)
        })
        .and_then(|i| match history.get(i) {
            Some(CommittedEvent::ZoneChange {
                object,
                from: Zone::Stack,
                to: Zone::Battlefield,
                ..
            }) => Some((*object, i)),
            _ => None,
        })
        .filter(|&(_, aura_entry)| completed_spells_between_v1(state, copies, aura_entry, entered));
    if let Some((aura, aura_entry)) = aura {
        let explained = |&(cast_at, _): &(usize, PlayerId)| {
            cast_at > after
                && !history[aura_entry..entered].iter().any(is_step_boundary)
                && necromancy_response_v1(state, cast_at, aura_entry).is_some_and(|link| {
                    necromancy_can_explain_v1(state, link, aura_entry, card, entered)
                })
        };
        let cast = history
            .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
            .take_while(|(position, _)| *position < aura_entry)
            .filter_map(|(position, event)| match event {
                CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == aura => {
                    Some((position, receipt.controller))
                }
                _ => None,
            })
            .last()
            .filter(explained);
        if let Some((_, caster)) = cast {
            return Some(caster);
        }
    }
    let printing = CARD_DEFS.get(usize::from(physical_printing_v1(state, sprite)?))?;
    if printing.mana_value == 0 {
        return None;
    }
    reanimate_controller_v1(state, card, entered, copies)
}

/// Whether every row after the entry `from` onto the battlefield and before
/// the return at `to` that could stand for another return, cast or
/// resolution (`return_interval_crossed_v1`) belongs to a spell cast after
/// `from` that completed before `to` (round 15a of PR #1173, rulings
/// 1689-1696): a response to the entering Aura's trigger, which resolves
/// first. Each is read by its own cast identity and stack generation, never
/// by proximity, identity number or a live name:
/// - One checked publication followed immediately by its SpellCast marker.
///   Retargets keep the original cast and identity.
/// - Its departure before `to`: its move off the stack, not onto the
///   battlefield, at its cast's stack generation, or a Prepare copy's
///   cessation naming its cast identity (`PrepareCopyCeasedV1`). Round 15j
///   (rulings 1725-1732): or a creature spell's own checked entry, onto the
///   battlefield under its cast's controller at that generation, of a card
///   that makes no return (`unrelated_creature_entry_v1`).
///
/// A spell cast before `from` leaving the stack is not read as a response.
/// Round 15l (rulings 1750-1761): from below the waiting trigger it cannot
/// have resolved, so it departs only as removed, never onto the
/// battlefield (`removed_from_below_v1`): by its exact cast and departure
/// while a response is open, or with none open by a cycled Decree of
/// Silence's counter or, round 16j (rulings 1780-1787), a cast Spellstutter
/// Sprite's, or, round 17a (rulings 1829-1838), one put from a hand.
///
/// An unrelated creature from hand (for example, Aether Vial) contributes
/// no cast or return. Round 17a: Goblin Welder too, whose only return is
/// its own activated ability (`unrelated_creature_entry_v1`). Round 19a
/// (rulings 1922-1931): a Sprite's return from a graveyard and its
/// responding Necromancy's entry that a completed counter of a spell from
/// below accounts for (`inner_sprite_returns_v1`, computed for this window):
/// the Sprite's entry crosses nothing, and that Necromancy, cast here,
/// closes by its entry at its cast's stack generation. Other crossings,
/// including a possible return by Karmic Guide or another Aura, a published
/// activation, and unfinished responses still refuse.
fn completed_spells_between_v1(
    state: &GameState,
    copies: &EntryCopiesV1,
    from: usize,
    to: usize,
) -> bool {
    let history = &state.engine.event_history;
    // Round 19a (rulings 1922-1931): the entries that completed counters by
    // Sprites returned from a graveyard account for.
    let inner = inner_sprite_returns_v1(state, copies, from, to);
    // Spells cast after `from` still on the stack: the spell, its cast
    // identity and its stack generation.
    let mut open: Vec<(ObjectId, StackItemId, u32)> = Vec::new();
    for i in from + 1..to {
        let Some(event) = history.get(i) else {
            return false;
        };
        match permanent_response_row_v1(state, from, to, i, event) {
            Some(true) => continue,
            Some(false) => {}
            None => return false,
        }
        match event {
            row @ (CommittedEvent::PublishedCastIdentityV1 { .. }
            | CommittedEvent::SpellCast { .. }) => {
                if !response_cast_row_v1(state, i, row, &mut open) {
                    return false;
                }
            }
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Stack,
                to: left_for,
                ..
            } => {
                let Some(at) = open.iter().position(|&(spell, ..)| spell == *object) else {
                    // Round 15l: a spell from below, removed while the
                    // trigger waits.
                    if *left_for == Zone::Battlefield
                        || !removed_from_below_v1(state, copies, from, i, *object, !open.is_empty())
                    {
                        return false;
                    }
                    continue;
                };
                // Round 19a: or the entry of a responding Necromancy whose
                // Sprite's completed counter accounts for it.
                if (*left_for == Zone::Battlefield
                    && !inner.contains(&i)
                    && !unrelated_creature_entry_v1(state, copies, i))
                    || zone_and_zcc_before(state, *object, i) != Some((Zone::Stack, open[at].2))
                {
                    return false;
                }
                open.remove(at);
            }
            CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => {
                let Some(at) = open
                    .iter()
                    .position(|&(_, identity, _)| identity == *stack_item_id)
                else {
                    // Round 15l: a Prepare copy from below, by its own cast
                    // identity.
                    let responding = !open.is_empty();
                    if !prepare_copy_cast_v1(state, i, *stack_item_id).is_some_and(|copy| {
                        removed_from_below_v1(state, copies, from, i, copy, responding)
                    }) {
                        return false;
                    }
                    continue;
                };
                open.remove(at);
            }
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Hand,
                to: Zone::Battlefield,
                ..
            } if !open.iter().any(|&(spell, ..)| spell == *object)
                && unrelated_creature_entry_v1(state, copies, i) => {}
            // Round 19a: a Sprite's return that its completed counter
            // accounts for.
            event if return_interval_crossed_v1(Some(event)) && !inner.contains(&i) => {
                return false
            }
            _ => {}
        }
    }
    open.is_empty()
}

/// A creature that cannot explain the return. A cast has an exact
/// printing, controller and stack generation. An entry straight from hand
/// has no cast to consume. Check its owner and incarnation without guessing
/// which ability put it there. Check both routes for competing returners,
/// including the actual definition of a creature that copied on entry.
///
/// Round 17a of PR #1173 (rulings 1829-1838): a creature whose only
/// registered return is its own activated ability (Goblin Welder) returns
/// nothing by entering. Activating it publishes the ability
/// (`record_activated_ability`), a row every caller's scan reads as a
/// crossing. Any other registered route is a possible competing return.
fn unrelated_creature_entry_v1(state: &GameState, copies: &EntryCopiesV1, at: usize) -> bool {
    let history = &state.engine.event_history;
    let Some(event) = history.get(at) else {
        return false;
    };
    let CommittedEvent::ZoneChange {
        object,
        from,
        to: Zone::Battlefield,
        controller_before,
    } = event
    else {
        return false;
    };
    let Some(card) = state.objects.try_get(*object) else {
        return false;
    };
    if *from == Zone::Stack && card.spell_copy_origin.is_some() {
        return permanent_response_entry_v1(state, at).is_some();
    }
    let owner = card.owner;
    let printing = match from {
        Zone::Stack => {
            let Some((cast_at, receipt)) = history
                .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
                .take_while(|(position, _)| *position < at)
                .filter_map(|(position, cast)| match cast {
                    CommittedEvent::PublishedCastIdentityV1 { receipt }
                        if receipt.spell == *object =>
                    {
                        Some((position, receipt))
                    }
                    _ => None,
                })
                .last()
            else {
                return false;
            };
            let Ok(Some(printing)) =
                crate::cast_identity_v1::checked_printing(state, cast_at, receipt, owner)
            else {
                return false;
            };
            if receipt.controller != *controller_before
                || later_spell_outstanding_v1(state, cast_at, at)
                || zone_and_zcc_before(state, *object, at)
                    != Some((Zone::Stack, receipt.stack_zone_change_count))
            {
                return false;
            }
            printing
        }
        Zone::Hand => {
            let Some((Zone::Hand, before)) = zone_and_zcc_before(state, *object, at) else {
                return false;
            };
            if *controller_before != owner
                || card.v4.is_token
                || before.checked_add(1).map(|n| (Zone::Battlefield, n))
                    != zone_and_zcc_at(state, *object, at)
            {
                return false;
            }
            let Some(printing) = physical_printing_v1(state, *object) else {
                return false;
            };
            printing
        }
        _ => return false,
    };
    CARD_DEFS
        .get(usize::from(printing))
        .is_some_and(|definition| definition.has_type(crate::card_def::CardType::Creature))
        && !unpublished_entry_return_v1(printing)
        && registered_route(printing).is_none_or(|route| {
            matches!(
                route,
                Route::ResolvingAbility {
                    kind: StackItemKind::ActivatedAbility,
                    ..
                }
            )
        })
        && copies.entered_as(state, *object, at, None).is_some()
        && response_entry_v1(state, copies, event, at).is_none()
}

/// Possible competing controllers, kept separate because only
/// Necromancy needs a surviving Aura to make a return.
struct ResponseReturnsV1 {
    guide: Option<PlayerId>,
    necromancies: Vec<PlayerId>,
}

enum ResponseEntryV1 {
    Guide(PlayerId),
    Tidebinder,
}

/// Use the definition at entry, even for a copy or a creature sacrificed
/// to Flash. Neither of these triggers publishes its target. A Guide
/// can return a card from its controller's graveyard. The caller accounts
/// for a Guide returned by another player's Aura. A Tidebinder can
/// counter one ability already on the stack when it enters.
fn response_entry_v1(
    state: &GameState,
    copies: &EntryCopiesV1,
    event: &CommittedEvent,
    at: usize,
) -> Option<ResponseEntryV1> {
    let (object, created, controller) = match event {
        CommittedEvent::ZoneChange {
            object,
            to: Zone::Battlefield,
            controller_before,
            ..
        } => (*object, None, *controller_before),
        CommittedEvent::CreateToken {
            object,
            token_def,
            controller,
            ..
        } => (*object, Some(*token_def), *controller),
        _ => return None,
    };
    let (definition, _) = copies.entered_as(state, object, at, created)?;
    match CARD_DEFS.get(usize::from(definition))?.name {
        crate::eternal_premodern_p2c_v1::KARMIC_GUIDE => Some(ResponseEntryV1::Guide(controller)),
        "Tishana's Tidebinder" => Some(ResponseEntryV1::Tidebinder),
        _ => None,
    }
}

/// One Guide can return one creature card from its controller's
/// graveyard. The same graveyard incarnation must have been there
/// when this Guide entered. Its trigger survives the Guide leaving.
fn take_guide_return_v1(
    state: &GameState,
    guides: &mut Vec<(PlayerId, usize)>,
    (card, generation): (ObjectId, u32),
) -> bool {
    if guides.is_empty() || !creature_card_v1(state, card) {
        return false;
    }
    let Some(live) = state.objects.try_get(card) else {
        return false;
    };
    let Some(at) = guides.iter().position(|&(player, at)| {
        player == live.owner
            && zone_and_zcc_at(state, card, at) == Some((Zone::Graveyard, generation))
    }) else {
        return false;
    };
    guides.remove(at);
    true
}
/// Check the responses between a waiting return and the entry of `card`.
/// `published` is the Animate Dead trigger's publication or Reanimate's
/// finalized cast. All responses above it must finish before the entry
/// (rulings 1242-1254 and 1255-1268). Return the other controllers still
/// possible at the entry (rulings 1353-1367), or None on a contradiction.
/// - No step boundary (`is_step_boundary`): a trigger cannot wait across
///   one, as the live check of `validate_retained_abilities` requires.
/// - Each spell cast after the publication (its published identity or its
///   bare `SpellCast`) leaves the stack before the entry: none is still
///   outstanding above the trigger. A Prepare copy leaves by its own cast
///   identity (`PrepareCopyCeasedV1`), with no move of its card.
/// - A lower departure needs the same evidence as above Necromancy:
///   the aim of the top open response (cast or copy), a demonstrated
///   retarget that can trigger a counter, or a separate counter trigger.
///   Read a Prepare departure this way when its cast is known.
/// - A copy-producer publication after it is a response ability above the
///   trigger. One whose registered route returns a card from a graveyard
///   must be targeted and never name `card`: an untargeted graveyard return
///   (another Animate Dead trigger) or one naming `card` could be the return
///   at the entry. Only its return slot (`graveyard_target_slot_v1`), a
///   card in a graveyard at that generation when published, explains one
///   later return of that incarnation (rulings 1269-1280).
/// - A spell cast after it whose printing's own entry trigger returns a
///   graveyard card with no publication (`unpublished_entry_return_v1`,
///   Necromancy) and that entered the battlefield from the stack explains
///   one later return, while that incarnation is still on the battlefield,
///   of a card in a graveyard at the same generation since that entry.
/// - A Karmic Guide entry can account for one otherwise unexplained
///   return of a creature card from its controller's graveyard. Its
///   trigger can survive its departure. A Guide that could still have
///   returned this card leaves its owner possible, without proving that
///   the trigger resolved or even fired through a suppression effect.
/// - Any other return from a graveyard lies within an outstanding spell's
///   resolution; otherwise it could be this trigger's own return, so one
///   Aura never explains two.
/// - A returning permanent that explained no return leaves its trigger
///   unaccounted for (rulings 1281-1293; `necromancy_resolve_enters` does
///   nothing when its source has left or its target is no longer legal).
///   Its incarnation gone from the battlefield before the entry cannot make
///   this return, and one of `controller`'s, the trigger's own controller,
///   contradicts nothing even if its unrecorded target was `card`.
///   Otherwise it needs its own explanation, each used once: a creature
///   card in a graveyard at the same generation since its entry that left
///   that graveyard, not for the battlefield, before the entry (its lost
///   target), or an opportunity to counter its trigger. Either Tidebinder
///   entered after it or a counter spell (Stifle or Consign to Memory)
///   was cast after it and resolved before the return (rulings 1340-1351).
///   A spell resolves only from the top of the stack, so
///   one that left while a spell cast after it was still there was removed
///   (countered), not resolved, and counters nothing (rulings 1353-1367).
///   Otherwise its unrecorded target could be `card`, under another
///   controller, which refuses: its trigger then made the return, not
///   Animate Dead's (`entry_trigger_return_controllers_v1` reads that return
///   on its own, rulings 1369-1381). Even when explained, its target stays
///   unrecorded and could still be `card`, so its controller stays possible
///   for the entry beside `controller`; neither displaces the other.
///
/// A move onto the battlefield from another zone needs no explanation,
/// but may itself supply a trigger. Abilities write no resolution rows, so an
/// ability response is taken as completed when the trigger resolves.
fn completed_responses_v1(
    state: &GameState,
    published: usize,
    card: ObjectId,
    controller: PlayerId,
    entry: usize,
    copies: &EntryCopiesV1,
) -> Option<ResponseReturnsV1> {
    let history = &state.engine.event_history;
    let mut guides: Vec<(PlayerId, usize)> = Vec::new();
    // Spells cast after the publication still on the stack, each with its
    // cast, whether its printing returns a graveyard card from its own
    // entry, whether it counters a target triggered ability, and its caster.
    let mut open: Vec<(ObjectId, usize, bool, bool, PlayerId)> = Vec::new();
    // One possible counter per completed counter spell or Tidebinder entry.
    let mut countered: Vec<usize> = Vec::new();
    // Such spells that entered from the stack: the permanent, its
    // battlefield generation, its entry and its controller; each explains
    // one return.
    let mut entered: Vec<(ObjectId, u32, usize, PlayerId)> = Vec::new();
    // Return-slot targets of response publications, at their graveyard
    // generation then; each explains one return.
    let mut targeted: Vec<(ObjectId, u32)> = Vec::new();
    // Creature cards that left a graveyard, not for the battlefield: the
    // card, its graveyard generation and the move.
    let mut lost: Vec<(ObjectId, u32, usize)> = Vec::new();
    for i in published + 1..entry {
        let event = history.get(i)?;
        if is_step_boundary(event) {
            return None;
        }
        if permanent_response_row_v1(state, published, entry, i, event)? {
            continue;
        }
        let mut returned_under = None;
        match event {
            // A later copy must finish even if a different copy removed
            // the lower spell. Permanent copies were checked above.
            CommittedEvent::SpellCopyCreatedV1 { .. }
                if spell_copy_outstanding_v1(state, i, entry) =>
            {
                return None;
            }
            CommittedEvent::PublishedCastIdentityV1 { receipt } => {
                if !open.iter().any(|&(spell, ..)| spell == receipt.spell) {
                    let printing = state.objects.try_get(receipt.spell).and_then(|live| {
                        crate::cast_identity_v1::checked_printing(state, i, receipt, live.owner)
                            .ok()
                            .flatten()
                    });
                    open.push((
                        receipt.spell,
                        i,
                        printing.is_some_and(unpublished_entry_return_v1),
                        printing.is_some_and(ability_counter_v1),
                        receipt.controller,
                    ));
                }
            }
            CommittedEvent::SpellCast {
                spell,
                controller: caster,
            } => {
                if !open.iter().any(|(open_spell, ..)| open_spell == spell) {
                    open.push((*spell, i, false, false, *caster));
                }
            }
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Stack,
                to,
                ..
            } => {
                if let Some(at) = open.iter().position(|(spell, ..)| spell == object) {
                    let (_, cast_at, returns, counters, caster) = open.remove(at);
                    // A spell resolves only from the top of the stack: one
                    // leaving while a spell cast after it is still there was
                    // removed, not resolved, and counters nothing.
                    let resolved = !open.iter().any(|&(_, later, ..)| later > cast_at);
                    if counters && resolved {
                        countered.push(cast_at);
                    }
                    if returns && *to == Zone::Battlefield {
                        let Some((Zone::Battlefield, generation)) =
                            zone_and_zcc_at(state, *object, i)
                        else {
                            return None;
                        };
                        entered.push((*object, generation, i, caster));
                    }
                } else if matches!(to, Zone::Battlefield | Zone::Stack)
                    || (open_leaves_unexplained_v1(
                        state,
                        open.last().map(|cast| cast.1),
                        published,
                        (i, entry),
                        *object,
                    ) && !countered_below_v1(state, published, i, *object, copies))
                {
                    return None;
                }
            }
            // A Prepare copy, cast from exile, leaves the stack by its own
            // cast identity with no move of its card, never entering.
            CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => {
                let copy = prepare_copy_cast_v1(state, i, *stack_item_id);
                if let Some(at) =
                    copy.and_then(|copy| open.iter().position(|(spell, ..)| *spell == copy))
                {
                    let (_, cast_at, _, counters, _) = open.remove(at);
                    let resolved = !open.iter().any(|&(_, later, ..)| later > cast_at);
                    if counters && resolved {
                        countered.push(cast_at);
                    }
                } else if copy.map_or(open.is_empty(), |copy| {
                    open_leaves_unexplained_v1(
                        state,
                        open.last().map(|cast| cast.1),
                        published,
                        (i, entry),
                        copy,
                    )
                }) && !copy
                    .is_some_and(|copy| countered_below_v1(state, published, i, copy, copies))
                {
                    return None;
                }
            }
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Graveyard,
                to: Zone::Battlefield,
                ..
            } => {
                let generation = match zone_and_zcc_before(state, *object, i) {
                    Some((Zone::Graveyard, generation)) => Some(generation),
                    _ => None,
                };
                let by_slot = generation.and_then(|generation| {
                    targeted
                        .iter()
                        .position(|&target| target == (*object, generation))
                });
                let by_entry = generation.and_then(|generation| {
                    entered
                        .iter()
                        .position(|&(permanent, since, entered_at, _)| {
                            zone_and_zcc_before(state, permanent, i)
                                == Some((Zone::Battlefield, since))
                                && zone_and_zcc_at(state, *object, entered_at)
                                    == Some((Zone::Graveyard, generation))
                        })
                });
                if let Some(at) = by_slot {
                    targeted.remove(at);
                } else if let Some(at) = by_entry {
                    returned_under = Some(entered.remove(at).3);
                } else if open.is_empty()
                    && !take_guide_return_v1(state, &mut guides, (*object, generation?))
                {
                    return None;
                }
            }
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Graveyard,
                ..
            } => {
                let generation = match zone_and_zcc_before(state, *object, i) {
                    Some((Zone::Graveyard, generation)) => Some(generation),
                    _ => None,
                };
                if let Some(generation) = generation.filter(|_| creature_card_v1(state, *object)) {
                    lost.push((*object, generation, i));
                }
            }
            CommittedEvent::CopyProducerAbilityPublishedV1 { publication } => {
                if let Some(Route::ResolvingAbility {
                    from: Zone::Graveyard,
                    targeted: by_target,
                    ..
                }) = registered_route(publication.source.card_def)
                {
                    let slot = if by_target {
                        graveyard_target_slot_v1(publication.source.card_def)
                            .and_then(|slot| publication.targets.get(slot))
                    } else {
                        None
                    };
                    let Some(Target::Object(returned)) = slot else {
                        return None;
                    };
                    if publication.targets.contains(&Target::Object(card)) {
                        return None;
                    }
                    if let Some((Zone::Graveyard, generation)) =
                        zone_and_zcc_at(state, *returned, i)
                    {
                        targeted.push((*returned, generation));
                    }
                }
            }
            _ => {}
        }
        match response_entry_v1(state, copies, event, i) {
            Some(ResponseEntryV1::Guide(player)) => {
                guides.push((returned_under.unwrap_or(player), i))
            }
            Some(ResponseEntryV1::Tidebinder) => countered.push(i),
            None => {}
        }
    }
    if !open.is_empty() {
        return None;
    }
    // A source gone before the entry cannot make this return, and one of
    // the trigger's own controller contradicts nothing; the rest each need
    // an explanation of their own, and their controllers stay possible.
    let mut possible = Vec::new();
    for (permanent, since, entered_at, returner) in entered {
        if zone_and_zcc_before(state, permanent, entry) != Some((Zone::Battlefield, since))
            || returner == controller
        {
            continue;
        }
        // A possible lost target must have left its graveyard after this
        // permanent entered. A possible counter also has to come later.
        if let Some(at) = lost.iter().position(|&(object, generation, left_at)| {
            left_at > entered_at
                && zone_and_zcc_at(state, object, entered_at) == Some((Zone::Graveyard, generation))
        }) {
            lost.remove(at);
        } else if let Some(at) = countered
            .iter()
            .position(|&opportunity| opportunity > entered_at)
        {
            countered.remove(at);
        } else {
            return None;
        }
        if !possible.contains(&returner) {
            possible.push(returner);
        }
    }
    // The caller already established that this card has remained in
    // its graveyard incarnation since before every response.
    let guide = guides.into_iter().map(|(player, _)| player).find(|player| {
        *player != controller
            && state
                .objects
                .try_get(card)
                .is_some_and(|live| live.owner == *player)
            && creature_card_v1(state, card)
    });
    Some(ResponseReturnsV1 {
        guide,
        necromancies: possible,
    })
}

/// Whether `printing` is a spell that counters a target triggered ability
/// (rulings 1340-1351): Stifle and Consign to Memory
/// (`eternal_legacy_e5b_v1` `counter_target_ability`,
/// `counter_triggered_ability_or_colorless_spell`). Its target, a stack
/// item, writes no row and a countered ability writes none either, so a
/// cast of one shows only that some waiting trigger may have been
/// countered, never which.
fn ability_counter_v1(printing: u16) -> bool {
    cfg!(feature = "eternal-fixtures")
        && CARD_DEFS
            .get(usize::from(printing))
            .is_some_and(|definition| matches!(definition.name, "Stifle" | "Consign to Memory"))
}

/// Whether `object`'s physical printing is a creature card (rulings
/// 1281-1293): a possible target of Necromancy's entry trigger in a
/// graveyard.
fn creature_card_v1(state: &GameState, object: ObjectId) -> bool {
    physical_printing_v1(state, object)
        .and_then(|printing| CARD_DEFS.get(usize::from(printing)))
        .is_some_and(|definition| definition.has_type(crate::card_def::CardType::Creature))
}

/// The target slot whose card a registered targeted graveyard-return
/// ability returns (rulings 1269-1280): Goblin Welder sacrifices target 0
/// and returns target 1 (`eternal_legacy_e7a_v1` `goblin_welder_effect`);
/// Recurring Nightmare returns target 0
/// (`eternal_cube_c5c_v1::nightmare_return`). None for any other.
fn graveyard_target_slot_v1(card_def: u16) -> Option<usize> {
    match CARD_DEFS.get(usize::from(card_def))?.name {
        "Goblin Welder" => Some(1),
        "Recurring Nightmare" => Some(0),
        _ => None,
    }
}

/// Whether `printing` is a permanent spell whose own entry trigger puts a
/// target creature card from a graveyard onto the battlefield and writes no
/// copy-producer publication (rulings 1269-1280): Necromancy
/// (`eternal_cube_c5c_v1` `necromancy_resolve_enters`), which may be cast as
/// though it had flash, so it can answer a waiting trigger.
fn unpublished_entry_return_v1(printing: u16) -> bool {
    cfg!(feature = "eternal-fixtures")
        && CARD_DEFS
            .get(usize::from(printing))
            .is_some_and(|definition| definition.name == "Necromancy")
}

enum TriggerReturnV1 {
    Bound(PlayerId),
    Possible(Vec<PlayerId>),
    ConflictingLoss,
}

/// The controllers of Necromancy entry triggers (`unpublished_entry_return_v1`)
/// that must have made the return of `object` at its entry row `entry`,
/// with a retained pair taking precedence over any waiting spell
/// or Aura. Without that pair, try the resolving spell and Aura first
/// (`resolving_return_controllers_v1`; rulings 1369-1381). Necromancy's
/// trigger writes no row and its target goes unrecorded, but it puts a
/// creature card from either graveyard onto the battlefield under its own
/// controller (`eternal_cube_c5c_v1` `necromancy_resolve_enters`), which
/// the entry row's `controller_before`, the graveyard's controller, never
/// shows. A Necromancy counts when, in the entry's step, its checked
/// published cast is followed by its own move from the stack onto the
/// battlefield under its caster (the trigger's controller); `object`, a
/// creature card, already lay in that graveyard incarnation then; that
/// Necromancy incarnation is still on the battlefield at the entry (its
/// trigger does nothing otherwise); and its trigger was neither spent nor
/// kept from resolving there (`unspent_entry_trigger_v1`). Each such
/// controller is possible, and together they rule out the graveyard's
/// controller. Keep a contradictory response separate from missing
/// evidence if only the recorded control interval would support the return.
///
/// That record (`eternal_cube_c5c_v1` `necromancies`, rulings 1406-1415)
/// comes first where it still exists. Its pair naming that Necromancy
/// incarnation and `object`'s incarnation from this entry binds the return
/// to that trigger's controller alone, exact evidence that no weaker reading
/// of control may widen. While that Necromancy incarnation is on the
/// battlefield its record never lapses (it goes only with the leave
/// trigger), so any other record (another card's, another generation's, one
/// with no card) or none shows that its trigger did not return `object`.
/// Once it has left, the record can be gone legitimately, and the reading
/// below stands. That pair also rules out a different creature card's
/// return in between as the one that spent the trigger (rulings
/// 1416-1425); every other check on the trigger still applies.
///
/// A possible target of the trigger lost in between (rulings 1383-1393),
/// or a completed ability counter (rulings 1394-1405), never proves the
/// unrecorded trigger spent:
/// - The recorded departures right after the entry show the return
///   (`departed_with_entry_return_v1`): that controller counts as above.
/// - Otherwise, where the permanent entered as a creature,
///   nothing shows whether this trigger or something unrecorded made the
///   return: that controller and the entry row's `controller_before` are
///   both possible, unless another Necromancy counts as above.
/// - Otherwise this Necromancy is no evidence: a return of a permanent that
///   is no creature leaves exactly those departures (Necromancy falls off
///   its host and its leave trigger has the controller sacrifice it,
///   `eternal_cube_c5c_v1` `invalid_necromancy_aura`,
///   `necromancy_resolve_leaves`).
fn entry_trigger_return_controllers_v1(
    state: &GameState,
    object: ObjectId,
    entry: usize,
    copies: &EntryCopiesV1,
) -> Option<TriggerReturnV1> {
    let history = &state.engine.event_history;
    if !matches!(
        history.get(entry),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Graveyard,
            to: Zone::Battlefield,
            ..
        })
    ) || !creature_card_v1(state, object)
    {
        return None;
    }
    let (Zone::Graveyard, generation) = zone_and_zcc_before(state, object, entry)? else {
        return None;
    };
    // Neither a spell nor a trigger waits across a step boundary.
    let start = (0..entry)
        .rev()
        .find(|&i| history.get(i).is_some_and(is_step_boundary))
        .map_or(0, |boundary| boundary + 1);
    // The incarnation `object` entered as, and the engine's records of
    // Necromancy returns, each a pair of exact incarnations.
    let entrant = match zone_and_zcc_at(state, object, entry) {
        Some((Zone::Battlefield, entered_as)) => Some(ObjectLinkV4 {
            object,
            zone_change_count: entered_as,
        }),
        _ => None,
    };
    let records = state
        .eternal_v1
        .as_ref()
        .map_or(&[][..], |eternal| eternal.c5c.necromancies.as_slice());
    // Controllers of a trigger that must have made the return, and of one
    // that may have where nothing attributes the return.
    let mut returned = Vec::new();
    let mut unattributed = Vec::new();
    let mut conflicting_loss = false;
    for cast_at in start..entry {
        let Some(CommittedEvent::PublishedCastIdentityV1 { receipt }) = history.get(cast_at) else {
            continue;
        };
        let printing = state.objects.try_get(receipt.spell).and_then(|live| {
            crate::cast_identity_v1::checked_printing(state, cast_at, receipt, live.owner)
                .ok()
                .flatten()
        });
        if !printing.is_some_and(unpublished_entry_return_v1) {
            continue;
        }
        let Some(entered) = (cast_at + 1..entry).find(|&i| {
            matches!(history.get(i), Some(CommittedEvent::ZoneChange { object: moved, .. })
                if *moved == receipt.spell)
        }) else {
            continue;
        };
        let Some(CommittedEvent::ZoneChange {
            from: Zone::Stack,
            to: Zone::Battlefield,
            controller_before,
            ..
        }) = history.get(entered)
        else {
            continue;
        };
        let Some((Zone::Battlefield, since)) = zone_and_zcc_at(state, receipt.spell, entered)
        else {
            continue;
        };
        if *controller_before != receipt.controller
            || zone_and_zcc_before(state, receipt.spell, entry) != Some((Zone::Battlefield, since))
            || zone_and_zcc_at(state, object, entered) != Some((Zone::Graveyard, generation))
        {
            continue;
        }
        let aura = ObjectLinkV4 {
            object: receipt.spell,
            zone_change_count: since,
        };
        let bound = entrant.is_some_and(|entrant| records.contains(&(aura, Some(entrant))));
        let Some(unspent) = unspent_entry_trigger_v1(state, entered, object, entry, bound, copies)
        else {
            // When the Aura and its host left together, the recorded
            // departure can supply independent control evidence. It
            // cannot explain a contradictory loss above this trigger.
            // Try the other supported returns before ruling this out.
            if !conflicting_loss
                && crate::graveyard_order_v1::enabled(state)
                && departed_with_entry_return_v1(
                    state,
                    receipt.spell,
                    object,
                    entry,
                    receipt.controller,
                )
                && conflicting_sprite_loss_v1(state, entered, entry)
            {
                conflicting_loss = true;
            }
            continue;
        };
        if bound {
            return Some(TriggerReturnV1::Bound(receipt.controller));
        }
        if crate::state::battlefield_incarnation_holds(state, aura) {
            continue;
        }
        if unspent
            || departed_with_entry_return_v1(
                state,
                receipt.spell,
                object,
                entry,
                receipt.controller,
            )
        {
            if !returned.contains(&receipt.controller) {
                returned.push(receipt.controller);
            }
        } else if !unattributed.contains(&receipt.controller)
            && copies
                .entered_as(state, object, entry, None)
                .is_some_and(|(definition, face)| definition_is_creature_v1(definition, face))
        {
            unattributed.push(receipt.controller);
        }
    }
    if !returned.is_empty() {
        return Some(TriggerReturnV1::Possible(returned));
    }
    let Some(CommittedEvent::ZoneChange {
        controller_before, ..
    }) = history.get(entry)
    else {
        return None;
    };
    if !unattributed.is_empty() && !unattributed.contains(controller_before) {
        unattributed.push(*controller_before);
    }
    if !unattributed.is_empty() {
        Some(TriggerReturnV1::Possible(unattributed))
    } else {
        conflicting_loss.then_some(TriggerReturnV1::ConflictingLoss)
    }
}

/// Whether the recorded departures right after `object`'s entry row `entry`
/// show its return by the entry trigger of `necromancy`, on the battlefield
/// at `entry`, under that trigger's controller `caster` (rulings
/// 1383-1393): in the entry's step, Necromancy's first move after the
/// entry, from the battlefield, and only after it `object`'s first, from the
/// battlefield under `caster`. Necromancy attached to a returned permanent
/// that is no creature falls off at once, and its leave trigger has that
/// permanent's controller sacrifice it (`eternal_cube_c5c_v1`
/// `invalid_necromancy_aura`, `necromancy_resolve_leaves`). A departure in
/// a later step, or one of `object` first, is never read as its entry
/// controller.
fn departed_with_entry_return_v1(
    state: &GameState,
    necromancy: ObjectId,
    object: ObjectId,
    entry: usize,
    caster: PlayerId,
) -> bool {
    let history = &state.engine.event_history;
    let mut left = false;
    for i in entry + 1..history.len() {
        let Some(event) = history.get(i) else {
            return false;
        };
        if is_step_boundary(event) {
            return false;
        }
        let CommittedEvent::ZoneChange {
            object: moved,
            from,
            controller_before,
            ..
        } = event
        else {
            continue;
        };
        if *moved == object {
            return left && *from == Zone::Battlefield && *controller_before == caster;
        }
        if *moved == necromancy && !left {
            if *from != Zone::Battlefield {
                return false;
            }
            left = true;
        }
    }
    false
}

/// A response cast above the waiting trigger can itself put the top
/// creature of its caster's graveyard onto the battlefield (Shallow Grave
/// or Corpse Dance). Require the checked spell on the stack at the return
/// and its own departure before another return, spell or step. Buyback
/// can return it to hand and flashback sends it to exile. It can explain
/// at most one return even after the delayed exile record is consumed.
/// Round 19d of PR #1173 (rulings 1938-1947): "its caster" is the player it
/// resolves under, its caster or the caster of a completed Commandeer aimed
/// at it. Round 20c (rulings 2005-2017, review of 504207bea, finding 3): as
/// that departure records it (`resolved_under_v1`). Round 21b (rulings
/// 2054-2063): a Commandeer that could have resolved, under its controller
/// as its own departure records it.
fn graveyard_spell_response_v1(
    state: &GameState,
    cast_at: usize,
    object: ObjectId,
    entry: usize,
) -> bool {
    let history = &state.engine.event_history;
    let Some(CommittedEvent::PublishedCastIdentityV1 { receipt }) = history.get(cast_at) else {
        return false;
    };
    let Some(caster_card) = state.objects.try_get(receipt.spell) else {
        return false;
    };
    let Ok(Some(printing)) =
        crate::cast_identity_v1::checked_printing(state, cast_at, receipt, caster_card.owner)
    else {
        return false;
    };
    let Some(left) = (entry + 1..history.len()).find(|&i| {
        history
            .get(i)
            .is_some_and(|row| is_step_boundary(row) || return_interval_crossed_v1(Some(row)))
    }) else {
        return false;
    };
    if !matches!(history.get(left), Some(CommittedEvent::ZoneChange {
        object: spell,
        from: Zone::Stack,
        to: Zone::Graveyard | Zone::Hand | Zone::Exile,
        ..
    }) if *spell == receipt.spell)
    {
        return false;
    }
    // Round 20b of PR #1173 (rulings 2005-2017): none when contradicted.
    // Round 20c: under the player that departure records.
    let Some(resolver) = resolved_under_v1(state, (cast_at, receipt), entry, left) else {
        return false;
    };
    matches!(
        registered_route(printing),
        Some(Route::ResolvingSpell {
            from: Zone::Graveyard,
            targeted: false,
            under_owner: false,
        })
    ) && state
        .objects
        .try_get(object)
        .is_some_and(|card| card.owner == resolver && !card.v4.is_token)
        && creature_card_v1(state, object)
        && zone_and_zcc_before(state, receipt.spell, entry)
            == Some((Zone::Stack, receipt.stack_zone_change_count))
}

/// The player under whose control the spell of the published cast
/// `receipt`, at the row `cast_at`, resolved the return at the row `entry`,
/// as its own move off the stack at the row `left` records it (round 20c of
/// PR #1173, rulings 2005-2017, review of 504207bea, finding 3).
/// `engine::gain_control_of_spell_v1` sets both the stack item's and the
/// object's controller, so that move's `controller_before` names the
/// player who controlled the spell as it left. That player is bound to
/// positive evidence (`spell_takers_v1`): the caster, or the controller, as
/// its own departure records it, of a Commandeer aimed at the spell that
/// could have resolved before `entry` (a copy's, its arena object's
/// controller, rounds 22b and 23d). Round 21b of PR #1173 (rulings
/// 2054-2063, review of 11fce7756, finding 2): a Commandeer itself taken
/// counts under its taker's controller. Round 21c (finding 3): one that left
/// with a later spell still above it was removed, not resolved, and counts
/// for nothing. One that could have resolved may still have been countered
/// (its departure does not tell), so the caster stays possible; that
/// allowance never establishes a changed controller (ruling 2057). Any
/// other player, a row at `left` that is not that spell's move off the
/// stack, or takers' rows that contradict the history refuse (None). The
/// caller requires the spell on the stack at its cast's generation at the
/// return and no move between the return and `left`.
fn resolved_under_v1(
    state: &GameState,
    (cast_at, receipt): (usize, &crate::cast_identity_v1::ReceiptV1),
    entry: usize,
    left: usize,
) -> Option<PlayerId> {
    let Some(CommittedEvent::ZoneChange {
        object,
        from: Zone::Stack,
        controller_before,
        ..
    }) = state.engine.event_history.get(left)
    else {
        return None;
    };
    if *object != receipt.spell {
        return None;
    }
    let takers = spell_takers_v1(state, (cast_at, receipt), entry)?;
    takers
        .controllers
        .contains(controller_before)
        .then_some(*controller_before)
}

/// Round 22c of PR #1173 (rulings 2190-2199, review of 51c712437, finding
/// 3): the players under whom the spell of the published cast `receipt` (at
/// `cast_at`) may stand before its return at the row `entry`, each in a
/// possible history in which `card`, that graveyard incarnation, is its
/// target (`spell_takers_v1`, `SpellTakersV1::outcomes`). In each history
/// the target is its cast's, with the card in that incarnation at the cast,
/// or the choice of the last Misdirection or Commandeer aimed at it that
/// resolved there, with the card in that incarnation just before that
/// spell's move off the stack, when it chose (round 19d of PR #1173,
/// rulings 1938-1947, review of 80d283b77, finding 3;
/// `eternal_cards_v1::e3`, `engine::retarget_spell_targets_v1`; round 21a,
/// rulings 2054-2063, review of 11fce7756, finding 1: a Commandeer offers
/// the taken spell's targets again as it resolves, its control changed or
/// not, `eternal_vintage_e7b_v1::stage_retarget_slot`). The target and the
/// controller come from one history: a Commandeer that chose took the spell
/// for its controller first, and one countered did neither. A new graveyard
/// target writes no `Targeted` row, so it is not read; the caller's
/// resolution (the return, its identifying loss and the spell's departure)
/// shows it. None when the takers' rows contradict the history (round 20b,
/// rulings 2005-2017).
fn aimed_under_v1(
    state: &GameState,
    (cast_at, receipt): (usize, &crate::cast_identity_v1::ReceiptV1),
    card: (ObjectId, u32),
    entry: usize,
) -> Option<Vec<PlayerId>> {
    let takers = spell_takers_v1(state, (cast_at, receipt), entry)?;
    let mut players = Vec::new();
    for (player, chosen) in takers.outcomes {
        let incarnation = match chosen {
            None => zone_and_zcc_at(state, card.0, cast_at),
            Some(left) => zone_and_zcc_before(state, card.0, left),
        };
        if incarnation == Some((Zone::Graveyard, card.1)) && !players.contains(&player) {
            players.push(player);
        }
    }
    Some(players)
}

/// What the Commandeers and Misdirections read by `spell_takers_v1` show
/// about the aimed spell.
struct SpellTakersV1 {
    /// The players who may control it at the window's end, its caster first.
    controllers: Vec<PlayerId>,
    /// Round 22c (rulings 2190-2199, review of 51c712437, finding 3): its
    /// possible histories, each its controller at the window's end with the
    /// departure of the taker whose resolution last chose its target, or
    /// None for its cast's own. Their controllers are `controllers`.
    outcomes: Vec<(PlayerId, Option<usize>)>,
}

/// One spell `spell_takers_v1` reads: the aimed spell, or a Commandeer or a
/// Misdirection cast or copied after it.
struct TakenSpellV1 {
    spell: ObjectId,
    identity: StackItemId,
    generation: u32,
    /// Its published cast, or a copy's creation.
    cast: usize,
    /// A virtual copy (round 22b of PR #1173): announced after its creation,
    /// gone by its cessation, never by a move, and never a crime's writer.
    copy: bool,
    /// Round 24b (rulings 2291-2304, review of 9d93f1059, finding 2): a
    /// copy's parent's aim as the copy was made (`copy_parent_aim_v1`),
    /// which its announcement may keep.
    parent_aim: Option<(ObjectId, u32)>,
    /// Round 25c (rulings 2365-2376, review of bc55c9bc2, finding 3): a
    /// copy's parent when it is read here too, the spell collected at the
    /// stack incarnation its creation names.
    parent: Option<usize>,
    /// `Some(true)` for a Commandeer, `Some(false)` for a Misdirection,
    /// None for the aimed spell.
    commandeer: Option<bool>,
    relevant: bool,
    /// The players who may control it now, its caster at first.
    controllers: Vec<PlayerId>,
    /// A taker's current aim, its last target row's target and generation.
    aim: Option<(ObjectId, u32)>,
    announced: bool,
    left: bool,
}

/// Round 24b of PR #1173 (rulings 2291-2304, review of 9d93f1059, finding
/// 2): the aim of the parent `origin` records as the copy created at the
/// row `created` was made, read from the history whether or not anything
/// reads that parent: the target and generation of the parent's last
/// `Targeted` row before the creation, its announcement however early, or a
/// later retarget. The parent is the stack incarnation the origin names:
/// the identity its cast published at that generation, or a parent copy's
/// as created there (`SpellCopyCreatedV1`). Some(None) when there is no such
/// row, or no such publication or creation: evidence absent. None, round 25c
/// (rulings 2365-2376, review of bc55c9bc2, finding 3), when that row names
/// the parent itself or its run's crime is another player's or a copy's.
/// Round 31c (rulings 3062-3075, review of 06fad1f02, finding
/// 3): or when that row, not the parent's announcement, breaks the retarget
/// contract (`retarget_bound_v1`) before the creation. Round 32f (rulings
/// 3212-3227, review of 973fa2c76, finding 6): or when that row is a
/// physical parent's announcement that is not the run just before its
/// publication under its caster, naming a spell alive on the stack where it
/// was written. Round 33a (rulings 3303-3315, review of 87f316456, finding
/// 1): for a snapshot copy made once its physical parent had left that
/// incarnation, neither a Storm batch's copy nor a chain's later link, the
/// row read is the parent's announcement, the targets the copy froze,
/// however the parent was retargeted since. Round 33c (finding 3): each
/// None is a contradiction the history proves, which refuses the reader
/// (`spell_takers_v1`), never an absent aim that a copy's live fresh choice
/// could stand beside. Round 34a (rulings 3353-3365, review of c514db205,
/// finding 1): None too when such a frozen copy's origin records a parent
/// controller other than the caster the parent's publication names. Round
/// 34b (finding 2): and when a physical parent of a printing whose every
/// cast names one target has two target rows before its publication.
fn copy_parent_aim_v1(
    state: &GameState,
    origin: crate::state::SpellCopyOriginV4,
    created: usize,
) -> Option<Option<(ObjectId, u32)>> {
    let history = &state.engine.event_history;
    // The parent's publication or creation, its identity, and a physical
    // parent's caster as its receipt records it.
    let Some((made, parent, caster)) = history
        .of_kinds_v2(&[
            EventKindV1::PublishedCastIdentityV1,
            EventKindV1::SpellCopyCreatedV1,
        ])
        .take_while(|(position, _)| *position < created)
        .filter_map(|(position, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt }
                if !origin.parent_was_copy
                    && receipt.spell == origin.parent
                    && receipt.stack_zone_change_count == origin.parent_stack_zone_change_count =>
            {
                Some((position, receipt.stack_item_id, Some(receipt.controller)))
            }
            CommittedEvent::SpellCopyCreatedV1 {
                copy,
                stack_item_id,
                ..
            } if origin.parent_was_copy
                && *copy == origin.parent
                && zone_and_zcc_before(state, *copy, position + 1)
                    == Some((Zone::Stack, origin.parent_stack_zone_change_count)) =>
            {
                Some((position, *stack_item_id, None))
            }
            _ => None,
        })
        .last()
    else {
        return Some(None);
    };
    if origin.parent_was_copy {
        timely_copy_v1(state, made, created)?;
    }
    // Round 33a (rulings 3303-3315, review of 87f316456, finding 1): a
    // snapshot copy made once its physical parent has left the incarnation
    // its origin names keeps the targets that parent was cast with. Its
    // writer (`standard_spell_copy::materialize_copy_snapshot`: Casualty,
    // Replicate, Thousand-Year Storm, Chandra, Hope's Beacon) froze the stack
    // item as its trigger was put on the stack, just after the cast, and
    // `validate_copy_snapshot` holds it to the parent only while the parent is
    // still there. So that parent's announcement, the run just before its
    // publication, is its aim, not a later retarget, and it is checked below
    // as any physical parent's announcement is. A Storm batch's copy keeps the
    // parent's final targets (`engine::create_targeted_storm_copies_v1`), a
    // chain's later link its resolving copy's (`chain_link_v1`), and every
    // other writer copies a parent still on the stack, so each reads the
    // last row before its creation, as before.
    let frozen = !origin.parent_was_copy
        && zone_and_zcc_before(state, origin.parent, created)
            != Some((Zone::Stack, origin.parent_stack_zone_change_count))
        && !storm_batch_copy_v1(state, created)
        && !chain_link_v1(state, created, &origin);
    // Round 34a (rulings 3353-3365, review of c514db205, finding 1): that
    // writer also froze the parent's controller into the copy's origin
    // (`parent_controller`, the snapshot's source contract's), and nothing
    // could change it between the cast and the snapshot: no player has
    // priority there. So a frozen copy's origin records the caster its
    // parent's publication names, whether or not the announcement survives.
    // A live parent's origin may name a later controller (a Commandeer), and
    // a Storm batch's, a chain link's and a copied parent's are read as
    // before (`copy_creation_v1`).
    if frozen && caster != Some(origin.parent_controller) {
        return None;
    }
    // The parent's target rows before the creation: each one's place, aim
    // and player.
    let rows: Vec<(usize, (ObjectId, u32), PlayerId)> = history
        .of_kinds_v2(&[EventKindV1::Targeted])
        .take_while(|(position, _)| *position < created)
        .filter_map(|(position, event)| match event {
            CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item,
                targeting_controller,
            } if *targeting_stack_item == parent => Some((
                position,
                (*target, *target_zone_change_count),
                *targeting_controller,
            )),
            _ => None,
        })
        .collect();
    // Round 34b (rulings 3353-3365, review of c514db205, finding 2): a
    // physical parent of a printing whose every cast names one target
    // (`single_target_printing_v1`) is announced once before its
    // publication: the cast logs its one target's row
    // (`engine::log_final_targeting_events`), then publishes, and its
    // identity exists only from that cast, with no priority between. So two
    // of its rows before its publication cannot both be real, whichever row
    // is read below and however a later genuine retarget follows. A cast
    // whose publication is absent was already left absent above, and a
    // printing with more targets is not read so.
    let before_publication = rows.iter().filter(|(position, ..)| *position < made);
    if !origin.parent_was_copy
        && single_target_printing_v1(origin.parent_card_def)
        && before_publication.count() > 1
    {
        return None;
    }
    let bound = if frozen { made } else { created };
    let Some(&(row, aim, controller)) = rows.iter().rev().find(|(position, ..)| *position < bound)
    else {
        return Some(None);
    };
    // Round 31c (rulings 3062-3075, review of 06fad1f02, finding 3): an
    // impossible or invented row cannot launder a copy's fresh target as
    // kept. The parent's announcement, a cast's run before its publication
    // or a copy's first run after its creation before anything else is
    // cast, copied or leaves the stack, is read as before; any later row is
    // a retarget, which obeys the retarget contract, its writer gone before
    // the copy is made, itself a row that casts or copies a spell. An aim
    // alive when its row was written and gone since, an inherited contract
    // that became illegal, is still kept, whether its parent is cast or
    // copied. Round 33b (rulings 3303-3315, review of 87f316456, finding 2):
    // a copied parent's announcement is its first row there, the one its
    // writer logs; a second row of its identity before anything else is
    // cast, copied or leaves the stack is a later run.
    let announced = if origin.parent_was_copy {
        made < row
            && !(made + 1..row).any(|at| {
                stack_changing_v1(history.get(at))
                    || matches!(
                        history.get(at),
                        Some(CommittedEvent::Targeted {
                            targeting_stack_item,
                            ..
                        }) if *targeting_stack_item == parent
                    )
            })
    } else {
        row < made
    };
    if !announced
        && !matches!(
            retarget_bound_v1(
                state,
                (origin.parent, origin.parent_stack_zone_change_count),
                parent,
                row,
                created + 1,
            ),
            Some(Some(_))
        )
    {
        return None;
    }
    // Round 25c (rulings 2365-2376, review of bc55c9bc2, finding 3): that
    // row as its writer leaves it, whether or not the parent is read: not
    // naming the parent itself, and any crime of its run directly after it
    // under its player, never a copy's.
    let crime = match history.get(row + 1) {
        Some(CommittedEvent::CrimeCommitted {
            player,
            targeting_stack_item,
        }) if *targeting_stack_item == parent => Some(*player),
        _ => None,
    };
    // Round 32f (rulings 3212-3227, review of 973fa2c76, finding 6): a
    // physical parent's announcement, however early, before the window
    // where the copy is read included, is checked against its own receipt:
    // the run just before its publication (`engine::log_final_targeting_events`,
    // then `cast_identity_v1::publish`), under its caster, naming a spell
    // alive on the stack where it was written (`stack_incarnation_live_v1`),
    // as a collected cast's is. An aim impossible when it was chosen is no
    // contract to keep. One that became illegal later still is, and its
    // liveness at the copy's creation is not required. Only that one row is
    // read: a later retarget is bound above, and a copied parent's first run
    // as before.
    if !origin.parent_was_copy
        && announced
        && (row + 1 + usize::from(crime.is_some()) != made
            || caster != Some(controller)
            || !stack_incarnation_live_v1(state, aim, row))
    {
        return None;
    }
    (aim.0 != origin.parent
        && crime.is_none_or(|player| !origin.parent_was_copy && player == controller))
    .then_some(Some(aim))
}

/// Round 26a,b of PR #1173 (rulings 2439-2450, review of e76f918e4,
/// findings 1 and 2): the copy created at the row `created` as its writer
/// made it. First the player who controlled the copy then, its copier;
/// second the parent's controller its origin records, when that is evidence
/// of who controlled the parent at the creation. Both None when the row is
/// no copy's creation. Round 27a (rulings 2572-2583, review of 1ae4efc98,
/// finding 1): None when the history contradicts what the writer binds.
/// - A Storm copy (`engine::create_storm_spell_copies`,
///   `engine::create_targeted_storm_copies_v1`) is one of a run of creations
///   directly followed by its batch record, which lists it at its place in
///   the run, in creation order. Its owner is the spell's owner and its
///   controller the caster as the cast bound them, both in its origin, which
///   the cast receipt just before the batch's `SpellCast` marker records with
///   that exact incarnation. That caster is frozen at the cast, so it is
///   never evidence of a later controller of the parent. Round 27a: a
///   creation at a place the batch names is one of its copies, so another
///   identity listed there, a copied parent, an arena copy owned by another
///   player than the origin's owner, or a receipt whose owner or caster
///   differs from the origin's contradicts the writer (the engine's batch
///   check binds all but the arena copy's owner). An arena copy or a
///   receipt absent, or a receipt of another incarnation (an infoset
///   template's), contradicts nothing and binds no copier.
/// - Any other copy (`standard_spell_copy`, `engine::copy_spell_for`,
///   `engine::copy_resolving_spell_for_v1`) is its copier's, its owner. Its
///   origin records the parent's controller as the copy was made, the
///   source contract's then. Round 27b,c (findings 2 and 3): that record is
///   evidence of it whenever the parent is on the stack at the incarnation
///   it names, whether it names the parent's caster or repeats an earlier
///   creation's: `standard_spell_copy::validate_copy_snapshot` refuses a
///   snapshot whose live parent there has another controller, and every
///   other writer reads the live parent. Only a record made once a
///   physical parent has left that incarnation is none: a cast trigger's
///   snapshot copy (Casualty, Replicate, Thousand-Year Storm) made after
///   its parent left records the controller the cast froze. A copied
///   parent is read only before its cessation (`spell_takers_v1`), so its
///   record is evidence. Round 28a (rulings 2765-2776, review of 545140d5c,
///   finding 1): nor is a chain's later link's, whether or not its physical
///   root is still on the stack: `engine::copy_resolving_spell_for_v1`
///   gives it the resolving copy's origin unchanged when that names a
///   physical parent, a Lutri copy's still waiting root included, though a
///   Commandeer has taken that root since. Such a link's record equals the
///   resolving copy's creation's, and that copy's cessation is the next row
///   to cast, copy or remove a spell (none when the history ends inside
///   that resolution, the copy not yet ceased). Chain of Vapor and Chain of
///   Smog share that writer. An equal record made any other way, an
///   independent copy's, stays evidence. Round 29a (rulings 2858-2869,
///   review of 44be53ae6, finding 1): only a root of one of those printings
///   can have such a link (`chain_printing_v1`), so an equal record of any
///   other printing's copy is evidence, even when the copy it equals ceases
///   next, as a second Lutri copy of a Counterspell countering the first.
///
/// Never orders identities by number: the batch's place alone binds a copy.
fn copy_creation_v1(
    state: &GameState,
    created: usize,
) -> Option<(Option<PlayerId>, Option<PlayerId>)> {
    let history = &state.engine.event_history;
    let Some(CommittedEvent::SpellCopyCreatedV1 {
        copy,
        stack_item_id,
        origin,
    }) = history.get(created)
    else {
        return Some((None, None));
    };
    let owner = state.objects.try_get(*copy).map(|card| card.owner);
    // The first row after the run of creations this one is in.
    let end = (created + 1..history.len())
        .find(|&at| {
            !matches!(
                history.get(at),
                Some(CommittedEvent::SpellCopyCreatedV1 { .. })
            )
        })
        .unwrap_or(history.len());
    if let Some(CommittedEvent::StormCopiesCreatedV1 { cast, copies, .. }) = history.get(end) {
        if let Some(listed) = copies
            .len()
            .checked_sub(end - created)
            .and_then(|place| copies.get(place))
        {
            let receipt = usize::try_from(*cast)
                .ok()
                .and_then(|marker| marker.checked_sub(1))
                .and_then(|at| match history.get(at) {
                    Some(CommittedEvent::PublishedCastIdentityV1 { receipt }) => Some(receipt),
                    _ => None,
                });
            // Round 27a (rulings 2572-2583, review of 1ae4efc98, finding 1).
            if listed != stack_item_id
                || origin.parent_was_copy
                || owner.is_some_and(|owner| owner != origin.parent_owner)
                || receipt.is_some_and(|receipt| {
                    (receipt.owner, receipt.controller)
                        != (origin.parent_owner, origin.parent_controller)
                })
            {
                return None;
            }
            let bound = owner.is_some()
                && receipt.is_some_and(|receipt| {
                    (receipt.spell, receipt.stack_zone_change_count)
                        == (origin.parent, origin.parent_stack_zone_change_count)
                });
            return Some((bound.then_some(origin.parent_controller), None));
        }
    }
    // Round 27b,c (rulings 2572-2583, review of 1ae4efc98, findings 2 and 3).
    let live = origin.parent_was_copy
        || (zone_and_zcc_before(state, origin.parent, created)
            == Some((Zone::Stack, origin.parent_stack_zone_change_count))
            && !chain_link_v1(state, created, origin));
    Some((owner, live.then_some(origin.parent_controller)))
}

/// Round 28a of PR #1173 (rulings 2765-2776, review of 545140d5c, finding
/// 1): whether the copy created at the row `created` with `origin` is a
/// chain's later link, made inside the resolution of the copy it continues
/// with that copy's origin unchanged. That copy's creation records the same
/// origin, and its cessation is the next row to cast, copy or remove a
/// spell; with no such row the history ends inside that resolution, the
/// copy not yet ceased. Round 29a (rulings 2858-2869, review of 44be53ae6,
/// finding 1): only a chain's printing makes such a link
/// (`chain_printing_v1`). Shared by `copy_creation_v1` and, round 33a,
/// `copy_parent_aim_v1`.
fn chain_link_v1(
    state: &GameState,
    created: usize,
    origin: &crate::state::SpellCopyOriginV4,
) -> bool {
    let history = &state.engine.event_history;
    if !chain_printing_v1(origin.parent_card_def) {
        return false;
    }
    let next = (created + 1..history.len())
        .find(|&at| stack_changing_v1(history.get(at)))
        .and_then(|at| history.get(at));
    history
        .of_kinds_v2(&[EventKindV1::SpellCopyCreatedV1])
        .take_while(|(position, _)| *position < created)
        .any(|(position, event)| match event {
            CommittedEvent::SpellCopyCreatedV1 {
                copy: resolving,
                stack_item_id: identity,
                origin: earlier,
            } if earlier == origin => match next {
                Some(CommittedEvent::SpellCopyCeasedV1 {
                    copy: ceased,
                    stack_item_id,
                }) => ceased == resolving && stack_item_id == identity,
                Some(_) => false,
                None => !(position + 1..created).any(|at| {
                    matches!(
                        history.get(at),
                        Some(CommittedEvent::SpellCopyCeasedV1 {
                            copy: ceased,
                            stack_item_id,
                        }) if ceased == resolving && stack_item_id == identity
                    )
                }),
            },
            _ => false,
        })
}

/// Round 33a of PR #1173 (rulings 3303-3315, review of 87f316456, finding
/// 1): whether the creation at the row `created` is one of a Storm batch's
/// copies by its place (`copy_creation_v1`): a run of creations directly
/// followed by its batch record, which has a place for it, counted from the
/// run's end. Whether that place lists this copy is `copy_creation_v1`'s
/// check, not read here.
fn storm_batch_copy_v1(state: &GameState, created: usize) -> bool {
    let history = &state.engine.event_history;
    let end = (created + 1..history.len())
        .find(|&at| {
            !matches!(
                history.get(at),
                Some(CommittedEvent::SpellCopyCreatedV1 { .. })
            )
        })
        .unwrap_or(history.len());
    matches!(
        history.get(end),
        Some(CommittedEvent::StormCopiesCreatedV1 { copies, .. })
            if copies.len() >= end - created
    )
}

/// Round 29a of PR #1173 (rulings 2858-2869, review of 44be53ae6, finding
/// 1): whether a spell of this printing copies itself while it resolves,
/// the copy naming the same root (`engine::copy_resolving_spell_for_v1`):
/// Chain of Vapor and Chain of Smog, read by their programs as
/// `engine::printing_copies_itself_resolving_v1` reads them.
fn chain_printing_v1(printing: u16) -> bool {
    let Some(definition) = CARD_DEFS.get(usize::from(printing)) else {
        return false;
    };
    let effect = (definition.spell_effect)();
    effect == Some(crate::eternal_cube_c1b_v1::chain_of_smog())
        || effect == Some(crate::eternal_vintage_e7b_v1::chain_of_vapor())
}

/// Whether `event` casts, copies or removes a spell: a copy's announcement
/// comes before any such row after its creation, and a retarget's writer
/// leaves the stack at the first one after the retarget.
fn stack_changing_v1(event: Option<&CommittedEvent>) -> bool {
    matches!(
        event,
        Some(
            CommittedEvent::ZoneChange { .. }
                | CommittedEvent::PublishedCastIdentityV1 { .. }
                | CommittedEvent::SpellCast { .. }
                | CommittedEvent::SpellCopyCreatedV1 { .. }
                | CommittedEvent::SpellCopyCeasedV1 { .. }
                | CommittedEvent::PrepareCopyCeasedV1 { .. }
        )
    )
}

fn redirector_printing_v1(printing: u16) -> bool {
    Some(printing) == card_id_by_name("Commandeer")
        || Some(printing) == card_id_by_name("Misdirection")
}

/// Round 30a of PR #1173 (rulings 2973-2986, review of 2c7b76e25, finding
/// 1): whether the row `exit`, the first after a retarget to cast, copy or
/// remove a spell (`stack_changing_v1`), may be the departure of a writer
/// that `spell_takers_v1` does not collect. Only a Commandeer or a
/// Misdirection, cast or copied, writes a retarget
/// (`engine::retarget_spell_targets_v1`), as it resolves, and leaves next:
/// by its move off the stack, or a copy by its cessation. No Prepare copy
/// is either (`eternal_vintage_e7b_v1::is_prepare_spell_definition`). That
/// reader collects each one cast or copied after the aimed spell; one cast
/// before it and later moved onto a collected spell is a genuine writer it
/// does not collect, as is a cast whose printing cannot be read. So the
/// departure is a possible writer's when the printing its spell's latest
/// published cast or its copy's creation records is either, or cannot be
/// read. The departure of a spell of another printing, such as a Dark
/// Ritual, or any other row, is no writer's.
///
/// Round 31a (rulings 3062-3075, review of 06fad1f02, finding 1): a
/// concealed publication (`PublicIdentityV1::Concealed`) is affirmative
/// evidence, not absent evidence: it is published exactly when the cast
/// spell is face down (`cast_identity_v1::publish`), and a face-down spell
/// is neither a Commandeer nor a Misdirection, which have no face-down
/// cast. Such a departure is no writer's. Only no publication, a missing
/// object or a publication that fails its check leaves the printing
/// unread.
fn uncollected_writer_exit_v1(
    state: &GameState,
    own: (ObjectId, u32),
    aimed: usize,
    exit: usize,
) -> bool {
    let history = &state.engine.event_history;
    match history.get(exit) {
        Some(CommittedEvent::ZoneChange {
            object,
            from: Zone::Stack,
            ..
        }) => {
            let published = history
                .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
                .take_while(|(position, _)| *position < exit)
                .filter_map(|(position, event)| match event {
                    CommittedEvent::PublishedCastIdentityV1 { receipt }
                        if receipt.spell == *object =>
                    {
                        Some((position, receipt))
                    }
                    _ => None,
                })
                .last()
                .map(|(position, receipt)| {
                    let owner = state.objects.try_get(*object).ok_or(())?.owner;
                    crate::cast_identity_v1::checked_printing(state, position, receipt, owner)
                });
            match published {
                Some(Ok(Some(printing))) => redirector_printing_v1(printing),
                Some(Ok(None)) => false,
                None | Some(Err(())) => true,
            }
        }
        Some(CommittedEvent::SpellCopyCeasedV1 {
            copy,
            stack_item_id,
        }) => history
            .of_kinds_v2(&[EventKindV1::SpellCopyCreatedV1])
            .take_while(|(position, _)| *position < exit)
            .find_map(|(created, event)| match event {
                CommittedEvent::SpellCopyCreatedV1 {
                    copy: made,
                    stack_item_id: identity,
                    ..
                } if made == copy || identity == stack_item_id => Some(created),
                _ => None,
            })
            .is_none_or(|created| {
                created < aimed
                    && ended_spell_copy_v1(state, created, exit + 1).is_some_and(
                        |(printing, left)| left == exit && redirector_printing_v1(printing),
                    )
                    && last_target_in_v1(state, *stack_item_id, created + 1..aimed) == Some(own)
            }),
        _ => false,
    }
}

/// Round 31b,c of PR #1173 (rulings 3062-3075, review of 06fad1f02,
/// findings 2 and 3): the contract of a retarget, read from the history
/// alone, whichever spell it names: the target row at `at` of the spell
/// `identity` at its stack incarnation `own`, a later run than its
/// announcement. Only a Commandeer or a Misdirection writes one, as it
/// resolves (`engine::retarget_spell_targets_v1`): it finds that spell on
/// the stack at that incarnation or fails, chooses a new target that the
/// row records alive on the stack, never the spell itself, and writes a row
/// only when the target changes, comparing target objects, so that the same
/// object at another generation is no change. It leaves next: the first row
/// after the run, its crime included, to cast, copy or remove a spell is its
/// departure, a possible writer's by its printing
/// (`uncollected_writer_exit_v1`). None when the row breaks any of that,
/// names another identity, or follows no earlier row of the identity naming
/// a target; Some(None) when no such row comes before `limit`, the history
/// ending inside the writer's resolution; else that row. A reader that
/// collects the writer binds it further (`spell_takers_v1`). Read for each
/// retarget of a collected Commandeer or Misdirection, of a spell observer
/// whose every cast names one spell and of a copy of such a spell, and for
/// the parent row a copy's kept contract reads (`copy_parent_aim_v1`).
fn retarget_bound_v1(
    state: &GameState,
    own: (ObjectId, u32),
    identity: StackItemId,
    at: usize,
    limit: usize,
) -> Option<Option<usize>> {
    let history = &state.engine.event_history;
    let Some(CommittedEvent::Targeted {
        target,
        target_zone_change_count,
        targeting_stack_item,
        ..
    }) = history.get(at)
    else {
        return None;
    };
    // The object the identity's last earlier row names.
    let previous = history
        .of_kinds_v2(&[EventKindV1::Targeted])
        .take_while(|(position, _)| *position < at)
        .filter_map(|(_, event)| match event {
            CommittedEvent::Targeted {
                target,
                targeting_stack_item,
                ..
            } if *targeting_stack_item == identity => Some(*target),
            _ => None,
        })
        .last();
    if *targeting_stack_item != identity
        || *target == own.0
        || previous.is_none_or(|object| object == *target)
        || !stack_incarnation_live_v1(state, own, at)
        || !stack_incarnation_live_v1(state, (*target, *target_zone_change_count), at)
    {
        return None;
    }
    let crime = matches!(
        history.get(at + 1),
        Some(CommittedEvent::CrimeCommitted {
            targeting_stack_item,
            ..
        }) if *targeting_stack_item == identity
    );
    let Some(exit) =
        (at + 1 + usize::from(crime)..limit).find(|&row| stack_changing_v1(history.get(row)))
    else {
        return Some(None);
    };
    uncollected_writer_exit_v1(state, own, at, exit).then_some(Some(exit))
}

/// Round 27e of PR #1173 (rulings 2572-2583, review of 1ae4efc98, finding
/// 5): whether a cast of this printing names exactly one target in all the
/// forms it may take together, its base, kicked, modal, adventure, omen and
/// bestow forms (as `engine::printing_target_specs_v1` lists them), none a
/// distribution or a variable count. Its target row naming a spell is then
/// its only target, and the crime directly after it is logged exactly when
/// that spell's controller is not the row's player
/// (`standard_keywords_v1::targets_commit_crime`). A form with more targets,
/// or two forms with one each that a modal cast might combine, is not.
fn single_target_printing_v1(printing: u16) -> bool {
    printing_target_count_v1(printing) == Some(1)
}

/// Sum across all forms, so only a known zero rules out every target.
/// Keep distributions and variable counts distinct from zero.
fn printing_target_count_v1(printing: u16) -> Option<u32> {
    use crate::card_def::TargetSpec;
    let definition = CARD_DEFS.get(usize::from(printing))?;
    let forms = [
        Some(definition.target_spec),
        definition.kicked_target_spec,
        definition.mode2.as_ref().map(|mode| mode.target_spec),
        definition.mode3.as_ref().map(|mode| mode.target_spec),
        definition
            .adventure
            .as_ref()
            .map(|adventure| adventure.target_spec),
        definition.omen.as_ref().map(|omen| omen.target_spec),
        definition.bestow.as_ref().map(|bestow| bestow.target_spec),
    ];
    let mut targets = 0u32;
    for spec in forms.into_iter().flatten().chain(
        definition
            .additional_modes
            .iter()
            .map(|mode| mode.target_spec),
    ) {
        if matches!(
            spec,
            TargetSpec::KickerControlledCreatures | TargetSpec::CounterDistribution
        ) {
            return None;
        }
        targets += u32::from(crate::engine::target_count(spec));
    }
    Some(targets)
}

/// Round 29d,e of PR #1173 (rulings 2858-2869, review of 44be53ae6,
/// findings 4 and 5): whether every cast of this printing names exactly one
/// spell: its base form is its only one (no kicked, modal, adventure, omen
/// or bestow form), and its kind binds its one target to an object in the
/// stack zone (`state::stack_target_contract_is_structurally_valid`, one
/// target at least and at most by `engine::target_min_count` and
/// `engine::target_count`). A kind that may name an ability
/// (`StackObject`), a player or a permanent, or that may name nothing, is
/// not. Under the Standard MageZero fixtures the writer logs that target's
/// row under the caster, then at most its crime, just before the
/// publication (`engine::log_final_targeting_events`, then
/// `cast_identity_v1::publish`).
fn single_spell_printing_v1(printing: u16) -> bool {
    use crate::card_def::TargetSpec;
    let Some(definition) = CARD_DEFS.get(usize::from(printing)) else {
        return false;
    };
    definition.kicked_target_spec.is_none()
        && definition.mode2.is_none()
        && definition.mode3.is_none()
        && definition.adventure.is_none()
        && definition.omen.is_none()
        && definition.bestow.is_none()
        && definition.additional_modes.is_empty()
        && matches!(
            definition.target_spec,
            TargetSpec::AnySpellOnStack
                | TargetSpec::InstantSpellOnStack
                | TargetSpec::BlueSpellOnStack
                | TargetSpec::RedSpellOnStack
                | TargetSpec::ArtifactOrEnchantmentSpellOnStack
                | TargetSpec::SorcerySpellOnStack
                | TargetSpec::NoncreatureSpellOnStack
                | TargetSpec::CreatureSpellOnStack
                | TargetSpec::ArtifactSpellOnStack
                | TargetSpec::SpellManaValueAtMostControlledSubtypes { .. }
                | TargetSpec::SpellYouDontControl
                | TargetSpec::SpellWithManaValueV1(_)
        )
}

/// Round 21b of PR #1173 (rulings 2054-2063, review of 11fce7756, findings
/// 2 and 3): what the Commandeers and Misdirections cast after the spell of
/// the published cast `receipt` (at `cast_at`) and before the row `before`
/// show about it, read in one bounded forward pass, with no recursion
/// through responses or returns. It replaces the reading of each name alone
/// (round 19d, rulings 1938-1947; round 20b, rulings 2005-2017), which
/// required every such spell to leave under its caster and took every
/// departure for a resolution.
/// - The spells read: the aimed spell, and each Commandeer or Misdirection
///   with a checked published cast (`checked_printing`) or a copy's
///   creation (round 22b, below) in the window. A
///   taker is relevant when one of its `Targeted` rows names the aimed spell
///   or a relevant taker, repeated until nothing changes (at most once per
///   taker); the others are not read.
/// - Each relevant spell keeps the players who may control it, at first its
///   caster, and each taker its current aim.
/// - A taker's rows come in runs by its own cast identity: one `Targeted`
///   row, then at most its crime, under one player. Its announcement is the
///   run just before its publication (`engine::log_final_targeting_events`),
///   under its caster, which every relevant taker has. A later run before
///   its departure is a retarget (`engine::retarget_spell_targets_v1`),
///   written inside the resolution of another relevant taker aimed at it,
///   which leaves next, with no cast and no other move between, and which
///   could have resolved (below). A Commandeer writes it under its own
///   controller, as its departure records it; a Misdirection under one of
///   the retargeted spell's possible controllers. Either way that
///   controller is then the retargeted spell's, and its aim changes. A row
///   naming the aimed spell names its cast's stack generation (round 20b).
/// - Round 21d of PR #1173 (rulings 2054-2063, review of 11fce7756, finding
///   4): each target row names its target on the stack at the generation
///   it records there; a retarget's writer is aimed at the retargeted
///   taker's own stack incarnation, and the retarget changes that taker's
///   aim (an unchanged one writes no row). The crime is the writer's
///   (`engine::targets_commit_crime`) where a read target's possible
///   controllers settle it: required when none of them is the run's player,
///   forbidden when that player is the only one, otherwise unread. The
///   target's controller is never inferred from its final card.
/// - A taker's departure, its first move after its publication: off the
///   stack, not onto the battlefield, at its cast's stack generation, under
///   one of its possible controllers. It could have resolved only when no
///   spell cast after it is still on the stack there (the engine resolves
///   the top item). A departure with a later spell still above it is a
///   removal (round 21c, finding 3): no contradiction, since a spell may
///   leave without resolving, but it authorizes nothing. A Commandeer that
///   could have resolved adds its departure's controller to its relevant
///   aim's possible controllers and removes none, since it may still have
///   been countered (ruling 2057). A taker aimed at the aimed spell that
///   could have resolved is a possible retargeter of it. Its aim is read at
///   that spell's stack incarnation (round 21d). Round 22c (rulings
///   2190-2199, review of 51c712437, finding 3): the aimed spell's possible
///   histories carry its controller and its target's chooser together, one
///   pass, no recursion. Such a taker either was countered, the history
///   unchanged, or resolved: a Commandeer first takes the spell for its
///   controller, then keeps the target or chooses one; a Misdirection
///   chooses one. An earlier choice followed by a countered taker stays
///   possible.
/// - Round 22a of PR #1173 (rulings 2190-2199, review of 51c712437,
///   finding 1): a spell above leaves by its own kind of row. A physical
///   spell moves; a Prepare copy, a virtual spell cast from exile, leaves
///   by its cessation naming its cast's identity (`PrepareCopyCeasedV1`);
///   a copy by its cessation naming the copy and its identity.
/// - Round 22b (finding 2): a copy of a Commandeer or a Misdirection is
///   read from its creation (`SpellCopyCreatedV1`), its arena object
///   keeping that exact origin and its parent's printing, under the player
///   who made it. Its announcement is its first run after its creation,
///   before anything else is cast, copied or leaves the stack; it never
///   writes a crime, so its runs settle none. Its departure is its
///   cessation (`SpellCopyCeasedV1`) with its identity, never a move, under
///   its arena object's controller (round 23d, below). A copy that
///   retargets writes inside its own resolution, its cessation next. A row
///   naming a read copy lies between its creation and its cessation.
/// - Round 22d (finding 4): no target row names its own spell. Round 22e
///   (finding 5): an unread target's controller settles the crime too when
///   it is proved: its caster, by its own checked published cast at that
///   stack generation, with no other target row naming that incarnation
///   since, so nothing could have taken it. Otherwise it stays unread.
/// - Round 23b (rulings 2257-2266, review of dc0c75a3b, finding 2): a
///   copy's announcement may keep its parent's exact contract, the parent's
///   aim as the copy was made, after that target has left the stack; a new
///   choice names a spell on the stack.
/// - Round 23d (finding 4): a copy resolves under one player, its arena
///   object's controller (`engine::gain_control_of_spell_v1` sets it with
///   its stack item's), which must be one of its possible controllers: the
///   writer of each of its retargets as a Commandeer, and the only player
///   its cessation adds to its aim's possible controllers. Round 23e
///   (finding 5): at `before` no copy made after the aimed spell's cast is
///   still on the stack, above it.
/// - Round 23f (finding 6): every target row but a kept contract names its
///   target within its lifetime on the stack, a Prepare copy's and a copy's
///   included, read or not (`stack_incarnation_live_v1`). Round 23g
///   (finding 7): an ability's target row leaves an unread target's proved
///   caster standing; only a spell's can take it.
/// - Round 24a (rulings 2291-2304, review of 9d93f1059, finding 1): that
///   binds every collected spell's target rows, whether or not it is read,
///   so a fresh choice of a spell gone is refused even when it leaves
///   nothing reading its spell. Round 24b (finding 2): the kept contract is
///   the parent's aim as the copy was made, read from the history whether or
///   not the parent is read (`copy_parent_aim_v1`).
/// - Round 24d (finding 4): a copy leaves the stack by its cessation or by
///   its move off it, a permanent spell's copy resolving into a token.
///   Round 24e (finding 5): at `before` nothing cast or copied after the
///   aimed spell is still on the stack, by the covering test that tells a
///   taker's removal: a physical spell's move, a Prepare copy's cessation, a
///   copy's cessation or move. That binds the return alone; a taker may
///   leave under a later spell.
/// - Round 24g (finding 7): a crime, logged or not, keeps only the possible
///   controllers of a read target that fit it, its possible histories with
///   them, so a later row written under one player is checked against that
///   evidence. Round 24h (finding 8): only a spell that could take control
///   breaks an unread target's proof, a Commandeer cast or copied
///   (`control_taker_identity_before_v1`); a known nontaker's target row,
///   such as a Counterspell's, leaves it standing.
/// - Round 25b (rulings 2365-2376, review of bc55c9bc2, finding 2): the
///   covering test releases a physical spell only at its move off the
///   stack incarnation its cast made. Round 25c (finding 3): every collected
///   spell's runs are checked locally as their writer leaves them, read or
///   not: no row names its own spell, a crime directly follows its target
///   row under that row's player and never a copy's, a cast's announcement
///   is under its caster and a copy's under its copier; and a read copy
///   whose announcement kept its parent's aim reads that parent too, when
///   collected, its aim's history then read in full.
/// - Round 25d (finding 4): a copy's creation from a read spell still on
///   the stack records that spell's controller as the copy was made, which
///   must be possible and becomes the only one, its possible histories with
///   it. Round 25e,f (findings 5 and 6): an unread target's possible
///   controllers come from one bounded pass from its origin, a checked cast
///   or a copy's creation (`unread_controllers` below): later creations
///   from it narrow them, and a Commandeer, cast or copied, adds its
///   resolver only when it left aimed at that target with nothing later
///   still above it. One still waiting, removed or aimed away, and any
///   other spell or ability, leaves them as they are.
/// - Round 26a,b (rulings 2439-2450, review of e76f918e4, findings 1 and 2):
///   a copy is its copier's as its writer made it (`copy_creation_v1`): a
///   Storm copy bound to its batch and its cast is the caster's, even when
///   another player owns it, and any other copy its owner's. A creation's
///   record of its parent's controller narrows it only when that record is
///   evidence of control at the creation: a Storm copy, or a cast trigger's
///   snapshot copy, records the caster as the cast froze it, even after a
///   transfer, and a chain's later link keeps its root's first origin (as
///   round 27b,c below states it).
/// - Round 26c (finding 3): every collected cast has its announcement, read
///   or not. Round 26d (finding 4): an unread target's pass also reads every
///   run of a collected cast naming it on the stack, each keeping only the
///   possible controllers its crime or its absence fits, so later runs are
///   read against earlier ones; only a possible transfer adds a player back.
///   Round 26e (finding 5): the pass ends at the target's own departure or
///   cessation, whose controller must be possible. Each incarnation a
///   collected cast's run names that no read spell tracks is so read to
///   `before`, whether or not anything reads that cast.
/// - Round 27a (rulings 2572-2583, review of 1ae4efc98, finding 1): a
///   creation the batch's place names whose copy's identity, parent kind,
///   arena owner or cast receipt contradicts that batch's writer is refused,
///   not left unread (`copy_creation_v1`); an absent one binds nothing.
///   Round 27b,c (findings 2 and 3): a creation's record of its parent's
///   controller made while that parent is on the stack at that incarnation
///   is evidence for a read spell and an unread target alike, though it
///   names the parent's caster or copier or repeats an earlier creation's;
///   one made after a physical parent left, a chain's later link's or a
///   late snapshot copy's, is none.
/// - Round 27d (finding 4): a retarget of a collected spell nothing reads is
///   checked against its writer, the next spell to leave when collected: a
///   Commandeer's resolver, or a Misdirection's retargeted spell's possible
///   controllers. Round 27e (finding 5): a checked cast of another printing
///   with one target in every form (`single_target_printing_v1`), never a
///   copy or a Prepare copy, is an observer: its run naming a spell on the
///   stack, read or not, keeps only the possible controllers its crime or
///   its absence fits, as a taker's does. Round 27f (finding 6): a collected
///   copy has its announcement, its first run, as a cast does.
/// - Round 28a (rulings 2765-2776, review of 545140d5c, finding 1): a
///   chain's later link keeps the origin of the copy it continues, so its
///   record is no evidence even while its physical root is still on the
///   stack, taken since (`copy_creation_v1`); an equal record of an
///   independent copy still is. Round 28b (finding 2): an unread target's
///   own target row on the stack, a copy's announcement or a retarget, is
///   under its controller then, which becomes the only one; a Commandeer's
///   retarget of the spell it takes is under the player it takes it for,
///   its departure next. Round 28c,d (findings 3 and 4): an observer's
///   crime directly after its target row is under that row's player, and
///   each spell on the stack an observer names is read as a collected
///   cast's targets are (`observed`).
/// - Round 29a (rulings 2858-2869, review of 44be53ae6, finding 1): only a
///   chain's printing makes such a link (`chain_printing_v1`); an equal
///   record of another printing's independent copy stays evidence, though
///   the copy it equals ceases next. Round 29b (finding 2): each spell on
///   the stack a collected copy's row names is read as a cast's are
///   (`observed`), a copied Commandeer's transfer included, though it
///   writes no crime. Round 29c (finding 3): a retarget's writer, read or
///   not, was aimed at the retargeted spell's incarnation and could have
///   resolved where it left, nothing cast or copied after it still above
///   it (`covered`). Round 29d,e (findings 4 and 5): an observer whose every
///   cast names one spell (`single_spell_printing_v1`) has its
///   announcement, under the Standard MageZero fixtures: the run just
///   before its publication, under its caster, its target row naming
///   another spell alive on the stack at the generation it records, then at
///   most its crime. Its later runs are read as before.
/// - Round 30a-c (rulings 2973-2986, review of 2c7b76e25, findings 1 to 3):
///   a retarget of a collected spell nothing reads keeps the read path's
///   contract: that spell still on the stack at its incarnation, its aim
///   changed, and the next spell to leave its writer, a collected one or a
///   Commandeer or Misdirection this reader does not collect
///   (`uncollected_writer_exit_v1`). Any other spell leaving there, or the
///   spell itself, refuses it.
/// - Round 30d,e (findings 4 and 5): each collected cast's own incarnation,
///   and each spell observer's, is read to its own departure (`observed`),
///   though nothing reads or names it. A spell observer's run is one target
///   row and at most its crime, never followed directly by another row of
///   its identity; before its publication only its announcement; and its
///   crime has its own target row just before it, under the same player.
/// - Round 30f,g (findings 6 and 7): a copy of a printing whose every cast
///   names one spell, under the same fixtures, names a spell alive on the
///   stack at the generation its row records, unless its announcement keeps
///   its parent's aim, as a collected copy does. And no cast here publishes
///   an identity past the allocator's last (`next_stack_item_id`).
/// - Round 31a (rulings 3062-3075, review of 06fad1f02, finding 1): a
///   concealed publication is a face-down spell's, never a writer's.
/// - Round 31b,c (findings 2 and 3): one retarget contract
///   (`retarget_bound_v1`, then the collected writer's binding, `written`)
///   for a collected spell's retarget nothing reads and for each later run
///   of a spell observer whose every cast names one spell or of a copy of
///   such a spell, whatever player it names: no row naming its own spell,
///   a changed target object, both spells alive, and an actual writer
///   leaving next, aimed at that incarnation, able to resolve and writing
///   under a player it could. A read taker's retarget compares target
///   objects too, and a copy's kept contract reads only a parent row that
///   is the parent's announcement or keeps that contract
///   (`copy_parent_aim_v1`).
/// - Round 31d (finding 4): each copy of a printing whose every cast names
///   one spell has its announcement, its first row after its creation
///   before anything else is cast, copied or leaves the stack, under its
///   copier, as a collected copy has; only a copy with no such row before
///   `before`, its writer stopped, may lack it.
/// - Round 32a (rulings 3212-3227, review of 973fa2c76, finding 1): a
///   concealed publication is affirmative evidence of a face-down spell,
///   never a Commandeer, in an unread target's pass too
///   (`control_taker_identity_before_v1`).
/// - Round 32b-d (findings 2 to 4): no row of such a copy names the copy
///   itself, its announcement included, and no crime names it, as no copy
///   commits one. Each copy's own incarnation, a collected copy's and such
///   a copy's, is followed to its own move or cessation (`observed`), under
///   a player that could control it there, and each spell alive on the
///   stack such a copy's row names is read as a collected copy's is. A
///   copy's row imputes no crime, and a cessation with no retained arena
///   object no controller.
/// - Round 32e (finding 5): one resolving writer, one actual retarget: no
///   two retarget rows read here, a collected spell's, a spell observer's,
///   such a copy's or a read taker's, share one writer's departure, nor both
///   lie inside a resolution the history ends in (`exits`).
/// - Round 32f (finding 6): a physical parent's announcement, however
///   early, gives a copy a kept contract only when it was possible as
///   written: the run just before its publication, under its caster,
///   naming a spell alive there (`copy_parent_aim_v1`).
/// - Round 33a (rulings 3303-3315, review of 87f316456, finding 1): a
///   snapshot copy made once its physical parent left the stack keeps that
///   announcement, the targets it froze at the cast, though a retarget
///   changed the parent since; a Storm batch's copy, a chain's later link
///   and a copy of a live parent read the parent's last row, as before
///   (`copy_parent_aim_v1`).
/// - Round 33b (finding 2): a copy announces its target once. Its
///   announcement is its first row after its creation, before anything else
///   is cast, copied or leaves the stack, wherever a copy's announcement is
///   read (a collected copy's here and in the main loop, `spell_copies`',
///   and a copied parent's in `copy_parent_aim_v1`); a second row there is a
///   later run, a retarget, bound as any is.
/// - Round 33c (finding 3): a parent contract the history contradicts
///   (`copy_parent_aim_v1`'s None: a row naming the parent itself, a crime
///   no writer logs, a broken retarget or an announcement impossible as
///   written) refuses the reader, whatever the copy's own row names; only
///   a parent row or publication absent leaves the aim absent, and a copy's
///   live fresh choice is then read as before. Round 33d (finding 4): no
///   crime anywhere names a collected copy, a taker's or one of
///   `spell_copies`, before the window or the copy's creation included.
/// - Round 34a (rulings 3353-3365, review of c514db205, finding 1): a
///   snapshot copy made once its physical parent left the stack records
///   that parent's caster, as its publication names it, as the parent's
///   controller, the snapshot taken at the cast (`copy_parent_aim_v1`).
///   Round 34b (finding 2): a copy's physical parent of a printing whose
///   every cast names one target has at most one target row before its
///   publication, its announcement, whatever later row a copy reads.
///
/// Any other row of a relevant taker, or a broken rule above, contradicts
/// the history: None. Otherwise the aimed spell's possible controllers at
/// `before` and its possible histories. The aimed spell's own rows are not
/// read. Shared by `resolved_under_v1` and `aimed_under_v1`.
fn spell_takers_v1(
    state: &GameState,
    (cast_at, receipt): (usize, &crate::cast_identity_v1::ReceiptV1),
    before: usize,
) -> Option<SpellTakersV1> {
    let history = &state.engine.event_history;
    let commandeer = card_id_by_name("Commandeer");
    let misdirection = card_id_by_name("Misdirection");
    let mut spells = vec![TakenSpellV1 {
        spell: receipt.spell,
        identity: receipt.stack_item_id,
        generation: receipt.stack_zone_change_count,
        cast: cast_at,
        copy: false,
        parent_aim: None,
        parent: None,
        commandeer: None,
        relevant: true,
        controllers: vec![receipt.controller],
        aim: None,
        announced: true,
        left: false,
    }];
    // Round 27e (rulings 2572-2583, review of 1ae4efc98, finding 5): the
    // checked casts of other printings with one target
    // (`single_target_printing_v1`), never a copy, which logs no crime.
    let mut observers: Vec<StackItemId> = Vec::new();
    // Round 29d,e (rulings 2858-2869, review of 44be53ae6, findings 4 and
    // 5): the observers whose every cast names one spell
    // (`single_spell_printing_v1`), under the Standard MageZero fixtures,
    // which log that target's row: each publication's position, identity,
    // spell and caster. Round 30d (rulings 2973-2986, review of 2c7b76e25,
    // finding 4): the spell at its stack incarnation.
    let mut spell_observers: Vec<(usize, StackItemId, (ObjectId, u32), PlayerId)> = Vec::new();
    // Round 30f (rulings 2973-2986, review of 2c7b76e25, finding 6): the
    // copies of such printings, under the same fixtures: each creation's
    // position and identity, and the aim its parent had as it was made
    // (`copy_parent_aim_v1`). Round 31b,c (rulings 3062-3075, review of
    // 06fad1f02, findings 2 and 3): with the copy at its stack incarnation.
    // Round 31d (finding 4): and its copier as its writer made it
    // (`copy_creation_v1`).
    #[allow(clippy::type_complexity)]
    let mut spell_copies: Vec<(
        usize,
        StackItemId,
        (ObjectId, u32),
        Option<(ObjectId, u32)>,
        PlayerId,
    )> = Vec::new();
    for (position, event) in history
        .of_kinds_v2(&[
            EventKindV1::PublishedCastIdentityV1,
            EventKindV1::SpellCopyCreatedV1,
        ])
        .skip_while(|(position, _)| *position <= cast_at)
        .take_while(|(position, _)| *position < before)
    {
        let (spell, identity, generation, printing, controller, copied) = match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt: taker } => {
                // Round 30g (rulings 2973-2986, review of 2c7b76e25, finding
                // 7): each identity a cast here publishes was issued by the
                // allocator (`engine::next_stack_item_id`, which counts up
                // and returns the value it reached), so none is past the
                // last one issued, as a copy's below. One past it was never
                // issued: None. No order among issued values is read.
                if taker.stack_item_id.0 > state.engine.next_stack_item_id {
                    return None;
                }
                let Some(owner) = state.objects.try_get(taker.spell).map(|card| card.owner) else {
                    continue;
                };
                let Ok(Some(printing)) =
                    crate::cast_identity_v1::checked_printing(state, position, taker, owner)
                else {
                    continue;
                };
                (
                    taker.spell,
                    taker.stack_item_id,
                    taker.stack_zone_change_count,
                    printing,
                    taker.controller,
                    None,
                )
            }
            // Round 22b (rulings 2190-2199, review of 51c712437, finding 2):
            // a copy as its creation records it, its arena object keeping
            // that exact origin and its parent's printing, under the player
            // who made it, on the stack since then at one generation. Round
            // 26b (rulings 2439-2450, review of e76f918e4, finding 2): that
            // player as its writer made it (`copy_creation_v1`), a Storm
            // copy's caster even when another player owns it.
            CommittedEvent::SpellCopyCreatedV1 {
                copy,
                stack_item_id,
                origin,
            } => {
                let Some(card) = state.objects.try_get(*copy) else {
                    continue;
                };
                if card.spell_copy_origin != Some(*origin)
                    || card.card_def != origin.parent_card_def
                    || stack_item_id.0 == 0
                    || stack_item_id.0 > state.engine.next_stack_item_id
                {
                    continue;
                }
                let Some((Zone::Stack, generation)) =
                    zone_and_zcc_before(state, *copy, position + 1)
                else {
                    continue;
                };
                // Round 27a (rulings 2572-2583, review of 1ae4efc98, finding
                // 1): a creation that contradicts its writer, None.
                let (Some(copier), _) = copy_creation_v1(state, position)? else {
                    continue;
                };
                (
                    *copy,
                    *stack_item_id,
                    generation,
                    origin.parent_card_def,
                    copier,
                    Some(*origin),
                )
            }
            _ => continue,
        };
        let is_commandeer = if Some(printing) == commandeer {
            true
        } else if Some(printing) == misdirection {
            false
        } else {
            if copied.is_none() && single_target_printing_v1(printing) {
                observers.push(identity);
                if cfg!(feature = "standard-magezero-fixtures")
                    && single_spell_printing_v1(printing)
                {
                    spell_observers.push((position, identity, (spell, generation), controller));
                }
            }
            // Round 30f: a copy of a printing whose every cast names one
            // spell.
            if let Some(origin) = copied {
                if cfg!(feature = "standard-magezero-fixtures")
                    && single_spell_printing_v1(printing)
                {
                    // Round 33c (rulings 3303-3315, review of 87f316456,
                    // finding 3): a parent contract the history contradicts,
                    // None, not an absent aim.
                    spell_copies.push((
                        position,
                        identity,
                        (spell, generation),
                        copy_parent_aim_v1(state, origin, position)?,
                        controller,
                    ));
                }
            }
            continue;
        };
        let parent = copied.and_then(|origin| {
            (0..spells.len()).find(|&y| {
                spells[y].copy == origin.parent_was_copy
                    && (spells[y].spell, spells[y].generation)
                        == (origin.parent, origin.parent_stack_zone_change_count)
            })
        });
        // Round 33c: as for `spell_copies`.
        let parent_aim = match copied {
            Some(origin) => copy_parent_aim_v1(state, origin, position)?,
            None => None,
        };
        spells.push(TakenSpellV1 {
            spell,
            identity,
            generation,
            cast: position,
            copy: copied.is_some(),
            parent_aim,
            parent,
            commandeer: Some(is_commandeer),
            relevant: false,
            controllers: vec![controller],
            aim: None,
            announced: false,
            left: false,
        });
    }
    // As for a completed writer, check every collected copy, even one
    // outside the eventual chain. This includes round 33d's history-wide
    // crime exclusion. The scan below also checks incomplete prefixes.
    for created in spells
        .iter()
        .filter(|spell| spell.copy)
        .map(|spell| spell.cast)
        .chain(spell_copies.iter().map(|(created, ..)| *created))
    {
        timely_copy_v1(state, created, before)?;
    }
    // The objects each taker's target rows name, read once. Round 24a
    // (rulings 2291-2304, review of 9d93f1059, finding 1): each such row,
    // whether or not anything reads its spell below, names its target within
    // its lifetime on the stack (`stack_incarnation_live_v1`, round 23f), but
    // a copy's announcement, its first run after its creation, keeping its
    // parent's aim as the copy was made (round 24b, finding 2;
    // `standard_spell_copy::copy_snapshot_assignment_is_legal`: an unchanged
    // illegal original may remain).
    //
    // Round 25c (rulings 2365-2376, review of bc55c9bc2, finding 3): each
    // such run is also checked here as its writer leaves it, read below or
    // not, so losing the last relevance edge hides no impossible contract.
    // No row names its own spell (`engine::retarget_spell_targets_v1`
    // excludes it, as every announcement does). A run is one target row and
    // at most its crime, directly after it, under that row's player and
    // never a copy's (`engine::log_final_targeting_events` logs both under
    // the item's controller, no crime for a copy). A cast's row before its
    // publication is its announcement, the run just before it, under its
    // caster; a copy writes nothing before its creation, and its first run
    // after it, before anything else is cast, copied or leaves the stack, is
    // under its copier.
    //
    // Round 26c,d (rulings 2439-2450, review of e76f918e4, findings 3 and 4):
    // whether each collected cast was announced, and the incarnations its
    // runs name, read or not (`observed`, below).
    let mut named: Vec<Vec<ObjectId>> = vec![Vec::new(); spells.len()];
    let mut kept_contract = vec![false; spells.len()];
    let mut cast_announced = vec![false; spells.len()];
    let mut observed: Vec<(ObjectId, u32)> = Vec::new();
    // Round 27d (rulings 2572-2583, review of 1ae4efc98, finding 4): each
    // collected spell's runs after its announcement, its retargets: the
    // spell, the row and the run's player.
    let mut retargets: Vec<(usize, usize, PlayerId)> = Vec::new();
    let taker_identity =
        |identity: &StackItemId| (1..spells.len()).find(|&k| spells[k].identity == *identity);
    for i in cast_at + 2..before {
        match history.get(i) {
            Some(CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item,
                targeting_controller,
            }) => {
                let Some(k) = taker_identity(targeting_stack_item) else {
                    continue;
                };
                let aim = (*target, *target_zone_change_count);
                let taker = &spells[k];
                let run_row = |at: usize| {
                    matches!(
                        history.get(at),
                        Some(
                            CommittedEvent::Targeted { targeting_stack_item: id, .. }
                                | CommittedEvent::CrimeCommitted { targeting_stack_item: id, .. }
                        ) if id == targeting_stack_item
                    )
                };
                let crime = run_row(i + 1)
                    && matches!(
                        history.get(i + 1),
                        Some(CommittedEvent::CrimeCommitted { .. })
                    );
                let end = i + 1 + usize::from(crime);
                // A copy's first run after its creation. Round 33b (rulings
                // 3303-3315, review of 87f316456, finding 2): its first row
                // there, as `spell_copies`' announcement is: the writer logs
                // one (`standard_spell_copy`), so a second row of its
                // identity before anything else is cast, copied or leaves
                // the stack is a later run, a retarget, bound below.
                let first = taker.copy
                    && taker.cast < i
                    && !(taker.cast + 1..i).any(|at| {
                        stack_changing_v1(history.get(at))
                            || matches!(
                                history.get(at),
                                Some(CommittedEvent::Targeted {
                                    targeting_stack_item: id,
                                    ..
                                }) if id == targeting_stack_item
                            )
                    });
                let announcement = if taker.copy { first } else { i < taker.cast };
                if aim.0 == taker.spell
                    || run_row(end)
                    || (taker.copy && crime)
                    || (taker.copy && i < taker.cast)
                    || (i < taker.cast && end != taker.cast)
                    || (announcement && taker.controllers != [*targeting_controller])
                {
                    return None;
                }
                let kept = first && taker.parent_aim == Some(aim);
                let live = stack_incarnation_live_v1(state, aim, i);
                if !(kept || live) {
                    return None;
                }
                kept_contract[k] |= kept;
                named[k].push(*target);
                // Round 27f (rulings 2572-2583, review of 1ae4efc98, finding
                // 6): a copy's announcement too.
                cast_announced[k] |= announcement;
                if !announcement {
                    retargets.push((k, i, *targeting_controller));
                }
                // Round 29b (rulings 2858-2869, review of 44be53ae6, finding
                // 2): a copy's row too, when it names a spell on the stack; a
                // kept contract may name one gone, and is not read so. A
                // copied Commandeer takes control before it retargets, as a
                // cast one does, though it writes no crime, so the
                // incarnation it names is read through its departure
                // (`unread_controllers`), whatever else names it. A cast's row
                // always names a live one (above).
                if live && !observed.contains(&aim) {
                    observed.push(aim);
                }
            }
            Some(CommittedEvent::CrimeCommitted {
                player,
                targeting_stack_item,
            }) if taker_identity(targeting_stack_item).is_some() => {
                // Its own spell's target row just before it, by its player.
                if !matches!(
                    history.get(i - 1),
                    Some(CommittedEvent::Targeted {
                        targeting_stack_item: id,
                        targeting_controller,
                        ..
                    }) if id == targeting_stack_item && targeting_controller == player
                ) {
                    return None;
                }
            }
            _ => {}
        }
    }
    // Round 26c (rulings 2439-2450, review of e76f918e4, finding 3): every
    // collected cast has its announcement, read below or not: each has a
    // target, whose row the writer logs (`engine::log_final_targeting_events`).
    // Round 27f (rulings 2572-2583, review of 1ae4efc98, finding 6): every
    // collected copy too, whatever its later runs name: its writer logs its
    // first run as the copy is made (`standard_spell_copy`), before anything
    // else is cast, copied or leaves the stack. Only a copy with no such row
    // after it before `before` may lack it, as when its writer stopped at a
    // crossed meter, which logs no row.
    if (1..spells.len()).any(|k| {
        !cast_announced[k]
            && (!spells[k].copy
                || (spells[k].cast + 1..before).any(|at| stack_changing_v1(history.get(at))))
    }) {
        return None;
    }
    // Relevance, to a fixpoint: each round marks at least one more spell.
    // Round 25c (rulings 2365-2376, review of bc55c9bc2, finding 3): a read
    // copy whose announcement kept its parent's aim reads that parent too,
    // when it is collected here, so the history that made the aim is read.
    loop {
        let relevant: Vec<ObjectId> = spells
            .iter()
            .filter(|spell| spell.relevant)
            .map(|spell| spell.spell)
            .collect();
        let mut changed = false;
        for (spell, named) in spells.iter_mut().zip(&named) {
            if !spell.relevant && named.iter().any(|object| relevant.contains(object)) {
                spell.relevant = true;
                changed = true;
            }
        }
        let parents: Vec<usize> = (1..spells.len())
            .filter_map(|k| {
                spells[k]
                    .parent
                    .filter(|&y| spells[k].relevant && kept_contract[k] && !spells[y].relevant)
            })
            .collect();
        for y in parents {
            spells[y].relevant = true;
            changed = true;
        }
        if !changed {
            break;
        }
    }
    // Round 22a (rulings 2190-2199, review of 51c712437, finding 1): the
    // cast identities of Prepare copies, virtual spells cast from exile that
    // leave by their cessation alone (`prepare_copy_cast_v1`).
    let prepared: Vec<StackItemId> = history
        .of_kinds_v2(&[EventKindV1::PrepareCopyCeasedV1])
        .filter_map(|(_, event)| match event {
            CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => Some(*stack_item_id),
            _ => None,
        })
        .collect();
    // Round 27e: a Prepare copy is cast as a virtual copy.
    observers.retain(|identity| !prepared.contains(identity));
    spell_observers.retain(|(_, identity, _, _)| !prepared.contains(identity));
    // Round 28c,d (rulings 2765-2776, review of 545140d5c, findings 3 and
    // 4): an observer's crime directly after its target row is under that
    // row's player, the item's controller, as the writer logs both
    // (`engine::log_final_targeting_events`). A crime with no target row
    // before it, at a player or at a target that logs no row, is left as it
    // is. And each incarnation an observer's row names on the stack is read
    // as a collected cast's is (`observed`, below), its whole pass to
    // `before`, so the crime its runs require or forbid there is checked
    // though no taker names it.
    //
    // Round 30e (rulings 2973-2986, review of 2c7b76e25, finding 5): an
    // observer whose every cast names one spell (`spell_observers`) logs one
    // target row per run, as a collected cast does: its target row, then at
    // most its crime, never another row of its identity directly after
    // them, and before its publication only the run that ends there, its
    // announcement (below). Its crime has its own target row just before
    // it, under the same player, as a collected cast's has: its one target
    // is a spell, whose row the writer always logs. So a second
    // announcement row, or a crime standing alone, is no writer's.
    //
    // Round 31b,c (rulings 3062-3075, review of 06fad1f02, findings 2 and
    // 3): every later run of such an observer, or of such a copy, is a
    // retarget, whatever player it names, and obeys the retarget contract
    // (`retarget_bound_v1`), as a collected spell's does: so a row naming
    // its own spell, an unchanged object, a spell gone or a target gone, or
    // a row that no writer's departure follows, is refused here. A row whose
    // writer leaves at a collected spell's departure is bound to that writer
    // below (`later`): the retargeted incarnation, the row, that departure
    // and the row's player. Round 32e (rulings 3212-3227, review of
    // 973fa2c76, finding 5): every bound row, its departure None when the
    // history ends inside its writer's resolution, so that no two rows share
    // one (`exits`, below).
    #[allow(clippy::type_complexity)]
    let mut later: Vec<((ObjectId, u32), usize, Option<usize>, PlayerId)> = Vec::new();
    for i in cast_at + 2..before {
        match history.get(i) {
            // Round 30f (rulings 2973-2986, review of 2c7b76e25, finding 6):
            // a row of a copy of such a printing (`spell_copies`) names a
            // spell alive on the stack at the generation it records
            // (`stack_incarnation_live_v1`), as a collected copy's does,
            // unless it is its announcement, its first run after its
            // creation before anything else is cast, copied or leaves the
            // stack, keeping its parent's aim as the copy was made: an
            // unchanged illegal original may remain, a new choice must be
            // legal (`standard_spell_copy::copy_snapshot_assignment_is_legal`).
            // Round 31b,c: its announcement is its first row there; any
            // other is a later run.
            Some(CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item,
                targeting_controller,
            }) if spell_copies
                .iter()
                .any(|(_, identity, ..)| identity == targeting_stack_item) =>
            {
                let aim = (*target, *target_zone_change_count);
                for &(created, identity, incarnation, parent_aim, _) in &spell_copies {
                    if identity != *targeting_stack_item {
                        continue;
                    }
                    // Round 32b (rulings 3212-3227, review of 973fa2c76,
                    // finding 2): no row names its own copy, its
                    // announcement included: the copy's writer chooses its
                    // targets before the copy is on the stack, and a
                    // retarget never names the spell it changes
                    // (`engine::retarget_spell_targets_v1`), as no collected
                    // spell's row does (round 25c).
                    if aim.0 == incarnation.0 {
                        return None;
                    }
                    let announcement = created < i
                        && !(created + 1..i).any(|at| {
                            stack_changing_v1(history.get(at))
                                || matches!(
                                    history.get(at),
                                    Some(CommittedEvent::Targeted {
                                        targeting_stack_item: id,
                                        ..
                                    }) if *id == identity
                                )
                        });
                    if announcement {
                        if !(parent_aim == Some(aim) || stack_incarnation_live_v1(state, aim, i)) {
                            return None;
                        }
                    } else {
                        let exit = retarget_bound_v1(state, incarnation, identity, i, before)?;
                        later.push((incarnation, i, exit, *targeting_controller));
                    }
                }
                // Round 32d (finding 4): each spell alive on the stack such a
                // row names is read as a collected copy's is (`observed`,
                // round 29b); a kept contract naming one gone is not read
                // so. The copy logs no crime, so its row is no evidence of
                // that spell's controller (`unread_controllers` reads only
                // `writers`' runs so).
                if stack_incarnation_live_v1(state, aim, i) && !observed.contains(&aim) {
                    observed.push(aim);
                }
            }
            // Round 32c (finding 3): no copy commits a crime. Round 33d
            // (rulings 3303-3315, review of 87f316456, finding 4): a crime
            // naming such a copy is refused before this scan, wherever it
            // stands, so none reaches it.
            Some(CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item,
                targeting_controller,
            }) if observers.contains(targeting_stack_item) => {
                if matches!(
                    history.get(i + 1),
                    Some(CommittedEvent::CrimeCommitted { player, targeting_stack_item: id })
                        if id == targeting_stack_item && player != targeting_controller
                ) {
                    return None;
                }
                if let Some(&(published, _, incarnation, _)) = spell_observers
                    .iter()
                    .find(|(_, identity, ..)| identity == targeting_stack_item)
                {
                    let run_row = |at: usize| {
                        matches!(
                            history.get(at),
                            Some(
                                CommittedEvent::Targeted { targeting_stack_item: id, .. }
                                    | CommittedEvent::CrimeCommitted { targeting_stack_item: id, .. }
                            ) if id == targeting_stack_item
                        )
                    };
                    let crime = run_row(i + 1)
                        && matches!(
                            history.get(i + 1),
                            Some(CommittedEvent::CrimeCommitted { .. })
                        );
                    let end = i + 1 + usize::from(crime);
                    if run_row(end) || (i < published && end != published) {
                        return None;
                    }
                    // Round 31b,c: a run after its publication, a retarget.
                    if published < i {
                        let exit = retarget_bound_v1(
                            state,
                            incarnation,
                            *targeting_stack_item,
                            i,
                            before,
                        )?;
                        later.push((incarnation, i, exit, *targeting_controller));
                    }
                }
                let aim = (*target, *target_zone_change_count);
                if !observed.contains(&aim) && stack_incarnation_live_v1(state, aim, i) {
                    observed.push(aim);
                }
            }
            Some(CommittedEvent::CrimeCommitted {
                player,
                targeting_stack_item,
            }) if spell_observers
                .iter()
                .any(|(_, identity, ..)| identity == targeting_stack_item) =>
            {
                if !matches!(
                    i.checked_sub(1).and_then(|at| history.get(at)),
                    Some(CommittedEvent::Targeted {
                        targeting_stack_item: id,
                        targeting_controller,
                        ..
                    }) if id == targeting_stack_item && targeting_controller == player
                ) {
                    return None;
                }
            }
            _ => {}
        }
    }
    // Round 29d,e (rulings 2858-2869, review of 44be53ae6, findings 4 and
    // 5): each such observer's announcement is the run just before its
    // publication, under its caster, as the writer logs it
    // (`engine::log_final_targeting_events`, then `cast_identity_v1::publish`,
    // nothing between): its target row naming its cast's identity, then at
    // most its crime. The row names another spell on the stack at the
    // generation it records, alive there (`stack_incarnation_live_v1`), the
    // one target its kind binds to the stack zone. So no crime stands alone
    // before its publication, and the row that the crime and the observed
    // spell's pass read above is its own. Its later runs, its retargets,
    // are read as above.
    for &(published, identity, (spell, _), caster) in &spell_observers {
        let crime = matches!(
            published.checked_sub(1).and_then(|at| history.get(at)),
            Some(CommittedEvent::CrimeCommitted {
                player,
                targeting_stack_item,
            }) if *player == caster && *targeting_stack_item == identity
        );
        let announced = published
            .checked_sub(1 + usize::from(crime))
            .is_some_and(|row| match history.get(row) {
                Some(CommittedEvent::Targeted {
                    target,
                    target_zone_change_count,
                    targeting_stack_item,
                    targeting_controller,
                }) => {
                    *targeting_stack_item == identity
                        && *targeting_controller == caster
                        && *target != spell
                        && stack_incarnation_live_v1(
                            state,
                            (*target, *target_zone_change_count),
                            row,
                        )
                }
                _ => false,
            });
        if !announced {
            return None;
        }
    }
    // Round 31d (rulings 3062-3075, review of 06fad1f02, finding 4): each
    // copy of such a printing (`spell_copies`) has its announcement, read
    // or not, as a collected copy has (round 27f, and its copier, round
    // 22b): its writer makes it under its copier and logs its one target's
    // row under that player before anything else is cast, copied or leaves
    // the stack (`standard_spell_copy`, which sets the copy's controller
    // before logging; `engine::finish_spell_copy_targets`), so control of it
    // cannot change first. Its first row after its creation, before any such
    // row, names its copier as `copy_creation_v1` binds it, and a later run,
    // after such a row, never stands for it: it is a retarget (above). Only
    // a copy with no such row before `before` may lack it, as when its
    // writer stopped at a crossed meter, which logs no row. Read by
    // position: no identity implies a time.
    for &(created, identity, _, _, copier) in &spell_copies {
        let first = (created + 1..before).find(|&at| {
            stack_changing_v1(history.get(at))
                || matches!(
                    history.get(at),
                    Some(CommittedEvent::Targeted {
                        targeting_stack_item,
                        ..
                    }) if *targeting_stack_item == identity
                )
        });
        match first.and_then(|at| history.get(at)) {
            None => {}
            Some(CommittedEvent::Targeted {
                targeting_controller,
                ..
            }) if *targeting_controller == copier => {}
            Some(_) => return None,
        }
    }
    // Round 23d (rulings 2257-2266, review of dc0c75a3b, finding 4): the
    // player a read copy resolved under, its arena object's controller,
    // which `engine::gain_control_of_spell_v1` keeps with its stack item's,
    // when that is one of its possible controllers.
    let arena_controller = |spell: &TakenSpellV1| {
        state
            .objects
            .try_get(spell.spell)
            .map(|card| card.controller)
            .filter(|player| spell.controllers.contains(player))
    };
    // Whether a spell cast or copied after `own`, from the row `start` (just
    // past its own cast marker or creation), is still on the stack at the
    // row `at`. A physical spell leaves by its move, a Prepare copy by its
    // cessation naming the identity published just before its cast, and a
    // copy by its cessation naming the copy and its identity or its move off
    // the stack (round 24d). The one covering test, for a taker's removal and
    // for the return itself (round 24d,e, below). Round 25b (rulings
    // 2365-2376, review of bc55c9bc2, finding 2): a physical spell leaves
    // only by its move off the stack incarnation its cast made, as the
    // receipt just before its marker records it, or else as the history
    // rebuilds it just after the marker: from the stack, not back onto it,
    // at that generation. A move from another zone or generation, or no
    // incarnation read, leaves it covering.
    let covered = |own: ObjectId, start: usize, at: usize| {
        (start..at).any(|q| match history.get(q) {
            Some(CommittedEvent::SpellCast { spell, .. }) if *spell != own => {
                let published = match q.checked_sub(1).and_then(|p| history.get(p)) {
                    Some(CommittedEvent::PublishedCastIdentityV1 { receipt }) => Some(receipt),
                    _ => None,
                };
                let identity = published.map(|receipt| receipt.stack_item_id);
                let virtual_cast = identity.is_some_and(|id| prepared.contains(&id));
                let incarnation = published
                    .filter(|receipt| receipt.spell == *spell)
                    .map(|receipt| receipt.stack_zone_change_count)
                    .or_else(|| match zone_and_zcc_before(state, *spell, q + 1) {
                        Some((Zone::Stack, generation)) => Some(generation),
                        _ => None,
                    });
                !(q + 1..at).any(|m| match history.get(m) {
                    Some(CommittedEvent::ZoneChange {
                        object,
                        from: Zone::Stack,
                        to,
                        ..
                    }) => {
                        !virtual_cast
                            && object == spell
                            && *to != Zone::Stack
                            && incarnation.is_some_and(|generation| {
                                zone_and_zcc_before(state, *spell, m)
                                    == Some((Zone::Stack, generation))
                            })
                    }
                    Some(CommittedEvent::PrepareCopyCeasedV1 { stack_item_id }) => {
                        virtual_cast && identity == Some(*stack_item_id)
                    }
                    _ => false,
                })
            }
            Some(CommittedEvent::SpellCopyCreatedV1 { copy, .. }) if *copy != own => {
                spell_copy_outstanding_v1(state, q, at)
            }
            _ => false,
        })
    };
    // Round 25e,f (rulings 2365-2376, review of bc55c9bc2, findings 5 and
    // 6): the possible controllers, at the row `at`, of the stack
    // incarnation `target` that no read spell tracks, in one bounded forward
    // pass from its origin, with no recursion. Its origin is the latest one
    // at that incarnation before `at`: a checked published cast, its caster;
    // or a copy's creation, the arena copy keeping that exact origin, its
    // copier as its writer made it (`copy_creation_v1`, round 26b, rulings
    // 2439-2450, review of e76f918e4, finding 2: a Storm copy's caster, not
    // its owner), whoever controls it since. After it:
    // - a copy's creation from it records its controller then, the source
    //   contract's (round 25d), which must be possible and is then the only
    //   one. Round 26a (finding 1): only a record that is evidence of it
    //   (`copy_creation_v1`); a Storm copy records the caster as the cast
    //   froze it, even after a transfer. Round 27b,c (rulings 2572-2583,
    //   review of 1ae4efc98, findings 2 and 3): every such record, whomever
    //   it names, as for a read spell; a contradicted creation, None;
    // - only a Commandeer's resolution passes control
    //   (`E7bOpV1::CommandeerV1`): a Commandeer, cast or copied
    //   (`control_taker_identity_before_v1`), whose last target row names
    //   `target` and which leaves, by its move off its own stack incarnation
    //   or by its cessation, with nothing cast or copied after it still
    //   above it (`covered`), may have resolved; it adds its resolver, its
    //   departure's controller or the arena copy's, keeping the alternative
    //   that it was countered. One still waiting, removed under a later
    //   spell or aimed away adds nothing, nor does any other spell or an
    //   ability;
    // - round 26d (rulings 2439-2450, review of e76f918e4, finding 4): a run
    //   of a collected cast (`writers`) naming `target` while it is on the
    //   stack at that incarnation is evidence of its controller then: the
    //   writer logs the crime exactly when that controller is not the run's
    //   player (`engine::targets_commit_crime`), Commandeer and Misdirection
    //   each having one target. Only the players that fit stay, so each
    //   later run is read against every earlier one, a possible transfer
    //   alone adding a player back; a retarget that transfers nothing adds
    //   none. Round 27e (rulings 2572-2583, review of 1ae4efc98, finding
    //   5): a run of an observer, a checked cast of another printing with
    //   one target in every form (`single_target_printing_v1`), alike;
    // - round 28b (rulings 2765-2776, review of 545140d5c, finding 2): its
    //   own target row on the stack, under its controller then, which is
    //   then the only one; a Commandeer's retarget of it, written before
    //   that Commandeer's departure adds its resolver, is read against that
    //   departure. Round 29c (rulings 2858-2869, review of 44be53ae6,
    //   finding 3): a departure that could be a resolution, not covered;
    // - round 26e (finding 5): its own departure ends it, under the player
    //   it records, which must be possible: a physical spell's move off that
    //   incarnation, or a copy's move or its cessation, under its arena
    //   object's controller, kept from its time on the stack (the arena
    //   object of a copy that moved, a permanent's, may change since).
    // Some(None) when no origin is read there, or a copy that may have
    // resolved under a player this pass cannot read; None when the evidence
    // contradicts itself.
    //
    // Round 26d: the collected casts, read or not, but Prepare copies, which
    // are cast as virtual copies. Round 27e: and the observers.
    let writers: Vec<StackItemId> = (1..spells.len())
        .filter(|&k| !spells[k].copy && !prepared.contains(&spells[k].identity))
        .map(|k| spells[k].identity)
        .chain(observers.iter().copied())
        .collect();
    let unread_controllers = |target: (ObjectId, u32),
                              at: usize|
     -> Option<Option<Vec<PlayerId>>> {
        let (object, generation) = target;
        let mut origin = None;
        for (position, event) in history
            .of_kinds_v2(&[
                EventKindV1::PublishedCastIdentityV1,
                EventKindV1::SpellCopyCreatedV1,
            ])
            .take_while(|(position, _)| *position < at)
        {
            match event {
                CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if (receipt.spell, receipt.stack_zone_change_count) == target =>
                {
                    let proved = state.objects.try_get(object).is_some_and(|card| {
                        crate::cast_identity_v1::checked_printing(
                            state, position, receipt, card.owner,
                        )
                        .is_ok()
                    });
                    origin = Some((
                        position,
                        None,
                        receipt.stack_item_id,
                        proved.then_some(receipt.controller),
                    ));
                }
                CommittedEvent::SpellCopyCreatedV1 {
                    copy,
                    stack_item_id,
                    origin: made,
                } if *copy == object => {
                    let kept = state.objects.try_get(object).is_some_and(|card| {
                        card.spell_copy_origin == Some(*made)
                            && zone_and_zcc_before(state, object, position + 1)
                                == Some((Zone::Stack, generation))
                    });
                    // Round 27a (rulings 2572-2583, review of 1ae4efc98,
                    // finding 1): a creation that contradicts its writer,
                    // None.
                    let copier = if kept {
                        // This observes control, not a target. A copy can
                        // have begun on an ability or a player.
                        copy_announcement_v1(state, position, before)?;
                        copy_creation_v1(state, position)?.0
                    } else {
                        None
                    };
                    origin = Some((position, Some(*stack_item_id), *stack_item_id, copier));
                }
                _ => {}
            }
        }
        // Round 28b (rulings 2765-2776, review of 545140d5c, finding 2): its
        // own identity too, its cast's or its creation's.
        let Some((start, identity, own, Some(first))) = origin else {
            return Some(None);
        };
        // A copy's identity, its creation's.
        let copied = identity.is_some();
        let mut possible = vec![first];
        // Each identity's last target row so far.
        let mut aims: Vec<(StackItemId, (ObjectId, u32))> = Vec::new();
        for m in start + 1..at {
            match history.get(m) {
                Some(CommittedEvent::Targeted {
                    target: named,
                    target_zone_change_count,
                    targeting_stack_item,
                    targeting_controller,
                }) => {
                    let aim = (*named, *target_zone_change_count);
                    match aims.iter_mut().find(|(id, _)| id == targeting_stack_item) {
                        Some((_, last)) => *last = aim,
                        None => aims.push((*targeting_stack_item, aim)),
                    }
                    // Round 26d: a collected cast's run naming it on the
                    // stack, its crime directly after its target row.
                    if aim == target
                        && writers.contains(targeting_stack_item)
                        && zone_and_zcc_before(state, object, m) == Some((Zone::Stack, generation))
                    {
                        let crime = matches!(
                            history.get(m + 1),
                            Some(CommittedEvent::CrimeCommitted {
                                targeting_stack_item: id,
                                ..
                            }) if id == targeting_stack_item
                        );
                        possible.retain(|player| (player != targeting_controller) == crime);
                        if possible.is_empty() {
                            return None;
                        }
                    }
                    // Round 28b (rulings 2765-2776, review of 545140d5c,
                    // finding 2): its own target row on the stack, a copy's
                    // announcement or a retarget, is logged under its
                    // controller then (`engine::log_final_targeting_events`),
                    // which is then the only one. A Commandeer's resolution
                    // writes the retarget of the spell it takes under the
                    // player it takes it for, before its departure adds that
                    // player: the next row to cast, copy or remove a spell is
                    // then that Commandeer's departure or cessation, aimed at
                    // this spell, under that player. Any other row under a
                    // player who cannot control it contradicts the history; a
                    // history ending before that row leaves it unread. Round
                    // 29c (rulings 2858-2869, review of 44be53ae6, finding 3):
                    // and that Commandeer could have resolved there, nothing
                    // cast or copied after it still above it (`covered`), its
                    // identity its cast's at the incarnation it leaves or its
                    // copy's creation's; a covered one was removed, not
                    // resolved, and wrote nothing.
                    if *targeting_stack_item == own
                        && zone_and_zcc_before(state, object, m) == Some((Zone::Stack, generation))
                    {
                        if !possible.contains(targeting_controller) {
                            let Some(next) =
                                (m + 1..history.len()).find(|&w| stack_changing_v1(history.get(w)))
                            else {
                                return Some(None);
                            };
                            // Its identity, the player it resolved for, and
                            // whether it could have resolved.
                            let taker = match history.get(next) {
                                Some(CommittedEvent::ZoneChange {
                                    object: moved,
                                    from: Zone::Stack,
                                    to,
                                    controller_before,
                                }) if *to != Zone::Stack => history
                                    .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
                                    .take_while(|(position, _)| *position < next)
                                    .filter_map(|(position, event)| match event {
                                        CommittedEvent::PublishedCastIdentityV1 { receipt }
                                            if receipt.spell == *moved =>
                                        {
                                            Some((
                                                position,
                                                receipt.stack_item_id,
                                                receipt.stack_zone_change_count,
                                            ))
                                        }
                                        _ => None,
                                    })
                                    .last()
                                    .filter(|&(_, _, stacked)| {
                                        zone_and_zcc_before(state, *moved, next)
                                            == Some((Zone::Stack, stacked))
                                    })
                                    .map(|(cast, taker, _)| {
                                        (
                                            taker,
                                            Some(*controller_before),
                                            !covered(*moved, cast + 2, next),
                                        )
                                    }),
                                Some(CommittedEvent::SpellCopyCeasedV1 {
                                    copy,
                                    stack_item_id,
                                }) => history
                                    .of_kinds_v2(&[EventKindV1::SpellCopyCreatedV1])
                                    .take_while(|(position, _)| *position < next)
                                    .find_map(|(position, event)| match event {
                                        CommittedEvent::SpellCopyCreatedV1 {
                                            copy: made,
                                            stack_item_id: identity,
                                            ..
                                        } if made == copy && identity == stack_item_id => {
                                            Some(position)
                                        }
                                        _ => None,
                                    })
                                    .map(|created| {
                                        (
                                            *stack_item_id,
                                            state
                                                .objects
                                                .try_get(*copy)
                                                .map(|card| card.controller),
                                            !covered(*copy, created + 1, next),
                                        )
                                    }),
                                _ => None,
                            };
                            if !taker.is_some_and(|(taker, resolver, resolved)| {
                                resolved
                                    && resolver == Some(*targeting_controller)
                                    && aims.contains(&(taker, target))
                                    && control_taker_identity_before_v1(state, taker, target, next)
                            }) {
                                return None;
                            }
                        }
                        possible = vec![*targeting_controller];
                    }
                }
                Some(CommittedEvent::SpellCopyCreatedV1 { origin: made, .. })
                    if made.parent_was_copy == copied
                        && (made.parent, made.parent_stack_zone_change_count) == target =>
                {
                    // Round 27b,c (rulings 2572-2583, review of 1ae4efc98,
                    // findings 2 and 3): any record that is evidence, as
                    // for a read spell below, whomever it names.
                    if copy_creation_v1(state, m)?.1.is_some() {
                        possible.retain(|player| *player == made.parent_controller);
                        if possible.is_empty() {
                            return None;
                        }
                    }
                }
                // Round 26e: its own departure, a move off that incarnation.
                Some(CommittedEvent::ZoneChange {
                    object: moved,
                    from: Zone::Stack,
                    to,
                    controller_before,
                }) if *moved == object
                    && *to != Zone::Stack
                    && zone_and_zcc_before(state, object, m) == Some((Zone::Stack, generation)) =>
                {
                    return possible
                        .contains(controller_before)
                        .then(|| Some(vec![*controller_before]));
                }
                // Round 26e: a copy's cessation, under its arena object's
                // controller when that object is still the ceased copy.
                Some(CommittedEvent::SpellCopyCeasedV1 {
                    copy,
                    stack_item_id,
                }) if *copy == object && identity == Some(*stack_item_id) => {
                    let retained = state
                        .objects
                        .try_get(object)
                        .filter(|card| {
                            card.zone == Zone::Stack && card.zone_change_count == generation
                        })
                        .map(|card| card.controller);
                    return match retained {
                        Some(player) => possible.contains(&player).then(|| Some(vec![player])),
                        None => Some(Some(possible)),
                    };
                }
                Some(CommittedEvent::ZoneChange {
                    object: moved,
                    from: Zone::Stack,
                    to,
                    controller_before,
                }) if *to != Zone::Stack
                    && aims.iter().any(|(_, aim)| *aim == target)
                    && !possible.contains(controller_before) =>
                {
                    // The leaving spell's own cast and identity at the
                    // incarnation it leaves.
                    let cast = history
                        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
                        .take_while(|(position, _)| *position < m)
                        .filter_map(|(position, event)| match event {
                            CommittedEvent::PublishedCastIdentityV1 { receipt }
                                if receipt.spell == *moved =>
                            {
                                Some((
                                    position,
                                    receipt.stack_item_id,
                                    receipt.stack_zone_change_count,
                                ))
                            }
                            _ => None,
                        })
                        .last();
                    if let Some((cast_at, identity, stacked)) = cast {
                        if aims.contains(&(identity, target))
                            && zone_and_zcc_before(state, *moved, m) == Some((Zone::Stack, stacked))
                            && control_taker_identity_before_v1(state, identity, target, m)
                            && !covered(*moved, cast_at + 2, m)
                        {
                            possible.push(*controller_before);
                        }
                    }
                }
                Some(CommittedEvent::SpellCopyCeasedV1 {
                    copy,
                    stack_item_id,
                }) if aims.contains(&(*stack_item_id, target))
                    && control_taker_identity_before_v1(state, *stack_item_id, target, m) =>
                {
                    let created = history
                        .of_kinds_v2(&[EventKindV1::SpellCopyCreatedV1])
                        .take_while(|(position, _)| *position < m)
                        .find_map(|(position, event)| match event {
                            CommittedEvent::SpellCopyCreatedV1 {
                                copy: made,
                                stack_item_id: identity,
                                ..
                            } if made == copy && identity == stack_item_id => Some(position),
                            _ => None,
                        });
                    // A copy that may have resolved under a player this
                    // pass cannot read leaves the target unread.
                    let resolver = state.objects.try_get(*copy).map(|card| card.controller);
                    let (Some(created), Some(resolver)) = (created, resolver) else {
                        return Some(None);
                    };
                    if !covered(*copy, created + 1, m) && !possible.contains(&resolver) {
                        possible.push(resolver);
                    }
                }
                _ => {}
            }
        }
        Some(Some(possible))
    };
    // The relevant taker `found` picks.
    fn taker_of(spells: &[TakenSpellV1], found: impl Fn(&TakenSpellV1) -> bool) -> Option<usize> {
        (1..spells.len()).find(|&k| spells[k].relevant && found(&spells[k]))
    }
    // The first row after a spell's cast marker, or after a copy's creation.
    fn start_of(spell: &TakenSpellV1) -> usize {
        spell.cast + if spell.copy { 1 } else { 2 }
    }
    // Round 26c-e (rulings 2439-2450, review of e76f918e4, findings 3 to 5):
    // each incarnation a collected cast's run names, read or not, that no
    // read spell tracks, its whole pass to `before` consistent: every such
    // run's crime, its creations, transfers and its own departure or
    // cessation. A read spell's are checked below, as every run naming it is
    // a read taker's.
    //
    // Round 30d (rulings 2973-2986, review of 2c7b76e25, finding 4): and
    // each collected cast's own incarnation, and each spell observer's, so
    // that one nothing reads or names is followed to its own departure as
    // well, under a player that could control it then: its caster, unless a
    // Commandeer's resolution passed it, which a row naming it shows. The
    // aimed spell is read below.
    //
    // Round 32d (rulings 3212-3227, review of 973fa2c76, finding 4): and
    // each copy's own incarnation, a collected copy's and each copy of a
    // printing whose every cast names one spell (`spell_copies`), followed
    // from its creation under its copier to its own move or cessation. Its
    // cessation is under its arena object's controller when that object is
    // still the ceased copy, which must be possible there; with no such
    // object it imputes none, and the copy's own rows impute no crime.
    for incarnation in (1..spells.len())
        .map(|k| (spells[k].spell, spells[k].generation))
        .chain(
            spell_observers
                .iter()
                .map(|&(_, _, incarnation, _)| incarnation),
        )
        .chain(
            spell_copies
                .iter()
                .map(|&(_, _, incarnation, _, _)| incarnation),
        )
    {
        if !observed.contains(&incarnation) {
            observed.push(incarnation);
        }
    }
    for &target in &observed {
        let tracked = spells
            .iter()
            .any(|spell| spell.relevant && (spell.spell, spell.generation) == target);
        if !tracked {
            unread_controllers(target, before)?;
        }
    }
    // Round 27d (rulings 2572-2583, review of 1ae4efc98, finding 4): each
    // retarget of a collected spell that nothing reads is written by the next
    // spell to leave (`stack_changing_v1`), under the player it writes it
    // for, as a read taker's is below: a Commandeer, resolving, writes it
    // under the player it resolved for (its departure's, or its arena
    // copy's), a Misdirection under the retargeted spell's controller, which
    // must be possible there (`unread_controllers`). A writer that is not
    // collected, the spell itself, or none before `before`, leaves it as it
    // is. Round 29c (rulings 2858-2869, review of 44be53ae6, finding 3): as
    // the read path below requires of a read taker's writer, a collected
    // writer's last target row before the retarget names that spell's
    // incarnation, and it could have resolved there, nothing cast or copied
    // after it still above it (`covered`); a covered writer was removed, not
    // resolved, and wrote nothing. Only a Commandeer or a Misdirection, cast
    // or copied, both collected, retargets a spell
    // (`engine::retarget_spell_targets_v1`).
    //
    // Round 30a-c (rulings 2973-2986, review of 2c7b76e25, findings 1 to 3):
    // the read path's retarget contract, though the retargeted spell never
    // names the aimed one. That spell is still on the stack at that
    // incarnation (`stack_incarnation_live_v1`; the writer finds it there or
    // fails), and the row changes its aim, its last target row before naming
    // something else (an unchanged target writes no row). The next spell to
    // leave is the writer: a collected one, checked as before, or one this
    // reader does not collect (`uncollected_writer_exit_v1`), which is left
    // as it is. Anything else leaving there, such as a Dark Ritual cast
    // between the writer's aim and its departure, or the spell itself,
    // explains nothing. None before `before` still leaves it as it is.
    //
    // Round 31b,c (rulings 3062-3075, review of 06fad1f02, findings 2 and
    // 3): one contract for every retarget read here, a collected spell's
    // that nothing reads and each later run of a spell observer whose every
    // cast names one spell or of a copy of such a spell (`later`), read or
    // not. Its history part, the spells alive, a changed object (the writer
    // compares target objects), the new target alive and a possible
    // writer's departure next, is `retarget_bound_v1`. A writer collected
    // here is then bound as the read path below binds a read taker's
    // (`written`): cast or copied before the row, not the retargeted spell
    // itself, its last target row before it naming that incarnation, able to
    // resolve there (not `covered`), and writing under the player it
    // resolved for (a Commandeer: its departure's, or its arena copy's) or
    // under the retargeted spell's controller, which must be possible there
    // (a Misdirection; `unread_controllers`). A writer this reader does not
    // collect leaves the row as it is.
    let written =
        |own: (ObjectId, u32), at: usize, next: usize, player: PlayerId| -> Option<bool> {
            let writer = match history.get(next) {
                Some(CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Stack,
                    controller_before,
                    ..
                }) => (1..spells.len())
                    .find(|&r| {
                        !spells[r].copy
                            && spells[r].spell == *object
                            && spells[r].cast < at
                            && zone_and_zcc_before(state, *object, next)
                                == Some((Zone::Stack, spells[r].generation))
                    })
                    .map(|r| (r, Some(*controller_before))),
                Some(CommittedEvent::SpellCopyCeasedV1 {
                    copy,
                    stack_item_id,
                }) => (1..spells.len())
                    .find(|&r| {
                        spells[r].copy
                            && spells[r].spell == *copy
                            && spells[r].identity == *stack_item_id
                            && spells[r].cast < at
                    })
                    .map(|r| (r, state.objects.try_get(*copy).map(|card| card.controller))),
                _ => None,
            };
            let Some((r, resolver)) = writer else {
                return Some(true);
            };
            let aimed = (cast_at + 2..at).rev().find_map(|m| match history.get(m) {
                Some(CommittedEvent::Targeted {
                    target,
                    target_zone_change_count,
                    targeting_stack_item,
                    ..
                }) if *targeting_stack_item == spells[r].identity => {
                    Some((*target, *target_zone_change_count))
                }
                _ => None,
            });
            if (spells[r].spell, spells[r].generation) == own
                || aimed != Some(own)
                || covered(spells[r].spell, start_of(&spells[r]), next)
            {
                return Some(false);
            }
            Some(if spells[r].commandeer == Some(true) {
                resolver.is_none_or(|resolver| resolver == player)
            } else {
                unread_controllers(own, at)?.is_none_or(|possible| possible.contains(&player))
            })
        };
    // Round 32e (rulings 3212-3227, review of 973fa2c76, finding 5): one
    // resolving writer, one actual retarget. A Commandeer or a Misdirection
    // changes the target of the one spell it names once as it resolves
    // (`engine::retarget_spell_targets_v1`), and every spell whose retarget
    // is read here has one target, so its run is one row; then it leaves.
    // So each departure explains at most one retarget row read here, this
    // loop's, `later`'s or a read taker's below, whatever lies between them
    // (`exits`). Two rows inside a resolution the history ends in share that
    // one writer too. A genuine repeat has its own writer and departure
    // each.
    let mut exits: Vec<Option<usize>> = Vec::new();
    for &(k, at, player) in &retargets {
        if spells[k].relevant {
            continue;
        }
        let own = (spells[k].spell, spells[k].generation);
        let exit = retarget_bound_v1(state, own, spells[k].identity, at, before)?;
        if exits.contains(&exit) {
            return None;
        }
        exits.push(exit);
        let Some(next) = exit else {
            continue;
        };
        if !written(own, at, next, player)? {
            return None;
        }
    }
    for &(own, at, exit, player) in &later {
        if exits.contains(&exit) {
            return None;
        }
        exits.push(exit);
        let Some(next) = exit else {
            continue;
        };
        if !written(own, at, next, player)? {
            return None;
        }
    }
    // Round 22c: the aimed spell's possible histories, at first its caster
    // and its cast's own target.
    let mut outcomes: Vec<(PlayerId, Option<usize>)> = vec![(receipt.controller, None)];
    let mut i = cast_at + 2;
    while i < before {
        let row = history.get(i)?;
        let identity = match row {
            CommittedEvent::Targeted {
                targeting_stack_item,
                ..
            }
            | CommittedEvent::CrimeCommitted {
                targeting_stack_item,
                ..
            } => Some(*targeting_stack_item),
            _ => None,
        };
        if let Some(k) =
            identity.and_then(|id| taker_of(&spells, |spell: &TakenSpellV1| spell.identity == id))
        {
            // One run: its target row, then at most its crime, by one player.
            let CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_controller: controller,
                ..
            } = row
            else {
                return None;
            };
            let aim = (*target, *target_zone_change_count);
            let ours = |at: usize| {
                matches!(
                    history.get(at),
                    Some(
                        CommittedEvent::Targeted { targeting_stack_item, .. }
                            | CommittedEvent::CrimeCommitted { targeting_stack_item, .. }
                    ) if *targeting_stack_item == spells[k].identity
                )
            };
            let mut end = i + 1;
            if let Some(CommittedEvent::CrimeCommitted { player, .. }) = history.get(end) {
                if ours(end) {
                    if player != controller {
                        return None;
                    }
                    end += 1;
                }
            }
            let taker = &spells[k];
            // Round 22b: a cast is announced just before its publication; a
            // copy by its first run after its creation, before anything
            // else is cast, copied, or leaves the stack
            // (`standard_spell_copy::materialize_copy_snapshot`).
            let announcement = !taker.announced
                && if taker.copy {
                    taker.cast < i
                        && !(taker.cast + 1..i).any(|at| stack_changing_v1(history.get(at)))
                } else {
                    end == taker.cast
                };
            // Round 21d (rulings 2054-2063, review of 11fce7756, finding
            // 4): its target on the stack at the generation the row names
            // (round 23f, finding 6, within its lifetime; round 24a, checked
            // above for every collected spell's row, a copy's kept contract
            // excepted, round 23b and 24b), and its crime as the writer
            // decides it (`engine::targets_commit_crime`) for a read spell
            // whose possible controllers settle it: logged when none of them
            // is this player, never when this player is the only one.
            if ours(end) {
                return None;
            }
            // Round 22d (rulings 2190-2199, review of 51c712437, finding 4):
            // no row names its own spell (`engine::retarget_spell_targets_v1`
            // excludes it, as every announcement does). Round 22b bound a
            // row naming a read copy to the copy's time on the stack; round
            // 23f binds every virtual spell so, above.
            if aim.0 == spells[k].spell {
                return None;
            }
            let crime = end == i + 2;
            // Round 22b: a copy never writes a crime
            // (`engine::log_final_targeting_events`).
            if spells[k].copy && crime {
                return None;
            }
            // Round 24g: a read target's possible controllers this run's
            // crime leaves, applied once its own checks below are done.
            let mut narrowed: Option<(usize, Vec<PlayerId>)> = None;
            if !spells[k].copy {
                // The target's possible controllers: a read spell's, or,
                // round 22e (finding 5), an unread spell's, read from its
                // origin (round 23g, finding 7: an ability takes no spell;
                // round 24h, finding 8: nor any spell but a Commandeer).
                // Round 25e,f (rulings 2365-2376, review of bc55c9bc2,
                // findings 5 and 6): by the shared pass `unread_controllers`
                // above, a copy's origin included, which tells a Commandeer
                // that could have resolved from one still waiting, removed or
                // aimed away. Otherwise unread.
                let tracked = (0..spells.len()).find(|&y| {
                    spells[y].relevant
                        && !spells[y].left
                        && (spells[y].spell, spells[y].generation) == aim
                });
                let possible = match tracked {
                    Some(y) => Some(spells[y].controllers.clone()),
                    None => unread_controllers(aim, i)?,
                };
                // Round 24g (rulings 2291-2304, review of 9d93f1059, finding
                // 7): the writer logs the crime exactly when the target's
                // controller is not this player (`engine::targets_commit_crime`),
                // so only the possible controllers that fit this run remain,
                // none refusing. A read target keeps them from here on, its
                // possible histories with them, until a possible transfer
                // adds a player again.
                if let Some(possible) = possible {
                    let consistent: Vec<PlayerId> = possible
                        .into_iter()
                        .filter(|player| (*player != *controller) == crime)
                        .collect();
                    if consistent.is_empty() {
                        return None;
                    }
                    narrowed = tracked.map(|y| (y, consistent));
                }
            }
            if announcement {
                // Its announcement, under its caster or copier.
                if taker.controllers != [*controller] {
                    return None;
                }
                spells[k].announced = true;
            } else if taker.announced && taker.cast < i && !taker.left {
                // A retarget, inside the resolution of the next spell to
                // leave, a relevant taker aimed at it that could resolve.
                let next = (end..before).find(|&at| stack_changing_v1(history.get(at)))?;
                // Round 32e (finding 5): a departure no other retarget row
                // read here has used (`exits`).
                if exits.contains(&Some(next)) {
                    return None;
                }
                exits.push(Some(next));
                // Round 22b: a physical writer leaves by its move, under
                // the player it resolved for; a copy by its cessation,
                // naming the copy and its identity, which records no
                // controller. Round 23d (finding 4): a copy resolved under
                // its arena object's controller, the same player for each
                // of its retargets and its cessation.
                let (r, resolver) = match history.get(next) {
                    Some(CommittedEvent::ZoneChange {
                        object,
                        from: Zone::Stack,
                        controller_before,
                        ..
                    }) => (
                        taker_of(&spells, |spell: &TakenSpellV1| {
                            !spell.copy && spell.spell == *object && spell.cast < i && !spell.left
                        })?,
                        *controller_before,
                    ),
                    Some(CommittedEvent::SpellCopyCeasedV1 {
                        copy,
                        stack_item_id,
                    }) => {
                        let r = taker_of(&spells, |spell: &TakenSpellV1| {
                            spell.copy
                                && spell.spell == *copy
                                && spell.identity == *stack_item_id
                                && spell.cast < i
                                && !spell.left
                        })?;
                        (r, arena_controller(&spells[r])?)
                    }
                    _ => return None,
                };
                let redirector = &spells[r];
                // A Commandeer writes it under its own controller, a
                // Misdirection under the retargeted spell's.
                let written = if redirector.commandeer == Some(true) {
                    resolver == *controller
                } else {
                    taker.controllers.contains(controller)
                };
                // Round 21d: aimed at this taker's own stack incarnation, and
                // a changed aim (an unchanged one writes no row). Round 31b,c
                // (rulings 3062-3075, review of 06fad1f02, findings 2 and 3):
                // the writer compares target objects
                // (`engine::retarget_spell_targets_v1`), so the same object at
                // another generation is no change either.
                if r == k
                    || redirector.aim != Some((taker.spell, taker.generation))
                    || taker.aim.is_some_and(|(object, _)| object == aim.0)
                    || covered(redirector.spell, start_of(redirector), next)
                    || !written
                {
                    return None;
                }
                spells[k].controllers = vec![*controller];
            } else {
                return None;
            }
            if let Some((y, consistent)) = narrowed {
                if y == 0 {
                    outcomes.retain(|(player, _)| consistent.contains(player));
                }
                spells[y].controllers = consistent;
            }
            spells[k].aim = Some(aim);
            i = end;
            continue;
        }
        // Round 27e (rulings 2572-2583, review of 1ae4efc98, finding 5): an
        // observer's target row naming a read spell on the stack, cast
        // before it, is its only target; its crime, directly after it, is
        // logged exactly when that spell's controller is not the row's player
        // (`engine::targets_commit_crime`), so only the possible controllers
        // that fit stay, its possible histories with them, as for a taker's
        // run above. A crime of a copy, or of a spell with more targets, or
        // at a player, is never read so.
        if let CommittedEvent::Targeted {
            target,
            target_zone_change_count,
            targeting_stack_item,
            targeting_controller,
        } = row
        {
            if observers.contains(targeting_stack_item) {
                let crime = matches!(
                    history.get(i + 1),
                    Some(CommittedEvent::CrimeCommitted { targeting_stack_item: id, .. })
                        if id == targeting_stack_item
                );
                let read = (0..spells.len()).find(|&y| {
                    spells[y].relevant
                        && !spells[y].left
                        && spells[y].cast < i
                        && (spells[y].spell, spells[y].generation)
                            == (*target, *target_zone_change_count)
                });
                if let Some(y) = read {
                    let consistent: Vec<PlayerId> = spells[y]
                        .controllers
                        .iter()
                        .copied()
                        .filter(|player| (*player != *targeting_controller) == crime)
                        .collect();
                    if consistent.is_empty() {
                        return None;
                    }
                    if y == 0 {
                        outcomes.retain(|(player, _)| consistent.contains(player));
                    }
                    spells[y].controllers = consistent;
                }
            }
        }
        // Round 25d (rulings 2365-2376, review of bc55c9bc2, finding 4): a
        // copy's creation records its parent's controller as the copy was
        // made, the source contract's then
        // (`standard_spell_copy::materialize_validated_copy_snapshot`), not
        // the parent's caster nor the copy's own controller. For a read
        // parent still on the stack at that incarnation it must be one of the
        // possible controllers, and is then the only one, its possible
        // histories with it, until a later possible transfer adds a player
        // again. Without such a creation the alternatives stand. Round 26a
        // (rulings 2439-2450, review of e76f918e4, finding 1): only a record
        // that is evidence of it (`copy_creation_v1`): a Storm copy records
        // the caster as the cast froze it, even after a transfer. Round
        // 27b,c (rulings 2572-2583, review of 1ae4efc98, findings 2 and 3):
        // every such record, whether it names the parent's caster or
        // copier or repeats an earlier creation's; a contradicted creation,
        // None.
        if let CommittedEvent::SpellCopyCreatedV1 { origin, .. } = row {
            let recorded = copy_creation_v1(state, i)?.1;
            let parent = (0..spells.len()).find(|&y| {
                spells[y].relevant
                    && !spells[y].left
                    && spells[y].copy == origin.parent_was_copy
                    && (spells[y].spell, spells[y].generation)
                        == (origin.parent, origin.parent_stack_zone_change_count)
                    && recorded.is_some()
            });
            if let Some(y) = parent {
                if !spells[y].controllers.contains(&origin.parent_controller) {
                    return None;
                }
                if y == 0 {
                    outcomes.retain(|(player, _)| *player == origin.parent_controller);
                }
                spells[y].controllers = vec![origin.parent_controller];
            }
        }
        // A taker's departure, with the players it may have resolved for:
        // a physical one's move under one of its possible controllers, or
        // a copy's cessation (round 22b), naming its identity, under its
        // arena object's controller, one of them (round 23d).
        let departure = match row {
            CommittedEvent::ZoneChange {
                object,
                from,
                to,
                controller_before,
                ..
            } => taker_of(&spells, |spell: &TakenSpellV1| {
                spell.spell == *object && spell.cast < i && !spell.left
            })
            .map(|k| {
                let taker = &spells[k];
                let moved = !taker.copy
                    && *from == Zone::Stack
                    && *to != Zone::Battlefield
                    && taker.controllers.contains(controller_before)
                    && zone_and_zcc_before(state, *object, i)
                        == Some((Zone::Stack, taker.generation));
                (k, moved.then(|| vec![*controller_before]))
            }),
            CommittedEvent::SpellCopyCeasedV1 {
                copy,
                stack_item_id,
            } => taker_of(&spells, |spell: &TakenSpellV1| {
                spell.copy && spell.spell == *copy && spell.cast < i && !spell.left
            })
            .map(|k| {
                let taker = &spells[k];
                (
                    k,
                    arena_controller(taker)
                        .filter(|_| taker.identity == *stack_item_id)
                        .map(|player| vec![player]),
                )
            }),
            _ => None,
        };
        if let Some((k, resolvers)) = departure {
            let taker = &spells[k];
            let resolvers = resolvers.filter(|_| taker.announced)?;
            let (start, aim, takes) = (start_of(taker), taker.aim, taker.commandeer == Some(true));
            let own = taker.spell;
            spells[k].left = true;
            // Round 21c: one that left with a later spell still above it
            // was removed, not resolved, and authorizes nothing.
            if !covered(own, start, i) {
                let aimed = aim.and_then(|aimed| {
                    (0..spells.len()).find(|&y| {
                        spells[y].relevant
                            && !spells[y].left
                            && (spells[y].spell, spells[y].generation) == aimed
                    })
                });
                if let Some(y) = aimed {
                    if takes {
                        for &resolver in &resolvers {
                            if !spells[y].controllers.contains(&resolver) {
                                spells[y].controllers.push(resolver);
                            }
                        }
                    }
                    if y == 0 {
                        // Round 22c (rulings 2190-2199, review of 51c712437,
                        // finding 3): each history goes on unchanged (this
                        // taker countered), or with it resolved: a
                        // Commandeer first takes the spell for its
                        // controller, then keeps its target or chooses one;
                        // a Misdirection chooses one.
                        let mut grown = outcomes.clone();
                        for &(player, chosen) in &outcomes {
                            let resolved: Vec<(PlayerId, Option<usize>)> = if takes {
                                resolvers
                                    .iter()
                                    .flat_map(|&resolver| [(resolver, chosen), (resolver, Some(i))])
                                    .collect()
                            } else {
                                vec![(player, Some(i))]
                            };
                            for outcome in resolved {
                                if !grown.contains(&outcome) {
                                    grown.push(outcome);
                                }
                            }
                        }
                        outcomes = grown;
                    }
                }
            }
        }
        i += 1;
    }
    if spells
        .iter()
        .any(|spell| spell.relevant && !spell.announced)
    {
        return None;
    }
    // Round 23e (rulings 2257-2266, review of dc0c75a3b, finding 5): the
    // aimed spell resolves at `before` only with no copy made after its cast
    // still above it there; a copy made earlier, or one that has ceased, is
    // not. Round 24d,e (rulings 2291-2304, review of 9d93f1059, findings 4
    // and 5): nor any spell cast after it, by the covering test the removals
    // above read: a physical spell until its move, a Prepare copy until its
    // cessation, a copy until its cessation or its move off the stack (a
    // resolved permanent copy's). Read for the return alone: a taker that
    // left under a later spell was removed (round 21c), no contradiction.
    if covered(receipt.spell, cast_at + 2, before) {
        return None;
    }
    Some(SpellTakersV1 {
        controllers: spells.swap_remove(0).controllers,
        outcomes,
    })
}

/// A targeted graveyard return spell cast above the waiting trigger
/// (Reanimate, as though it had flash) can resolve the return of `card`
/// (its graveyard incarnation) at the entry row `entry` itself (round 14l
/// of PR #1173, rulings 1669-1676). Its graveyard target writes no
/// `Targeted` row, so the resolution is shown instead: the checked
/// published cast at `cast_at` of a printing whose registered route returns
/// its target from a graveyard under its caster, and
/// `spell_resolved_return_v1` for that exact incarnation, the spell on the
/// stack at its cast generation, for a positive mana value its caster's one
/// identifying life loss, and its own departure with no other return, cast
/// or resolution between (one return only).
///
/// Round 15h of PR #1173 (rulings 1705-1712): a creature card of mana value
/// zero (Walking Ballista) leaves no loss. Its return is shown by the same
/// resolution with no life loss of the caster in it
/// (`spell_resolved_return_v1` with no `responses`). The caller reads this
/// only for its top open response, its own scan having read every row
/// above the spell, and the spell must still leave the stack before the
/// waiting return. So `completed_responses_v1` is never read here. Its
/// graveyard target writes no `Targeted` row (`engine.rs`
/// `log_final_targeting_events`), so only the card's unchanged graveyard
/// incarnation from the cast to the entry is recorded. An unrecorded
/// ability above the spell returning the card, the spell then leaving the
/// stack unresolved with its target gone, leaves the same rows; either way
/// the return lies above the waiting trigger.
fn targeted_spell_response_v1(
    state: &GameState,
    cast_at: usize,
    card: (ObjectId, u32),
    entry: usize,
) -> bool {
    matches!(
        targeted_spell_evidence_v1(state, cast_at, card, entry),
        Some(ReturnEvidenceV1::Resolved(_))
    )
}

fn targeted_spell_evidence_v1(
    state: &GameState,
    cast_at: usize,
    card: (ObjectId, u32),
    entry: usize,
) -> Option<ReturnEvidenceV1> {
    let history = &state.engine.event_history;
    let Some(CommittedEvent::PublishedCastIdentityV1 { receipt }) = history.get(cast_at) else {
        return None;
    };
    let caster_card = state.objects.try_get(receipt.spell)?;
    let printing =
        crate::cast_identity_v1::checked_printing(state, cast_at, receipt, caster_card.owner)
            .ok()??;
    if !matches!(
        registered_route(printing),
        Some(Route::ResolvingSpell {
            from: Zone::Graveyard,
            targeted: true,
            under_owner: false,
        })
    ) {
        return None;
    }
    spell_resolved_return_v1(state, cast_at, receipt, card, entry, None)
}

/// A second Necromancy can resolve above a waiting return. Retain the
/// responding Aura's exact entry until a graveyard card returns. Its
/// attachment record can disappear when its cleanup sacrifice resolves.
fn necromancy_response_v1(
    state: &GameState,
    cast_at: usize,
    entered: usize,
) -> Option<ObjectLinkV4> {
    let history = &state.engine.event_history;
    let CommittedEvent::PublishedCastIdentityV1 { receipt } = history.get(cast_at)? else {
        return None;
    };
    let CommittedEvent::ZoneChange {
        object,
        from: Zone::Stack,
        to: Zone::Battlefield,
        controller_before,
        ..
    } = history.get(entered)?
    else {
        return None;
    };
    if *object != receipt.spell
        || *controller_before != receipt.controller
        || zone_and_zcc_before(state, *object, entered)
            != Some((Zone::Stack, receipt.stack_zone_change_count))
    {
        return None;
    }
    let owner = state.objects.try_get(*object)?.owner;
    let printing =
        crate::cast_identity_v1::checked_printing(state, cast_at, receipt, owner).ok()??;
    if !unpublished_entry_return_v1(printing) {
        return None;
    }
    let (Zone::Battlefield, since) = zone_and_zcc_at(state, *object, entered)? else {
        return None;
    };
    Some(ObjectLinkV4 {
        object: *object,
        zone_change_count: since,
    })
}

/// The Aura's trigger needs a live source when it returns the card. A
/// surviving pair identifies its one host. After the Aura leaves, the
/// original entry and the return still have to name the same incarnations.
fn necromancy_can_explain_v1(
    state: &GameState,
    aura: ObjectLinkV4,
    entered: usize,
    (card, generation): (ObjectId, u32),
    returned: usize,
) -> bool {
    if zone_and_zcc_before(state, aura.object, returned)
        != Some((Zone::Battlefield, aura.zone_change_count))
        || zone_and_zcc_at(state, card, entered) != Some((Zone::Graveyard, generation))
    {
        return false;
    }
    let Some(eternal) = state.eternal_v1.as_ref() else {
        return false;
    };
    if let Some((_, host)) = eternal
        .c5c
        .necromancies
        .iter()
        .find(|(link, _)| *link == aura)
    {
        return host.is_some_and(|host| {
            host.object == card && generation.checked_add(1) == Some(host.zone_change_count)
        });
    }
    !crate::state::battlefield_incarnation_holds(state, aura)
        && state.engine.event_history[returned + 1..].iter().any(|row| {
            matches!(row, CommittedEvent::ZoneChange { object, from: Zone::Battlefield, .. } if *object == aura.object)
        })
}

/// Whether the entry trigger of a Necromancy that entered at the row
/// `entered` still waited to resolve at `object`'s entry row `entry`
/// (rulings 1369-1381, the rows between read as `completed_responses_v1`
/// reads a waiting Animate Dead trigger's): `Some(true)` when nothing
/// between could have spent it, `Some(false)` when only the loss of a
/// possible target or a completed ability counter could have (rulings
/// 1383-1393 and 1394-1405: neither shows that the unrecorded target or the
/// countered ability was this trigger's), and None when it cannot have
/// waited unspent:
/// - No creature card in a graveyard at `entered` left it at that
///   generation for the battlefield (possibly this trigger's one return),
///   unless `bound`: the engine's record pairing this Necromancy
///   incarnation with `object`'s entering incarnation shows that a
///   different card's return did not spend the trigger (rulings 1416-1425).
///   One that left it for another zone is a possible lost target. A
///   different card's return that a graveyard-return publication in between
///   accounts for, its return slot naming that graveyard incarnation
///   (`graveyard_target_slot_v1`, as `completed_responses_v1` reads it, each
///   slot used once), need not have spent the trigger either (rulings
///   1426-1436); the card could still have been its unrecorded target, so it
///   too is a possible lost target. An intervening Guide can likewise
///   explain one creature return from its controller's graveyard.
///   So can a second Necromancy or a resolving Shallow Grave or Corpse
///   Dance, or a resolving targeted return spell (`targeted_spell_response_v1`,
///   round 14l; round 15h, of a card of mana value zero, the responses above
///   it read by this scan). In each case the trigger still needs independent
///   departure evidence.
/// - A spell countering a target triggered ability (`ability_counter_v1`)
///   cast after the entry completes when it leaves the stack with no spell
///   cast after it still there, its departure and not its printing alone
///   showing that it resolved: it possibly countered the trigger. One
///   removed under a later spell counters nothing.
/// - No spell from below the trigger left the stack with none cast after
///   the entry still there: had it resolved, the trigger had left first.
///   Spellstutter Sprite's entry trigger countering it there is the one
///   departure that leaves the trigger waiting (`countered_below_v1`,
///   rulings 1600-1609). Round 35 of PR #1173 (rulings 3506-3514): nor with
///   some still there when an ability's target row naming it follows all of
///   their casts (`aimed_above_open_v1`): that ability is above them, so it
///   needs the same counter. Round 36 (rulings 3548-3554): read first from
///   the topmost of them, the one that can be resolving
///   (`open_leaves_unexplained_v1`): its own recorded target naming that
///   incarnation explains the departure, and recorded targets naming only
///   others leave it needing the same counter. Round 37 (rulings
///   3580-3586): with none of them still there, a copy created after the
///   entry and still on the stack is the topmost and is read the same way,
///   provided it ceases or leaves before `entry`. A Prepare copy's
///   departure is read so only when its cast is known.
/// - No copy-producer publication whose registered route returns a card
///   from a graveyard names `object`: that ability could be the return.
/// - Every spell cast after the entry left the stack before `entry`: the
///   trigger resolves only after them.
///
/// A Prepare copy leaves the stack by its own cast identity
/// (`PrepareCopyCeasedV1`, `prepare_copy_cast_v1`), never by a move of its
/// card, and its departure counts as a move off the stack does.
fn unspent_entry_trigger_v1(
    state: &GameState,
    entered: usize,
    object: ObjectId,
    entry: usize,
    bound: bool,
    copies: &EntryCopiesV1,
) -> Option<bool> {
    let history = &state.engine.event_history;
    // Spells cast after the entry still on the stack, each with its cast and
    // whether it counters a target triggered ability.
    let mut open: Vec<(ObjectId, usize, bool)> = Vec::new();
    // Whether a possible target left its graveyard for another zone, or a
    // completed ability counter possibly countered the trigger.
    let mut possibly_spent = false;
    // Each response can account for at most one return.
    let mut targeted: Vec<(ObjectId, u32)> = Vec::new();
    let mut necromancies = Vec::new();
    let mut guides = Vec::new();
    for i in entered + 1..entry {
        let event = history.get(i)?;
        if permanent_response_row_v1(state, entered, entry, i, event)? {
            continue;
        }
        match event {
            // Check every intervening copy, including one left underneath
            // the copy that removed a spell.
            CommittedEvent::SpellCopyCreatedV1 { .. }
                if spell_copy_outstanding_v1(state, i, entry) =>
            {
                return None;
            }
            CommittedEvent::PublishedCastIdentityV1 { receipt } => {
                if !open.iter().any(|&(spell, ..)| spell == receipt.spell) {
                    let counters = state
                        .objects
                        .try_get(receipt.spell)
                        .and_then(|live| {
                            crate::cast_identity_v1::checked_printing(state, i, receipt, live.owner)
                                .ok()
                                .flatten()
                        })
                        .is_some_and(ability_counter_v1);
                    open.push((receipt.spell, i, counters));
                }
            }
            CommittedEvent::SpellCast { spell, .. } => {
                if !open.iter().any(|&(open_spell, ..)| open_spell == *spell) {
                    open.push((*spell, i, false));
                }
            }
            CommittedEvent::ZoneChange {
                object: moved,
                from: Zone::Stack,
                to,
                ..
            } => {
                if let Some(at) = open.iter().position(|&(spell, ..)| spell == *moved) {
                    let (_, cast_at, counters) = open.remove(at);
                    if let Some(aura) = necromancy_response_v1(state, cast_at, i) {
                        necromancies.push((aura, i));
                    }
                    if counters && !open.iter().any(|&(_, later, _)| later > cast_at) {
                        possibly_spent = true;
                    }
                } else if matches!(to, Zone::Battlefield | Zone::Stack)
                    || (open_leaves_unexplained_v1(
                        state,
                        open.last().map(|cast| cast.1),
                        entered,
                        (i, entry),
                        *moved,
                    ) && !countered_below_v1(state, entered, i, *moved, copies))
                {
                    return None;
                }
            }
            // A Prepare copy, cast from exile, leaves the stack by its own
            // cast identity with no move of its card (rulings 1539-1546).
            CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => {
                let copy = prepare_copy_cast_v1(state, i, *stack_item_id);
                if let Some(at) =
                    copy.and_then(|copy| open.iter().position(|&(spell, ..)| spell == copy))
                {
                    let (_, cast_at, counters) = open.remove(at);
                    if counters && !open.iter().any(|&(_, later, _)| later > cast_at) {
                        possibly_spent = true;
                    }
                } else if copy.map_or(open.is_empty(), |copy| {
                    open_leaves_unexplained_v1(
                        state,
                        open.last().map(|cast| cast.1),
                        entered,
                        (i, entry),
                        copy,
                    )
                }) && !copy
                    .is_some_and(|copy| countered_below_v1(state, entered, i, copy, copies))
                {
                    return None;
                }
            }
            CommittedEvent::ZoneChange {
                object: moved,
                from: Zone::Graveyard,
                to,
                ..
            } => {
                if let Some((Zone::Graveyard, generation)) = zone_and_zcc_before(state, *moved, i) {
                    let card = (*moved, generation);
                    // Consume a slot even if the card came to the graveyard
                    // too late to have been Necromancy's own target.
                    let explained = if *to != Zone::Battlefield {
                        false
                    } else if let Some(at) = targeted.iter().position(|target| *target == card) {
                        targeted.remove(at);
                        true
                    } else if let Some(at) = necromancies.iter().rposition(|&(aura, since)| {
                        !open.iter().any(|&(_, later, _)| later > since)
                            && necromancy_can_explain_v1(state, aura, since, card, i)
                    }) {
                        necromancies.remove(at);
                        true
                    } else {
                        take_guide_return_v1(state, &mut guides, card)
                            || open.last().is_some_and(|&(_, cast_at, _)| {
                                graveyard_spell_response_v1(state, cast_at, *moved, i)
                                    || targeted_spell_response_v1(state, cast_at, card, i)
                            })
                    };
                    if creature_card_v1(state, *moved)
                        && zone_and_zcc_at(state, *moved, entered)
                            == Some((Zone::Graveyard, generation))
                    {
                        if *to != Zone::Battlefield {
                            possibly_spent = true;
                        } else if *moved == object {
                            return None;
                        } else if explained {
                            possibly_spent = true;
                        } else if !bound {
                            return None;
                        }
                    }
                }
            }
            CommittedEvent::CopyProducerAbilityPublishedV1 { publication } => {
                if let Some(Route::ResolvingAbility {
                    from: Zone::Graveyard,
                    targeted: by_target,
                    ..
                }) = registered_route(publication.source.card_def)
                {
                    if publication.targets.contains(&Target::Object(object)) {
                        return None;
                    }
                    let slot = if by_target {
                        graveyard_target_slot_v1(publication.source.card_def)
                            .and_then(|slot| publication.targets.get(slot))
                    } else {
                        None
                    };
                    if let Some(Target::Object(returned)) = slot {
                        if let Some((Zone::Graveyard, generation)) =
                            zone_and_zcc_at(state, *returned, i)
                        {
                            targeted.push((*returned, generation));
                        }
                    }
                }
            }
            _ => {}
        }
        if let Some(ResponseEntryV1::Guide(controller)) = response_entry_v1(state, copies, event, i)
        {
            guides.push((controller, i));
        }
    }
    open.is_empty().then_some(!possibly_spent)
}

/// An ability's target above the last open cast can keep that cast
/// from explaining the lower departure when its own aim is unknown.
/// Read by history position, never by identity number (rounds 35-36).
fn aimed_above_open_v1(state: &GameState, latest: usize, at: usize, spell: ObjectId) -> bool {
    state.engine.event_history[latest + 1..at]
        .iter()
        .any(|row| match row {
            CommittedEvent::Targeted {
                target,
                targeting_stack_item,
                ..
            } => *target == spell && !spell_identity_before_v1(state, *targeting_stack_item, at),
            _ => false,
        })
}

/// Both response lists append in history order and remove in place.
/// Only the last surviving cast can be on top, unless a still later
/// copy is waiting. If neither explains the lower departure, it needs
/// independent counter evidence. A bare or unread cast retains the
/// round 35 fallback only without an intervening ability aim.
fn open_leaves_unexplained_v1(
    state: &GameState,
    cast_at: Option<usize>,
    entered: usize,
    (at, entry): (usize, usize),
    spell: ObjectId,
) -> bool {
    match top_open_aim_v1(state, cast_at, entered, (at, entry), spell, true) {
        Some(names) => !names,
        None => cast_at.is_none_or(|latest| aimed_above_open_v1(state, latest, at, spell)),
    }
}

/// A retarget in a removal proof needs a specific writer. Its final aim
/// names this incarnation, it was above the waiting response or copy,
/// and it is uncovered at its exit. A cast announces before publication,
/// a copy after creation. Neither can have an intervening departure.
fn redirector_exit_v1(
    state: &GameState,
    after: usize,
    target: (ObjectId, u32),
    aimed: usize,
    exit: usize,
) -> bool {
    let history = &state.engine.event_history;
    let (start, identity, printing, from) = match history.get(exit) {
        Some(CommittedEvent::ZoneChange {
            object,
            from: Zone::Stack,
            to,
            ..
        }) if !matches!(to, Zone::Battlefield | Zone::Stack) => {
            let Some((cast, receipt)) =
                (after + 1..aimed).rev().find_map(|i| match history.get(i) {
                    Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                        if receipt.spell == *object =>
                    {
                        Some((i, receipt))
                    }
                    _ => None,
                })
            else {
                return false;
            };
            let Some(card) = state.objects.try_get(*object) else {
                return false;
            };
            let Ok(Some(printing)) =
                crate::cast_identity_v1::checked_printing(state, cast, receipt, card.owner)
            else {
                return false;
            };
            if !stack_incarnation_live_v1(state, (*object, receipt.stack_zone_change_count), exit) {
                return false;
            }
            // A single object target immediately precedes the publication,
            // with at most the crime it committed between them.
            let crime = matches!(history.get(cast - 1), Some(CommittedEvent::CrimeCommitted {
                targeting_stack_item, player,
            }) if *targeting_stack_item == receipt.stack_item_id && *player == receipt.controller);
            let Some(from) = cast.checked_sub(1 + usize::from(crime)) else {
                return false;
            };
            (cast, receipt.stack_item_id, printing, from)
        }
        Some(CommittedEvent::SpellCopyCeasedV1 {
            copy,
            stack_item_id,
        }) => {
            let Some(created) = spell_copy_creation_v1(state, *stack_item_id) else {
                return false;
            };
            if created <= after || created >= aimed {
                return false;
            }
            let Some((printing, ceased)) = ended_spell_copy_v1(state, created, exit + 1) else {
                return false;
            };
            if ceased != exit || !spell_copy_outstanding_v1(state, created, exit) {
                return false;
            }
            // Renaming the trigger's marker instead would leave the real
            // announcement in place. A later aim still counts, but must
            // itself be a retarget. The copy commits no crime, so its
            // writer leaves next. retarget_bound_v1 only follows an exit
            // to ended_spell_copy_v1, never back to this proof.
            let mut marks = (created + 1..aimed).rev().filter(|&i| {
                matches!(history.get(i), Some(CommittedEvent::Targeted {
                    targeting_stack_item, ..
                }) if targeting_stack_item == stack_item_id)
            });
            let Some(last) = marks.next() else {
                return false;
            };
            if marks.next().is_some()
                && retarget_bound_v1(state, (*copy, 0), *stack_item_id, last, aimed)
                    != Some(Some(last + 1))
            {
                return false;
            }
            (created, *stack_item_id, printing, last)
        }
        _ => return false,
    };
    from > after
        && redirector_printing_v1(printing)
        && last_target_in_v1(state, identity, from..aimed) == Some(target)
        && !later_spell_outstanding_v1(state, start, exit)
}

/// A current Painter mask alone says nothing about an earlier choice.
/// Prove the same physical Painter and its color were already present,
/// with no intervening copy or possible loss of its printed ability.
/// As for Bloodletter, unknown suppression or phasing proves nothing.
fn painter_active_at_v1(state: &GameState, at: usize) -> bool {
    use crate::eternal_legacy_e9a_v1::{active_permanents, PAINTERS_SERVANT};
    if !cfg!(feature = "eternal-fixtures") {
        return false;
    }
    active_permanents(state, PAINTERS_SERVANT, None).any(|object| {
        let live = state.objects.get(object);
        let host = ObjectLinkV4 {
            object,
            zone_change_count: live.zone_change_count,
        };
        !live.v4.is_token
            && live
                .v4
                .chosen_color
                .is_some_and(|color| crate::card_def::mana_color_mask(color) != 0)
            && zone_and_zcc_before(state, object, at)
                == Some((Zone::Battlefield, host.zone_change_count))
            && latest_battlefield_entry(state, object, at).is_some_and(|entry| {
                matches!(
                    state.engine.event_history[entry],
                    CommittedEvent::ZoneChange {
                        from: Zone::Stack,
                        ..
                    }
                )
            })
            && physical_printing_v1(state, object) == Some(live.card_def)
            && !crate::standard_cards_v1::had_card_def_matching(
                state,
                object,
                host.zone_change_count,
                |def| def != live.card_def,
            )
            && bloodletter_face_down_at_v1(state, host, at) == Ok(Some(false))
            && !phase_possible_at_loss_v1(state, host, at)
            && [
                #[cfg(feature = "popular-202612-fixtures")]
                black_sun_at_loss_v1(state, host, at, None),
                dress_down_at_loss_v1(state, host, at),
                bloodletter_aura_at_v1(state, host, at, None),
                suppression_without_auras_v1(state, host, at, None),
            ]
            .iter()
            .all(|value| *value == Some(false))
    })
}

/// An ability target writes no object marker. On a change to an object
/// the new target must be a live spell of a kind this counter can name.
/// Read the cast generation or copy origin, never a later battlefield
/// form. Cast receipts do not select an Adventure/Omen half, so keep
/// either printed spell form possible. A concealed spell is colorless.
fn delayed_counter_aim_v1(state: &GameState, name: &str, copy: ObjectId, aimed: usize) -> bool {
    use crate::card_def::CardType;
    let history = &state.engine.event_history;
    let Some(CommittedEvent::Targeted {
        target,
        target_zone_change_count: generation,
        ..
    }) = history.get(aimed)
    else {
        return false;
    };
    if *target == copy || !stack_incarnation_live_v1(state, (*target, *generation), aimed) {
        return false;
    }
    let Some(card) = state.objects.try_get(*target) else {
        return false;
    };
    // Consign reads the stack object's effective_color_mask and Painter,
    // not object_color_mask (which also handles Lattice and spell forms).
    // Painter adds color to concealed spells too.
    if name == "Consign to Memory" && painter_active_at_v1(state, aimed) {
        return false;
    }
    let printing = if let Some(origin) = card.spell_copy_origin {
        origin.parent_card_def
    } else {
        let Some((cast, receipt)) = (0..aimed).rev().find_map(|i| match history.get(i) {
            Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                if receipt.spell == *target && receipt.stack_zone_change_count == *generation =>
            {
                Some((i, receipt))
            }
            _ => None,
        }) else {
            return false;
        };
        match crate::cast_identity_v1::checked_printing(state, cast, receipt, card.owner) {
            Ok(Some(printing)) => printing,
            Ok(None) => return name == "Consign to Memory",
            Err(()) => return false,
        }
    };
    let Some(definition) = CARD_DEFS.get(usize::from(printing)) else {
        return false;
    };
    match name {
        "Consign to Memory" => crate::card_def::mana_colors_mask(definition.colors) == 0,
        "Spider-Sense" => {
            let eligible = |types: &[CardType]| {
                types.contains(&CardType::Instant) || types.contains(&CardType::Sorcery)
            };
            eligible(definition.types)
                || definition
                    .omen_spell_form()
                    .is_some_and(|(_, types)| eligible(types))
        }
        _ => false,
    }
}

/// Identities claimed by a different writer. Match owners, not references:
/// Storm and Thousand-Year Storm name both the trigger and its copies,
/// and a copy can have its own resolution and target receipts. A resolved
/// Lutri or Spellstutter Sprite need not have a publication receipt.
fn copy_identity_collision_v1(row: &CommittedEvent, identity: StackItemId) -> bool {
    use crate::effect::thousand_year_storm_v1::JournalV1 as Storm;
    use crate::eternal_cards_v1::e3::dungeons::occurrences::RoomJournalV1;
    use crate::eternal_cards_v1::owned_draws_v1::{denial, portent, standstill, JournalV1 as Draw};
    use crate::event::CommittedEvent as Event;
    use crate::faebloom_trick_v43::JournalV43;
    match row {
        Event::StormCopiesCreatedV1 { trigger, .. }
        | Event::ThousandYearStormV1 {
            journal: Storm::Copy { trigger, .. },
        } => *trigger == identity,
        Event::ThousandYearStormV1 {
            journal: Storm::Published { item, .. },
        }
        | Event::AshrootDispatchV2 {
            journal: crate::ashroot_dispatch_v2::JournalV2::Published { item, .. },
        }
        | Event::SphinxLoreV1 {
            journal: crate::effect::sphinx_lore_v1::JournalV1::Published { item, .. },
        }
        | Event::AuthorityEntryPublishedV1 { item, .. }
        | Event::WildwoodTriggerPublishedV1 { item }
        | Event::CerberusPublishedV1 { item, .. }
        | Event::GreatwurmPublishedV1 { item, .. }
        | Event::StromkirkPublishedV2 { item, .. }
        | Event::VampireGourmandPublishedV2 { item, .. }
        | Event::GarrukDrawPublishedV1 { item, .. }
        | Event::ArahboTokenPublishedV1 { item, .. }
        | Event::SphinxsTutelagePublishedV1 { item, .. }
        | Event::LathrilCombatPublishedV1 { item, .. }
        | Event::CuratorPublishedV1 { item, .. }
        | Event::BanishingPublishedV1 { item } => item.v4.stack_item_id == identity,
        Event::FishingPoleJournalV39 { journal } => matches!(journal.as_ref(),
            crate::fishing_pole_v39::lifecycle::JournalV39::Published { item, .. }
                if item.v4.stack_item_id == identity),
        Event::HighSocietyHunterJournalV45 { journal } => matches!(journal.as_ref(),
            crate::high_society_hunter_custody_v45::JournalV45::Published { item, .. }
                if item.v4.stack_item_id == identity),
        Event::FiendishPandaJournalV1 { journal } => matches!(journal.as_ref(),
            crate::fiendish_panda_v1::custody::JournalV1::Published { item, .. }
                if item.v4.stack_item_id == identity),
        Event::ConquerorJournalV49 { journal } => matches!(journal.as_ref(),
            crate::bloodthirsty_conqueror_v49::custody::JournalV49::Published { item, .. }
                if item.v4.stack_item_id == identity),
        Event::FakeJournalV50 { journal } => matches!(journal.as_ref(),
            crate::fake_your_own_death_v50::spell_custody::JournalV50::DeathPublished { item, .. }
                if item.v4.stack_item_id == identity),
        Event::ConquerorJournalV59 { journal } => matches!(journal.as_ref(),
            crate::snack_wide_life_v59::custody::JournalV59::Published { item, .. }
                if item.v4.stack_item_id == identity),
        Event::TinybonesV72 { journal } => matches!(journal.as_ref(),
            crate::engine::tinybones_v72::JournalV72::Published { item, .. }
                if item.v4.stack_item_id == identity),
        Event::KaitoCunningV75 { journal } => matches!(journal.as_ref(),
            crate::effect::kaito_cunning_v75::JournalV75::TriggerPublished { item, .. }
                if item.v4.stack_item_id == identity),
        Event::EtaliPrimalStormReceiptV1 { journal } => matches!(journal.as_ref(),
            crate::etali_primal_storm_receipts_v1::JournalV1::Published { item, .. }
                if item.v4.stack_item_id == identity),
        Event::FaebloomJournalV43 { journal } => matches!(journal.as_ref(),
            JournalV43::TriggerPublished { item, .. } | JournalV43::TargetInput { item, .. }
                if item.v4.stack_item_id == identity),
        Event::EternalOwnedDrawV1 { journal } => match journal.as_ref() {
            // Only abilities use StandardStagedDrawV1 (including Ertai).
            // Generic draw instructions can also belong to a spell copy.
            Draw::StandardStagedDrawV1 { item, .. }
            | Draw::CurieDrawCount { item, .. }
            | Draw::DenialV1(denial::JournalV1::Published { item, .. })
            | Draw::PortentV1(portent::JournalV1::Published { item, .. })
            | Draw::StandstillV1(standstill::JournalV1::Published { item, .. })
            | Draw::DungeonRoomV1(RoomJournalV1::Published { item, .. }) => *item == identity,
            _ => other_target_owner_v1(row, identity),
        },
        Event::EquipmentDamagePublishedV4 { .. }
        | Event::GorehornPublishedV1 { .. }
        | Event::RaidEntryPublishedV1 { .. }
        | Event::FrenziedGoblinPublishedV1 { .. }
        | Event::ZulAshurPublishedV1 { .. }
        | Event::DrakusethDamageSourceV76 { .. }
        | Event::SourcePowerActivationCommittedV1 { .. } => other_target_owner_v1(row, identity),
        Event::PublishedCastIdentityV1 { .. }
        | Event::SpellCopyCreatedV1 { .. }
        | Event::CrimeCommitted { .. }
        | Event::CopyProducerAbilityPublishedV1 { .. }
        | Event::CopyEntryProvenanceV1 { .. }
        | Event::StormTriggerPlacedV1 { .. }
        | Event::NivMizzetVisionaryTriggerStackedV1 { .. }
        | Event::CopiedTokenSacrificePublishedV1 { .. } => {
            event_uses_stack_item(row, identity, false)
        }
        _ => false,
    }
}

struct CopyAnnouncementV1 {
    copy: ObjectId,
    identity: StackItemId,
    printing: u16,
    delayed: Option<usize>,
}

/// Shared by exit, control and removal proofs. Read only the first marker
/// here. Later retargets still determine the final aim. Never follow another
/// writer here, even for a copy whose first object marker came late.
fn copy_announcement_v1(
    state: &GameState,
    created: usize,
    at: usize,
) -> Option<CopyAnnouncementV1> {
    use crate::effect::thousand_year_storm_v1::JournalV1 as Storm;
    let history = &state.engine.event_history;
    let CommittedEvent::SpellCopyCreatedV1 {
        copy,
        stack_item_id: identity,
        origin,
    } = history.get(created)?
    else {
        return None;
    };
    let card = state.objects.try_get(*copy)?;
    let printing = origin.parent_card_def;
    CARD_DEFS.get(usize::from(printing))?;
    if identity.0 == 0
        || identity.0 > state.engine.next_stack_item_id
        || card.spell_copy_origin != Some(*origin)
        || (!card.v4.is_token && card.card_def != printing)
        || history
            .iter()
            .enumerate()
            .any(|(i, row)| i != created && copy_identity_collision_v1(row, *identity))
    {
        return None;
    }
    let mut announcement = CopyAnnouncementV1 {
        copy: *copy,
        identity: *identity,
        printing,
        delayed: None,
    };
    let Some((first, controller)) = history
        .of_kinds_v2(&[EventKindV1::Targeted])
        .take_while(|(i, _)| *i < at)
        .find_map(|(i, row)| match row {
            CommittedEvent::Targeted {
                targeting_stack_item,
                targeting_controller,
                ..
            } if targeting_stack_item == identity => Some((i, *targeting_controller)),
            _ => None,
        })
    else {
        // Untargeted spells and prefixes still waiting for a choice.
        // This is never evidence that the copy named a particular target.
        return Some(announcement);
    };
    if first <= created {
        return None;
    }
    // Storm creates the entire batch before announcing any copy's
    // targets. Skip only the remainder of that run of creations.
    let mut start = created + 1;
    let batch = storm_batch_copy_v1(state, created);
    if batch {
        copy_creation_v1(state, created)?;
        while matches!(
            history.get(start),
            Some(CommittedEvent::SpellCopyCreatedV1 { .. })
        ) {
            start += 1;
        }
    }
    if redirector_printing_v1(printing) && !batch {
        // A redirector always targets an object, even when keeping its
        // parent's target. Lutri logs it immediately. A Thousand-Year
        // Storm snapshot can publish its own copy records first.
        if controller != card.owner
            || (start..first).any(|i| match history.get(i) {
                Some(CommittedEvent::ThousandYearStormV1 {
                    journal: Storm::Copy { item, .. },
                }) => item.v4.stack_item_id != *identity,
                Some(CommittedEvent::ThousandYearStormV1 {
                    journal: Storm::TargetFaces { item, .. },
                }) => item != identity,
                _ => true,
            })
        {
            return None;
        }
    } else if (start..first).any(|i| stack_changing_v1(history.get(i))) {
        announcement.delayed = Some(first);
    }
    Some(announcement)
}

fn timely_copy_v1(state: &GameState, created: usize, at: usize) -> Option<CopyAnnouncementV1> {
    let announcement = copy_announcement_v1(state, created, at)?;
    announcement.delayed.is_none().then_some(announcement)
}

/// Only removal proofs allow a counter that first targeted an ability.
/// Its change to a spell logs an object marker, no crime, then immediately
/// the redirector's departure. The redirector itself cannot use this path.
fn removal_copy_v1(state: &GameState, created: usize, at: usize) -> Option<(StackItemId, u16)> {
    let announcement = copy_announcement_v1(state, created, at)?;
    if let Some(first) = announcement.delayed {
        let name = CARD_DEFS.get(usize::from(announcement.printing))?.name;
        if first + 1 >= at
            || !redirector_exit_v1(state, created, (announcement.copy, 0), first, first + 1)
            || !delayed_counter_aim_v1(state, name, announcement.copy, first)
        {
            return None;
        }
    }
    Some((announcement.identity, announcement.printing))
}

/// A different reason a spell can leave through an untargeted response:
/// a retarget above it can trigger Ward or Reality Smasher. Such a trigger
/// counters the targeting spell without targeting it. The grant need not
/// survive. Require that spell's own retarget of a battlefield incarnation,
/// its crime and the exit of a possible redirector, all above the response.
fn retarget_trigger_above_v1(
    state: &GameState,
    (spell, generation): (ObjectId, u32),
    after: usize,
    at: usize,
) -> bool {
    let history = &state.engine.event_history;
    let Some(identity) = history[..after].iter().rev().find_map(|row| match row {
        CommittedEvent::PublishedCastIdentityV1 { receipt }
            if receipt.spell == spell && receipt.stack_zone_change_count == generation =>
        {
            Some(receipt.stack_item_id)
        }
        _ => None,
    }) else {
        return false;
    };
    // A retarget writes one contiguous run of object markers. All are
    // by the crime's player. Only an opposing permanent can have caused
    // Ward or Smasher, even when a player target caused the crime.
    for crime in after + 1..at {
        let Some(CommittedEvent::CrimeCommitted {
            player,
            targeting_stack_item,
        }) = history.get(crime)
        else {
            continue;
        };
        if *targeting_stack_item != identity || crime + 1 >= at {
            continue;
        }
        let mut first = crime;
        let mut opposing = false;
        while first > after + 1 {
            let Some(CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item,
                targeting_controller,
            }) = history.get(first - 1)
            else {
                break;
            };
            if *targeting_stack_item != identity {
                break;
            }
            if targeting_controller != player {
                opposing = false;
                break;
            }
            first -= 1;
            let host = ObjectLinkV4 {
                object: *target,
                zone_change_count: *target_zone_change_count,
            };
            // A later transfer can leave control at targeting unknown.
            // Exclude only a permanent proved to be the player's own.
            opposing |= zone_and_zcc_before(state, *target, first)
                == Some((Zone::Battlefield, *target_zone_change_count))
                && controller_before_history_v1(state, host, first) != Some(*player);
        }
        if opposing && redirector_exit_v1(state, after, (spell, generation), first, crime + 1) {
            return true;
        }
    }
    false
}

/// A bad destination can break the zone rewind without erasing the
/// lower spell's published generation. Do not cross another departure
/// or a newer bare cast of that object to find a receipt.
fn published_generation_v1(state: &GameState, spell: ObjectId, at: usize) -> Option<u32> {
    let history = &state.engine.event_history;
    let cast = history[..at].iter().rposition(|event| match event {
        CommittedEvent::SpellCast { spell: object, .. }
        | CommittedEvent::ZoneChange { object, .. } => *object == spell,
        _ => false,
    })?;
    let published = cast.checked_sub(1)?;
    let CommittedEvent::PublishedCastIdentityV1 { receipt } = history.get(published)? else {
        return None;
    };
    if receipt.spell != spell {
        return None;
    }
    let owner = state.objects.try_get(spell)?.owner;
    crate::cast_identity_v1::checked_printing(state, published, receipt, owner).ok()?;
    Some(receipt.stack_zone_change_count)
}

/// Can the latest open cast or a copy above it explain this departure?
/// A known single-target spell needs its last aim, other spells can name
/// several objects. A redirector can trigger a counter but cannot remove
/// its target itself. A return window can also admit a separately proved
/// Ward or Smasher counter, even with no open cast. A caller asking only
/// about copy removal must still prove that the copy itself did it.
fn top_open_aim_v1(
    state: &GameState,
    cast_at: Option<usize>,
    entered: usize,
    (at, entry): (usize, usize),
    spell: ObjectId,
    return_window: bool,
) -> Option<bool> {
    let history = &state.engine.event_history;
    let floor = cast_at.unwrap_or(entered);
    // A lower permanent cannot resolve through the waiting return, and
    // moving back to the stack is not a removal.
    if matches!(
        history.get(at)?,
        CommittedEvent::ZoneChange {
            from: Zone::Stack,
            to: Zone::Battlefield | Zone::Stack,
            ..
        }
    ) {
        return Some(false);
    }
    // The first live copy going backwards is the only possible top copy.
    let copied = if history.has_any(&[EventKindV1::SpellCopyCreatedV1]) {
        history[floor + 1..at]
            .iter()
            .enumerate()
            .rev()
            .find_map(|(offset, row)| {
                let created = floor + 1 + offset;
                (matches!(row, CommittedEvent::SpellCopyCreatedV1 { .. })
                    && spell_copy_outstanding_v1(state, created, at))
                .then_some(created)
            })
    } else {
        None
    };
    let generation = match history.get(at)? {
        CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => history
            .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
            .take_while(|(position, _)| *position < at)
            .filter_map(|(_, event)| match event {
                CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.stack_item_id == *stack_item_id && receipt.spell == spell =>
                {
                    Some(receipt.stack_zone_change_count)
                }
                _ => None,
            })
            .last(),
        _ => match zone_and_zcc_before(state, spell, at) {
            Some((Zone::Stack, generation)) => Some(generation),
            _ => None,
        },
    };
    // A trigger aiming at the same spell (for example Lutri) neither
    // causes nor rules out a separate redirect. It remains relevant only
    // to the unread-cast fallback in open_leaves_unexplained_v1.
    let retargeted = || {
        return_window
            && generation.is_some_and(|g| {
                retarget_trigger_above_v1(state, (spell, g), copied.unwrap_or(floor), at)
            })
    };
    let (identity, printing) = match copied {
        Some(created) => {
            if spell_copy_outstanding_v1(state, created, entry) {
                return Some(false);
            }
            let Some((identity, printing)) = removal_copy_v1(state, created, at) else {
                return Some(false);
            };
            (identity, Some(printing))
        }
        None => {
            let Some(cast_at) = cast_at else {
                return Some(retargeted());
            };
            // A bare cast has no identity to read.
            let CommittedEvent::PublishedCastIdentityV1 { receipt } = history.get(cast_at)? else {
                return None;
            };
            (
                receipt.stack_item_id,
                state.objects.try_get(receipt.spell).and_then(|live| {
                    crate::cast_identity_v1::checked_printing(state, cast_at, receipt, live.owner)
                        .ok()
                        .flatten()
                }),
            )
        }
    };
    let rows: Vec<(ObjectId, u32)> = history[entered + 1..at]
        .iter()
        .filter_map(|row| match row {
            CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item,
                ..
            } if *targeting_stack_item == identity => Some((*target, *target_zone_change_count)),
            _ => None,
        })
        .collect();
    // A known cast still has a printing and object aims when a broken
    // zone chain hides the lower generation. Keep the exact-generation
    // requirement for a copy. Never defer to a cast underneath it.
    if generation.is_none() {
        if copied.is_some() {
            return Some(false);
        }
        printing?;
    }
    // A receipt alone narrows the direct match. It cannot resurrect a
    // failed zone rewind for a copy or for the retarget proof.
    let expected = generation.or_else(|| published_generation_v1(state, spell, at));
    let names =
        |&(target, named): &(ObjectId, u32)| target == spell && expected.is_none_or(|g| named == g);
    // Every supported spell that removes just another spell targets it.
    // Ending the turn also disposes of the waiting return or counter.
    // A known printing with no recorded aim cannot defer to a lower cast.
    let direct = match printing {
        Some(printing) if redirector_printing_v1(printing) => Some(false),
        Some(printing) => Some(match printing_target_count_v1(printing) {
            Some(0) => false,
            Some(1) => rows.last().is_some_and(names),
            _ => rows.iter().any(names),
        }),
        None => rows.iter().any(names).then_some(true),
    };
    if direct != Some(true) && retargeted() {
        return Some(true);
    }
    direct
}

/// Round 38 of PR #1173 (rulings 3594-3620): whether a spell copy removed
/// `spell` at the row `at`, from below a waiting return or counter whose
/// window opened at the row `after`, with no spell cast after `after` still
/// on the stack. The proof is the common copy evidence of
/// `top_open_aim_v1` with nothing open:
/// - the latest copy created after `after`, not ceased or moved off the
///   stack before `at`;
/// - its own checked origin, identity and announcement (`removal_copy_v1`);
/// - its own target rows naming exactly the incarnation `spell` leaves, the
///   last one for a single-target printing;
/// - not a Commandeer or a Misdirection;
/// - ceased or moved off the stack before the row `until`, the end of the
///   caller's own window.
///
/// No scan is entered, so nothing recurses.
fn copy_removed_v1(
    state: &GameState,
    after: usize,
    (at, until): (usize, usize),
    spell: ObjectId,
) -> bool {
    top_open_aim_v1(state, None, after, (at, until), spell, false) == Some(true)
}

/// The live controller of `object` when it can stand for the controller its
/// entry at the row `entry` put it under, where control changes go
/// unrecorded (rulings 1255-1268): the live object is that same
/// incarnation, still on the battlefield, and the entry did not come from
/// the stack (a permanent spell enters under its own controller, the entry
/// row's `controller_before`, CR 608.3a). A later incarnation's or a
/// departed card's controller never stands in for the entering player.
fn live_entrant_controller_v1(
    state: &GameState,
    object: ObjectId,
    entry: usize,
) -> Option<PlayerId> {
    let live = state.objects.try_get(object)?;
    (live.zone == Zone::Battlefield
        && zone_and_zcc_at(state, object, entry)
            == Some((Zone::Battlefield, live.zone_change_count))
        && !matches!(
            state.engine.event_history.get(entry),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Stack,
                ..
            })
        ))
    .then_some(live.controller)
}

/// The controller of the one `Targeted` row of `identity` logged before its
/// publication at `cast_at` and after the previous cast (round 9 of PR
/// #1173, finding 9): `engine::finalize_cast` writes the original target
/// under the casting controller before it publishes the cast, and a later
/// redirect is a separate row after it, by whoever redirected. None unless
/// exactly one such row exists.
#[cfg(feature = "popular-202612-fixtures")]
fn original_marker_controller_v1(
    state: &GameState,
    cast_at: usize,
    identity: StackItemId,
) -> Option<PlayerId> {
    let history = &state.engine.event_history;
    let start = history[..cast_at]
        .iter()
        .rposition(|row| {
            matches!(
                row,
                event::CommittedEvent::SpellCast { .. }
                    | event::CommittedEvent::PublishedCastIdentityV1 { .. }
            )
        })
        .map_or(0, |at| at + 1);
    let mut markers = (start..cast_at).filter_map(|at| match history.get(at) {
        Some(event::CommittedEvent::Targeted {
            targeting_stack_item,
            targeting_controller,
            ..
        }) if *targeting_stack_item == identity => Some(*targeting_controller),
        _ => None,
    });
    match (markers.next(), markers.next()) {
        (Some(controller), None) => Some(controller),
        _ => None,
    }
}

/// The copied end-step sacrifice count and Nightmare flag the native
/// histories give the token incarnation `token` as it was created (round 9
/// of PR #1173, findings 7 and 8): its unique `CopiedTokenAbilitiesEnteredV1`
/// count (zero with none) and whether a `NightmareCopyEnteredV1` names it.
/// The creation writes both from the installed values, and they stay after
/// the token departs. None when several ability entries name it.
fn native_token_abilities_v1(state: &GameState, token: ObjectLinkV4) -> Option<(u32, bool)> {
    let history = &state.engine.event_history;
    let mut counts = history
        .of_kinds_v2(&[EventKindV1::CopiedTokenAbilitiesEnteredV1])
        .filter_map(|(_, event)| match event {
            event::CommittedEvent::CopiedTokenAbilitiesEnteredV1 {
                source, instances, ..
            } if source.source == token.object
                && source.zone_change_count == token.zone_change_count =>
            {
                Some(*instances)
            }
            _ => None,
        });
    let count = match (counts.next(), counts.next()) {
        (None, _) => 0,
        (Some(count), None) => count,
        _ => return None,
    };
    let nightmare = history
        .of_kinds_v2(&[EventKindV1::NightmareCopyEnteredV1])
        .any(|(_, event)| {
            matches!(event, event::CommittedEvent::NightmareCopyEnteredV1 { entry }
                if entry.source.source == token.object
                    && entry.source.zone_change_count == token.zone_change_count)
        });
    Some((count, nightmare))
}

/// Whether the token-copy receipt of `producer` naming its creation at
/// `create_at` is Springheart Nantuko's (round 9 of PR #1173, finding 6): it
/// claims that definition, or its recorded source at its recorded
/// generation was a Springheart Nantuko on the battlefield at the creation,
/// whatever definition it claims. A receipt so resolved faces the
/// Springheart checks, its claimed definition among them; genuine receipts
/// of other writers stay theirs.
fn springheart_writer_v1(
    state: &GameState,
    producer: &AbilitySourceContractV4,
    create_at: usize,
) -> bool {
    card_id_by_name(crate::eternal_cube_c8b_v1::SPRINGHEART_NANTUKO) == Some(producer.card_def)
        || (zone_and_zcc_at(state, producer.source, create_at)
            == Some((Zone::Battlefield, producer.zone_change_count))
            && object_was_named_on_battlefield_at(
                state,
                producer.source,
                crate::eternal_cube_c8b_v1::SPRINGHEART_NANTUKO,
                create_at,
            ))
}

/// Whether `card_def` is Fable of the Mirror-Breaker, whose back face is
/// Reflection of Kiki-Jiki.
fn reflection_definition_v1(card_def: u16) -> bool {
    CARD_DEFS
        .get(usize::from(card_def))
        .and_then(|def| def.transform_face.as_ref())
        .is_some_and(|face| face.name == "Reflection of Kiki-Jiki")
}

/// A possible receipt-free token copy for one controller (round 9 of PR
/// #1173, finding 2, and round 9b, items 1 and 3) by Reflection of
/// Kiki-Jiki's ability, Three Steps Ahead's copy mode or Blue Sun's Twilight
/// at X five or more, from recorded evidence only: the identity, its final
/// copy target's incarnation, the rows marking targets under it (first and
/// last), and where a creation it explains may lie (after `opens`, before
/// `closes`).
struct ReceiptFreeCopyV1 {
    identity: StackItemId,
    target: ObjectLinkV4,
    marked: (usize, usize),
    opens: usize,
    closes: usize,
    #[cfg(feature = "popular-202612-fixtures")]
    spell_printing: Option<u16>,
}

/// The receipt-free copy opportunities of `controller` before `end`
/// (`ReceiptFreeCopyV1`). These writers copy their target's live copiable
/// values as they resolve, through `standard_cards_v1::try_create_token_copy`
/// or `eternal_cube_c8b_v1::create_token_copy` without a receipt, so no
/// record links a creation to them (#1166); each is a bounded possibility.
///
/// For Three Steps Ahead and Blue Sun's Twilight, check the printing of a
/// cast against its publication, or the origin of a spell copy against
/// its creation record. Each has a separate stack identity. A cast logs
/// the original targets before publication. A spell copy logs them after
/// creation, even when it keeps the same targets. The copy mode targets
/// a battlefield permanent at its recorded generation. Three Steps Ahead
/// can also have an earlier stack target for its counter mode. A redirect
/// can change the final permanent target. Credit a creation only after
/// the last target row and before the spell departs or its copy ceases.
/// A spell waiting on the stack has not made its token yet.
/// Blue Sun's Twilight copies only at X five or more. A known lower X
/// rules it out, while an unrecorded X leaves it possible.
///
/// Reflection of Kiki-Jiki: an activation pays its {T} before its targets
/// are logged (`engine.rs`: the cost payment, then
/// `log_final_targeting_events`). Each `Tap` row of a Reflection (Fable of
/// the Mirror-Breaker transformed, on the battlefield at that incarnation and
/// possibly `controller`'s) is bound to the first `Targeted` row after it in
/// the same step, with no other Reflection tap between: that row's identity
/// is no published cast, a possible allocated identity owning no other
/// record, marked last there, by `controller`, naming another permanent on
/// the battlefield. An earlier target row is never bound to a later tap, and
/// each tap and identity is used once. It explains creations after that row
/// in the step (the ability resolves before the step ends).
fn receipt_free_copy_opportunities_v1(
    state: &GameState,
    end: usize,
    controller: PlayerId,
) -> Vec<ReceiptFreeCopyV1> {
    let history = &state.engine.event_history;
    let row = |at: usize| history.get(at).filter(|_| at < end);
    let battlefield = Zone::Battlefield;
    let boundary = |event: &event::CommittedEvent| {
        matches!(
            event,
            event::CommittedEvent::UpkeepBegan { .. }
                | event::CommittedEvent::BeginningPrecombatMainV1 { .. }
                | event::CommittedEvent::BeginningOfCombat { .. }
                | event::CommittedEvent::BeginningEndStep { .. }
        )
    };
    let step_end = |at: usize| {
        (at + 1..end)
            .find(|&i| row(i).is_some_and(boundary))
            .unwrap_or(end)
    };
    let marks = |identity: StackItemId| {
        let rows: Vec<usize> = (0..end)
            .filter(|&at| {
                matches!(row(at), Some(event::CommittedEvent::Targeted { targeting_stack_item, .. })
                    if *targeting_stack_item == identity)
            })
            .collect();
        Some((*rows.first()?, *rows.last()?))
    };
    // The battlefield target a row of `identity` at `at` names, if any.
    let copy_target = |at: usize, identity: StackItemId| match row(at) {
        Some(event::CommittedEvent::Targeted {
            target,
            target_zone_change_count,
            targeting_stack_item,
            targeting_controller,
        }) if *targeting_stack_item == identity
            && zone_and_zcc_at(state, *target, at)
                == Some((battlefield, *target_zone_change_count)) =>
        {
            Some((
                ObjectLinkV4 {
                    object: *target,
                    zone_change_count: *target_zone_change_count,
                },
                *targeting_controller,
            ))
        }
        _ => None,
    };
    let fable =
        card_id_by_name("Fable of the Mirror-Breaker").filter(|&id| reflection_definition_v1(id));
    // Each tap belongs to its own incarnation, including a second tap
    // before the marker. A later equip can cover the source definition.
    let reflection_at = |object: ObjectId, at: usize| {
        let (Zone::Battlefield, generation) = zone_and_zcc_at(state, object, at)? else {
            return None;
        };
        incarnation_had_card_def_v1(state, object, generation, fable?).then_some(generation)
    };
    let copying = [
        card_id_by_name("Three Steps Ahead"),
        card_id_by_name("Blue Sun's Twilight"),
    ];
    let blue_sun = card_id_by_name("Blue Sun's Twilight");
    // A spell is popped before its effect runs. While it is still waiting,
    // its target cannot explain an earlier creation, even if a copy of it
    // has resolved. A popped spell can have made a token before suspending.
    let can_explain = |id: StackItemId, printing: u16| {
        copying.contains(&Some(printing))
            && !state.stack.iter().any(|item| item.v4.stack_item_id == id)
            && !(Some(printing) == blue_sun
                && state.engine.pending_effect.as_ref().is_some_and(|pending| {
                    let item = &pending.resolving_item;
                    item.v4.stack_item_id == id && item.v4.x_value < 5
                }))
    };
    let mut opportunities = Vec::new();
    let mut published = std::collections::BTreeSet::new();
    for (at, event) in history
        .of_kinds_v2(&[
            EventKindV1::PublishedCastIdentityV1,
            EventKindV1::SpellCopyCreatedV1,
        ])
        .take_while(|(at, _)| *at < end)
    {
        let (source, identity, printing, virtual_copy) = match event {
            event::CommittedEvent::PublishedCastIdentityV1 { receipt } => {
                published.insert(receipt.stack_item_id);
                let Some(printing) = state.objects.try_get(receipt.spell).and_then(|spell| {
                    crate::cast_identity_v1::checked_printing(state, at, receipt, spell.owner)
                        .ok()
                        .flatten()
                }) else {
                    continue;
                };
                if receipt.controller != controller {
                    continue;
                }
                (receipt.spell, receipt.stack_item_id, printing, false)
            }
            event::CommittedEvent::SpellCopyCreatedV1 {
                copy,
                stack_item_id,
                origin,
            } => {
                published.insert(*stack_item_id);
                // The arena object retains the exact origin after ceasing.
                // The copy's owner can differ from the parent's controller.
                let Some(spell) = state.objects.try_get(*copy) else {
                    continue;
                };
                if spell.owner != controller
                    || spell.spell_copy_origin != Some(*origin)
                    || spell.card_def != origin.parent_card_def
                    || stack_item_id.0 == 0
                    || stack_item_id.0 > state.engine.next_stack_item_id
                {
                    continue;
                }
                (*copy, *stack_item_id, spell.card_def, true)
            }
            _ => continue,
        };
        if !can_explain(identity, printing) {
            continue;
        }
        let closes = (at + 1..end)
            .find(|&i| match row(i) {
                Some(event::CommittedEvent::ZoneChange { object, .. }) => *object == source,
                Some(event::CommittedEvent::SpellCopyCeasedV1 { copy, .. }) => *copy == source,
                _ => false,
            })
            .unwrap_or(end);
        let Some(marked) = marks(identity) else {
            continue;
        };
        let start = if virtual_copy {
            // Unlike a cast, a copied spell publishes its own targets AFTER
            // its creation. A counter mode may target the stack first.
            if marked.0 <= at || timely_copy_v1(state, at, closes).is_none() {
                continue;
            }
            let Some((_, original_controller)) =
                (at + 1..closes).find_map(|i| copy_target(i, identity))
            else {
                continue;
            };
            if original_controller != controller {
                continue;
            }
            at + 1
        } else {
            let start = history[..at]
                .iter()
                .rposition(|previous| {
                    matches!(
                        previous,
                        event::CommittedEvent::SpellCast { .. }
                            | event::CommittedEvent::PublishedCastIdentityV1 { .. }
                    )
                })
                .map_or(0, |previous| previous + 1);
            let originals: Vec<(ObjectLinkV4, PlayerId)> = (start..at)
                .filter_map(|i| copy_target(i, identity))
                .collect();
            let [(_, original_controller)] = originals.as_slice() else {
                continue;
            };
            if *original_controller != controller {
                continue;
            }
            start
        };
        let Some((target, _)) = (start..closes).rev().find_map(|i| copy_target(i, identity)) else {
            continue;
        };
        opportunities.push(ReceiptFreeCopyV1 {
            identity,
            target,
            marked,
            opens: at,
            closes,
            #[cfg(feature = "popular-202612-fixtures")]
            spell_printing: Some(printing),
        });
    }
    let mut used = std::collections::BTreeSet::new();
    for tap in 0..end {
        let Some(event::CommittedEvent::Tap { object: reflection }) = row(tap) else {
            continue;
        };
        let Some(generation) = reflection_at(*reflection, tap) else {
            continue;
        };
        if !may_control_at_v1(state, (*reflection, generation), tap, controller, None) {
            continue;
        }
        let stop = step_end(tap);
        let Some(marker) = (tap + 1..stop)
            .find(|&i| matches!(row(i), Some(event::CommittedEvent::Targeted { .. })))
        else {
            continue;
        };
        if (tap + 1..marker).any(|i| {
            matches!(row(i), Some(event::CommittedEvent::Tap { object })
                if reflection_at(*object, i).is_some())
        }) {
            continue;
        }
        let Some(event::CommittedEvent::Targeted {
            targeting_stack_item: identity,
            ..
        }) = row(marker)
        else {
            continue;
        };
        let Some((target, marker_controller)) = copy_target(marker, *identity) else {
            continue;
        };
        let Some(marked) = marks(*identity) else {
            continue;
        };
        // Every row of the identity lies in this activation: none before
        // its tap, the last at the bound row.
        if marker_controller != controller
            || marked.0 < tap
            || marked.1 != marker
            || target.object == *reflection
            || published.contains(identity)
            || !stack_item_in_bounds(state, *identity, None)
            || history
                .iter()
                .any(|event| event_uses_stack_item(event, *identity, true))
            || !used.insert(*identity)
        {
            continue;
        }
        opportunities.push(ReceiptFreeCopyV1 {
            identity: *identity,
            target,
            marked,
            opens: marker,
            closes: stop,
            #[cfg(feature = "popular-202612-fixtures")]
            spell_printing: None,
        });
    }
    opportunities
}

/// The definition the target of `opportunity` has just before the creation
/// at `first`, when that opportunity can explain it: `first` within its
/// window, after its last target row, the target there at the marked
/// generation and possibly `controller`'s just before (each writer rechecks
/// its target as it resolves). A token's definition then
/// (`token_def_at_v1`); a nontoken permanent's, by that incarnation's own
/// records then (`incarnation_def_at_v1`, round 9b, item 2), never its live
/// or later definition. None otherwise.
fn receipt_free_copy_definition_v1(
    state: &GameState,
    opportunity: &ReceiptFreeCopyV1,
    first: usize,
    controller: PlayerId,
) -> Option<u16> {
    let target = opportunity.target;
    let explains = opportunity.opens < first
        && first < opportunity.closes
        && opportunity.marked.1 < first
        && zone_and_zcc_before(state, target.object, first)
            == Some((Zone::Battlefield, target.zone_change_count))
        && may_control_at_v1(
            state,
            (target.object, target.zone_change_count),
            first - 1,
            controller,
            None,
        );
    if !explains {
        return None;
    }
    if state.objects.try_get(target.object)?.v4.is_token {
        token_def_at_v1(state, target.object, first)
    } else {
        incarnation_def_at_v1(state, target, first)
    }
}

/// The definition the nontoken permanent incarnation `link` had just before
/// `at`, by its own records (round 9b of PR #1173, item 2), never a later or
/// borrowed one: the latest copy record on that incarnation since it entered
/// that still applies there (a Saheeli application that turn and an Absorbing
/// Man application before its expiry, each checked directly; an entry
/// application, checked by `entry_application_direct_v1`, lasting the
/// incarnation; a Phyrexian Metamorph's copy as it entered); else the
/// definition it entered as (`entering_definition_v1`: its cast or physical
/// printing). None when the applicable record fails its check.
fn incarnation_def_at_v1(state: &GameState, link: ObjectLinkV4, at: usize) -> Option<u16> {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    let history = &state.engine.event_history;
    let at = at.min(history.len());
    let entered = (0..at)
        .rev()
        .find(|&i| {
            matches!(
                history.get(i),
                Some(event::CommittedEvent::ZoneChange {
                    object,
                    to: Zone::Battlefield,
                    ..
                }) if *object == link.object
            ) && zone_and_zcc_at(state, link.object, i)
                == Some((Zone::Battlefield, link.zone_change_count))
        })
        .unwrap_or(0);
    for i in (entered..at).rev() {
        match history.get(i) {
            Some(event::CommittedEvent::CopyEntryProvenanceV1 { journal }) => {
                match journal.as_ref() {
                    ProvenanceV1::SaheeliApplied {
                        source,
                        stack_item,
                        host,
                        model,
                        values,
                    } if *host == link => {
                        if (i + 1..at).any(|k| {
                            matches!(
                                history.get(k),
                                Some(event::CommittedEvent::UpkeepBegan { .. })
                            )
                        }) {
                            continue;
                        }
                        let agrees = saheeli_application_direct_v1(
                            state,
                            i,
                            *source,
                            *stack_item,
                            *host,
                            *model,
                            values,
                        ) && link_could_have_card_def(state, *model, values.card_def);
                        return agrees.then_some(values.card_def);
                    }
                    ProvenanceV1::EntryCopyApplied {
                        host,
                        donor,
                        values,
                    } if *host == link => {
                        return entry_application_direct_v1(state, i, *host, *donor, values)
                            .map(|_| values.card_def);
                    }
                    ProvenanceV1::AbsorbingCopyApplied {
                        host,
                        donor,
                        until_turn_of,
                        card_def,
                        face_index,
                        stack_item,
                        ..
                    } if *host == link => {
                        if absorbing_expired_before_v1(state, *until_turn_of, i + 1, at) {
                            continue;
                        }
                        let agrees = absorbing_application_direct_v1(
                            state,
                            i,
                            *host,
                            *donor,
                            *until_turn_of,
                            *card_def,
                            *face_index,
                            *stack_item,
                        ) && link_could_have_card_def(state, *donor, *card_def);
                        return agrees.then_some(*card_def);
                    }
                    _ => {}
                }
            }
            Some(event::CommittedEvent::MeddlingMageEntryV1 { journal }) => {
                if let JournalV1::MetamorphCopied { entrant, copy, .. } = journal.as_ref() {
                    if entrant.source == link.object
                        && entrant.zone_change_count == link.zone_change_count
                    {
                        return Some(
                            copy.values
                                .as_ref()
                                .map_or(copy.copied.card_def, |values| values.card_def),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    entering_definition_v1(state, link)
}

/// Whether a copy record before `before` gives `definition` the creature
/// grant `grant`: an entry application, a token receipt, a Saheeli
/// application or a Phyrexian Metamorph copy (the records with copiable
/// values). With none, no token of that definition can have inherited that
/// grant, and `copied_token_grant_v1` looks no further.
#[cfg(feature = "popular-202612-fixtures")]
fn grant_origin_recorded_v1(
    state: &GameState,
    before: usize,
    definition: u16,
    grant: CreatureGrantV1,
) -> bool {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    let granted = |values: &CopiableValuesV1| {
        values.card_def == definition && values.mods.creature_grant_v1 == grant
    };
    state
        .engine
        .event_history
        .of_kinds_v2(&[
            EventKindV1::CopyEntryProvenanceV1,
            EventKindV1::MeddlingMageEntryV1,
        ])
        .take_while(|(at, _)| *at < before)
        .any(|(_, event)| match event {
            event::CommittedEvent::CopyEntryProvenanceV1 { journal } => match journal.as_ref() {
                ProvenanceV1::EntryCopyApplied { values, .. }
                | ProvenanceV1::TokenCopyCreated { values, .. }
                | ProvenanceV1::SaheeliApplied { values, .. } => granted(values),
                _ => false,
            },
            event::CommittedEvent::MeddlingMageEntryV1 { journal } => matches!(
                journal.as_ref(),
                JournalV1::MetamorphCopied { copy, .. }
                    if copy.values.as_ref().is_some_and(granted)
            ),
            _ => false,
        })
}

/// Aegis and E7a can hide the installed modifiers. Phasing also hides
/// the permanent, without ending its incarnation. Check the saved links
/// directly because the gameplay queries exclude phased permanents.
/// Saheeli replaces the installed modifiers and Absorbing Man has a
/// separate copy record.
#[cfg(feature = "popular-202612-fixtures")]
fn hidden_token_mods_v1(state: &GameState, token: ObjectLinkV4) -> Option<C8bCopyModsV1> {
    let live = state.objects.try_get(token.object)?;
    if !crate::state::battlefield_incarnation_holds(state, token)
        || live.v4.face_down_v1.is_some()
        || (live.zone == Zone::Battlefield
            && !crate::standard_cards_v1::overwriting_copy_on_top(state, token))
        || crate::eternal_cube_c8b_v1::has_saheeli_copy_link(state, token)
        || state.eternal_v1.as_ref().is_some_and(|eternal| {
            eternal
                .c8c
                .absorbing_copies
                .iter()
                .any(|copy| copy.host == token)
        })
    {
        return None;
    }
    Some(current_copy_mods(state, token).unwrap_or_default())
}

/// The creature grant observed on the receipt-free token `token`, created
/// at `created` with `definition` (rulings 918-945 on PR #1173):
/// `Ok(Some(grant))` while that incarnation is on the battlefield with no
/// copy layer over it, its own installed grant, also read directly from
/// the same link under Aegis or E7a or while phased out. Otherwise
/// use the grant in the values that later copies taken from it with its
/// definition record, which preserve the source's grant: a Phyrexian
/// Metamorph copy naming it as copied, a token receipt naming it as donor,
/// a Saheeli application naming it as model, or the entry application of a
/// Phantasmal Image naming it as donor. A recipient with its own creature
/// copy rule (Mockingbird) records its own grant, never the donor's, so its
/// entry application observes nothing. Each observation is classified at
/// its own position (round 9 of PR #1173, finding 4): one taken while a
/// Saheeli, Sublime Artificer application covered the token that turn (the
/// latest on it, no upkeep since) observes that application's values and
/// must record its grant, else it contradicts the effect it was taken
/// under, and so does an application failing its direct checks
/// (`saheeli_application_direct_v1`). A matching Aegis can instead
/// expose a normal printing. A receiver seeing just that form observes
/// no underlying grant. All other observations of the token agree, or
/// the function reports a contradiction.
#[cfg(feature = "popular-202612-fixtures")]
fn observed_token_grant_v1(
    state: &GameState,
    token: ObjectLinkV4,
    created: usize,
    definition: u16,
) -> Result<Option<CreatureGrantV1>, ()> {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    if state.objects.try_get(token.object).is_some_and(|live| {
        live.zone == Zone::Battlefield && live.zone_change_count == token.zone_change_count
    }) && !copy_layer_over_v1(state, token.object)
    {
        return Ok(Some(creature_grant(state, token.object)));
    }
    if let Some(installed) = hidden_token_mods_v1(state, token) {
        return Ok(Some(installed.creature_grant_v1));
    }
    let history = &state.engine.event_history;
    let preserved = |values: &CopiableValuesV1| {
        (values.card_def == definition).then_some(values.mods.creature_grant_v1)
    };
    let layer_at = |at: usize| -> Result<Option<CreatureGrantV1>, ()> {
        for i in (created + 1..at).rev() {
            match history.get(i) {
                Some(event::CommittedEvent::UpkeepBegan { .. }) => return Ok(None),
                Some(event::CommittedEvent::CopyEntryProvenanceV1 { journal }) => {
                    if let ProvenanceV1::SaheeliApplied {
                        source,
                        stack_item,
                        host,
                        model,
                        values,
                    } = journal.as_ref()
                    {
                        if *host == token {
                            return if saheeli_application_direct_v1(
                                state,
                                i,
                                *source,
                                *stack_item,
                                *host,
                                *model,
                                values,
                            ) {
                                Ok(Some(values.mods.creature_grant_v1))
                            } else {
                                Err(())
                            };
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(None)
    };
    let mut own: Option<CreatureGrantV1> = None;
    for (at, event) in history
        .of_kinds_v2(&[
            EventKindV1::CopyEntryProvenanceV1,
            EventKindV1::MeddlingMageEntryV1,
        ])
        .filter(|(at, _)| *at > created)
    {
        let observed = match event {
            event::CommittedEvent::CopyEntryProvenanceV1 { journal } => match journal.as_ref() {
                ProvenanceV1::EntryCopyApplied {
                    host,
                    donor,
                    values,
                } if *donor == token && entry_rule_for_link(state, *host).is_none() => {
                    preserved(values)
                }
                ProvenanceV1::TokenCopyCreated { donor, values, .. } if *donor == token => {
                    preserved(values)
                }
                ProvenanceV1::SaheeliApplied { model, values, .. } if *model == token => {
                    preserved(values)
                }
                _ => None,
            },
            event::CommittedEvent::MeddlingMageEntryV1 { journal } => match journal.as_ref() {
                JournalV1::MetamorphCopied { copy, .. }
                    if copy.copied.source == token.object
                        && copy.copied.zone_change_count == token.zone_change_count =>
                {
                    match copy.values.as_ref() {
                        Some(values) => preserved(values),
                        None => (copy.copied.card_def == definition).then(CreatureGrantV1::default),
                    }
                }
                _ => None,
            },
            _ => None,
        };
        let Some(observed) = observed else {
            continue;
        };
        let layer = layer_at(at)?;
        if observed.is_empty()
            && overwriting_definition_at_v1(
                state,
                token,
                definition,
                definition,
                0,
                created + 1,
                at,
            )
        {
            continue;
        }
        match layer {
            Some(layer) => {
                if observed != layer {
                    return Err(());
                }
            }
            None => match own {
                None => own = Some(observed),
                Some(first) if first != observed => return Err(()),
                Some(_) => {}
            },
        }
    }
    Ok(own)
}

/// The creature grant of a receipt-free token that Esika's Chariot or Ocelot
/// Pride can have copied (rulings 905-945 on PR #1173). Both copy their
/// source's grant (`standard_cards_v1::try_create_token_copy`), and no
/// record links a creation to its source (#1166), so the grant is
/// validated, never derived: the grant observed on the token
/// (`observed_token_grant_v1`) is accepted when empty, as an ordinary
/// token's, and a nonempty one only when a copy record before the token's
/// creation gives its definition that grant (`grant_origin_recorded_v1`)
/// and some token a recorded opportunity can have copied into that creation
/// possibly had it (`copied_grant_supported_v1`). An observation alone
/// creates no grant. With none, `Some(None)`: the grant is unobserved,
/// which is no empty grant (round 11a of PR #1173, finding 4 of the review
/// at dec9bec72, rulings 1455-1462), and `receipt_free_token_mods_v1`
/// decides it. None refuses: retained copies that disagree, or an observed
/// grant with no such support.
#[cfg(feature = "popular-202612-fixtures")]
fn copied_token_grant_v1(
    state: &GameState,
    token: ObjectLinkV4,
    before: usize,
    depth: u8,
) -> Option<Option<CreatureGrantV1>> {
    let history = &state.engine.event_history;
    let Some((created, definition, controller)) =
        (0..before.min(history.len())).find_map(|at| match history.get(at) {
            Some(event::CommittedEvent::CreateToken {
                object,
                token_def,
                controller,
                ..
            }) if *object == token.object => Some((at, *token_def, *controller)),
            _ => None,
        })
    else {
        return Some(Some(CreatureGrantV1::default()));
    };
    let observed = match observed_token_grant_v1(state, token, created, definition) {
        Err(()) => return None,
        Ok(None) => return Some(None),
        Ok(Some(observed)) => observed,
    };
    if observed.is_empty() {
        return Some(Some(observed));
    }
    (grant_origin_recorded_v1(state, created, definition, observed)
        && copied_grant_supported_v1(state, (created, definition, controller), observed, depth))
    .then_some(Some(observed))
}

/// Whether the copy source `source` possibly had the creature grant `grant`
/// at `at` (rulings 934-945 on PR #1173, item 2): `grant_ancestry_v1` from
/// that one source. The absence of an observation is no empty grant, and
/// the demand alone gives none.
#[cfg(feature = "popular-202612-fixtures")]
fn source_grant_possible_v1(
    state: &GameState,
    source: ObjectLinkV4,
    at: usize,
    grant: CreatureGrantV1,
    depth: u8,
) -> bool {
    grant_ancestry_v1(state, vec![(source, at)], grant, depth)
}

/// Whether a source that a recorded opportunity can have copied into the
/// creation at `created` of `definition` for `controller` possibly had
/// `grant` there (`copy_opportunity_sources_v1`, `grant_ancestry_v1`).
#[cfg(feature = "popular-202612-fixtures")]
fn copied_grant_supported_v1(
    state: &GameState,
    (created, definition, controller): (usize, u16, PlayerId),
    grant: CreatureGrantV1,
    depth: u8,
) -> bool {
    let sources = copy_opportunity_sources_v1(state, (created, definition, controller))
        .into_iter()
        .map(|source| (source, created))
        .collect();
    grant_ancestry_v1(state, sources, grant, depth)
}

/// The copy sources that a recorded opportunity can have copied into the
/// creation at `created` of `definition` for `controller`, each of that
/// definition at the copy, with the checks of Springheart's trigger
/// conservation: an Esika's Chariot trigger's final target
/// (`chariot_opportunities_v1`, `chariot_target_definition_v1`); at that
/// player's end step with a life gain, Ocelot Prides and the city's
/// blessing, a token created that turn before a resolution's Cat
/// (`pride_end_step_v1`, `pride_fresh_cat_v1`, `pride_source_v1`); and the
/// target of a receipt-free Reflection of Kiki-Jiki or Three Steps Ahead
/// copy (`receipt_free_copy_opportunities_v1`, round 9 of PR #1173, finding
/// 2). Every source was on the battlefield before the creation.
#[cfg(feature = "popular-202612-fixtures")]
fn copy_opportunity_sources_v1(
    state: &GameState,
    (created, definition, controller): (usize, u16, PlayerId),
) -> Vec<ObjectLinkV4> {
    let history = &state.engine.event_history;
    let end = created + 1;
    let token = |object: ObjectId| ObjectLinkV4 {
        object,
        zone_change_count: 0,
    };
    let mut sources: Vec<ObjectLinkV4> = chariot_opportunities_v1(state, end, controller)
        .iter()
        .filter(|opportunity| {
            chariot_target_definition_v1(state, opportunity, created, controller)
                == Some(definition)
        })
        .map(|opportunity| ObjectLinkV4 {
            object: opportunity.target,
            zone_change_count: opportunity.generation,
        })
        .collect();
    sources.extend(
        receipt_free_copy_opportunities_v1(state, end, controller)
            .iter()
            .filter(|opportunity| {
                receipt_free_copy_definition_v1(state, opportunity, created, controller)
                    == Some(definition)
            })
            .map(|opportunity| opportunity.target),
    );
    if !city_blessed_v1(state, controller) {
        return sources;
    }
    let claimed = token_copy_claims_v1(state);
    for end_step in 0..created {
        if !matches!(
            history.get(end_step),
            Some(event::CommittedEvent::BeginningEndStep { active_player, .. })
                if *active_player == controller
        ) || (end_step + 1..created).any(|at| {
            matches!(
                history.get(at),
                Some(event::CommittedEvent::UpkeepBegan { .. })
            )
        }) {
            continue;
        }
        let Some((upkeep, _)) = pride_end_step_v1(state, end, controller, end_step) else {
            continue;
        };
        let mut requests = std::collections::BTreeSet::new();
        for start in end_step + 1..created {
            if pride_fresh_cat_v1(state, end, controller, start, &claimed, &mut requests) {
                sources.extend(
                    (upkeep..start)
                        .filter_map(|at| pride_source_v1(state, end, controller, at, start))
                        .filter(|&(_, copied)| copied == definition)
                        .map(|(source, _)| token(source)),
                );
            }
        }
    }
    sources
}

/// Whether some source in `start` (a copy source and the position it is
/// read at) possibly had the creature grant `grant` there (rulings 934-945
/// on PR #1173, and round 9, finding 5). A plain receipt-free token (no
/// receipt, no Fractured Identity creation, no copy application on it
/// before that position) keeps one grant for its incarnation: one whose
/// observation (`observed_token_grant_v1`) is that grant, or that nothing
/// observes, with a recorded origin of that grant for its definition
/// (`grant_origin_recorded_v1`), possibly had it when a source that an
/// opportunity can have copied into its own creation possibly had it
/// (`copy_opportunity_sources_v1`); the empty grant is its default. Any
/// other source is authenticated there (`authenticated_mods_for_link`,
/// which keeps its own bound). The search is a worklist, not recursion:
/// each step reads a source at the creation of the copy made from it, and
/// every source there was created strictly earlier, so the positions
/// strictly decrease along every path and no evidence, however malformed,
/// forms a cycle; each source and position is read once (the visited set),
/// so the work is bounded by the token creations and creation positions in
/// the history, whatever the ancestry's length, and authentication depth is
/// not spent per generation.
#[cfg(feature = "popular-202612-fixtures")]
fn grant_ancestry_v1(
    state: &GameState,
    start: Vec<(ObjectLinkV4, usize)>,
    grant: CreatureGrantV1,
    depth: u8,
) -> bool {
    let history = &state.engine.event_history;
    let mut visited = std::collections::BTreeSet::new();
    let mut pending = start;
    while let Some((source, at)) = pending.pop() {
        if !visited.insert((source.object, source.zone_change_count, at)) {
            continue;
        }
        let created = if source.zone_change_count == 0 {
            (0..at.min(history.len())).find_map(|position| match history.get(position) {
                Some(event::CommittedEvent::CreateToken {
                    object,
                    token_def,
                    controller,
                    ..
                }) if *object == source.object => Some((position, *token_def, *controller)),
                _ => None,
            })
        } else {
            None
        };
        let plain = created.filter(|_| {
            state
                .objects
                .try_get(source.object)
                .is_some_and(|live| live.v4.is_token)
                && token_copy_receipt_of_v1(state, source.object, at) == Some(None)
                && fractured_identity_grant_v1(state, source, at, depth).is_none()
                && !copy_applied_before_v1(state, source, at)
        });
        let Some((created, definition, controller)) = plain else {
            if authenticated_mods_for_link(state, source, at, depth + 1)
                .is_some_and(|mods| mods.creature_grant_v1 == grant)
            {
                return true;
            }
            continue;
        };
        let compatible = match observed_token_grant_v1(state, source, created, definition) {
            Err(()) => false,
            Ok(Some(observed)) => observed == grant,
            Ok(None) => true,
        };
        if !compatible {
            continue;
        }
        if grant.is_empty() {
            return true;
        }
        if grant_origin_recorded_v1(state, created, definition, grant) {
            pending.extend(
                copy_opportunity_sources_v1(state, (created, definition, controller))
                    .into_iter()
                    .map(|parent| (parent, created)),
            );
        }
    }
    false
}

/// Whether an entry, Saheeli or Absorbing Man copy application names
/// `link` as its host before `at`.
#[cfg(feature = "popular-202612-fixtures")]
fn copy_applied_before_v1(state: &GameState, link: ObjectLinkV4, at: usize) -> bool {
    state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::CopyEntryProvenanceV1])
        .take_while(|(position, _)| *position < at)
        .any(|(_, event)| {
            matches!(
                event,
                event::CommittedEvent::CopyEntryProvenanceV1 { journal }
                    if matches!(
                        journal.as_ref(),
                        ProvenanceV1::EntryCopyApplied { host, .. }
                            | ProvenanceV1::SaheeliApplied { host, .. }
                            | ProvenanceV1::AbsorbingCopyApplied { host, .. }
                            if *host == link
                    )
            )
        })
}

/// Computes the exact authenticated `C8bCopyModsV1` for `link` as of `before`
/// strictly from committed copy/token receipts and donor lineage, never from
/// global battlefield presence of unrelated cards.
fn authenticated_mods_for_link(
    state: &GameState,
    link: ObjectLinkV4,
    before: usize,
    depth: u8,
) -> Option<C8bCopyModsV1> {
    if depth > 8 {
        return None;
    }
    let live = state.objects.try_get(link.object)?;

    if let Some((_, applied)) = saheeli_applied_at_entry(state, link, before, depth + 1) {
        return Some(applied.mods.clone());
    }

    let history = &state.engine.event_history[..before];

    // Latest active Absorbing Man copy on `link` before `before`.
    for (at, ev) in history.iter().enumerate().rev() {
        let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
            continue;
        };
        let ProvenanceV1::AbsorbingCopyApplied {
            host,
            donor,
            until_turn_of,
            card_def,
            face_index,
            added_artifact,
            stack_item,
        } = journal.as_ref()
        else {
            continue;
        };
        if *host != link {
            continue;
        }
        if absorbing_expired_before_v1(state, *until_turn_of, at + 1, before) {
            break;
        }
        if !validate_absorbing_provenance(
            state,
            at,
            *host,
            *donor,
            *until_turn_of,
            *card_def,
            *face_index,
            *added_artifact,
            *stack_item,
            depth,
        ) {
            return None;
        }
        return Some(absorbing_mods(*added_artifact));
    }

    // As-enters copy on `link` (token or nontoken).
    for (at, ev) in history.iter().enumerate().rev() {
        let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
            continue;
        };
        let ProvenanceV1::EntryCopyApplied {
            host,
            donor,
            values,
        } = journal.as_ref()
        else {
            continue;
        };
        if *host != link {
            continue;
        }
        // Only battlefield copies inherit the donor's modifications.
        let kind = entry_application_direct_v1(state, at, *host, *donor, values)?;
        if kind == EntryCopyKindV1::SuperiorSpiderMan {
            return (values.mods == spider_man_mods()).then(|| values.mods.clone());
        }
        if !donor_def_and_face_match(
            state,
            *donor,
            at,
            values.card_def,
            values.face_index,
            Some(values.prototyped),
            depth + 1,
        ) {
            return None;
        }
        let installed = authenticated_mods_for_link(state, *donor, at, depth + 1)?;
        return captured_mods_match_v1(
            state,
            *donor,
            at,
            (values.card_def, values.face_index, values.prototyped),
            &installed,
            |visible| {
                let mut expected = visible.clone();
                match kind {
                    #[cfg(feature = "popular-202612-fixtures")]
                    EntryCopyKindV1::Creature(rule) => rule.grant().apply(&mut expected),
                    EntryCopyKindV1::PhantasmalImage => {
                        expected.merge_subtypes(&[Subtype::Illusion]);
                        expected.illusion_sacrifice = true;
                    }
                    EntryCopyKindV1::SuperiorSpiderMan => return false,
                }
                values.mods == expected
            },
        )
        .then(|| values.mods.clone());
    }

    // Token copy created by Vaultborn Tyrant or Springheart Nantuko. Its
    // receipt is the one naming its object anywhere in the history, before
    // this use (`token_copy_receipt_of_v1`; review of PR #1173 at
    // edfd38332, finding 3); with none, it is an ordinary token.
    if live.v4.is_token {
        // A selected row that is not this token's receipt is impossible:
        // refused (fail closed). No receipt at all is the ordinary token.
        if let Some(at) = token_copy_receipt_of_v1(state, link.object, before)? {
            let Some(event::CommittedEvent::CopyEntryProvenanceV1 { journal }) =
                state.engine.event_history.get(at)
            else {
                return None;
            };
            let ProvenanceV1::TokenCopyCreated {
                token,
                create_at,
                producer,
                donor,
                values,
                stack_item: _,
            } = journal.as_ref()
            else {
                return None;
            };
            if token.object != link.object {
                return None;
            }
            // The receipt is found by its token's object. The writer records
            // every token at generation 0, so a receipt naming this object
            // under another generation contradicts the token: refused, not
            // passed over to the receipt-free default below (review of PR
            // #1173 at 12afcb5ff, finding 1).
            if *token != link {
                return None;
            }
            // The receipt passes the identity and chronology checks every
            // token-copy receipt faces (`token_copy_receipt_admissible_v1`,
            // shared with Springheart's paid-Insect exemption): its batch is
            // checked whole, it binds its own creation, its identity is in
            // bounds and used by nothing outside the batch, and no receipt of
            // the same producer and donor overlaps it (reviews of PR #1173 at
            // 8e79bfd27, 873dfc8af and 12afcb5ff). No cast is ordered against
            // `stack_item` by number: a B21 rebuild renumbers stack identities
            // consistently but may reverse their order (#1151); the window and
            // the collision check place the producer by history position.
            token_copy_receipt_admissible_v1(state, at)?;
            if card_id_by_name(crate::eternal_cube_c8b_v1::VAULTBORN_TYRANT)
                == Some(producer.card_def)
            {
                // The producer's recorded owner is its physical card's,
                // which no zone change alters; its controller may differ
                // (review of PR #1173 at c1bcc9281, finding 6). The death
                // trigger records the zone it left (round 9, finding 7).
                if *donor
                    != (ObjectLinkV4 {
                        object: producer.source,
                        zone_change_count: producer.zone_change_count,
                    })
                    || producer.zone != crate::state::Zone::Battlefield
                    || !link_had_name(state, *donor, crate::eternal_cube_c8b_v1::VAULTBORN_TYRANT)
                    || state
                        .objects
                        .try_get(producer.source)
                        .is_none_or(|card| card.owner != producer.owner)
                {
                    return None;
                }
                let died_at =
                    history[..*create_at]
                        .iter()
                        .enumerate()
                        .rev()
                        .find_map(|(i, ev)| {
                            matches!(
                                ev,
                                event::CommittedEvent::ZoneChange {
                                    object,
                                    from: crate::state::Zone::Battlefield,
                                    to: crate::state::Zone::Graveyard,
                                    ..
                                } if *object == donor.object
                                    && zone_and_zcc_before(state, donor.object, i)
                                        == Some((
                                            crate::state::Zone::Battlefield,
                                            donor.zone_change_count,
                                        ))
                            )
                            .then_some(i)
                        })?;
                // The trigger's recorded controller is the one the Tyrant
                // died under, as its death row records it (round 9, finding
                // 7); its owner may differ.
                if !matches!(
                    state.engine.event_history.get(died_at),
                    Some(event::CommittedEvent::ZoneChange { controller_before, .. })
                        if *controller_before == producer.controller
                ) {
                    return None;
                }
                if !donor_def_and_face_match(
                    state,
                    *donor,
                    died_at,
                    values.card_def,
                    values.face_index,
                    Some(values.prototyped),
                    depth + 1,
                ) {
                    return None;
                }
                let expected = authenticated_mods_for_link(state, *donor, died_at, depth + 1)?;
                return artifact_capture_matches_v1(state, *donor, died_at, &expected, values)
                    .then(|| values.mods.clone());
            }
            if card_id_by_name(crate::eternal_cube_c8b_v1::SPRINGHEART_NANTUKO)
                == Some(producer.card_def)
            {
                if producer.source == donor.object
                    || zone_and_zcc_at(state, producer.source, *create_at)
                        != Some((crate::state::Zone::Battlefield, producer.zone_change_count))
                    || !object_was_named_on_battlefield_at(
                        state,
                        producer.source,
                        crate::eternal_cube_c8b_v1::SPRINGHEART_NANTUKO,
                        *create_at,
                    )
                    || zone_and_zcc_at(state, donor.object, *create_at)
                        != Some((crate::state::Zone::Battlefield, donor.zone_change_count))
                    || !donor_def_and_face_match(
                        state,
                        *donor,
                        *create_at,
                        values.card_def,
                        values.face_index,
                        Some(values.prototyped),
                        depth + 1,
                    )
                {
                    return None;
                }
                // Enforce Springheart Nantuko landfall-trigger conservation:
                // every resolved Springheart landfall trigger either emits a
                // `TokenCopyCreated` (distinct `stack_item`) or creates a
                // `Green Insect Token` (unique to Springheart Nantuko). Check
                // both that this producer itself witnessed a landfall before
                // `*create_at`, and that total Springheart landfall triggers
                // for `producer.controller` are >= token copies + declined
                // Green Insect tokens (both prefix up to `at` and globally).
                // An entry is a landfall when that incarnation entered as a
                // land, by its own records (`EntryCopiesV1::entered_as`, read
                // once): a land copied on entry stays a landfall after the
                // copy ends, and neither a later incarnation's nor a later
                // copy's land definition makes an earlier entry one (review
                // of PR #1173 at c1bcc9281, finding 1).
                let recorded_control =
                    crate::graveyard_order_v1::enabled(state).then(|| ControlFactsV1::read(state));
                let landfalls =
                    controlled_landfalls_v1(state, producer.controller, recorded_control.as_ref());
                // A Springheart Nantuko incarnation is a possible trigger
                // source of `producer.controller` at a landfall when it is on
                // the battlefield there and possibly theirs then: the most
                // opportunities consistent with the record. Only recorded
                // control intervals rule a controller out (`ControlFactsV1`,
                // read once); where changes go unrecorded, a present
                // controller, one at departure or a missing grant disproves
                // nothing, and the owner is never presumed (round 7 of PR
                // #1173, finding 2, and the lead's corrections of 20:58Z).
                let possible_source = |object: ObjectId, generation: u32, lf_idx: usize| {
                    recorded_control.as_ref().is_none_or(|facts| {
                        facts.possible((object, generation), lf_idx, producer.controller)
                    })
                };
                let count_springheart_triggers = |end: usize| -> (bool, usize) {
                    let mut producer_saw_landfall = false;
                    let mut triggers: usize = 0;
                    for &lf_idx in landfalls.iter().take_while(|&&i| i < end) {
                        // The producer itself witnessed an eligible landfall:
                        // its exact incarnation, possibly its controller's.
                        if zone_and_zcc_at(state, producer.source, lf_idx)
                            == Some((crate::state::Zone::Battlefield, producer.zone_change_count))
                            && possible_source(producer.source, producer.zone_change_count, lf_idx)
                        {
                            producer_saw_landfall = true;
                        }
                        let active_springhearts = state
                            .objects
                            .iter()
                            .filter(|&(obj_id, _)| {
                                object_was_named_on_battlefield_at(
                                    state,
                                    obj_id,
                                    crate::eternal_cube_c8b_v1::SPRINGHEART_NANTUKO,
                                    lf_idx,
                                ) && zone_and_zcc_at(state, obj_id, lf_idx).is_some_and(
                                    |(zone, generation)| {
                                        zone == crate::state::Zone::Battlefield
                                            && possible_source(obj_id, generation, lf_idx)
                                    },
                                )
                            })
                            .count();
                        triggers = triggers.saturating_add(active_springhearts);
                    }
                    (producer_saw_landfall, triggers)
                };
                // A paid copy whose copiable values are the Green Insect
                // token's is created as a Green Insect token too. Its trigger's
                // outcome is already counted once, through the receipt's
                // identity, so that creation is not also a declined payment:
                // exempt it from the fallback count, with its siblings, when a
                // receipt counted in the same bound authenticates it
                // (`springheart_paid_insects_v1`; review of PR #1173 at
                // 12afcb5ff). Fallback Insects, single or doubled, stay counted.
                // Every Springheart receipt of this controller in the bound,
                // by its claim or by its creation
                // (`springheart_receipt_concerns_v1`; review at c1bcc9281,
                // finding 4), is present evidence, never an absent one: it
                // must pass the direct checks its own copy would, its structure and its
                // recorded producer and host (`springheart_receipt_direct_v1`),
                // whether or not it is the selected donor, before it is
                // counted; otherwise the copy is refused, whatever spare
                // trigger capacity remains (round 7 of PR #1173, finding 3,
                // and the lead's corrections of 20:58Z).
                let count_springheart_outcomes =
                    |copy_end: usize, insect_end: usize, countered_end: usize| -> Option<usize> {
                        let mut copy_items = std::collections::BTreeSet::new();
                        for (i, ev) in state.engine.event_history[..copy_end].iter().enumerate() {
                            if let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev {
                                if let ProvenanceV1::TokenCopyCreated {
                                    token: named,
                                    create_at: created,
                                    producer: p,
                                    stack_item: item,
                                    ..
                                } = journal.as_ref()
                                {
                                    // Every receipt Springheart Nantuko wrote by its
                                    // source, whatever definition it claims (round
                                    // 9, finding 6).
                                    if springheart_writer_v1(state, p, *created)
                                        && springheart_receipt_concerns_v1(
                                            state,
                                            p,
                                            (*named, *created),
                                            producer.controller,
                                        )
                                    {
                                        if !springheart_receipt_direct_v1(state, i) {
                                            return None;
                                        }
                                        copy_items.insert(*item);
                                    }
                                }
                            }
                        }
                        let paid_insects =
                            springheart_paid_insects_v1(state, copy_end, producer.controller);
                        let countered_items: std::collections::BTreeSet<_> =
                            state.engine.event_history[..countered_end]
                                .iter()
                                .filter_map(|ev| countered_landfall_v1(ev, producer.controller))
                                .collect();
                        let insect_triggers = springheart_fallback_runs_v1(
                            state,
                            insect_end,
                            producer.controller,
                            &paid_insects,
                        );
                        Some(
                            copy_items
                                .len()
                                .saturating_add(insect_triggers)
                                .saturating_add(countered_items.len()),
                        )
                    };
                let (producer_saw_landfall, prefix_triggers) =
                    count_springheart_triggers(*create_at);
                let prefix_outcomes = count_springheart_outcomes(at + 1, *create_at, *create_at)?;
                let full_len = state.engine.event_history.len();
                let (_, total_triggers) = count_springheart_triggers(full_len);
                let total_outcomes = count_springheart_outcomes(full_len, full_len, full_len)?;
                if !producer_saw_landfall
                    || prefix_triggers < prefix_outcomes
                    || total_triggers < total_outcomes
                    || !springheart_outcomes_witnessed_v1(
                        state,
                        producer,
                        &landfalls,
                        recorded_control.as_ref(),
                    )
                {
                    return None;
                }
                // Require Springheart Nantuko to be attached to `donor` (either live
                // on the same incarnation, or via a committed Bestow cast targeting
                // exact `donor` before `*create_at`).
                if !springheart_attached_v1(state, producer, donor, *create_at)? {
                    return None;
                }
                let expected = authenticated_mods_for_link(state, *donor, *create_at, depth + 1)?;
                return captured_mods_match_v1(
                    state,
                    *donor,
                    *create_at,
                    (values.card_def, values.face_index, values.prototyped),
                    &expected,
                    |visible| *visible == values.mods,
                )
                .then(|| values.mods.clone());
            }
            return None;
        }
        // A receipt-free token: the plain token default, or the creature
        // grant a Fractured Identity resolution evidences, exactly, refused
        // when that evidence contradicts it (finding 3); else the grant
        // observed on it, when empty or supported by a possible Esika's
        // Chariot or Ocelot Pride source, refused otherwise (rulings
        // 905-933). With no observation the grant is unobserved, never an
        // empty one (round 11a of PR #1173, finding 4 of the review at
        // dec9bec72). Modifications it inherited beyond that grant stand
        // only with a supporting Three Steps Ahead copy and the same grant
        // (or, unobserved, its source's own), and only as every later copy
        // taken from it recorded them (`receipt_free_token_mods_v1`, rounds
        // 10d, 10h and 11a of PR #1173).
        #[cfg(feature = "popular-202612-fixtures")]
        {
            let grant = match fractured_identity_grant_v1(state, link, before, depth) {
                Some(evidenced) => Some(evidenced?),
                None => copied_token_grant_v1(state, link, before, depth)?,
            };
            return receipt_free_token_mods_v1(state, link, before, grant, depth);
        }
        #[cfg(not(feature = "popular-202612-fixtures"))]
        return Some(C8bCopyModsV1::default());
    }

    // Noncast Phyrexian Metamorph donor: exact inherited values + added_artifact.
    if let Some(prior) = noncast_entry_link(state, link, before) {
        let mut expected = prior
            .values
            .as_ref()
            .map(|v| v.mods.clone())
            .unwrap_or_default();
        expected.added_artifact = true;
        return Some(expected);
    }

    // Cast Phyrexian Metamorph donor: only `added_artifact: true` when copying.
    if link_had_name(state, link, "Phyrexian Metamorph") {
        let same_incarnation = live.zone == crate::state::Zone::Battlefield
            && live.zone_change_count == link.zone_change_count;
        let is_uncopied =
            same_incarnation && !crate::eternal_vintage_v1::active_copy(state, link.object);
        if is_uncopied {
            return Some(C8bCopyModsV1::default());
        }
        return Some(C8bCopyModsV1 {
            added_artifact: true,
            ..Default::default()
        });
    }

    #[cfg(feature = "popular-202612-fixtures")]
    if entry_rule_for_link(state, link).is_some() {
        return None;
    }
    // Phantasmal Image / Superior Spider-Man that recorded a copy definition
    // must have an `EntryCopyApplied` receipt; only an uncopied instance has
    // empty mods.
    for name in [
        crate::eternal_cube_c8b_v1::PHANTASMAL_IMAGE,
        crate::eternal_cube_c8b_v1::SUPERIOR_SPIDER_MAN,
    ] {
        if let Some(id) = card_id_by_name(name) {
            if crate::standard_cards_v1::had_card_def(
                state,
                link.object,
                link.zone_change_count,
                id,
            ) {
                return None;
            }
        }
    }

    Some(C8bCopyModsV1::default())
}

/// What a later copy taken from a receipt-free token records of its
/// copiable modifications (round 10h of PR #1173, rulings 1445-1454): the
/// projection of them that the receiver preserves, as that receiver's own
/// check reads them.
#[cfg(feature = "popular-202612-fixtures")]
enum TokenModsSeenV1 {
    /// Exactly these: the token's own installed modifications while that
    /// incarnation is on the battlefield with no copy layer over it, a
    /// Phyrexian Metamorph copy, or a token receipt other than Vaultborn
    /// Tyrant's.
    Exact(C8bCopyModsV1),
    /// These with the Artifact type added: Vaultborn Tyrant's token receipt,
    /// or a Saheeli, Sublime Artificer application taking the token as its
    /// model (`validate_saheeli_provenance`).
    WithArtifact(C8bCopyModsV1),
    /// These with the Illusion subtype and the sacrifice added: a
    /// Phantasmal Image's entry application.
    Image(C8bCopyModsV1),
    /// These with a creature copy rule's grant applied, which replaces the
    /// donor's grant: a Mockingbird's entry application.
    Granted(CreatureGrantV1, C8bCopyModsV1),
    /// Only whether the Artifact type was added: an Absorbing Man copy
    /// (`validate_absorbing_provenance`).
    Artifact(bool),
}

#[cfg(feature = "popular-202612-fixtures")]
impl TokenModsSeenV1 {
    /// Whether a token with the modifications `mods` gives what this
    /// receiver recorded. Never the reverse: a receiver's own additions are
    /// not undone.
    fn admits(&self, mods: &C8bCopyModsV1) -> bool {
        match self {
            Self::Exact(seen) => mods == seen,
            Self::WithArtifact(seen) => {
                let mut projected = mods.clone();
                projected.added_artifact = true;
                projected == *seen
            }
            Self::Image(seen) => {
                let mut projected = mods.clone();
                projected.merge_subtypes(&[Subtype::Illusion]);
                projected.illusion_sacrifice = true;
                projected == *seen
            }
            Self::Granted(grant, seen) => {
                let mut projected = mods.clone();
                grant.apply(&mut projected);
                projected == *seen
            }
            Self::Artifact(added) => mods.added_artifact == *added,
        }
    }
}

/// The creation of the token `token` before `before`: its position,
/// definition and controller.
#[cfg(feature = "popular-202612-fixtures")]
fn token_creation_v1(
    state: &GameState,
    token: ObjectId,
    before: usize,
) -> Option<(usize, u16, PlayerId)> {
    let history = &state.engine.event_history;
    (0..before.min(history.len())).find_map(|at| match history.get(at) {
        Some(event::CommittedEvent::CreateToken {
            object,
            token_def,
            controller,
            ..
        }) if *object == token => Some((at, *token_def, *controller)),
        _ => None,
    })
}

/// The receivers of the receipt-free token `token`, created at `created`
/// with `definition` (rounds 10d and 10h of PR #1173): while that
/// incarnation remains face up, its installed modifications (including
/// while phased out or covered by Aegis or E7a), and each later copy taken from it
/// with its definition, by what that copy preserves (`TokenModsSeenV1`): a
/// Phyrexian Metamorph copy naming it as copied, a token receipt naming it
/// as donor, a Saheeli, Sublime Artificer application naming it as model,
/// an entry application naming it as donor, by its kind
/// (`entry_application_direct_v1`; Superior Spider-Man copies a graveyard
/// card and preserves nothing of it), and an Absorbing Man copy naming it
/// as donor. One taken while a Saheeli application covered the token that
/// turn (the latest on it, no upkeep since) records that application's
/// values and is passed over. `Err(())` when such an application fails its
/// direct checks (`saheeli_application_direct_v1`) or an entry application
/// fails its own.
#[cfg(feature = "popular-202612-fixtures")]
fn token_mods_seen_v1(
    state: &GameState,
    token: ObjectLinkV4,
    created: usize,
    definition: u16,
) -> Result<Vec<TokenModsSeenV1>, ()> {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    let mut seen = Vec::new();
    if state.objects.try_get(token.object).is_some_and(|live| {
        live.zone == Zone::Battlefield
            && live.zone_change_count == token.zone_change_count
            && live.v4.face_down_v1.is_none()
    }) && !copy_layer_over_v1(state, token.object)
    {
        seen.push(TokenModsSeenV1::Exact(
            crate::eternal_cube_c8b_v1::active_copy_mods(state, token.object).unwrap_or_default(),
        ));
    } else if let Some(installed) = hidden_token_mods_v1(state, token) {
        seen.push(TokenModsSeenV1::Exact(installed));
    }
    let history = &state.engine.event_history;
    let covered_at = |at: usize| -> Result<bool, ()> {
        for i in (created + 1..at).rev() {
            match history.get(i) {
                Some(event::CommittedEvent::UpkeepBegan { .. }) => return Ok(false),
                Some(event::CommittedEvent::CopyEntryProvenanceV1 { journal }) => {
                    if let ProvenanceV1::SaheeliApplied {
                        source,
                        stack_item,
                        host,
                        model,
                        values,
                    } = journal.as_ref()
                    {
                        if *host == token {
                            return if saheeli_application_direct_v1(
                                state,
                                i,
                                *source,
                                *stack_item,
                                *host,
                                *model,
                                values,
                            ) {
                                Ok(true)
                            } else {
                                Err(())
                            };
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(false)
    };
    let vaultborn = card_id_by_name(crate::eternal_cube_c8b_v1::VAULTBORN_TYRANT);
    // An equal-printing borrow is visible only in a receiver that saw
    // the normal form, including its own independently added exceptions.
    let plain_borrow = |at, receiver: &TokenModsSeenV1| {
        receiver.admits(&C8bCopyModsV1::default())
            && overwriting_definition_at_v1(
                state,
                token,
                definition,
                definition,
                0,
                created + 1,
                at,
            )
    };
    for (at, event) in history
        .of_kinds_v2(&[
            EventKindV1::CopyEntryProvenanceV1,
            EventKindV1::MeddlingMageEntryV1,
        ])
        .filter(|(at, _)| *at > created)
    {
        let receiver = match event {
            event::CommittedEvent::CopyEntryProvenanceV1 { journal } => match journal.as_ref() {
                ProvenanceV1::TokenCopyCreated {
                    donor,
                    producer,
                    values,
                    ..
                } if *donor == token && values.card_def == definition => {
                    Some(if Some(producer.card_def) == vaultborn {
                        TokenModsSeenV1::WithArtifact(values.mods.clone())
                    } else {
                        TokenModsSeenV1::Exact(values.mods.clone())
                    })
                }
                ProvenanceV1::SaheeliApplied { model, values, .. }
                    if *model == token && values.card_def == definition =>
                {
                    Some(TokenModsSeenV1::WithArtifact(values.mods.clone()))
                }
                // Its kind is read only for one not taken under a Saheeli
                // application.
                ProvenanceV1::EntryCopyApplied {
                    host,
                    donor,
                    values,
                } if *donor == token && values.card_def == definition => {
                    if !covered_at(at)? {
                        let receiver =
                            match entry_application_direct_v1(state, at, *host, *donor, values)
                                .ok_or(())?
                            {
                                EntryCopyKindV1::Creature(rule) => {
                                    TokenModsSeenV1::Granted(rule.grant(), values.mods.clone())
                                }
                                EntryCopyKindV1::PhantasmalImage => {
                                    TokenModsSeenV1::Image(values.mods.clone())
                                }
                                EntryCopyKindV1::SuperiorSpiderMan => continue,
                            };
                        if !plain_borrow(at, &receiver) {
                            seen.push(receiver);
                        }
                    }
                    continue;
                }
                ProvenanceV1::AbsorbingCopyApplied {
                    donor,
                    card_def,
                    added_artifact,
                    ..
                } if *donor == token && *card_def == definition => {
                    Some(TokenModsSeenV1::Artifact(*added_artifact))
                }
                _ => None,
            },
            event::CommittedEvent::MeddlingMageEntryV1 { journal } => match journal.as_ref() {
                JournalV1::MetamorphCopied { copy, .. }
                    if copy.copied.source == token.object
                        && copy.copied.zone_change_count == token.zone_change_count =>
                {
                    match copy.values.as_ref() {
                        Some(values) => (values.card_def == definition)
                            .then(|| TokenModsSeenV1::Exact(values.mods.clone())),
                        None => (copy.copied.card_def == definition)
                            .then(|| TokenModsSeenV1::Exact(C8bCopyModsV1::default())),
                    }
                }
                _ => None,
            },
            _ => None,
        };
        let Some(receiver) = receiver else {
            continue;
        };
        if covered_at(at)? || plain_borrow(at, &receiver) {
            continue;
        }
        seen.push(receiver);
    }
    Ok(seen)
}

/// The creation of `source` when, read at `at`, it is a plain receipt-free
/// token as `grant_ancestry_v1` reads one (round 10h of PR #1173): a
/// token's first incarnation created before `at`, with no receipt, no
/// Fractured Identity creation and no copy application on it before `at`.
#[cfg(feature = "popular-202612-fixtures")]
fn plain_receipt_free_v1(
    state: &GameState,
    source: ObjectLinkV4,
    at: usize,
    depth: u8,
) -> Option<(usize, u16, PlayerId)> {
    if source.zone_change_count != 0 {
        return None;
    }
    let creation = token_creation_v1(state, source.object, at)?;
    (state
        .objects
        .try_get(source.object)
        .is_some_and(|live| live.v4.is_token)
        && token_copy_receipt_of_v1(state, source.object, at) == Some(None)
        && fractured_identity_grant_v1(state, source, at, depth).is_none()
        && !copy_applied_before_v1(state, source, at))
    .then_some(creation)
}

/// Recover the modifications a Three Steps Ahead spell could have given
/// the token at `creation` (rounds 10h and 11c of PR #1173). Both a cast
/// and a virtual copy can supply a matching opportunity. Each must explain
/// the token's definition, controller and creation position through
/// `receipt_free_copy_opportunities_v1` and `receipt_free_copy_definition_v1`.
/// Use the final target's complete copiable values just before creation.
/// A target that is a plain receipt-free token there
/// (`plain_receipt_free_v1`) had the values of its own creation, which the
/// search reads in turn, observed or not; any other target gives its
/// modifications authenticated there (`authenticated_mods_for_link`, within
/// its own depth bound). With `wanted`, only targets whose receivers all
/// admit it (`token_mods_seen_v1`) are read through, and only `wanted` is
/// returned, once found; else every value found, once. As in
/// `grant_ancestry_v1` the search is a worklist with a visited set: each
/// target was on the battlefield strictly before the creation copied from
/// it, so positions strictly decrease along every path, each token is read
/// once, and no authentication depth is spent per receipt-free generation.
#[cfg(feature = "popular-202612-fixtures")]
fn three_steps_origins_v1(
    state: &GameState,
    creation: (usize, u16, PlayerId),
    wanted: Option<&C8bCopyModsV1>,
    depth: u8,
) -> Vec<C8bCopyModsV1> {
    let mut found: Vec<C8bCopyModsV1> = Vec::new();
    let Some(three_steps) = card_id_by_name("Three Steps Ahead") else {
        return found;
    };
    let mut visited = std::collections::BTreeSet::new();
    let mut pending = vec![creation];
    while let Some((created, definition, controller)) = pending.pop() {
        let targets: Vec<ObjectLinkV4> =
            receipt_free_copy_opportunities_v1(state, created + 1, controller)
                .iter()
                .filter(|opportunity| {
                    opportunity.spell_printing == Some(three_steps)
                        && receipt_free_copy_definition_v1(state, opportunity, created, controller)
                            == Some(definition)
                })
                .map(|opportunity| opportunity.target)
                .collect();
        for target in targets {
            if let Some(origin) = plain_receipt_free_v1(state, target, created, depth) {
                if !visited.insert(target.object) {
                    continue;
                }
                let admitted = wanted.is_none_or(|wanted| {
                    token_mods_seen_v1(state, target, origin.0, origin.1)
                        .is_ok_and(|seen| seen.iter().all(|receiver| receiver.admits(wanted)))
                });
                if admitted {
                    pending.push(origin);
                }
                continue;
            }
            let Some(mods) = authenticated_mods_for_link(state, target, created, depth + 1) else {
                continue;
            };
            if wanted.is_none_or(|wanted| *wanted == mods) && !found.contains(&mods) {
                found.push(mods);
                if wanted.is_some() {
                    return found;
                }
            }
        }
    }
    found
}

/// The copiable modifications of the receipt-free token `link` as of
/// `before`, whose creature grant is `grant` (rounds 10d and 10h of PR
/// #1173: finding 4 of the review at dfb33c30d, rulings 1437-1454). Of the
/// receipt-free writers only Three Steps Ahead's copy mode copies its
/// target's complete values (`popular_w06_v1::copy_target`, through
/// `eternal_cube_c8b_v1::create_token_copy` with no receipt). Reflection of
/// Kiki-Jiki, Blue Sun's Twilight, Esika's Chariot and Ocelot Pride
/// (`standard_cards_v1::try_create_token_copy`) and Fractured Identity copy
/// a definition and a creature grant at most. A candidate stands only when
/// every receiver of the token admits it (`token_mods_seen_v1`): first the
/// plain default with that grant, which needs no support; else, with that
/// grant, modifications that a Three Steps Ahead copy can have given its
/// creation by independent earlier evidence, through receipt-free
/// intermediates whose own receivers admit them too
/// (`three_steps_origins_v1`). A receiver's record, a current value or a
/// later demand alone supports nothing. None when no candidate stands or
/// the receivers contradict their own checks.
///
/// `grant` is None when nothing observes the token's grant (round 11a of
/// PR #1173, finding 4 of the review at dec9bec72, rulings 1455-1462): the
/// token departed or a copy layer covers it, and only receivers that
/// replace a donor's grant with their own (a Mockingbird's entry
/// application) or keep none of it took copies from it outside such a
/// layer. An unobserved grant is no empty grant. The plain default
/// with no grant is still tried first, as before; else a candidate keeps
/// the grant of the source that independently supports it, and stands only
/// when every receiver admits it with every field that receiver preserves.
/// A later receiver's own grant, an overlay or another incarnation proves
/// nothing of the token's.
#[cfg(feature = "popular-202612-fixtures")]
fn receipt_free_token_mods_v1(
    state: &GameState,
    link: ObjectLinkV4,
    before: usize,
    grant: Option<CreatureGrantV1>,
    depth: u8,
) -> Option<C8bCopyModsV1> {
    let mut plain = C8bCopyModsV1::default();
    if let Some(grant) = grant {
        grant.apply(&mut plain);
    }
    let Some(creation) = token_creation_v1(state, link.object, before) else {
        return Some(plain);
    };
    let seen = token_mods_seen_v1(state, link, creation.0, creation.1).ok()?;
    if seen.iter().all(|receiver| receiver.admits(&plain)) {
        return Some(plain);
    }
    three_steps_origins_v1(state, creation, None, depth)
        .into_iter()
        .find(|candidate| {
            grant.is_none_or(|grant| candidate.creature_grant_v1 == grant)
                && seen.iter().all(|receiver| receiver.admits(candidate))
                && !three_steps_origins_v1(state, creation, Some(candidate), depth).is_empty()
        })
}

/// Checks that `mods` is a combination reachable from registered copy-modifier
/// producers (Plain, Superior Spider-Man, Absorbing Man, Phantasmal Image,
/// Metamorph/Saheeli/Vaultborn Tyrant).
fn copy_mods_structurally_valid(
    def: &crate::card_def::CardDef,
    face_index: u8,
    mods: &C8bCopyModsV1,
) -> bool {
    let mut expected_subtypes: Vec<u16> = match mods.override_name.as_deref() {
        None => {
            if mods.base_pt.is_some()
                || mods.added_creature
                || mods.added_legendary
                || mods.added_vigilance
            {
                return false;
            }
            Vec::new()
        }
        Some(crate::eternal_cube_c8b_v1::SUPERIOR_SPIDER_MAN) => {
            if mods.base_pt != Some((4, 4))
                || mods.added_creature
                || mods.added_legendary
                || mods.added_vigilance
                || face_index != 0
                || !crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def(def)
            {
                return false;
            }
            vec![
                Subtype::Spider.stable_id(),
                Subtype::Human.stable_id(),
                Subtype::Hero.stable_id(),
            ]
        }
        Some(crate::eternal_cube_c8c_v1::ABSORBING_MAN) => {
            if mods.base_pt != Some((4, 4))
                || !mods.added_creature
                || !mods.added_legendary
                || !mods.added_vigilance
            {
                return false;
            }
            vec![Subtype::Human.stable_id(), Subtype::Villain.stable_id()]
        }
        Some(_) => return false,
    };
    if mods.illusion_sacrifice {
        expected_subtypes.push(Subtype::Illusion.stable_id());
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(subtype) = mods.creature_grant_v1.subtype() {
        expected_subtypes.push(subtype.stable_id());
    }
    expected_subtypes.sort_unstable();
    expected_subtypes.dedup();
    mods.added_subtypes == expected_subtypes
}

fn animation_timestamp_valid_and_unique(
    state: &GameState,
    at: usize,
    host_link: ObjectLinkV4,
    timestamp: u64,
) -> bool {
    if timestamp >= state.engine.next_effect_timestamp {
        return false;
    }
    // Enforce uniqueness and chronological monotonicity across all `LandAnimated` receipts.
    for (i, ev) in state.engine.event_history.iter().enumerate() {
        if i == at {
            continue;
        }
        let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
            continue;
        };
        let ProvenanceV1::LandAnimated {
            animation_timestamp: other_ts,
            ..
        } = journal.as_ref()
        else {
            continue;
        };
        if *other_ts == timestamp
            || (i < at && *other_ts > timestamp)
            || (i > at && *other_ts < timestamp)
        {
            return false;
        }
    }
    // Must not collide with another permanent's live animation timestamp or any
    // live `until_end_of_turn` continuous-effect timestamp.
    if state
        .objects
        .iter()
        .any(|(id, o)| id != host_link.object && o.v4.animation_timestamp == Some(timestamp))
    {
        return false;
    }
    if state.engine.until_end_of_turn.iter().any(|eff| match eff {
        crate::engine::UntilEndOfTurnEffect::ResolvedSetEffect { timestamp: t, .. }
        | crate::engine::UntilEndOfTurnEffect::ResolvedObjectEffect { timestamp: t, .. }
        | crate::engine::UntilEndOfTurnEffect::ResolvedObjectKeywordEffect {
            timestamp: t, ..
        } => *t == timestamp,
        _ => false,
    }) {
        return false;
    }
    true
}

/// Authenticates that `donor` actually resolved `AnimateSource` or
/// `AnimateSourcePermanentlyV1` on this exact battlefield incarnation before
/// `entry` (and in the same turn for until-end-of-turn animations), bound to
/// an in-bounds unique `stack_item` and `animation_timestamp`. A card
/// definition having `animation: Some(_)` is never provenance by itself.
fn donor_land_animated_at_entry(
    state: &GameState,
    donor: AbilitySourceContractV4,
    def: &crate::card_def::CardDef,
    entry: usize,
) -> bool {
    let Some(anim) = def.animation else {
        return false;
    };
    let host_link = ObjectLinkV4 {
        object: donor.source,
        zone_change_count: donor.zone_change_count,
    };
    // Phasing keeps the activation on its original incarnation. Only a
    // departure moves the same-turn uses into the archive.
    let donor_same_incarnation = crate::state::battlefield_incarnation_holds(state, host_link);
    let can_have_expired_eot =
        !donor_same_incarnation || temporary_copy_may_have_expired_v1(state, entry);
    state.engine.event_history[..entry]
        .iter()
        .enumerate()
        .rev()
        .any(|(at, ev)| {
            let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
                return false;
            };
            let ProvenanceV1::LandAnimated {
                host,
                card_def,
                until_end_of_turn,
                stack_item,
                animation_timestamp,
            } = journal.as_ref()
            else {
                return false;
            };
            if *host != host_link
                || *card_def != donor.card_def
                || *until_end_of_turn != anim.until_end_of_turn
                || !stack_item_in_bounds(state, *stack_item, Some(host_link.object))
                || stack_item_collides_in_history(state, *stack_item, at, false)
                || !animation_timestamp_valid_and_unique(state, at, host_link, *animation_timestamp)
            {
                return false;
            }
            // No cast and no other animation is ordered against
            // `stack_item` by number: a B21 rebuild renumbers stack
            // identities consistently but may reverse their order (#1151).
            // The activation leaves no record of its own, so nothing places
            // it among the casts by history position; the record's place,
            // its timestamp (above) and its turn (below) bind it in time.
            let latest_later_ts =
                state.engine.event_history[at + 1..]
                    .iter()
                    .rev()
                    .find_map(|later_ev| {
                        let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = later_ev
                        else {
                            return None;
                        };
                        match journal.as_ref() {
                            ProvenanceV1::LandAnimated {
                                host: h,
                                animation_timestamp: ts,
                                ..
                            } if *h == host_link => Some(*ts),
                            _ => None,
                        }
                    });
            let expected_live_ts = latest_later_ts.unwrap_or(*animation_timestamp);
            if *until_end_of_turn {
                // The same land can be animated again at cleanup priority.
                // Only the activation after expiry can justify that capture.
                if state.engine.event_history[at + 1..entry].iter().any(saheeli_expired_v1) {
                    return false;
                }
                if !can_have_expired_eot
                    && state
                        .objects
                        .try_get(donor.source)
                        .is_none_or(|live| live.v4.animation_timestamp != Some(expected_live_ts))
                {
                    return false;
                }
            } else if donor_same_incarnation
                && state
                    .objects
                    .try_get(donor.source)
                    .is_none_or(|live| live.v4.animation_timestamp != Some(expected_live_ts))
            {
                return false;
            }
            if !has_upkeep_between(state, at + 1, state.engine.event_history.len())
                && state.step != crate::state::Step::Untap
            {
                let (turn_start, _) = turn_window_containing(state, at);
                let same_turn_consumed = state.engine.event_history[turn_start..]
                    .iter()
                    .filter(|ev| {
                        matches!(
                            ev,
                            event::CommittedEvent::CopyEntryProvenanceV1 { journal }
                                if matches!(
                                    journal.as_ref(),
                                    ProvenanceV1::LandAnimated { host: h, .. } if *h == host_link
                                ) || matches!(
                                    journal.as_ref(),
                                    ProvenanceV1::AbilityCountered {
                                        kind: CounteredAbilityKindV1::LandAnimate { host: h },
                                        ..
                                    } if *h == host_link
                                )
                        )
                    })
                    .count();
                let has_animate_ability = def.activated_abilities.iter().any(|a| {
                    matches!(
                        (a.effect)(),
                        crate::effect::EffectOp::AnimateSource
                            | crate::effect::EffectOp::AnimateSourcePermanentlyV1
                    )
                });
                if has_animate_ability {
                    if donor_same_incarnation {
                        if state.objects.try_get(donor.source).is_none_or(|live| {
                            if live.card_def != *card_def {
                                return false;
                            }
                            let total_uses =
                                crate::eternal_sideboard_s1b_v1::meddling_mage_entry::animate_ability_uses_for_object(
                                    live, *card_def,
                                ) as usize;
                            total_uses < same_turn_consumed
                        }) {
                            return false;
                        }
                    } else {
                        let departed_uses =
                            crate::eternal_sideboard_s1b_v1::departed_animate_uses_for(
                                state, host_link,
                            ) as usize;
                        if departed_uses < same_turn_consumed {
                            return false;
                        }
                    }
                }
            }
            zone_and_zcc_at(state, host.object, at)
                == Some((crate::state::Zone::Battlefield, host.zone_change_count))
                && incarnation_had_card_def_v1(
                    state,
                    host.object,
                    host.zone_change_count,
                    *card_def,
                )
        })
}

/// Authenticates that a non-artifact, non-creature donor was actually granted
/// Artifact or Creature at `entry` by a real battlefield effect or same-turn
/// targeting activation (never by an unused card in a library or hand, and
/// never by mere animation capability without an actual animation resolution).
fn donor_type_granted_at_entry(
    state: &GameState,
    donor: AbilitySourceContractV4,
    def: &crate::card_def::CardDef,
    face_index: u8,
    donor_same_incarnation: bool,
    entry: usize,
) -> bool {
    use crate::card_def::CardType;

    // Static battlefield permanents that were on the battlefield at `entry`
    // (covers cases where the static permanent left play after `entry`).
    if any_permanent_named_on_battlefield_at(state, "Mycosynth Lattice", None, entry) {
        return true;
    }
    let types = def.types_for_face(face_index);
    if types.contains(&CardType::Enchantment)
        && !def.subtypes_for_face(face_index).contains(&Subtype::Aura)
        && any_permanent_named_on_battlefield_at(state, "Opalescence", Some(donor.source), entry)
    {
        return true;
    }
    if any_permanent_named_on_battlefield_at(state, "Unable to Scream", None, entry)
        || any_permanent_named_on_battlefield_at(state, "Swift Reconfiguration", None, entry)
    {
        let aura_could_have_enchanted_donor = ["Unable to Scream", "Swift Reconfiguration"]
            .into_iter()
            .filter_map(card_id_by_name)
            .any(|aura_id| {
                state.objects.iter().any(|(id, live)| {
                    let Some((crate::state::Zone::Battlefield, zcc_at)) =
                        zone_and_zcc_at(state, id, entry)
                    else {
                        return false;
                    };
                    let is_aura = incarnation_had_card_def_v1(state, id, zcc_at, aura_id);
                    is_aura
                        && (!donor_same_incarnation
                            || live.zone != crate::state::Zone::Battlefield
                            || live.v4.attached_to.is_some_and(|host| {
                                host.object == donor.source
                                    && host.zone_change_count == donor.zone_change_count
                            }))
                })
            });
        if aura_could_have_enchanted_donor {
            return true;
        }
    }

    // Until-end-of-turn Liquimetal Coating: requires an actual Liquimetal
    // Coating on the battlefield that tapped and targeted this exact donor
    // incarnation in the same turn before `entry`.
    let history = &state.engine.event_history[..entry];
    if history.iter().enumerate().any(|(tap_at, ev)| {
        let event::CommittedEvent::Tap { object: coating } = ev else {
            return false;
        };
        tap_at + 1 < entry
            && !has_upkeep_between(state, tap_at + 2, entry)
            && object_was_named_on_battlefield_at(state, *coating, "Liquimetal Coating", tap_at)
            && matches!(
                history.get(tap_at + 1),
                Some(event::CommittedEvent::Targeted {
                    target,
                    target_zone_change_count,
                    ..
                }) if *target == donor.source && *target_zone_change_count == donor.zone_change_count
            )
    }) {
        return true;
    }

    // Permanent incarnation-bound type changes (Oko Elk, Lurking Skirge,
    // Badgermole Cub earthbend, Nissa +1) remain live while `donor_same_incarnation`
    // is true, so they only need historical fallback once the donor has left play.
    if !donor_same_incarnation {
        if history.iter().enumerate().any(|(at, ev)| {
            matches!(
                ev,
                event::CommittedEvent::Targeted {
                    target,
                    target_zone_change_count,
                    ..
                } if *target == donor.source && *target_zone_change_count == donor.zone_change_count
            ) && (any_permanent_named_on_battlefield_at(state, "Oko, Thief of Crowns", None, at)
                || (types.contains(&CardType::Land)
                    && (any_permanent_named_on_battlefield_at(state, "Badgermole Cub", None, at)
                        || any_permanent_named_on_battlefield_at(
                            state,
                            "Nissa, Who Shakes the World",
                            None,
                            at,
                        ))))
        }) {
            return true;
        }
        if types.contains(&CardType::Enchantment) && face_index == 0 && def.name == "Lurking Skirge"
        {
            return true;
        }
    }

    if types.contains(&CardType::Planeswalker)
        && face_index == 0
        && def.name == "Kaito, Bane of Nightmares"
    {
        let active_at_entry = history
            .iter()
            .rev()
            .find_map(|ev| match ev {
                event::CommittedEvent::UpkeepBegan { player } => Some(*player),
                _ => None,
            })
            .unwrap_or(state.active_player);
        if active_at_entry == donor.controller {
            return true;
        }
    }

    if def.animation.is_some() && donor_land_animated_at_entry(state, donor, def, entry) {
        return true;
    }

    if types.contains(&CardType::Land) {
        if let Some(life_id) = card_id_by_name("Life // Death") {
            let life_cast = history.iter().enumerate().any(|(at, ev)| {
                matches!(
                    ev,
                    event::CommittedEvent::SpellCast { spell, controller }
                        if *controller == donor.controller
                            && state.objects.try_get(*spell).is_some_and(|o| o.card_def == life_id)
                ) && !has_upkeep_between(state, at + 1, entry)
            });
            if life_cast {
                return true;
            }
        }
    }

    false
}

/// At the root of an anonymous copy chain, check the physical Metamorph
/// or the token's own creation. A later Image can inherit the token's
/// intrinsic artifact type without an added-artifact modifier. Its entry
/// receipt and exact inherited modifiers are checked along the donor chain
/// by `authenticated_mods_for_link`.
fn anonymous_origin_at_entry(
    state: &GameState,
    donor: ObjectLinkV4,
    card_def: u16,
    entry: usize,
) -> bool {
    let Some(live) = state.objects.try_get(donor.object) else {
        return false;
    };
    if !live.v4.is_token {
        return link_had_name(state, donor, "Phyrexian Metamorph")
            && (live.zone != Zone::Battlefield
                || live.zone_change_count != donor.zone_change_count
                || crate::eternal_vintage_v1::active_copy(state, donor.object));
    }
    if donor.zone_change_count != 0
        || zone_and_zcc_before(state, donor.object, entry) != Some((Zone::Battlefield, 0))
    {
        return false;
    }
    let Some(history) = state.engine.event_history.get_range_v2(..entry) else {
        return false;
    };
    let mut creations = history.iter().filter_map(|event| match event {
        CommittedEvent::CreateToken {
            object,
            token_def,
            controller,
            ..
        } if *object == donor.object => Some((*token_def, *controller)),
        _ => None,
    });
    creations.next() == Some((card_def, live.owner)) && creations.next().is_none()
}

/// Authenticates a completed `MetamorphCopyV1` against the copied face's entry
/// replacement contract, `CopiableValuesV1` bounds and provenance, and donor
/// artifact/creature legality (CR 614.12, 707.2, 707.9).
///
/// Threat-model boundary: snapshots are produced and stored by our own pinned
/// code, so stateless restore validation guards against corruption and engine
/// bugs, not an adversary. Direct edits of `S1bStateV1` departed-use counters
/// (`departed_animate_uses`, `departed_discard_uses`,
/// `departed_effect_discard_uses`) that produce a state
/// byte-for-byte identical to a legal alternative game are out of scope for
/// stateless restore validation; integrity of stored snapshots rests on the
/// record hashes in manifests and receipts.
pub(crate) fn validate_completed_copy(
    state: &GameState,
    copy: &crate::eternal_sideboard_s1b_v1::meddling_mage_entry::MetamorphCopyV1,
    entry: usize,
) -> bool {
    use crate::card_def::{CardType, CARD_DEFS};
    if copy.physical.zone == crate::state::Zone::Stack {
        return copy.values.is_none()
            && copy.entry_answer.is_none()
            && copy.prepared_at.is_none()
            && copy.discarded_at.is_none()
            && crate::eternal_sideboard_s1b_v1::meddling_mage_entry::owns_definition(
                copy.copied.card_def,
            );
    }
    let Some(def) = CARD_DEFS.get(usize::from(copy.copied.card_def)) else {
        return false;
    };
    if (def.object_name.is_empty()
        && !crate::eternal_vintage_v1::anonymous_metamorph_is_exact(copy.copied.card_def))
        || !(def.is_executable() || def.is_token)
        || def.name == crate::self_reflection_v1::ANONYMOUS_BLUEPRINT
    {
        return false;
    }
    if let Some(values) = &copy.values {
        if values.card_def != copy.copied.card_def
            || (values.face_index == 0
                && values.mods.is_empty()
                && !values.prototyped
                && values.copied_end_step_sacrifices_v1 == 0
                && !values.copied_nightmare_v1)
        {
            return false;
        }
    }
    let face_index = copy.values.as_ref().map_or(0, |v| v.face_index);
    let face_name = match face_index {
        0 => def.object_name,
        1 => {
            let Some(back) = def.transform_face.as_ref() else {
                return false;
            };
            back.name
        }
        _ => return false,
    };
    if unsupported_copy_face(def, face_index, face_name).is_some() {
        return false;
    }
    let answer_ok = match (face_name, copy.entry_answer) {
        ("Painter's Servant", Some(EntryAnswer::Color(color))) => {
            crate::eternal_legacy_e9a_v1::statics::COLORS.contains(&color)
        }
        ("Serra's Emissary", Some(EntryAnswer::ProtectionType(index))) => {
            u16::from(index) < crate::eternal_e5a_v1::statics::PROTECTION_CHOICE_COUNT
        }
        ("Pithing Needle", Some(EntryAnswer::NeedleName(id))) => {
            CARD_DEFS.get(usize::from(id)).is_some_and(|named| {
                !named.object_name.is_empty() && (named.is_executable() || named.is_token)
            })
        }
        ("Phyrexian Revoker", Some(EntryAnswer::RevokerName(id))) => {
            CARD_DEFS.get(usize::from(id)).is_some_and(|named| {
                !named.object_name.is_empty()
                    && (named.is_executable() || named.is_token)
                    && !named.has_type(CardType::Land)
            })
        }
        ("Cavern of Souls", Some(EntryAnswer::CreatureType(id))) => {
            Subtype::from_stable_id(id).is_some_and(Subtype::is_creature_type)
        }
        ("Mox Diamond", Some(EntryAnswer::Discard(Some(_)))) => true,
        (
            "Painter's Servant" | "Serra's Emissary" | "Pithing Needle" | "Phyrexian Revoker"
            | "Cavern of Souls" | "Mox Diamond",
            _,
        ) => false,
        (_, None) => true,
        (_, Some(_)) => false,
    };
    if !answer_ok {
        return false;
    }

    let default_mods = C8bCopyModsV1::default();
    let mods = copy.values.as_ref().map_or(&default_mods, |v| &v.mods);
    let prototyped = copy.values.as_ref().is_some_and(|v| v.prototyped);
    let sacrifices = copy
        .values
        .as_ref()
        .map_or(0, |v| v.copied_end_step_sacrifices_v1);
    let nightmare = copy.values.as_ref().is_some_and(|v| v.copied_nightmare_v1);

    if prototyped
        && (face_index != 0 || crate::eternal_pauper_pf2c_v1::prototype_profile(def).is_none())
    {
        return false;
    }
    if !copy_mods_structurally_valid(def, face_index, mods) {
        return false;
    }
    let Some(donor_live) = state.objects.try_get(copy.copied.source) else {
        return false;
    };
    let donor_link = ObjectLinkV4 {
        object: copy.copied.source,
        zone_change_count: copy.copied.zone_change_count,
    };
    let donor_same_incarnation = donor_live.zone == crate::state::Zone::Battlefield
        && donor_live.zone_change_count == copy.copied.zone_change_count;
    let donor_saheeli_live = crate::state::battlefield_incarnation_holds(state, donor_link)
        && crate::eternal_cube_c8b_v1::has_saheeli_copy_link(state, donor_link);
    let saheeli_at_entry = saheeli_applied_at_entry(state, donor_link, entry, 0);
    let saheeli_covered = saheeli_at_entry.is_some();
    let captured = |installed: &C8bCopyModsV1| {
        captured_mods_match_v1(
            state,
            donor_link,
            entry,
            (copy.copied.card_def, face_index, prototyped),
            installed,
            |visible| visible == mods,
        )
    };
    if let Some((saheeli_at, applied)) = saheeli_at_entry {
        if !donor_saheeli_live
            && crate::state::battlefield_incarnation_holds(state, donor_link)
            && !temporary_copy_may_have_expired_v1(state, saheeli_at)
        {
            return false;
        }
        if !donor_live.v4.is_token && has_token_origin_v1(state, donor_link.object) {
            return false;
        }
        // An independently evidenced borrow can hide the applied modifiers.
        // The copied abilities have their own contracts below.
        let expected_nightmare =
            copy.copied.card_def == applied.card_def && applied.copied_nightmare_v1;
        if !installed_donor_matches_v1(
            state,
            donor_link,
            entry,
            (saheeli_at, applied),
            copy.copied.card_def,
            face_index,
            Some(prototyped),
        ) || !captured(&applied.mods)
            || sacrifices != applied.copied_end_step_sacrifices_v1
            || nightmare != expected_nightmare
        {
            return false;
        }
    } else {
        if !donor_def_and_face_match(
            state,
            donor_link,
            entry,
            copy.copied.card_def,
            face_index,
            Some(prototyped),
            0,
        ) {
            return false;
        }
        let Some(expected_mods) = authenticated_mods_for_link(state, donor_link, entry, 0) else {
            return false;
        };
        if !captured(&expected_mods) {
            return false;
        }

        if donor_saheeli_live
            || (donor_same_incarnation
                && !crate::standard_cards_v1::active_aegis_copy(state, copy.copied.source)
                && !crate::eternal_legacy_e7a_v1::active_copy(state, copy.copied.source))
        {
            if donor_live.v4.face_down_v1.is_some() {
                return false;
            }
            if donor_saheeli_live {
                // donor_def_and_face_match has already checked the captured
                // definition and face, including any intervening Aegis.
                // A later Saheeli activation also preserves the prior
                // modifications unless Absorbing Man covered the donor.
                if !has_valid_post_entry_saheeli(state, donor_link, entry) {
                    return false;
                }
                let Some(saved) = read_state(state)
                    .and_then(|c8b| c8b.saheeli_copies.iter().find(|c| c.host == donor_link))
                else {
                    return false;
                };
                if !crate::eternal_cube_c8c_v1::active_copy(state, copy.copied.source)
                    && !has_unexpired_absorbing_before(state, donor_link, entry)
                {
                    let mut saved_mods = saved.prev_mods.clone().unwrap_or_default();
                    if crate::eternal_vintage_v1::active_copy(state, copy.copied.source) {
                        saved_mods.added_artifact = true;
                    }
                    if !captured(&saved_mods) {
                        return false;
                    }
                }
            } else if donor_live.card_def == copy.copied.card_def {
                let Some(live_vals) =
                    capture_battlefield_copiable_values(state, copy.copied.source)
                else {
                    return false;
                };
                if !prototype_capture_matches_v1(
                    state,
                    donor_link,
                    entry,
                    copy.copied.card_def,
                    face_index,
                    live_vals.prototyped,
                    prototyped,
                ) {
                    return false;
                }
                let donor_was_absorbing =
                    link_had_name(state, donor_link, crate::eternal_cube_c8c_v1::ABSORBING_MAN);
                if donor_was_absorbing {
                    // The receiver has its own Artifact exception. All other
                    // modifiers must still agree unless the layer changed.
                    let mut comparable = live_vals.mods.clone();
                    comparable.added_artifact = mods.added_artifact;
                    if &comparable != mods
                        && !absorbing_change_after_entry_v1(state, donor_link, entry, &live_vals)
                    {
                        return false;
                    }
                } else if !captured(&live_vals.mods) {
                    return false;
                }
                if !crate::eternal_cube_c8c_v1::is_absorbing_copy(state, copy.copied.source)
                    && reconstruct_face_at_entry(
                        state,
                        copy.copied.source,
                        donor_live.v4.face_index,
                        entry,
                    ) != Some(face_index)
                {
                    return false;
                }
            }
        }
    }

    match event::historical_copiable_token_abilities_v1(state, copy.copied) {
        Ok(expected) => {
            if sacrifices != expected && !(sacrifices == 0 && saheeli_covered) {
                return false;
            }
        }
        Err(_) => return false,
    }
    match crate::effect::harvester_v1::historical_nightmare(state, copy.copied, entry) {
        Ok(expected) => {
            if (!saheeli_covered || nightmare) && nightmare != expected {
                return false;
            }
        }
        Err(_) => return false,
    }

    let face_types = def.types_for_face(face_index);
    let naturally_eligible = face_types.contains(&CardType::Artifact)
        || face_types.contains(&CardType::Creature)
        || mods.added_artifact
        || mods.added_creature;
    if !naturally_eligible {
        // Never allow a live post-entry land animation (e.g. Mishra's Factory
        // activated after Metamorph entered) to bypass `donor_land_animated_at_entry`.
        let animated_live = donor_same_incarnation
            && def.animation.is_some()
            && donor_live.v4.animation_timestamp.is_some();
        let live_eligible = !animated_live
            && donor_same_incarnation
            && (crate::engine::object_has_type(state, copy.copied.source, CardType::Artifact)
                || crate::engine::object_has_type(state, copy.copied.source, CardType::Creature));
        if !live_eligible
            && !donor_type_granted_at_entry(
                state,
                copy.copied,
                def,
                face_index,
                donor_same_incarnation,
                entry,
            )
        {
            return false;
        }
    }

    true
}

/// Recover non-token inherited copy abilities from the committed entry.
/// Ordinary token creations have a separate receipt.
pub(crate) fn inherited_values(
    state: &GameState,
    source: AbilitySourceContractV4,
    before: usize,
) -> Option<&CopiableValuesV1> {
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(values) = creature_inherited_values(state, source, before) {
        return Some(values);
    }
    noncast_entry(state, source, before)?.values.as_ref()
}

fn noncast_entry(
    state: &GameState,
    source: AbilitySourceContractV4,
    before: usize,
) -> Option<&crate::eternal_sideboard_s1b_v1::meddling_mage_entry::MetamorphCopyV1> {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    if !cfg!(feature = "eternal-fixtures") {
        return None;
    }
    state
        .engine
        .event_history
        .of_kinds_v2(&[crate::event_history_v1::EventKindV1::MeddlingMageEntryV1])
        .take_while(|(at, _)| *at < before)
        .find_map(|(at, event)| {
            let crate::event::CommittedEvent::MeddlingMageEntryV1 { journal } = event else {
                return None;
            };
            let JournalV1::MetamorphCopied {
                entrant,
                copy,
                entry_history_index,
            } = journal.as_ref()
            else {
                return None;
            };
            (entry_history_index.checked_add(1) == Some(at)
                && entrant.source == source.source
                && entrant.owner == source.owner
                && entrant.zone_change_count == source.zone_change_count
                && copy.physical.zone != crate::state::Zone::Stack)
                .then_some(copy)
        })
}

/// Saheeli can cover this new nontoken entry until cleanup. Its existing
/// saved record already restores the underlying subtype list. Recover the
/// underlying ability flags from the entry instead of extending that record.
pub(crate) fn set_covered_by_saheeli(state: &mut GameState, object: ObjectId, covered: bool) {
    if !(crate::eternal_vintage_v1::active_copy(state, object)
        || cfg!(feature = "popular-202612-fixtures")
            && crate::eternal_cube_c8b_v1::active_copy(state, object))
    {
        return;
    }
    let source = AbilitySourceContractV4::capture(state, object);
    let Some(values) = inherited_values(state, source, state.engine.event_history.len()) else {
        return;
    };
    let count = values.copied_end_step_sacrifices_v1;
    let nightmare = values.copied_nightmare_v1;
    if count == 0 && !nightmare {
        return;
    }
    let live = state.objects.get_mut(object);
    let prior = live.v4.copied_nightmare_v1;
    live.v4.copied_end_step_sacrifices_v1 = if covered { 0 } else { count };
    live.v4.copied_nightmare_v1 = !covered && nightmare;
    crate::effect::harvester_v1::record_layer(state, object, prior);
}

pub(crate) fn installed_values_match(
    state: &GameState,
    entrant: AbilitySourceContractV4,
    copy: &crate::eternal_sideboard_s1b_v1::meddling_mage_entry::MetamorphCopyV1,
) -> bool {
    let Some(live) = state.objects.try_get(entrant.source) else {
        return false;
    };
    let host = ObjectLinkV4 {
        object: entrant.source,
        zone_change_count: entrant.zone_change_count,
    };
    if !crate::state::battlefield_incarnation_holds(state, host) {
        return true;
    }
    // The entry marker survives phasing and every later copy layer.
    // Saheeli alone replaces it, saving the original on the first overlay
    // for cleanup. Compare the exact link before skipping covered values.
    let values = copy.values.as_ref();
    if read_state(state)
        .is_some_and(|c8b| c8b.saheeli_copies.iter().any(|saved| saved.host == host))
    {
        return saved_saheeli_values_match_v1(state, host, None, entrant.card_def, values);
    }
    let prototype = state
        .eternal_v1
        .as_ref()
        .is_some_and(|eternal| eternal.pf2c.prototyped_permanents.contains(&host));
    if prototype != values.is_some_and(|values| values.prototyped) {
        return false;
    }
    if live.zone == crate::state::Zone::Command
        || crate::standard_cards_v1::active_aegis_copy(state, entrant.source)
        || crate::eternal_cube_c8c_v1::is_absorbing_copy(state, entrant.source)
        || crate::eternal_legacy_e7a_v1::active_copy(state, entrant.source)
    {
        return true;
    }
    let mods = current_copy_mods(state, host);
    let expected_mods = values
        .map(|values| &values.mods)
        .filter(|mods| !mods.is_empty());
    let installed_answer = match copy.entry_answer {
        #[cfg(feature = "popular-202612-fixtures")]
        Some(
            EntryAnswer::CreatureCopy(_)
            | EntryAnswer::PeacekeeperGroup(_)
            | EntryAnswer::PeacekeeperName(_),
        ) => false,
        None | Some(EntryAnswer::Discard(Some(_))) => true,
        Some(EntryAnswer::Discard(None)) => false,
        Some(EntryAnswer::Color(color)) => live.v4.chosen_color == Some(color),
        Some(EntryAnswer::ProtectionType(index)) => state
            .eternal_v1
            .as_ref()
            .is_some_and(|et| et.e5a.emissary_types.contains(&(host, index))),
        Some(EntryAnswer::NeedleName(name)) => state
            .eternal_v1
            .as_ref()
            .is_some_and(|et| et.lurrus.needle_names.contains(&(host, name))),
        Some(EntryAnswer::RevokerName(name)) => state
            .eternal_v1
            .as_ref()
            .is_some_and(|et| et.e7b.revoker_names.contains(&(host, name))),
        Some(EntryAnswer::CreatureType(id)) => state
            .eternal_v1
            .as_ref()
            .and_then(|et| et.e3.as_ref())
            .is_some_and(|e3| {
                e3.cavern_types
                    .iter()
                    .any(|(source, ty)| *source == host && ty.stable_id() == id)
            }),
    };
    installed_answer
        && live.card_def == entrant.card_def
        && mods.as_ref() == expected_mods
        && live.v4.face_index == values.map_or(0, |values| values.face_index)
        && live.v4.copied_nightmare_v1 == values.is_some_and(|values| values.copied_nightmare_v1)
        && live.v4.copied_end_step_sacrifices_v1
            == values.map_or(0, |values| values.copied_end_step_sacrifices_v1)
}

#[cfg(all(test, feature = "eternal-fixtures"))]
mod tests {
    use super::*;
    use crate::engine::{advance_until_decision, Action, Decision};
    use crate::state::{Step, Target, Zone};

    fn offered_copy_state(player: PlayerId, donor_name: &str) -> (GameState, ObjectId, ObjectId) {
        let cards = ["Island", "Reanimate", "Phyrexian Metamorph", donor_name]
            .map(|name| card_id_by_name(name).unwrap());
        let mut state = GameState::new_from_libraries(
            &cards,
            &cards,
            |id| {
                crate::card_def::CARD_DEFS[usize::from(id)]
                    .object_name
                    .into()
            },
            137,
        );
        state.active_player = player;
        state.priority_player = player;
        state.step = Step::Main1;
        let mut place = |name: &str, zone| {
            let seat = &mut state.players[player.index()];
            let pos = seat
                .library
                .iter()
                .position(|id| state.objects.get(*id).card_def == card_id_by_name(name).unwrap())
                .unwrap();
            let object = seat.library.remove(pos);
            state.objects.get_mut(object).zone = zone;
            match zone {
                Zone::Hand => seat.hand.push(object),
                Zone::Graveyard => seat.graveyard.push(object),
                Zone::Battlefield => seat.battlefield.push(object),
                _ => unreachable!(),
            }
            object
        };
        let spell = place("Reanimate", Zone::Hand);
        let entrant = place("Phyrexian Metamorph", Zone::Graveyard);
        let donor = place(donor_name, Zone::Battlefield);
        state.players[player.index()].mana_pool[crate::mana::ManaColor::B.pool_index()] = 1;
        advance_until_decision(&mut state);
        crate::engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
        advance_until_decision(&mut state);
        crate::engine::issue_and_step_for_test(
            &mut state,
            Action::ChooseTarget(Target::Object(entrant)),
        )
        .unwrap();
        for _ in 0..24 {
            match advance_until_decision(&mut state) {
                Decision::ChooseEffectTargets { source, .. } if source == entrant => {
                    return (state, entrant, donor);
                }
                Decision::CastSpellOrPass { .. } => {
                    crate::engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
                }
                other => panic!("unexpected copy decision: {other:?}"),
            }
        }
        panic!("missing copy decision")
    }

    fn completed_copy_state(player: PlayerId, donor_name: &str) -> GameState {
        let (mut state, entrant, donor) = offered_copy_state(player, donor_name);
        let surface = crate::policy_surface_v5::PolicySurfaceV5::new();
        let flat = |state: &GameState| {
            crate::rl::observe_policy_v5_unhashed_for_flat_policy(
                state, &surface, player, 0, 0, 0, 1,
            )
        };
        assert!(flat(&state).is_err());
        crate::engine::issue_and_step_for_test(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(donor)),
        )
        .unwrap();
        for _ in 0..24 {
            let response = advance_until_decision(&mut state);
            let action = match response {
                Decision::ChooseMeddlingMageNameV1 { .. } => Action::ChooseEffectOption(0),
                Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
                Decision::CastSpellOrPass { .. } => Action::Pass,
                other => panic!("unexpected copy decision: {other:?}"),
            };
            crate::engine::issue_and_step_for_test(&mut state, action).unwrap();
        }
        assert_eq!(state.objects.get(entrant).zone, Zone::Battlefield);
        assert_eq!(
            state.objects.get(entrant).card_def,
            card_id_by_name(donor_name).unwrap()
        );
        assert_eq!(flat(&state).is_ok(), donor_name == "Mind Stone");
        state
    }

    #[test]
    fn reanimated_metamorph_prepared_receipt_stops_before_entry_receipt() {
        use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
        use crate::step_bound_v1::receipt_tests_v1::around_receipt;

        let (state, entrant, donor) = offered_copy_state(PlayerId::P0, "Mind Stone");
        let reanimate = state
            .stack
            .last()
            .expect("Reanimate still resolving")
            .source;
        assert_ne!(reanimate, ObjectId(0));
        let life = state.players[0].life;
        crate::step_bound_v1::late_writes_v1::take();
        let ((below, _), (crossed, _)) = around_receipt(
            &state,
            |state| crate::engine::step(state, Action::ChooseEffectTarget(Target::Object(donor))),
            |event| {
                matches!(event, CommittedEvent::MeddlingMageEntryV1 { journal }
                if matches!(journal.as_ref(), JournalV1::NoncastCopyPrepared { copy }
                    if copy.physical.source == entrant))
            },
        );
        let entered = |state: &GameState| {
            state.engine.event_history.iter().any(|event| {
                matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Graveyard, to: Zone::Battlefield, .. }
                    if *object == entrant)
            })
        };
        assert!(entered(&below));
        assert!(!entered(&crossed));
        assert_eq!(crossed.players[0].life, life);
        assert!(
            !crate::step_bound_v1::late_writes_v1::take().contains(&"Reanimate life-loss effect")
        );
        assert_eq!(
            crossed.engine.halted,
            Some((
                crate::engine::UnsupportedMechanic::StepBoundExceeded,
                reanimate
            ))
        );
    }

    #[test]
    fn flat_actor_observes_completed_nonmage_copies_and_refuses_pending_or_named_copies() {
        for player in [PlayerId::P0, PlayerId::P1] {
            for donor_name in ["Mind Stone", "Meddling Mage"] {
                completed_copy_state(player, donor_name);
            }
        }
    }

    #[test]
    fn cube_v1_copy_entry_history_stays_observable_across_extra_turn() {
        for player in [PlayerId::P0, PlayerId::P1] {
            let mut state = completed_copy_state(player, "Mind Stone");
            assert!(
                crate::eternal_sideboard_s1b_v1::meddling_mage_entry::requires_successor(&state)
            );
            assert!(!flat_requires_successor(&state));
            let walk = crate::policy_observation_v6::tests::put(
                &mut state,
                player,
                "Time Walk",
                Zone::Hand,
            );
            state.players[player.index()].mana_pool[crate::mana::ManaColor::U.pool_index()] = 1;
            state.players[player.index()].mana_pool[crate::mana::ManaColor::C.pool_index()] = 1;
            let mut cast = false;
            for _ in 0..8 {
                match advance_until_decision(&mut state) {
                    Decision::CastSpellOrPass {
                        player: actor,
                        castable_spells,
                        ..
                    } if actor == player && castable_spells.contains(&walk) => {
                        crate::engine::issue_and_step_for_test(&mut state, Action::CastSpell(walk))
                            .unwrap();
                        cast = true;
                        break;
                    }
                    Decision::CastSpellOrPass { .. } => {
                        crate::engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
                    }
                    other => panic!("unexpected Time Walk cast decision: {other:?}"),
                }
            }
            assert!(cast, "Time Walk was actually cast");
            for _ in 0..8 {
                if state.extra_turn_v1.is_some() {
                    break;
                }
                match advance_until_decision(&mut state) {
                    Decision::CastSpellOrPass { .. } => {
                        crate::engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
                    }
                    other => panic!("unexpected Time Walk resolution decision: {other:?}"),
                }
            }
            assert!(state.extra_turn_v1.is_some(), "Time Walk resolved");
            let surface = crate::policy_surface_v5::PolicySurfaceV5::new_for_session();
            assert!(crate::rl::extra_turn_observation_storage_v1(
                &state,
                &surface,
                player,
                0,
                0,
                (0, 1),
            )
            .is_err());
            crate::rl::observe_policy_v6_unhashed_for_cube_flat_policy(
                &state, &surface, player, 0, 0, 0, 1,
            )
            .unwrap();
        }
    }
}
