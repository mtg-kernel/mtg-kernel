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
use creature::{creature_grants_in_game, creature_inherited_values, entry_rule_for_link};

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
        "Stronghold Gambit" => Some(Route::ResolvingSpell {
            from: Zone::Hand,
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
        if publication.item.0 == 0
            || publication.item.0 > state.engine.next_stack_item_id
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

impl CopiableValuesV1 {
    /// Only the front face of a card, with nothing added.
    pub(crate) fn plain(card_def: u16) -> Self {
        Self {
            card_def,
            face_index: 0,
            mods: C8bCopyModsV1::default(),
            copied_end_step_sacrifices_v1: 0,
            copied_nightmare_v1: false,
            prototyped: false,
        }
    }

    /// Whether a copy has the printed rule that it enters tapped, which only a
    /// front face can have.
    pub(crate) fn enter_tapped(&self) -> bool {
        self.face_index == 0
            && crate::card_def::CARD_DEFS[usize::from(self.card_def)].enters_battlefield_tapped
    }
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
    if zone_and_zcc_before(state, link.object, at)
        == Some((crate::state::Zone::Battlefield, link.zone_change_count))
    {
        return true;
    }
    state.engine.event_history[..at]
        .iter()
        .enumerate()
        .any(|(i, ev)| {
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
    let matches_def = |id: ObjectId, live: &crate::state::GameObject, zcc: u32| -> bool {
        live.card_def == target_id
            || crate::standard_cards_v1::had_card_def(state, id, zcc, target_id)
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
    if at >= state.engine.event_history.len()
        || !stack_item_in_bounds(state, stack_item)
        || stack_item_collides_in_history(state, stack_item, at, true)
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
                        && (live.card_def == producer.card_def
                            || crate::standard_cards_v1::had_card_def(
                                state,
                                producer.source,
                                producer.zone_change_count,
                                producer.card_def,
                            ))
                })
                && object_was_link_on_battlefield_prior_to(state, link, at)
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
                let Some(live) = state.objects.try_get(*object) else {
                    return false;
                };
                matches!(
                    zone_and_zcc_before(state, *object, i),
                    Some((crate::state::Zone::Battlefield, zcc))
                        if live.card_def == vaultborn_id
                            || crate::standard_cards_v1::had_card_def(
                                state,
                                *object,
                                zcc,
                                vaultborn_id,
                            )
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

/// The catalog's form of a face-down creature: a 2/2 creature without color,
/// subtypes or abilities (CR 708.2a). A face-up permanent with this definition
/// is a copy of a face-down one and has no name (CR 707.2). The catalog's word
/// for it is a label, never a name in the game (`engine::effective_name`).
pub(crate) const FACE_DOWN_FORM: &str = "Face-down creature";

pub(crate) fn is_face_down_form(card_def: u16) -> bool {
    CARD_DEFS
        .get(usize::from(card_def))
        .is_some_and(|def| def.name == FACE_DOWN_FORM)
}

fn face_down_form() -> Option<u16> {
    card_id_by_name(FACE_DOWN_FORM).filter(|&form| {
        crate::self_reflection_v1::has_plain_creature_values(
            form,
            &[crate::card_def::CardType::Creature],
        )
    })
}

/// Whether `object` is face up and shows the form, so that the same public
/// definition as that of a face-down permanent doesn't mean face down here.
pub(crate) fn is_face_up_form(state: &GameState, object: ObjectId) -> bool {
    state
        .objects
        .try_get(object)
        .is_some_and(|live| live.v4.face_down_v1.is_none() && is_face_down_form(live.card_def))
}

/// Whether `live` has the ward {2} of disguise, which a copy of it has too (CR
/// 702.168a): a disguised permanent, or the form as a copy of one. The form
/// has no ward, so a copy has it only in the number saved with the permanent.
/// The Eternal catalogs have more ways to copy and refuse a disguised one.
pub(crate) fn has_disguise_ward(live: &crate::state::GameObject) -> bool {
    !cfg!(feature = "eternal-fixtures")
        && live.zone == Zone::Battlefield
        && live.v4.ward_generic == 2
        && (live.v4.face_down_v1.is_some() || is_face_down_form(live.card_def))
}

/// The form for a copy of the disguised permanent `live`. The copier also
/// gives it the ward.
pub(crate) fn disguised_copy_form(live: &crate::state::GameObject) -> Option<u16> {
    has_disguise_ward(live).then(face_down_form).flatten()
}

/// What a copy of the manifested or morphed permanent `object` is. `None` if
/// `object` is face up. Nothing in it depends on the hidden card.
///
/// Also `None` for a disguised one: its ward {2} is a copiable value
/// (CR 702.168a), and the form has no ward.
pub(crate) fn face_down_copy_values(
    state: &GameState,
    object: ObjectId,
) -> Option<CopiableValuesV1> {
    let live = state.objects.try_get(object)?;
    if !live.v4.face_down_v1?.disguised || live.v4.ward_generic != 0 {
        return None;
    }
    Some(CopiableValuesV1::plain(face_down_form()?))
}

/// What a copy of the battlefield permanent `object` is, face down or face up.
/// `None` for a disguised one, unless the catalog has a form for it.
pub(crate) fn copied_values(state: &GameState, object: ObjectId) -> Option<CopiableValuesV1> {
    face_down_copy_values(state, object)
        .or_else(|| capture_battlefield_copiable_values(state, object))
}

/// The public contract of a permanent that can be copied. It doesn't disclose
/// the card of a face-down one (CR 708.2).
pub(crate) fn donor_contract(state: &GameState, object: ObjectId) -> AbilitySourceContractV4 {
    let mut contract = AbilitySourceContractV4::capture(state, object);
    contract.card_def = crate::rl::projected_card_def(state, object, contract.zone_change_count);
    contract
}

/// Whether a receipt names `link` as the original of a copy that became the
/// form. `eternal_legacy_e7a_v1` then keeps its record that `link` was
/// manifested, also after `link` left.
pub(crate) fn form_was_copied_from(state: &GameState, link: ObjectLinkV4) -> bool {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    state
        .engine
        .event_history
        .of_kinds_v2(&[
            EventKindV1::CopyEntryProvenanceV1,
            EventKindV1::MeddlingMageEntryV1,
        ])
        .any(|(_, event)| match event {
            CommittedEvent::CopyEntryProvenanceV1 { journal } => matches!(
                journal.as_ref(),
                ProvenanceV1::EntryCopyApplied { donor, values, .. }
                | ProvenanceV1::SaheeliApplied { model: donor, values, .. }
                | ProvenanceV1::TokenCopyCreated { donor, values, .. }
                    if *donor == link && is_face_down_form(values.card_def)
            ),
            CommittedEvent::MeddlingMageEntryV1 { journal } => matches!(
                journal.as_ref(),
                JournalV1::NoncastCopyPrepared { copy }
                | JournalV1::ShowAndTellMetamorphChosen { copy }
                | JournalV1::MetamorphCopied { copy, .. }
                    if copy.copied.source == link.object
                        && copy.copied.zone_change_count == link.zone_change_count
                        && is_face_down_form(copy.copied.card_def)
            ),
            _ => false,
        })
}

/// Whether a Phyrexian Metamorph that wasn't cast entered as the form. The
/// engine proves the record of that copy at every step, and for that it needs
/// the record that the original was face down. No infoset export keeps those
/// two together. That the copy has the form is public.
pub(crate) fn uncast_metamorph_became_the_form(state: &GameState) -> bool {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::MeddlingMageEntryV1])
        .any(|(_, event)| {
            matches!(event, CommittedEvent::MeddlingMageEntryV1 { journal }
                if matches!(journal.as_ref(), JournalV1::MetamorphCopied { copy, .. }
                    if is_face_down_form(copy.copied.card_def)))
        })
}

/// Whether `link` became the permanent it is by resolving as a spell that was
/// cast face down.
fn was_cast_face_down(state: &GameState, link: ObjectLinkV4) -> bool {
    use crate::cast_identity_v1::PublicIdentityV1;
    state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .any(|(_, event)| {
            matches!(
                event,
                CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.spell == link.object
                        && receipt.stack_zone_change_count.checked_add(1)
                            == Some(link.zone_change_count)
                        && receipt.public_identity
                            == PublicIdentityV1::Concealed { disguised: true }
            )
        })
}

/// Whether `card_def` is what a copy of `link` became because `link` was face
/// down at `at`. That needs a record that `link` was face down: that it turned
/// face up later, that it is face down now, or, if it left face down, that it
/// was manifested or cast face down. No permanent turns face down.
pub(crate) fn copied_face_down(
    state: &GameState,
    link: ObjectLinkV4,
    card_def: u16,
    at: usize,
) -> bool {
    if face_down_form() != Some(card_def) {
        return false;
    }
    let Some(live) = state.objects.try_get(link.object) else {
        return false;
    };
    let turned_up = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::TurnedFaceUp])
        .find(|(_, event)| {
            matches!(
                event,
                CommittedEvent::TurnedFaceUp { object, zone_change_count }
                    if *object == link.object && *zone_change_count == link.zone_change_count
            )
        });
    if let Some((turned_up, _)) = turned_up {
        return turned_up > at;
    }
    if crate::state::battlefield_incarnation_holds(state, link) {
        return live.v4.face_down_v1.is_some_and(|face| face.disguised);
    }
    live.zone_change_count > link.zone_change_count
        && (crate::eternal_legacy_e7a_v1::was_manifested(state, link)
            || was_cast_face_down(state, link))
}

/// The public face of `link` as it left the battlefield, for a receipt that
/// has only its public definition: `Some(disguised)` if it was face down.
pub(crate) fn face_down_as_shown(
    state: &GameState,
    link: ObjectLinkV4,
    card_def: u16,
) -> Option<bool> {
    if card_id_by_name("Face-down card") == Some(card_def) {
        return Some(false);
    }
    let was_form = crate::standard_cards_v1::had_card_def(
        state,
        link.object,
        link.zone_change_count,
        card_def,
    ) || state
        .objects
        .try_get(link.object)
        .is_some_and(|live| live.v4.is_token);
    (is_face_down_form(card_def) && !was_form).then_some(true)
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
        return Some(CopiableValuesV1::plain(anonymous));
    }
    let mods = if crate::eternal_cube_c8c_v1::is_absorbing_copy(state, object) {
        let mut absorbing = C8bCopyModsV1 {
            added_artifact: crate::eternal_cube_c8c_v1::absorbing_copy_adds_artifact(state, object),
            override_name: Some(crate::eternal_cube_c8c_v1::ABSORBING_MAN.to_string()),
            base_pt: Some((4, 4)),
            added_creature: true,
            added_legendary: true,
            added_vigilance: true,
            added_haste: crate::eternal_cube_c8c_v1::absorbing_copy_has_haste(state, object),
            ..Default::default()
        };
        absorbing.merge_subtypes(&[Subtype::Human, Subtype::Villain]);
        absorbing
    } else {
        let mut current =
            crate::eternal_cube_c8b_v1::active_copy_mods(state, object).unwrap_or_default();
        current.added_artifact |= crate::eternal_vintage_v1::adds_artifact(state, object);
        // Reflection of Kiki-Jiki's token, unless another copy covers that.
        let link = ObjectLinkV4 {
            object,
            zone_change_count: live.zone_change_count,
        };
        current.added_haste |= crate::standard_cards_v1::is_reflection_token(state, link)
            && crate::standard_cards_v1::reflection_haste_is_covered(state, object) == Some(false);
        current
    };
    let copied_end_step_sacrifices_v1 =
        event::copiable_token_abilities_v1(state, object).unwrap_or(0);
    let copied_nightmare_v1 =
        crate::effect::harvester_v1::copiable_nightmare(state, object).unwrap_or(false);
    let prototyped = crate::eternal_pauper_pf2c_v1::is_prototyped_permanent(state, object);
    Some(CopiableValuesV1 {
        card_def: live.card_def,
        face_index: live.v4.face_index,
        mods,
        copied_end_step_sacrifices_v1,
        copied_nightmare_v1,
        prototyped,
    })
}

