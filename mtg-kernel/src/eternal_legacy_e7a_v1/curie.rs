//! Curie's original combat trigger and base-power last known information.

use super::{e7a, own_definition, queue_trigger, read_state, E7aOpV1, CURIE};
use crate::card_def::CARD_DEFS;
use crate::effect::{EffectOp, ExecCtx};
use crate::eternal_cards_v1::owned_draws_v1::{record, JournalV1};
use crate::eternal_cards_v1::EternalOpV1;
use crate::event::{CommittedEvent, ProposedEvent};
use crate::event_history_v1::EventKindV1;
use crate::ids::{ObjectId, PlayerId};
use crate::standard_cards_v1::StandardOpV1;
use crate::state::{AbilitySourceContractV4, GameState, ObjectLinkV4, Zone};
#[allow(unused_imports)] // Some deferring sites are feature-gated.
use crate::step_bound_v1::DeferCrossingV1 as _;

fn base_power(state: &GameState, object: ObjectId) -> u32 {
    crate::engine::effective_base_power(state, object)
        .unwrap_or(0)
        .max(0) as u32
}

/// Whether `object` has Curie's combat trigger: it shows Curie, or its newest
/// copy comes from her ability, which keeps the trigger. A newer copy hides
/// it.
fn curie(state: &GameState, object: ObjectId) -> bool {
    if !cfg!(feature = "eternal-fixtures") {
        return false;
    }
    let named = |id: u16| {
        CARD_DEFS
            .get(usize::from(id))
            .is_some_and(|definition| definition.name == CURIE)
    };
    match crate::copy_order_v1::curie_copy_is_newest(state, object) {
        Some(newest) => {
            newest
                || state
                    .objects
                    .try_get(object)
                    .is_some_and(|live| named(live.card_def))
        }
        // An older save goes by the card its copy record names, as before.
        None => own_definition(state, object).is_some_and(named),
    }
}

pub(crate) fn record_combat(state: &mut GameState, combat_at: usize) {
    if crate::step_bound_v1::crossed_v1(state).is_err() {
        return;
    }
    let Some(CommittedEvent::CombatDamageToPlayer {
        source,
        source_zone_change_count,
        amount,
        ..
    }) = state.engine.event_history.get(combat_at)
    else {
        return;
    };
    let Some(live) = state.objects.try_get(*source) else {
        return;
    };
    if *amount <= 0
        || live.zone != Zone::Battlefield
        || live.zone_change_count != *source_zone_change_count
        || !curie(state, *source)
        || !crate::continuous_characteristics_v1::printed_abilities_active(state, *source)
    {
        return;
    }
    let source = AbilitySourceContractV4::capture(state, *source);
    let journal = JournalV1::CurieCombat { combat_at, source };
    let event = CommittedEvent::EternalOwnedDrawV1 {
        journal: Box::new(journal),
    };
    state.engine.event_log.push(event.clone());
    state.engine.event_history.push(event).defer_crossing_v1();
}

pub(super) fn collect(state: &mut GameState, events: &[CommittedEvent]) {
    for event in events {
        let CommittedEvent::EternalOwnedDrawV1 { journal } = event else {
            continue;
        };
        if let JournalV1::CurieCombat { combat_at, source } = **journal {
            if combat_source(state, combat_at) == Some(source) {
                queue_trigger(
                    state,
                    source,
                    source.controller,
                    E7aOpV1::CurieDrawBoundV1 { combat_at },
                );
            }
        }
    }
}

pub(crate) fn combat_source(
    state: &GameState,
    combat_at: usize,
) -> Option<AbilitySourceContractV4> {
    let history = &state.engine.event_history;
    let CommittedEvent::EternalOwnedDrawV1 { journal } = history.get(combat_at.checked_add(1)?)?
    else {
        return None;
    };
    let JournalV1::CurieCombat {
        combat_at: original,
        source,
    } = **journal
    else {
        return None;
    };
    (original == combat_at
        && source.zone == Zone::Battlefield
        && matches!(history.get(combat_at), Some(CommittedEvent::CombatDamageToPlayer {
            source: object, source_zone_change_count, amount, ..
        }) if *object == source.source
            && *source_zone_change_count == source.zone_change_count && *amount > 0))
    .then_some(source)
}