/// What the copy effects on battlefield permanent `object` add to it. A copy of
/// it has that too (CR 707.2, 707.9). A face-down permanent passes on nothing.
pub(crate) fn copiable_exceptions(state: &GameState, object: ObjectId) -> C8bCopyModsV1 {
    // Standard has Reflection and Blue Sun's Twilight too. Only a token
    // can carry Reflection's copiable haste without the Eternal cards.
    if !cfg!(feature = "standard-magezero-fixtures")
        || state.objects.try_get(object).is_none_or(|live| {
            live.zone != crate::state::Zone::Battlefield
                || (!cfg!(feature = "eternal-fixtures") && !live.v4.is_token)
        })
    {
        return C8bCopyModsV1::default();
    }
    capture_battlefield_copiable_values(state, object)
        .map(|values| values.mods)
        .unwrap_or_default()
}

/// Whether a copy of battlefield permanent `object` has haste, because
/// `object` is Reflection of Kiki-Jiki's token or has copied that haste.
pub(crate) fn copiable_haste(state: &GameState, object: ObjectId) -> bool {
    copiable_exceptions(state, object).added_haste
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
                contracts.push(donor_contract(state, object));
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
    if printed_mox_menu(state).is_some() {
        return None;
    }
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

/// Show and Tell's private hand stage and a printed Mox both have their
/// own ordinary menus. Neither offers a copy or a choice of name.
pub(crate) fn flat_pending_requires_successor(state: &GameState) -> bool {
    use crate::linked_aura_operation_v1::GeneralChoiceV36;
    printed_mox_menu(state).is_none()
        && state.engine.linked_aura_operation_v1.pending_meddling_mage_v1.as_ref().is_some_and(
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

pub(crate) fn mox_options(state: &GameState, player: PlayerId) -> Vec<EntryAnswer> {
    std::iter::once(EntryAnswer::Discard(None))
        .chain(
            crate::eternal_legacy_e7a_v1::hand_land_cards(state, player)
                .into_iter()
                .map(|land| {
                    EntryAnswer::Discard(Some(AbilitySourceContractV4::capture(state, land)))
                }),
        )
        .collect()
}

/// A printed Mox uses its own entry text, so both contracts name the same
/// physical card. A Metamorph's donor is a different object on the battlefield.
pub(crate) fn printed_mox_menu(state: &GameState) -> Option<&Requirement> {
    use crate::linked_aura_operation_v1::GeneralChoiceV36;
    let pending = state
        .engine
        .linked_aura_operation_v1
        .pending_meddling_mage_v1
        .as_ref()?;
    let GeneralChoiceV36::CopyEntryOptionV1 { choice, .. } = &pending.choice else {
        return None;
    };
    (choice.physical == choice.copied
        && choice.physical.zone != crate::state::Zone::Battlefield
        && crate::card_def::CARD_DEFS
            .get(usize::from(choice.physical.card_def))
            .is_some_and(|def| def.name == crate::eternal_legacy_e7a_v1::MOX_DIAMOND)
        && choice.options.first() == Some(&EntryAnswer::Discard(None)))
    .then_some(choice.as_ref())
}

/// Why a returned Phyrexian Metamorph can't enter as a copy of this face yet.
///
/// Phyrexian Metamorph itself is not among them. By the rules, a copy of one can
/// copy something in turn (CR 707.5). That would be a permanent which the first
/// choice offers too, and with the same result. So a Metamorph that chooses a
/// plain one copies nothing more, like one that was cast.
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
    if live.v4.face_down_v1.is_some()
        && face_down_copy_values(state, contract.source)
            .is_none_or(|values| values.card_def != contract.card_def)
    {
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
        "Mox Diamond" => mox_options(state, player),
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
            .push((
                host,
                crate::eternal_lurrus_v1::ChosenCardNameV1::Front(named),
            )),
        EntryAnswer::RevokerName(named) => crate::eternal_vintage_e7b_v1::e7b_state(state)
            .revoker_names
            .push((
                host,
                crate::eternal_lurrus_v1::ChosenCardNameV1::Front(named),
            )),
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

fn zone_and_zcc_from(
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
    // Walk backwards so each rollback has to name the exact incarnation
    // restored at that point, even after another cast or a later draw.
    for (offset, event) in history.get_range_v2(start..)?.iter().enumerate().rev() {
        let (from, moves) = match event {
            CommittedEvent::CreateToken {
                object: created, ..
            } if *created == object => return None,
            CommittedEvent::ZoneChange {
                object: moved,
                from,
                ..
            } if *moved == object => (*from, 1),
            CommittedEvent::Draw {
                object: Some(drawn),
                ..
            } if *drawn == object => (Zone::Library, 1),
            CommittedEvent::SpellCast { spell, .. } if *spell == object => {
                let cast = finalized_cast(state, start.checked_add(offset)?, live.owner)?;
                (cast.origin_zone, 1)
            }
            CommittedEvent::PaidCostCardCastAbortedV1 { restored }
            | CommittedEvent::HarvesterCastReversedV1 { restored, .. }
                if restored.object == object =>
            {
                if restored.expected_zone_change_count != generation
                    || restored.expected_zone != zone
                    || !matches!(
                        zone,
                        Zone::Hand | Zone::Library | Zone::Graveyard | Zone::Exile
                    )
                {
                    return None;
                }
                // The matching Harvester announcement has no separate move.
                // Madness can restore to a different zone from the origin.
                let origin =
                    if let CommittedEvent::HarvesterCastReversedV1 { announcement, .. } = event {
                        let at = usize::try_from(*announcement).ok()?;
                        let CommittedEvent::HarvesterCastAnnouncedV1 { cast } = history.get(at)?
                        else {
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
                        zone
                    };
                (origin, 2)
            }
            _ => continue,
        };
        generation = generation.checked_sub(moves)?;
        zone = from;
    }
    Some((zone, generation))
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
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    live.card_def == target_id
        || crate::standard_cards_v1::had_card_def(state, object, zcc_at, target_id)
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
    state.objects.iter().any(|(id, live)| {
        if Some(id) == exclude {
            return false;
        }
        let Some((crate::state::Zone::Battlefield, zcc_at)) = zone_and_zcc_at(state, id, at) else {
            return false;
        };
        live.card_def == target_id
            || crate::standard_cards_v1::had_card_def(state, id, zcc_at, target_id)
    })
}

fn has_cleanup_boundary_after(state: &GameState, entry: usize) -> bool {
    state.engine.event_history[entry + 1..].iter().any(|ev| {
        matches!(
            ev,
            event::CommittedEvent::BeginningEndStep { .. }
                | event::CommittedEvent::UpkeepBegan { .. }
        )
    })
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

fn stack_item_in_bounds(state: &GameState, stack_item: crate::ids::StackItemId) -> bool {
    stack_item.0 > 0
        && stack_item.0 <= state.engine.next_stack_item_id
        && !state
            .stack
            .iter()
            .any(|row| row.v4.stack_item_id == stack_item)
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

fn link_could_have_card_def(state: &GameState, link: ObjectLinkV4, card_def: u16) -> bool {
    state.objects.try_get(link.object).is_some_and(|live| {
        live.card_def == card_def
            || crate::standard_cards_v1::had_card_def(
                state,
                link.object,
                link.zone_change_count,
                card_def,
            )
    })
}

/// Whether a copy effect without a receipt can have covered Saheeli's copy on
/// `link`: that of an ability `link` had itself, Assimilation Aegis's, or that
/// of Curie, whose ability Agatha's Soul Cauldron can lend. An Aegis or a Curie
/// counts anywhere in the game, also if it is a copy of something else now.
/// Such a copy of a card of the same name shows none of the values Saheeli's
/// has.
///
/// Stage's and Curie's copies have no end, and `eternal_legacy_e7a_v1` keeps a
/// record of them while `link` stays, also while it is phased out. If there is
/// none, `link` never was such a copy. Only after `link` left can one have been
/// there.
fn unrecorded_copy_possible(state: &GameState, link: ObjectLinkV4) -> bool {
    ended_copy_possible(state, link)
        || ((link_had_name(state, link, "Thespian's Stage")
            || any_object_is(state, "Curie, Emergent Intelligence"))
            && (!crate::state::battlefield_incarnation_holds(state, link)
                || crate::eternal_legacy_e7a_v1::active_copy(state, link.object)))
}

/// Whether such a copy can have ended while `link` stayed. Stage's and Curie's
/// have no end, so only Shifting Woodland's or Assimilation Aegis's can.
fn ended_copy_possible(state: &GameState, link: ObjectLinkV4) -> bool {
    link_had_name(state, link, "Shifting Woodland") || any_object_is(state, "Assimilation Aegis")
}

/// Whether `link` can have copied nothing as it entered, for a permanent whose own
/// ability lets it enter as a copy and that has no receipt of one. Another copy
/// effect may have changed it since, so that its card is noted as copied. While
/// `link` stays, the records of entry copies say it exactly. Phyrexian Metamorph has
/// records of its own (`eternal_vintage_v1::active_copy`).
fn can_have_copied_nothing(state: &GameState, link: ObjectLinkV4) -> bool {
    if crate::state::battlefield_incarnation_holds(state, link) {
        return !read_state(state)
            .is_some_and(|c8b| c8b.permanent_copies.iter().any(|copy| copy.host == link));
    }
    let (object, stay) = (link.object, link.zone_change_count);
    crate::standard_cards_v1::find_had_card_def(state, object, stay, Some).is_none()
        || unrecorded_copy_possible(state, link)
        || state.engine.event_history.iter().any(|ev| {
            let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
                return false;
            };
            matches!(journal.as_ref(), ProvenanceV1::SaheeliApplied { host, .. } if *host == link)
        })
}

/// Whether an object in any zone is a `name`, perhaps beneath a copy.
fn any_object_is(state: &GameState, name: &str) -> bool {
    card_id_by_name(name).is_some_and(|card| {
        state.objects.iter().any(|(object, live)| {
            live.card_def == card
                || crate::standard_cards_v1::printing_beneath_copies(state, object) == card
        })
    })
}

/// The card that `link` entered as, if it left a receipt as an entry copy or a
/// token copy before `before`.
fn recorded_entry_card(state: &GameState, link: ObjectLinkV4, before: usize) -> Option<u16> {
    state.engine.event_history[..before].iter().find_map(|ev| {
        let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
            return None;
        };
        match journal.as_ref() {
            ProvenanceV1::EntryCopyApplied { host, values, .. } if *host == link => {
                Some(values.card_def)
            }
            ProvenanceV1::TokenCopyCreated { token, values, .. } if *token == link => {
                Some(values.card_def)
            }
            _ => None,
        }
    })
}

/// Every set of additions that a copy of `link` can have, if it was copied as
/// `card_def` before `before`. All receipts of a copy are checked with this.
///
/// - What the receipts of `link` give.
/// - None at all, if a copy without a receipt can have covered that one
///   (`unrecorded_copy_possible`). If that can have been Thespian's Stage's, also
///   what it copied from a land: its ability leaves no receipt either.
/// - Only none, if in that case `link` left a receipt as an entry copy or a
///   token copy that names another card. This doesn't count while Saheeli's or
///   Absorbing Man's copy is on `link`: those name the card themselves.
///
/// A Phyrexian Metamorph left no such receipt. Before newer copies hid what an
/// entry copy adds, a copy of a covered one kept the additions. Such a save
/// has to load, so for a Metamorph both kinds stay possible.
fn copied_additions(
    state: &GameState,
    link: ObjectLinkV4,
    card_def: u16,
    before: usize,
    depth: u8,
) -> Option<Vec<C8bCopyModsV1>> {
    if copied_face_down(state, link, card_def, before) {
        return Some(vec![C8bCopyModsV1::default()]);
    }
    let mut possible = authenticated_mods_for_link(state, link, before, depth)?;
    if !unrecorded_copy_possible(state, link) || !link_could_have_card_def(state, link, card_def) {
        return Some(possible);
    }
    let covered = C8bCopyModsV1::default();
    let newer_receipt = saheeli_applied_at_entry(state, link, before, depth).is_some()
        || has_unexpired_absorbing_before(state, link, before);
    if !newer_receipt
        && recorded_entry_card(state, link, before).is_some_and(|entered_as| entered_as != card_def)
    {
        return Some(vec![covered]);
    }
    if link_had_name(state, link, "Thespian's Stage") {
        possible.extend(exceptions_in_game(state));
    }
    possible.push(covered);
    Some(possible)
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
        || host.object == donor.object
        || !stack_item_in_bounds(state, stack_item)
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
    // Enforce monotonic stack-item allocation order against spell casts before
    // the trigger went on the stack and after it resolved.
    for (cast_idx, ev) in history.iter().enumerate() {
        let event::CommittedEvent::PublishedCastIdentityV1 { receipt } = ev else {
            continue;
        };
        if cast_idx < first_target_at && receipt.stack_item_id >= stack_item {
            return false;
        }
        if cast_idx > at && receipt.stack_item_id <= stack_item {
            return false;
        }
    }
    if !donor_def_and_face_match(state, donor, at, card_def, face_index, depth + 1) {
        return false;
    }
    let Some(live) = state.objects.try_get(host.object) else {
        return false;
    };
    let host_still_same = live.zone == crate::state::Zone::Battlefield
        && live.zone_change_count == host.zone_change_count;
    if host_still_same
        && !has_player_upkeep_between(state, until_turn_of, at + 1, history.len())
        && !crate::eternal_cube_c8c_v1::active_copy(state, host.object)
        && !crate::copy_order_v1::has_lasting_copy(state, host)
    {
        return false;
    }
    copied_additions(state, donor, card_def, at, depth + 1).is_some_and(|possible| {
        possible
            .iter()
            .any(|mods| mods.added_artifact == added_artifact)
    })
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
            *host == link && !has_player_upkeep_between(state, *until_turn_of, i + 1, before)
        })
}

/// Whether Absorbing Man's ability made `link` another copy after `after`.
fn absorbed_again_after(state: &GameState, link: ObjectLinkV4, after: usize) -> bool {
    state.engine.event_history[after..].iter().any(|ev| {
        matches!(
            ev,
            event::CommittedEvent::CopyEntryProvenanceV1 { journal }
                if matches!(
                    journal.as_ref(),
                    ProvenanceV1::AbsorbingCopyApplied { host, .. } if *host == link
                )
        )
    })
}

/// Whether Absorbing Man's copy on `link` is another one now than at `at`: he has
/// copied something since, or the copy he had then has ended.
fn absorbing_copy_changed_since(state: &GameState, link: ObjectLinkV4, at: usize) -> bool {
    absorbed_again_after(state, link, at)
        || (has_unexpired_absorbing_before(state, link, at)
            && !crate::eternal_cube_c8c_v1::active_copy(state, link.object))
}

/// Payment may be inspected after the host has left. Require a copy that
/// was still active at payment and validate its original target and form. That
/// copy has to name the card itself, also if a newer one could have covered it.
pub(crate) fn absorbing_form_at_payment(
    state: &GameState,
    host: ObjectLinkV4,
    before: usize,
    card_def: u16,
) -> bool {
    before <= state.engine.event_history.len()
        && has_unexpired_absorbing_before(state, host, before)
        && donor_form_matches(state, host, before, card_def, 0, 0, false)
}

fn donor_def_and_face_match(
    state: &GameState,
    donor: ObjectLinkV4,
    at: usize,
    card_def: u16,
    face_index: u8,
    depth: u8,
) -> bool {
    donor_form_matches(state, donor, at, card_def, face_index, depth, true)
}

/// Whether `donor` can have shown this card and face at `at`. Unless
/// `absorbing_may_be_covered`, Absorbing Man's active copy has to name them.
fn donor_form_matches(
    state: &GameState,
    donor: ObjectLinkV4,
    at: usize,
    card_def: u16,
    face_index: u8,
    depth: u8,
    absorbing_may_be_covered: bool,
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
    if copied_face_down(state, donor, card_def, at) {
        return face_index == 0;
    }
    if !link_could_have_card_def(state, donor, card_def) {
        return false;
    }
    if let Some((s_at, applied)) = saheeli_applied_at_entry(state, donor, at, depth + 1) {
        return applied.card_def == card_def
            && face_after_transforms_between(
                state,
                donor.object,
                applied.face_index,
                s_at + 1,
                at,
            ) == Some(face_index);
    }
    let history = &state.engine.event_history[..at];
    // If `donor` has an active `AbsorbingCopyApplied` at `at`, authenticate it
    // and bind `card_def` and `face_index` to that exact copy, unless a newer copy
    // without a receipt can have covered it.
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
        if has_player_upkeep_between(state, *until_turn_of, abs_at + 1, at) {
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
        let shown = *abs_def == card_def
            && face_after_transforms_between(state, donor.object, *abs_face, abs_at + 1, at)
                == Some(face_index);
        if shown || !absorbing_may_be_covered || !unrecorded_copy_possible(state, donor) {
            return shown;
        }
        break;
    }
    // If `donor` had an `EntryCopyApplied` (Phantasmal Image / Superior
    // Spider-Man) before `at`, bind `card_def` and `face_index` to that entry copy,
    // unless a newer copy without a receipt can have covered it. The same holds for
    // a token copy below.
    if let Some((entry_at, entry_values)) = history.iter().enumerate().rev().find_map(|(i, ev)| {
        let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
            return None;
        };
        let ProvenanceV1::EntryCopyApplied { host, values, .. } = journal.as_ref() else {
            return None;
        };
        (*host == donor).then_some((i, values))
    }) {
        if (entry_values.card_def != card_def
            || face_after_transforms_between(
                state,
                donor.object,
                entry_values.face_index,
                entry_at + 1,
                at,
            ) != Some(face_index))
            && !unrecorded_copy_possible(state, donor)
        {
            return false;
        }
    } else if crate::eternal_vintage_v1::anonymous_metamorph_is_exact(card_def)
        && !anonymous_origin_at_entry(state, donor, card_def, at)
    {
        return false;
    }
    let Some(live) = state.objects.try_get(donor.object) else {
        return false;
    };
    if live.v4.is_token {
        if let Some((tok_create_at, tok_values)) =
            history.iter().enumerate().rev().find_map(|(_, ev)| {
                let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
                    return None;
                };
                let ProvenanceV1::TokenCopyCreated {
                    token,
                    create_at,
                    values,
                    ..
                } = journal.as_ref()
                else {
                    return None;
                };
                (*token == donor).then_some((*create_at, values))
            })
        {
            if (tok_values.card_def != card_def
                || face_after_transforms_between(
                    state,
                    donor.object,
                    tok_values.face_index,
                    tok_create_at + 1,
                    at,
                ) != Some(face_index))
                && !unrecorded_copy_possible(state, donor)
            {
                return false;
            }
        }
    }
    let same_incarnation = live.zone == crate::state::Zone::Battlefield
        && live.zone_change_count == donor.zone_change_count;
    // Whether `donor` can have been `card_def` at `at`, if it is `shows` now. It
    // had that definition once (`link_could_have_card_def`). If it is another
    // one now, a copy without a receipt gave it that, and has ended since. Such a
    // copy of the same card can also have shown the other face.
    let shown_before = |shows: u16, shows_face: u8| {
        ended_copy_possible(state, donor)
            || (shows == card_def
                && reconstruct_face_at_entry(state, donor.object, shows_face, at)
                    == Some(face_index))
    };
    if same_incarnation
        && !crate::standard_cards_v1::active_aegis_copy(state, donor.object)
        && !crate::eternal_legacy_e7a_v1::active_copy(state, donor.object)
        && !crate::eternal_cube_c8c_v1::active_copy(state, donor.object)
    {
        if crate::eternal_cube_c8b_v1::has_saheeli_copy(state, donor.object) {
            let Some(saved) = read_state(state)
                .and_then(|c8b| c8b.saheeli_copies.iter().find(|c| c.host == donor))
            else {
                return false;
            };
            if !shown_before(saved.card_def, saved.face_index) {
                return false;
            }
        } else if !shown_before(live.card_def, live.v4.face_index) {
            return false;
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
        || host.object == model.object
        || !values.mods.added_artifact
        || !stack_item_in_bounds(state, stack_item)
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
    let Some(def) = crate::card_def::CARD_DEFS.get(usize::from(values.card_def)) else {
        return false;
    };
    if !copy_mods_structurally_valid(def, values.face_index, &values.mods) {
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
    // Enforce monotonic stack-item allocation order against all spell casts,
    // and enforce sorcery-speed timing (CR 606.3: Saheeli's loyalty ability
    // cannot be activated while a cast spell is still on the stack).
    for (cast_idx, ev) in state.engine.event_history.iter().enumerate() {
        let event::CommittedEvent::PublishedCastIdentityV1 { receipt } = ev else {
            continue;
        };
        if cast_idx < first_target_at {
            if receipt.stack_item_id >= stack_item {
                return false;
            }
            let spell_left_before = state.engine.event_history[cast_idx + 1..first_target_at]
                .iter()
                .any(|later| {
                    matches!(
                        later,
                        event::CommittedEvent::ZoneChange {
                            object,
                            from: crate::state::Zone::Stack,
                            ..
                        } if *object == receipt.spell
                    )
                });
            if !spell_left_before {
                return false;
            }
        } else if cast_idx > first_target_at && receipt.stack_item_id <= stack_item {
            return false;
        }
    }
    // Bind `values` to `model` at `saheeli_at`.
    if !donor_def_and_face_match(
        state,
        model,
        saheeli_at,
        values.card_def,
        values.face_index,
        depth + 1,
    ) {
        return false;
    }
    let Some(possible) = copied_additions(state, model, values.card_def, saheeli_at, depth + 1)
    else {
        return false;
    };
    if copied_mods(&values.mods, possible, |mods| mods.added_artifact = true).is_none() {
        return false;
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
    let host_still_same = state.objects.try_get(host.object).is_some_and(|live| {
        live.zone == crate::state::Zone::Battlefield
            && live.zone_change_count == host.zone_change_count
    });
    if host_still_same && !has_cleanup_boundary_after(state, saheeli_at) {
        if !crate::eternal_cube_c8b_v1::has_saheeli_copy(state, host.object)
            && !crate::copy_order_v1::has_lasting_copy(state, host)
        {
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
/// exact slot-0 `host_link` as of `before` (same turn, no intervening upkeep).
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
        if matches!(ev, event::CommittedEvent::UpkeepBegan { .. }) {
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
        if matches!(ev, event::CommittedEvent::UpkeepBegan { .. }) {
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
    crate::standard_cards_v1::had_card_def(state, link.object, link.zone_change_count, target_id)
        || state
            .objects
            .try_get(link.object)
            .is_some_and(|live| live.card_def == target_id)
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

/// The cards whose token copies have the exceptions of the permanent they copy,
/// but leave no receipt. A new card like this belongs here. Lazotep Quarry
/// doesn't: it copies a card in exile, which has no exceptions.
const UNRECORDED_TOKEN_COPIERS: [&str; 8] = [
    "Blue Sun's Twilight",
    "Council of Reeds",
    "Esika's Chariot",
    "Fable of the Mirror-Breaker",
    "Fractured Identity",
    "Ocelot Pride",
    "Self-Reflection",
    "Three Steps Ahead",
];

/// Every set of exceptions that a token whose creation left no receipt can have
/// copied. The game must have a card that copies such a token and a card that
/// adds each exception. All sets have the haste of Reflection of Kiki-Jiki's
/// token if she made one: `mods_match` also accepts a copy without it.
fn unrecorded_token_mods(state: &GameState) -> Vec<C8bCopyModsV1> {
    // Any other token was not made as a copy, or it has a receipt.
    if !UNRECORDED_TOKEN_COPIERS
        .iter()
        .any(|name| any_object_is(state, name))
    {
        return vec![C8bCopyModsV1 {
            added_haste: crate::standard_cards_v1::has_had_reflection_token(state),
            ..Default::default()
        }];
    }
    exceptions_in_game(state)
}

/// Every set of exceptions that the cards which are or were in the game can give
/// a permanent.
fn exceptions_in_game(state: &GameState) -> Vec<C8bCopyModsV1> {
    use crate::eternal_cube_c8b_v1 as c8b;
    let haste = crate::standard_cards_v1::has_had_reflection_token(state);
    let mut all = vec![C8bCopyModsV1 {
        added_haste: haste,
        ..Default::default()
    }];
    if any_object_is(state, crate::eternal_cube_c8c_v1::ABSORBING_MAN) {
        all.push(absorbing_mods(false));
    }
    if any_object_is(state, c8b::SUPERIOR_SPIDER_MAN) {
        all.push(spider_man_mods());
    }
    if any_object_is(state, c8b::PHANTASMAL_IMAGE) {
        for mut mods in all.clone() {
            add_illusion(&mut mods);
            all.push(mods);
        }
    }
    if ["Phyrexian Metamorph", c8b::SAHEELI, c8b::VAULTBORN_TYRANT]
        .iter()
        .any(|name| any_object_is(state, name))
    {
        for mut mods in all.clone() {
            mods.added_artifact = true;
            all.push(mods);
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    let mut all = with_creature_grants(state, all);
    for mods in &mut all {
        mods.added_haste = haste;
    }
    all
}

/// The sets in `all`, and each of them with what the copy of a Mockingbird that
/// is or was in the game adds.
#[cfg(feature = "popular-202612-fixtures")]
fn with_creature_grants(state: &GameState, mut all: Vec<C8bCopyModsV1>) -> Vec<C8bCopyModsV1> {
    for grant in creature_grants_in_game(state) {
        for mut mods in all.clone() {
            grant.apply(&mut mods);
            all.push(mods);
        }
    }
    all
}

/// What Phantasmal Image's copy adds.
fn add_illusion(mods: &mut C8bCopyModsV1) {
    mods.merge_subtypes(&[Subtype::Illusion]);
    mods.illusion_sacrifice = true;
}

/// The saved `mods` of a copy, if it can have copied a permanent with one of the
/// `donor` sets and its own effect made the change `add`.
fn copied_mods(
    mods: &C8bCopyModsV1,
    donor: Vec<C8bCopyModsV1>,
    add: impl Fn(&mut C8bCopyModsV1),
) -> Option<Vec<C8bCopyModsV1>> {
    donor
        .into_iter()
        .any(|mut expected| {
            add(&mut expected);
            mods_match(mods, &expected)
        })
        .then(|| vec![mods.clone()])
}

/// Computes the authenticated `C8bCopyModsV1` for `link` as of `before` from
/// committed copy/token receipts and donor lineage. It is one set, except for a
/// token whose creation left no receipt: that one has every set it can have
/// (`unrecorded_token_mods`). `None` if a receipt doesn't fit.
fn authenticated_mods_for_link(
    state: &GameState,
    link: ObjectLinkV4,
    before: usize,
    depth: u8,
) -> Option<Vec<C8bCopyModsV1>> {
    if depth > 8 {
        return None;
    }
    let live = state.objects.try_get(link.object)?;

    if let Some((_, applied)) = saheeli_applied_at_entry(state, link, before, depth + 1) {
        return Some(vec![applied.mods.clone()]);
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
        if has_player_upkeep_between(state, *until_turn_of, at + 1, before) {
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
        let mut mods = absorbing_mods(*added_artifact);
        mods.added_haste = copied_additions(state, *donor, *card_def, at, depth + 1)
            .is_some_and(|copied| copied.iter().any(|mods| mods.added_haste));
        return Some(vec![mods]);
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
        // Each battlefield incarnation enters at most once, so `EntryCopyApplied`
        // must be unique per `host` link across all history.
        let duplicate_entry_copy =
            state
                .engine
                .event_history
                .iter()
                .enumerate()
                .any(|(i, other)| {
                    i != at
                        && matches!(
                            other,
                            event::CommittedEvent::CopyEntryProvenanceV1 { journal }
                                if matches!(
                                    journal.as_ref(),
                                    ProvenanceV1::EntryCopyApplied { host: h, .. } if *h == *host
                                )
                        )
                });
        let copied_def = crate::card_def::CARD_DEFS.get(usize::from(values.card_def))?;
        let host_still_same = live.zone == crate::state::Zone::Battlefield
            && live.zone_change_count == host.zone_change_count;
        if duplicate_entry_copy
            || host.object == donor.object
            || zone_and_zcc_at(state, host.object, at)
                != Some((crate::state::Zone::Battlefield, host.zone_change_count))
            || !crate::standard_cards_v1::had_card_def(
                state,
                host.object,
                host.zone_change_count,
                values.card_def,
            )
            || !copy_mods_structurally_valid(copied_def, values.face_index, &values.mods)
            || (host_still_same
                && !read_state(state)
                    .is_some_and(|c8b| c8b.permanent_copies.iter().any(|s| s.host == *host)))
        {
            return None;
        }
        #[cfg(feature = "popular-202612-fixtures")]
        if let Some(rule) = entry_rule_for_link(state, link) {
            if zone_and_zcc_before(state, donor.object, at)
                != Some((Zone::Battlefield, donor.zone_change_count))
                || !donor_def_and_face_match(
                    state,
                    *donor,
                    at,
                    values.card_def,
                    values.face_index,
                    depth + 1,
                )
            {
                return None;
            }
            let possible = copied_additions(state, *donor, values.card_def, at, depth + 1)?;
            return copied_mods(&values.mods, possible, |mods| rule.grant().apply(mods));
        }
        if link_had_name(state, link, crate::eternal_cube_c8b_v1::PHANTASMAL_IMAGE) {
            if zone_and_zcc_at(state, donor.object, at)
                != Some((crate::state::Zone::Battlefield, donor.zone_change_count))
                || !donor_def_and_face_match(
                    state,
                    *donor,
                    at,
                    values.card_def,
                    values.face_index,
                    depth + 1,
                )
            {
                return None;
            }
            let possible = copied_additions(state, *donor, values.card_def, at, depth + 1)?;
            return copied_mods(&values.mods, possible, add_illusion);
        }
        if link_had_name(state, link, crate::eternal_cube_c8b_v1::SUPERIOR_SPIDER_MAN) {
            if values.face_index != 0
                || zone_and_zcc_at(state, donor.object, at)
                    != Some((crate::state::Zone::Graveyard, donor.zone_change_count))
                || state
                    .objects
                    .try_get(donor.object)
                    .is_none_or(|d| d.card_def != values.card_def)
                || !crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def(copied_def)
            {
                return None;
            }
            let expected = spider_man_mods();
            return (values.mods == expected).then(|| vec![expected]);
        }
        return None;
    }

    // Token copy created by Vaultborn Tyrant or Springheart Nantuko.
    if live.v4.is_token {
        for (at, ev) in history.iter().enumerate().rev() {
            let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev else {
                continue;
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
                continue;
            };
            if *token != link {
                continue;
            }
            // Each token and each `CreateToken` event can be claimed by at most
            // one `TokenCopyCreated` receipt across all history.
            let duplicate_token_receipt =
                state
                    .engine
                    .event_history
                    .iter()
                    .enumerate()
                    .any(|(i, other)| {
                        i != at
                            && matches!(
                                other,
                                event::CommittedEvent::CopyEntryProvenanceV1 { journal }
                                    if matches!(
                                        journal.as_ref(),
                                        ProvenanceV1::TokenCopyCreated {
                                            token: other_tok,
                                            create_at: other_create,
                                            ..
                                        } if other_tok.object == token.object
                                            || *other_create == *create_at
                                    )
                            )
                    });
            // `stack_item` must be in bounds, not on the live stack, not
            // countered, and must not collide with any non-sibling history item
            // (siblings from the same doubled resolution share producer+donor).
            let stack_item_collision =
                state
                    .engine
                    .event_history
                    .iter()
                    .enumerate()
                    .any(|(i, other)| {
                        if i == at || !event_uses_stack_item(other, *stack_item, false) {
                            return false;
                        }
                        !matches!(
                            other,
                            event::CommittedEvent::CopyEntryProvenanceV1 { journal }
                                if matches!(
                                    journal.as_ref(),
                                    ProvenanceV1::TokenCopyCreated {
                                        producer: other_prod,
                                        donor: other_donor,
                                        stack_item: other_item,
                                        ..
                                    } if *other_item == *stack_item
                                        && *other_prod == *producer
                                        && *other_donor == *donor
                                )
                        )
                    });
            let bad_cast_order = state.engine.event_history[at + 1..].iter().any(|ev| {
                matches!(
                    ev,
                    event::CommittedEvent::PublishedCastIdentityV1 { receipt }
                        if *stack_item >= receipt.stack_item_id
                )
            });
            let broken_create_window = (*create_at + 1..at).any(|idx| {
                matches!(
                    history.get(idx),
                    Some(
                        event::CommittedEvent::PublishedCastIdentityV1 { .. }
                            | event::CommittedEvent::SpellCast { .. }
                            | event::CommittedEvent::UpkeepBegan { .. }
                            | event::CommittedEvent::BeginningEndStep { .. }
                    )
                )
            });
            let copied_def = crate::card_def::CARD_DEFS.get(usize::from(values.card_def))?;
            if duplicate_token_receipt
                || !stack_item_in_bounds(state, *stack_item)
                || stack_item_collision
                || bad_cast_order
                || broken_create_window
                || token.zone_change_count != 0
                || *create_at >= at
                || !copy_mods_structurally_valid(copied_def, values.face_index, &values.mods)
                || !matches!(
                    history.get(*create_at),
                    Some(event::CommittedEvent::CreateToken {
                        object,
                        token_def,
                        controller,
                        ..
                    }) if *object == token.object
                        && *token_def == values.card_def
                        && *controller == producer.controller
                )
            {
                return None;
            }
            if card_id_by_name(crate::eternal_cube_c8b_v1::VAULTBORN_TYRANT)
                == Some(producer.card_def)
            {
                if *donor
                    != (ObjectLinkV4 {
                        object: producer.source,
                        zone_change_count: producer.zone_change_count,
                    })
                    || !link_had_name(state, *donor, crate::eternal_cube_c8b_v1::VAULTBORN_TYRANT)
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
                if !donor_def_and_face_match(
                    state,
                    *donor,
                    died_at,
                    values.card_def,
                    values.face_index,
                    depth + 1,
                ) {
                    return None;
                }
                let possible =
                    copied_additions(state, *donor, values.card_def, died_at, depth + 1)?;
                return copied_mods(&values.mods, possible, |mods| mods.added_artifact = true);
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
                let springheart_id =
                    card_id_by_name(crate::eternal_cube_c8b_v1::SPRINGHEART_NANTUKO);
                let insect_id = card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN);
                let is_controller_landfall = |ev: &event::CommittedEvent| -> bool {
                    match ev {
                        event::CommittedEvent::ZoneChange {
                            object: land,
                            to: crate::state::Zone::Battlefield,
                            controller_before,
                            ..
                        } => state.objects.try_get(*land).is_some_and(|land_live| {
                            let is_land = crate::card_def::CARD_DEFS
                                .get(usize::from(land_live.card_def))
                                .is_some_and(|d| {
                                    d.has_type(crate::card_def::CardType::Land)
                                        || d.transform_face.as_ref().is_some_and(|back| {
                                            back.types.contains(&crate::card_def::CardType::Land)
                                        })
                                });
                            is_land
                                && (*controller_before == producer.controller
                                    || land_live.controller == producer.controller)
                        }),
                        event::CommittedEvent::CreateToken {
                            token_def,
                            controller,
                            ..
                        } => {
                            *controller == producer.controller
                                && crate::card_def::CARD_DEFS
                                    .get(usize::from(*token_def))
                                    .is_some_and(|d| d.has_type(crate::card_def::CardType::Land))
                        }
                        _ => false,
                    }
                };
                let count_springheart_triggers = |end: usize| -> (bool, usize) {
                    let mut producer_saw_landfall = false;
                    let mut triggers: usize = 0;
                    for (lf_idx, ev) in state.engine.event_history[..end].iter().enumerate() {
                        if !is_controller_landfall(ev) {
                            continue;
                        }
                        if zone_and_zcc_at(state, producer.source, lf_idx)
                            == Some((crate::state::Zone::Battlefield, producer.zone_change_count))
                        {
                            producer_saw_landfall = true;
                        }
                        let active_springhearts = state
                            .objects
                            .iter()
                            .filter(|&(obj_id, obj_live)| {
                                (obj_live.controller == producer.controller
                                    || obj_live.owner == producer.controller)
                                    && object_was_named_on_battlefield_at(
                                        state,
                                        obj_id,
                                        crate::eternal_cube_c8b_v1::SPRINGHEART_NANTUKO,
                                        lf_idx,
                                    )
                            })
                            .count();
                        triggers = triggers.saturating_add(active_springhearts);
                    }
                    (producer_saw_landfall, triggers)
                };
                let count_springheart_outcomes =
                    |copy_end: usize, insect_end: usize, countered_end: usize| -> usize {
                        let mut copy_items = std::collections::BTreeSet::new();
                        for ev in &state.engine.event_history[..copy_end] {
                            if let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev {
                                if let ProvenanceV1::TokenCopyCreated {
                                    producer: p,
                                    stack_item: item,
                                    ..
                                } = journal.as_ref()
                                {
                                    if Some(p.card_def) == springheart_id
                                        && p.controller == producer.controller
                                    {
                                        copy_items.insert(*item);
                                    }
                                }
                            }
                        }
                        let mut countered_items = std::collections::BTreeSet::new();
                        for ev in &state.engine.event_history[..countered_end] {
                            if let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = ev {
                                if let ProvenanceV1::AbilityCountered {
                                    stack_item: item,
                                    kind:
                                        CounteredAbilityKindV1::SpringheartLandfall { producer: p },
                                } = journal.as_ref()
                                {
                                    if Some(p.card_def) == springheart_id
                                        && p.controller == producer.controller
                                    {
                                        countered_items.insert(*item);
                                    }
                                }
                            }
                        }
                        let mut insect_triggers: usize = 0;
                        let mut prev_was_insect = false;
                        for ev in &state.engine.event_history[..insect_end] {
                            let is_insect = matches!(
                                ev,
                                event::CommittedEvent::CreateToken {
                                    token_def,
                                    controller,
                                    ..
                                } if Some(*token_def) == insect_id
                                    && *controller == producer.controller
                            );
                            if is_insect && !prev_was_insect {
                                insect_triggers = insect_triggers.saturating_add(1);
                            }
                            prev_was_insect = is_insect;
                        }
                        copy_items
                            .len()
                            .saturating_add(insect_triggers)
                            .saturating_add(countered_items.len())
                    };
                let (producer_saw_landfall, prefix_triggers) =
                    count_springheart_triggers(*create_at);
                let prefix_outcomes = count_springheart_outcomes(at + 1, *create_at, *create_at);
                let full_len = state.engine.event_history.len();
                let (_, total_triggers) = count_springheart_triggers(full_len);
                let total_outcomes = count_springheart_outcomes(full_len, full_len, full_len);
                if !producer_saw_landfall
                    || prefix_triggers < prefix_outcomes
                    || total_triggers < total_outcomes
                {
                    return None;
                }
                // Require Springheart Nantuko to be attached to `donor` (either live
                // on the same incarnation, or via a committed Bestow cast targeting
                // exact `donor` before `*create_at`).
                let producer_live = state.objects.try_get(producer.source)?;
                let donor_live = state.objects.try_get(donor.object)?;
                let producer_same = producer_live.zone == crate::state::Zone::Battlefield
                    && producer_live.zone_change_count == producer.zone_change_count;
                let donor_same = donor_live.zone == crate::state::Zone::Battlefield
                    && donor_live.zone_change_count == donor.zone_change_count;
                let live_attached = producer_same && producer_live.v4.attached_to == Some(*donor);
                if producer_same
                    && donor_same
                    && crate::engine::object_has_type(
                        state,
                        donor.object,
                        crate::card_def::CardType::Creature,
                    )
                    && !live_attached
                {
                    return None;
                }
                // A cast logs its target just before its receipt, and a new target
                // later. So the last one of its stack item counts.
                let bestow_cast_attached = history[..*create_at].iter().any(|ev| {
                    let event::CommittedEvent::PublishedCastIdentityV1 { receipt } = ev else {
                        return false;
                    };
                    if receipt.spell != producer.source
                        || receipt.stack_zone_change_count.checked_add(1)
                            != Some(producer.zone_change_count)
                    {
                        return false;
                    }
                    let last_target = history[..*create_at].iter().rev().find_map(|ev| match ev {
                        event::CommittedEvent::Targeted {
                            target,
                            target_zone_change_count,
                            targeting_stack_item,
                            ..
                        } if *targeting_stack_item == receipt.stack_item_id => {
                            Some((*target, *target_zone_change_count))
                        }
                        _ => None,
                    });
                    last_target == Some((donor.object, donor.zone_change_count))
                });
                if !live_attached && !bestow_cast_attached {
                    return None;
                }
                let possible =
                    copied_additions(state, *donor, values.card_def, *create_at, depth + 1)?;
                return copied_mods(&values.mods, possible, |_| {});
            }
            return None;
        }
        // Another token copy has no receipt of what it copied.
        return Some(unrecorded_token_mods(state));
    }

    // Noncast Phyrexian Metamorph donor: exact inherited values + added_artifact.
    if let Some(prior) = noncast_entry_link(state, link, before) {
        let mut expected = prior
            .values
            .as_ref()
            .map(|v| v.mods.clone())
            .unwrap_or_default();
        expected.added_artifact = true;
        return Some(vec![expected]);
    }

    // Phyrexian Metamorph that was cast, or that Metamorphosis Fanatic returned.
    if link_had_name(state, link, "Phyrexian Metamorph") {
        let stays = crate::state::battlefield_incarnation_holds(state, link);
        if stays && !crate::eternal_vintage_v1::active_copy(state, link.object) {
            return Some(vec![C8bCopyModsV1::default()]);
        }
        // It has no receipt of what it copied, so it can have every set. In an
        // older save it has none, which is one of them.
        let mut all = exceptions_in_game(state);
        for mods in &mut all {
            mods.added_artifact = true;
        }
        if !stays && can_have_copied_nothing(state, link) {
            all.push(C8bCopyModsV1::default());
        }
        return Some(all);
    }

    #[cfg(feature = "popular-202612-fixtures")]
    if entry_rule_for_link(state, link).is_some() && !can_have_copied_nothing(state, link) {
        return None;
    }
    // Phantasmal Image / Superior Spider-Man that recorded a copy definition
    // must have an `EntryCopyApplied` receipt, unless it copied nothing as it
    // entered and another effect made it a copy. Then its own mods are empty.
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
            ) && !can_have_copied_nothing(state, link)
            {
                return None;
            }
        }
    }

    Some(vec![C8bCopyModsV1::default()])
}

/// Whether a copy with the saved `mods` can have copied a permanent with
/// `expected`. A save from before copies had haste lacks it.
fn mods_match(mods: &C8bCopyModsV1, expected: &C8bCopyModsV1) -> bool {
    mods == expected
        || (!mods.added_haste
            && *expected
                == C8bCopyModsV1 {
                    added_haste: true,
                    ..mods.clone()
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
    donor_same_incarnation: bool,
    can_have_expired_eot: bool,
    entry: usize,
) -> bool {
    let Some(anim) = def.animation else {
        return false;
    };
    let host_link = ObjectLinkV4 {
        object: donor.source,
        zone_change_count: donor.zone_change_count,
    };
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
                || !stack_item_in_bounds(state, *stack_item)
                || stack_item_collides_in_history(state, *stack_item, at, false)
                || !animation_timestamp_valid_and_unique(state, at, host_link, *animation_timestamp)
            {
                return false;
            }
            // Enforce sound stack-item allocation ordering without rejecting
            // legal instant-speed LIFO stacking:
            // 1. A LandAnimated that already resolved at `at` was allocated
            //    before any spell cast at `cast_idx > at`.
            // 2. If a spell cast at `cast_idx < at` is still on the stack at
            //    `at` (leaves at `leave_idx > at`), LIFO requires `stack_item`
            //    to sit above it (`*stack_item > receipt.stack_item_id`).
            // 3. If that spell resolves across `entry` (`at < entry < leave_idx`),
            //    any later `LandAnimated` at `later_at > leave_idx` could not
            //    have been allocated between the spell cast and `stack_item`
            //    (`receipt.stack_item_id < later_item < *stack_item` is
            //    impossible under LIFO).
            // 4. Any later `LandAnimated` separated by an upkeep or end-step
            //    boundary was allocated after an empty stack (`*stack_item < later_item`).
            let full_history = &state.engine.event_history;
            for (cast_idx, hist_ev) in full_history.iter().enumerate() {
                let event::CommittedEvent::PublishedCastIdentityV1 { receipt } = hist_ev else {
                    continue;
                };
                if cast_idx > at {
                    if *stack_item >= receipt.stack_item_id {
                        return false;
                    }
                } else if cast_idx < at {
                    let leave_idx = full_history[cast_idx + 1..]
                        .iter()
                        .position(|later| {
                            matches!(
                                later,
                                event::CommittedEvent::ZoneChange {
                                    object,
                                    from: crate::state::Zone::Stack,
                                    ..
                                } if *object == receipt.spell
                            )
                        })
                        .map_or(full_history.len(), |off| cast_idx + 1 + off);
                    if at < leave_idx {
                        if *stack_item <= receipt.stack_item_id {
                            return false;
                        }
                        if entry < leave_idx {
                            let lifo_inversion =
                                full_history[leave_idx + 1..].iter().any(|later| {
                                    matches!(
                                        later,
                                        event::CommittedEvent::CopyEntryProvenanceV1 { journal }
                                            if matches!(
                                                journal.as_ref(),
                                                ProvenanceV1::LandAnimated {
                                                    stack_item: later_item,
                                                    ..
                                                } if *later_item > receipt.stack_item_id
                                                    && *later_item < *stack_item
                                            )
                                    )
                                });
                            if lifo_inversion {
                                return false;
                            }
                        }
                    }
                }
            }
            for (offset, later_ev) in full_history[at + 1..].iter().enumerate() {
                let later_at = at + 1 + offset;
                let event::CommittedEvent::CopyEntryProvenanceV1 { journal } = later_ev else {
                    continue;
                };
                let ProvenanceV1::LandAnimated {
                    stack_item: later_item,
                    ..
                } = journal.as_ref()
                else {
                    continue;
                };
                let stack_emptied_between = full_history[at + 1..later_at].iter().any(|mid| {
                    matches!(
                        mid,
                        event::CommittedEvent::UpkeepBegan { .. }
                            | event::CommittedEvent::BeginningEndStep { .. }
                    )
                });
                if stack_emptied_between && *stack_item >= *later_item {
                    return false;
                }
            }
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
                if has_upkeep_between(state, at + 1, entry) {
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
                && state.objects.try_get(host.object).is_some_and(|live| {
                    live.card_def == *card_def
                        || crate::standard_cards_v1::had_card_def(
                            state,
                            host.object,
                            host.zone_change_count,
                            *card_def,
                        )
                })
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
    let can_have_expired_eot = !donor_same_incarnation || has_cleanup_boundary_after(state, entry);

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
                    let is_aura = live.card_def == aura_id
                        || crate::standard_cards_v1::had_card_def(state, id, zcc_at, aura_id);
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

    if def.animation.is_some()
        && donor_land_animated_at_entry(
            state,
            donor,
            def,
            donor_same_incarnation,
            can_have_expired_eot,
            entry,
        )
    {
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
    let donor_saheeli_live = donor_same_incarnation
        && crate::eternal_cube_c8b_v1::has_saheeli_copy(state, copy.copied.source);
    // Whatever else is or was on a face-down donor, a copy of it shows none of it.
    let face_down_at_entry = copied_face_down(state, donor_link, copy.copied.card_def, entry);
    let saheeli_at_entry = if face_down_at_entry {
        None
    } else {
        saheeli_applied_at_entry(state, donor_link, entry, 0)
    };
    let saheeli_covered = saheeli_at_entry.is_some();

    if let Some((saheeli_at, applied)) = saheeli_at_entry {
        // A newer copy without a receipt can cover hers. It adds nothing.
        let newer_copy_possible =
            mods == &default_mods && !prototyped && unrecorded_copy_possible(state, donor_link);
        let hers = copy.copied.card_def == applied.card_def;
        let shown = (hers
            && mods == &applied.mods
            && prototyped == applied.prototyped
            && face_after_transforms_between(
                state,
                copy.copied.source,
                applied.face_index,
                saheeli_at + 1,
                entry,
            ) == Some(face_index))
            || (newer_copy_possible
                && (hers
                    || crate::standard_cards_v1::had_card_def(
                        state,
                        donor_link.object,
                        donor_link.zone_change_count,
                        copy.copied.card_def,
                    )));
        if !shown
            || sacrifices != applied.copied_end_step_sacrifices_v1
            || (nightmare != applied.copied_nightmare_v1 && (nightmare || !newer_copy_possible))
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
            0,
        ) {
            return false;
        }
        let possible = copied_additions(state, donor_link, copy.copied.card_def, entry, 0);
        if copied_mods(mods, possible.unwrap_or_default(), |_| {}).is_none() {
            return false;
        }
        // A newer copy of a card of the same name may have hidden the additions
        // from the Metamorph, and may have ended since.
        let maybe_covered = mods == &default_mods && unrecorded_copy_possible(state, donor_link);

        if donor_same_incarnation
            && !face_down_at_entry
            && !crate::standard_cards_v1::active_aegis_copy(state, copy.copied.source)
            && !crate::eternal_legacy_e7a_v1::active_copy(state, copy.copied.source)
        {
            if donor_live.v4.face_down_v1.is_some() {
                return false;
            }
            if donor_saheeli_live {
                // Donor was NOT covered by Saheeli at `entry`, so a live
                // `saheeli_copies` record must belong to a post-entry Saheeli
                // resolution. Compare unconditionally against its saved
                // pre-Saheeli definition, modifications, and face unless an
                // Absorbing Man copy covered the donor.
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
                    saved_mods.added_haste |=
                        crate::standard_cards_v1::is_reflection_token(state, donor_link);
                    // `donor_def_and_face_match` has compared the card and its
                    // face.
                    if !mods_match(mods, &saved_mods) && !maybe_covered {
                        return false;
                    }
                }
            } else if donor_live.card_def == copy.copied.card_def {
                let Some(live_vals) =
                    capture_battlefield_copiable_values(state, copy.copied.source)
                else {
                    return false;
                };
                let donor_was_absorbing =
                    link_had_name(state, donor_link, crate::eternal_cube_c8c_v1::ABSORBING_MAN);
                let absorbs_anew = absorbing_copy_changed_since(state, donor_link, entry);
                // A copy effect may have hidden a prototyped permanent's
                // values from the Metamorph, or may hide them only now. One
                // without a receipt never has such values itself.
                if prototyped != live_vals.prototyped
                    && !absorbs_anew
                    && (prototyped || !maybe_covered)
                    && !crate::eternal_pauper_pf2c_v1::has_prototype_mark(state, copy.copied.source)
                {
                    return false;
                }
                // If the Metamorph can have copied something else than what shows
                // now, only `copied_additions` says what that can have been.
                let compares = !absorbs_anew && !maybe_covered;
                if compares && donor_was_absorbing {
                    #[cfg(feature = "popular-202612-fixtures")]
                    if mods.creature_grant_v1 != live_vals.mods.creature_grant_v1 {
                        return false;
                    }
                    if mods.override_name != live_vals.mods.override_name
                        || mods.base_pt != live_vals.mods.base_pt
                        || mods.added_subtypes != live_vals.mods.added_subtypes
                        || mods.illusion_sacrifice != live_vals.mods.illusion_sacrifice
                        || mods.added_creature != live_vals.mods.added_creature
                        || mods.added_legendary != live_vals.mods.added_legendary
                        || mods.added_vigilance != live_vals.mods.added_vigilance
                    {
                        return false;
                    }
                } else if compares && !mods_match(mods, &live_vals.mods) {
                    return false;
                }
                if !crate::eternal_cube_c8c_v1::is_absorbing_copy(state, copy.copied.source)
                    && !ended_copy_possible(state, donor_link)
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
    if live.zone_change_count != entrant.zone_change_count
        || live.zone != crate::state::Zone::Battlefield
        || crate::eternal_cube_c8b_v1::has_saheeli_copy(state, entrant.source)
        || crate::standard_cards_v1::active_aegis_copy(state, entrant.source)
        || crate::eternal_cube_c8c_v1::is_absorbing_copy(state, entrant.source)
        || crate::eternal_legacy_e7a_v1::active_copy(state, entrant.source)
    {
        return true;
    }
    let host = ObjectLinkV4 {
        object: entrant.source,
        zone_change_count: entrant.zone_change_count,
    };
    let values = copy.values.as_ref();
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
        Some(EntryAnswer::NeedleName(name)) => state.eternal_v1.as_ref().is_some_and(|et| {
            let name = crate::eternal_lurrus_v1::ChosenCardNameV1::Front(name);
            et.lurrus.needle_names.contains(&(host, name))
        }),
        Some(EntryAnswer::RevokerName(name)) => state.eternal_v1.as_ref().is_some_and(|et| {
            let name = crate::eternal_lurrus_v1::ChosenCardNameV1::Front(name);
            et.e7b.revoker_names.contains(&(host, name))
        }),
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
        && crate::eternal_pauper_pf2c_v1::is_prototyped_permanent(state, entrant.source)
            == values.is_some_and(|values| values.prototyped)
}

#[cfg(all(test, feature = "eternal-fixtures"))]
mod tests {
    use super::*;
    use crate::engine::{advance_until_decision, Action, Decision};
    use crate::state::{Step, Target, Zone};

    mod face_down;

    fn offered_copy_state(player: PlayerId, donor_name: &str) -> (GameState, ObjectId, ObjectId) {
        offered_copy_state_of(player, donor_name, |_, _| {})
    }

    fn offered_copy_state_of(
        player: PlayerId,
        donor_name: &str,
        prepare: impl FnOnce(&mut GameState, ObjectId),
    ) -> (GameState, ObjectId, ObjectId) {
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
        prepare(&mut state, donor);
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

    /// Cavern of Souls offers the creature types of the player's main deck,
    /// also while the only creature card in it is a copy of Mind Stone.
    #[test]
    fn cavern_menu_matches_the_main_deck_while_its_metamorph_is_a_copy() {
        use crate::card_def::Subtype;
        use crate::eternal_cards_v1::e3::{cavern_type_options, cavern_types_for_cards};

        let deck = ["Island", "Reanimate", "Phyrexian Metamorph", "Mind Stone"]
            .map(|name| card_id_by_name(name).unwrap());
        let menu = cavern_types_for_cards(deck.into_iter());
        assert_eq!(menu.len(), 2);
        assert!(menu.contains(&Subtype::Phyrexian) && menu.contains(&Subtype::Shapeshifter));
        for player in [PlayerId::P0, PlayerId::P1] {
            let state = completed_copy_state(player, "Mind Stone");
            let loaded: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            for state in [state, loaded] {
                assert_eq!(cavern_type_options(&state, player), menu);
            }
        }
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