#[derive(Clone, Copy)]
pub(crate) struct DepartureV1 {
    pub(crate) source: AbilitySourceContractV4,
    pub(crate) power: u32,
}

/// Whether the draw from the combat damage at `combat_at` is over. An ordinary
/// draw leaves no count of its own, so it is over once `controller` has drawn
/// since and nothing holds the trigger any more. Before that, a trigger just
/// taken from the events can be in no queue yet.
fn finished(state: &GameState, combat_at: usize, controller: PlayerId) -> bool {
    if counted(state, combat_at) {
        return true;
    }
    let drawn = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::Draw])
        .any(|(at, event)| {
            at > combat_at
                && matches!(event, CommittedEvent::Draw { player, .. } if *player == controller)
        });
    if !drawn {
        return false;
    }
    let op = E7aOpV1::CurieDrawBoundV1 { combat_at };
    let draw = e7a(op.clone());
    let uncollected = state.engine.event_log.iter().any(|event| {
        matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(**journal, JournalV1::CurieCombat { combat_at: waiting, .. }
                if waiting == combat_at))
    });
    let queued = read_state(state)
        .is_some_and(|own| own.queued_triggers.iter().any(|trigger| trigger.op == op));
    !uncollected
        && !queued
        && !state
            .stack
            .iter()
            .any(|item| item.inline_effect.as_ref() == Some(&draw))
        && !crate::engine::queued_triggers_v1(state).any(|trigger| trigger.effect == draw)
}

/// Whether the draw from the combat damage at `combat_at` has a count of its
/// cards, which only a draw that a dredge may replace writes.
fn counted(state: &GameState, combat_at: usize) -> bool {
    state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::EternalOwnedDrawV1])
        .any(|(_, event)| {
            matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
                if matches!(**journal, JournalV1::CurieDrawCount { combat_at: counted, .. }
                    if counted == combat_at))
        })
}

/// The base power `object` leaves the battlefield with, for its draw from
/// combat damage. A draw that is not over needs it even if `object` is no
/// longer Curie, because a copy effect ended or a newer one covers her.
pub(crate) fn departure(state: &GameState, object: ObjectId) -> Option<DepartureV1> {
    let live = state.objects.try_get(object)?;
    if live.zone != Zone::Battlefield {
        return None;
    }
    let original_combat = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::EternalOwnedDrawV1])
        .any(|(_, event)| {
            matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
                if matches!(**journal, JournalV1::CurieCombat { combat_at, source }
                    if source.source == object && source.zone_change_count == live.zone_change_count
                        && combat_source(state, combat_at) == Some(source)
                        && (curie(state, object)
                            || !finished(state, combat_at, source.controller))))
        });
    original_combat.then(|| DepartureV1 {
        source: AbilitySourceContractV4::capture(state, object),
        power: base_power(state, object),
    })
}

pub(crate) fn capture_batch(state: &GameState, events: &[ProposedEvent]) -> Vec<DepartureV1> {
    events
        .iter()
        .filter_map(|event| match event {
            ProposedEvent::ZoneChange(change) => departure(state, change.object),
            _ => None,
        })
        .collect()
}

pub(crate) fn record_departure(state: &mut GameState, at: usize, departure: DepartureV1) {
    record(
        state,
        JournalV1::CurieDeparture {
            at,
            source: departure.source,
            power: departure.power,
        },
    );
}

/// Whether a combat draw of `source` waits on the stack.
pub(crate) fn draw_waits(state: &GameState, source: ObjectLinkV4) -> bool {
    state.stack.iter().any(|item| {
        matches!(
            item.inline_effect,
            Some(EffectOp::StandardV1(StandardOpV1::EternalV1(
                EternalOpV1::E7aV1(E7aOpV1::CurieDrawBoundV1 { .. })
            )))
        ) && item.v4.ability_source_contract.is_some_and(|own| {
            own.source == source.object && own.zone_change_count == source.zone_change_count
        })
    })
}

/// The base power of `object`, which is about to phase out, if a combat draw
/// of its own waits on the stack. Phasing out is not a zone change (702.26d),
/// so it writes no departure, and the draw uses this value (608.2h).
pub(crate) fn waiting_draw_power(state: &GameState, object: ObjectId) -> Option<u32> {
    let source = ObjectLinkV4 {
        object,
        zone_change_count: state.objects.try_get(object)?.zone_change_count,
    };
    draw_waits(state, source).then(|| base_power(state, object))
}

/// Released Curie triggers were queued directly from combat damage and have
/// no adjacent CurieCombat receipt. The source may since have left play.
pub(crate) fn legacy_combat_at(
    state: &GameState,
    source: AbilitySourceContractV4,
) -> Option<usize> {
    let last_damage = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::CombatDamageToPlayer])
        .filter_map(|(at, event)| {
            let CommittedEvent::CombatDamageToPlayer {
                source: card,
                source_zone_change_count,
                amount,
                ..
            } = event
            else {
                return None;
            };
            (*card == source.source
                && *source_zone_change_count == source.zone_change_count
                && *amount > 0)
                .then_some(at)
        })
        .last()?;
    combat_source(state, last_damage)
        .is_none()
        .then_some(last_damage)
}

pub(crate) fn legacy_draw_count(state: &GameState, ctx: &ExecCtx, fallback: u32) -> u32 {
    super::live_ability_source(ctx, state)
        .and_then(|source| crate::engine::effective_base_power(state, source))
        .map_or(fallback, |power| power.max(0) as u32)
}

pub(crate) fn draw_count(state: &GameState, ctx: &ExecCtx, combat_at: usize) -> Option<u32> {
    let source = combat_source(state, combat_at)?;
    if ctx.ability_source_contract != Some(source)
        || ctx.controller != source.controller
        || ctx.source != source.source
    {
        return None;
    }
    let live = state.objects.try_get(source.source)?;
    if live.owner != source.owner {
        return None;
    }
    if live.zone == Zone::Battlefield && live.zone_change_count == source.zone_change_count {
        return Some(base_power(state, source.source));
    }
    let phased = ObjectLinkV4 {
        object: source.source,
        zone_change_count: source.zone_change_count,
    };
    if let Some(power) = crate::eternal_e5a_v1::phasing::last_known_base_power(state, phased) {
        return Some(power);
    }
    departed_count_before(state, combat_at, source, state.engine.event_history.len())?
}

pub(crate) fn departed_count_before(
    state: &GameState,
    combat_at: usize,
    source: AbilitySourceContractV4,
    end: usize,
) -> Option<Option<u32>> {
    let history = &state.engine.event_history;
    let tail = combat_at.checked_add(2)?;
    let first_departure = history
        .get(tail..end)?
        .iter()
        .enumerate()
        .find_map(|(offset, event)| match event {
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Battlefield,
                to,
                controller_before,
            } if *object == source.source && *to != Zone::Battlefield => {
                Some((tail + offset, *controller_before))
            }
            _ => None,
        });
    let Some((departure_at, controller)) = first_departure else {
        return Some(None);
    };
    let receipt_at = departure_at.checked_add(1)?;
    if receipt_at >= end {
        return None;
    }
    let CommittedEvent::EternalOwnedDrawV1 { journal } = history.get(receipt_at)? else {
        return None;
    };
    match **journal {
        JournalV1::CurieDeparture {
            at,
            source: departed,
            power,
        } if at == departure_at
            && departed.source == source.source
            && departed.owner == source.owner
            && departed.controller == controller
            && departed.zone == Zone::Battlefield
            && departed.zone_change_count == source.zone_change_count =>
        {
            Some(Some(power))
        }
        _ => None,
    }
}
