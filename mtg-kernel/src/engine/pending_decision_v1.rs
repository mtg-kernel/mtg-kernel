//! Sources of staged decisions, read without walking or building an offer.

use super::{DiscardResume, SpellCopyStage, StackItemKind};
use crate::ids::{ObjectId, StackItemId};
use crate::state::{GameState, Step};
use std::hash::{Hash, Hasher};

#[cfg(feature = "eternal-fixtures")]
use crate::{
    card_def::CARD_DEFS,
    eternal_cards_v1::e3,
    eternal_legacy_e5b_v1 as miracle,
    event::CommittedEvent,
    state::{ObjectLinkV4, Zone},
};

/// Derived from the pending records and their bound objects. Keep the
/// snapshot and hash of those records as the only canonical representation.
#[derive(Debug, Clone, Default, Eq)]
pub(super) struct OwnersV1 {
    pub(super) discard: Option<(StackItemId, ObjectId)>,
    pub(super) unbound_discard: Option<ObjectId>,
    pub(super) muldrotha: Option<(u64, ObjectId)>,
    leyline: Option<(crate::leyline_axe_v1::OpeningV1, ObjectId)>,
    #[cfg(feature = "eternal-fixtures")]
    eternal: EternalOwnersV1,
    #[cfg(feature = "eternal-fixtures")]
    powder: Option<ObjectId>,
}

impl PartialEq for OwnersV1 {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Hash for OwnersV1 {
    fn hash<H: Hasher>(&self, _state: &mut H) {}
}

pub(crate) fn record_discard_owner(state: &mut GameState, item: StackItemId, source: ObjectId) {
    state.engine.decision_owners_v1.discard = Some((item, source));
    state.engine.decision_owners_v1.unbound_discard = None;
}

pub(crate) fn record_unbound_discard_owner(state: &mut GameState, source: Option<ObjectId>) {
    state.engine.decision_owners_v1.unbound_discard = source;
}

pub(crate) fn record_leyline_owner(state: &mut GameState, source: Option<ObjectId>) {
    state.engine.decision_owners_v1.leyline = state.leyline_opening_v1.zip(source);
}

#[cfg(feature = "eternal-fixtures")]
pub(crate) fn stage_london_decision_owner_v1(state: &mut GameState) {
    state.engine.decision_owners_v1.powder =
        crate::london_mulligan_v1::powder_source_at_staging_v1(state);
}

fn discard_owner(state: &GameState, resume: &DiscardResume) -> Option<ObjectId> {
    match resume {
        DiscardResume::FinishActivation { source, .. }
        | DiscardResume::FinishSpellResolution { source, .. }
        | DiscardResume::FinishOptionalCost { source, .. }
        | DiscardResume::FinishResumedSpellDiscard { source } => Some(*source),
        DiscardResume::FinishCast {
            source_contract, ..
        } => Some(source_contract.source),
        DiscardResume::FinishAbilityResolution { stack_item_id }
        | DiscardResume::FinishEffectContinuation { stack_item_id, .. } => state
            .engine
            .decision_owners_v1
            .discard
            .filter(|(item, _)| item == stack_item_id)
            .map(|(_, source)| source),
        DiscardResume::None => state.engine.decision_owners_v1.unbound_discard,
        DiscardResume::TimeStopCleanupV1 => None,
    }
}

/// Restore derives the index from the serialized incarnation while the
/// world is being decoded, before it can enter a metered interval.
pub(crate) fn rebuild(state: &mut GameState) {
    state.engine.decision_owners_v1.unbound_discard = None;
    state.engine.decision_owners_v1.discard =
        state
            .engine
            .pending_discard
            .as_ref()
            .and_then(|pending| match &pending.resume {
                DiscardResume::FinishAbilityResolution { stack_item_id } => state
                    .stack
                    .iter()
                    .find(|item| {
                        item.v4.stack_item_id == *stack_item_id && item.kind != StackItemKind::Spell
                    })
                    .map(|item| (*stack_item_id, item.source)),
                DiscardResume::FinishEffectContinuation { stack_item_id, .. } => state
                    .engine
                    .pending_effect
                    .as_ref()
                    .filter(|effect| effect.resolving_item.v4.stack_item_id == *stack_item_id)
                    .map(|effect| (*stack_item_id, effect.resolving_item.source)),
                _ => None,
            });
    state.engine.decision_owners_v1.muldrotha =
        super::muldrotha_v1::restore_decision_source_v1(state);
    let leyline = crate::leyline_axe_v1::source_at_staging_v1(state);
    record_leyline_owner(state, leyline);
    #[cfg(feature = "eternal-fixtures")]
    {
        rebuild_eternal_owners(state);
        stage_london_decision_owner_v1(state);
    }
}

#[cfg(feature = "eternal-fixtures")]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct EternalOwnersV1 {
    entry: Option<ObjectId>,
    miracle: Option<ObjectLinkV4>,
    // One first draw per seat. The index is into the current collection
    // buffer and the link guards against its reuse after a drain.
    miracle_draws: [Option<(usize, ObjectLinkV4)>; 2],
    // Some legacy choices remain latent while entering abilities are
    // suppressed or while there are no copy candidates.
    watch_implicit_entries: bool,
}

#[cfg(feature = "eternal-fixtures")]
fn implicit_entry_host(state: &GameState, object: ObjectId) -> bool {
    state
        .objects
        .try_get(object)
        .and_then(|live| CARD_DEFS.get(usize::from(live.card_def)))
        .is_some_and(|card| {
            matches!(
                card.name,
                "Pithing Needle"
                    | "Serra's Emissary"
                    | "Phyrexian Revoker"
                    | "Valgavoth's Lair"
                    | "Echoing Deeps"
                    | "Painter's Servant"
                    | "Shared Triumph"
                    | "Engineered Plague"
                    | "Phyrexian Processor"
                    | "Alpine Moon"
                    | "Phantasmal Image"
                    | "Superior Spider-Man"
                    | "Cavern of Souls"
                    | "Secluded Courtyard"
            ) || crate::copy_entry_v1::has_creature_copy_rule(card.name)
        })
}

#[cfg(feature = "eternal-fixtures")]
fn has_latent_entry(state: &GameState) -> bool {
    // Painter and the Lair can still owe a choice after their abilities
    // return. The copy choices only watch the current entry batch.
    state.players.iter().any(|player| {
        player.battlefield.iter().any(|&object| {
            state.objects.try_get(object).is_some_and(|live| {
                live.v4.chosen_color.is_none()
                    && CARD_DEFS
                        .get(usize::from(live.card_def))
                        .is_some_and(|card| {
                            matches!(card.name, "Painter's Servant" | "Valgavoth's Lair")
                        })
            })
        })
    }) || state.engine.event_log.iter().any(|event| {
        let object = match *event {
            CommittedEvent::ZoneChange {
                object,
                to: Zone::Battlefield,
                ..
            }
            | CommittedEvent::CreateToken { object, .. } => object,
            _ => return false,
        };
        state.objects.try_get(object).is_some_and(|live| {
            live.zone == Zone::Battlefield
                && CARD_DEFS
                    .get(usize::from(live.card_def))
                    .is_some_and(|card| {
                        matches!(
                            card.name,
                            "Echoing Deeps" | "Phantasmal Image" | "Superior Spider-Man"
                        ) || crate::copy_entry_v1::has_creature_copy_rule(card.name)
                    })
        })
    })
}

#[cfg(feature = "eternal-fixtures")]
fn rebuild_eternal_owners(state: &mut GameState) {
    // Some replay inputs hydrate the arena separately. Also leave malformed
    // zone rosters for their existing validators instead of projecting a
    // choice from their dangling references during deserialization.
    if !state.players.iter().all(|player| {
        player
            .battlefield
            .iter()
            .chain(&player.graveyard)
            .chain(&player.hand)
            .all(|&id| {
                state.objects.try_get(id).is_some_and(|live| {
                    CARD_DEFS.get(usize::from(live.card_def)).is_some()
                        && live.controller.index() < 2
                })
            })
    }) {
        return;
    }
    let miracle_draws = miracle::uncollected_miracle_links_v1(state);
    let watch_implicit_entries = has_latent_entry(state);
    let owners = &mut state.engine.decision_owners_v1.eternal;
    owners.miracle_draws = miracle_draws;
    owners.watch_implicit_entries = watch_implicit_entries;
    stage_eternal_entry_owner_v1(state);
}

/// Restage the legacy entry frontier when its producer publishes or a
/// choice is consumed. The card-specific records and selectors keep
/// authority over what the engine offers and accepts.
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn stage_eternal_entry_owner_v1(state: &mut GameState) {
    if crate::step_bound_v1::work_exceeded_v1(state) {
        return;
    }
    let miracle = miracle::live_miracle_offer(state);
    let entry = if miracle.is_none() {
        e3::entry_choice_source_at_staging_v1(state)
    } else {
        None
    };
    let watch = state
        .engine
        .decision_owners_v1
        .eternal
        .watch_implicit_entries
        && has_latent_entry(state);
    let owners = &mut state.engine.decision_owners_v1.eternal;
    owners.miracle = miracle;
    owners.entry = entry;
    owners.watch_implicit_entries = watch;
}

#[cfg(feature = "eternal-fixtures")]
pub(super) fn record_entry_prompt(state: &mut GameState, source: ObjectId) {
    if crate::step_bound_v1::work_exceeded_v1(state) {
        return;
    }
    let owners = &mut state.engine.decision_owners_v1.eternal;
    if owners.miracle.is_none_or(|offer| offer.object != source) {
        owners.entry = Some(source);
    }
}

#[cfg(feature = "eternal-fixtures")]
pub(crate) fn refresh_staged_eternal_entry_v1(state: &mut GameState) {
    let owners = &state.engine.decision_owners_v1.eternal;
    if owners.watch_implicit_entries || owners.entry.is_some() || owners.miracle.is_some() {
        stage_eternal_entry_owner_v1(state);
    }
}

#[cfg(feature = "eternal-fixtures")]
pub(crate) fn note_committed_entry_choice_v1(state: &mut GameState, log_index: usize) {
    let Some(committed) = state.engine.event_log.get(log_index) else {
        return;
    };
    let changed_entry = match *committed {
        CommittedEvent::Draw {
            player,
            object: Some(object),
        } => {
            if state.players[player.index()].draws_this_turn != 1 {
                return;
            }
            if let Some(link) = miracle::miracle_draw_link_v1(state, object) {
                state.engine.decision_owners_v1.eternal.miracle_draws[player.index()] =
                    Some((log_index, link));
            }
            return;
        }
        CommittedEvent::ZoneChange {
            object, from, to, ..
        } if matches!(from, Zone::Battlefield | Zone::Hand | Zone::Graveyard)
            || matches!(to, Zone::Battlefield | Zone::Graveyard) =>
        {
            (object, to == Zone::Battlefield)
        }
        CommittedEvent::CreateToken { object, .. }
        | CommittedEvent::Transformed { object, .. }
        | CommittedEvent::TurnedFaceUp { object, .. } => (object, true),
        _ => return,
    };
    let (object, entering) = changed_entry;
    let implicit = entering && implicit_entry_host(state, object);
    let owners = &mut state.engine.decision_owners_v1.eternal;
    owners.watch_implicit_entries |= implicit;
    if owners.watch_implicit_entries || owners.entry.is_some() || owners.miracle.is_some() {
        stage_eternal_entry_owner_v1(state);
    }
}

#[cfg(feature = "eternal-fixtures")]
fn eternal_owner(state: &GameState) -> Option<ObjectId> {
    let engine = &state.engine;
    let owners = &engine.decision_owners_v1.eternal;
    if let Some(offer) = owners
        .miracle
        .filter(|offer| miracle_link_live(state, *offer))
    {
        return Some(offer.object);
    }
    if engine.pending_effect.is_some()
        || crate::eternal_vintage_e7b_v1::dredge::draw_step_pending(state)
    {
        let first_draw = owners
            .miracle_draws
            .into_iter()
            .flatten()
            .filter(|&(index, link)| {
                matches!(
                    engine.event_log.get(index),
                    Some(CommittedEvent::Draw { object: Some(object), .. }) if *object == link.object
                ) && miracle_link_live(state, link)
            })
            .min_by_key(|(index, _)| *index);
        if let Some((_, link)) = first_draw {
            return Some(link.object);
        }
    }
    owners.entry
}

#[cfg(feature = "eternal-fixtures")]
fn miracle_link_live(state: &GameState, offer: ObjectLinkV4) -> bool {
    state.objects.try_get(offer.object).is_some_and(|card| {
        card.zone == Zone::Hand && card.zone_change_count == offer.zone_change_count
    })
}

/// Match the driver's pending menu precedence. An owner-free choice stops
/// this lookup, so choices waiting behind it cannot supply its source. A
/// `None` owner is not `ObjectId(0)`: `step_bound_v1::halt_source` then
/// falls through to the staged effect, the pending effect, the pending cast
/// and the resolution mark.
pub(crate) fn owner(state: &GameState) -> Option<ObjectId> {
    let engine = &state.engine;
    if crate::graveyard_order_v1::paused(state)
        || crate::graveyard_order_v1::has_saved_choice_v1(state)
    {
        // Ordering simultaneous graveyard arrivals is a batch decision.
        return None;
    }
    if crate::linked_aura_operation_v1::has_pending(state) {
        return crate::linked_aura_operation_v1::pending_decision_source_v1(state);
    }
    if crate::twinflame_tyrant_v1::combat::has_pending(state) {
        return crate::twinflame_tyrant_v1::combat::pending_decision_source_v1(state);
    }
    if crate::london_mulligan_v1::has_pending(state) {
        #[cfg(feature = "eternal-fixtures")]
        return engine.decision_owners_v1.powder;
        #[cfg(not(feature = "eternal-fixtures"))]
        return None;
    }
    if crate::eternal_opening_v1::owns_action(state) {
        return None;
    }
    if let Some(opening) = state.leyline_opening_v1 {
        return engine
            .decision_owners_v1
            .leyline
            .filter(|(staged, _)| *staged == opening)
            .map(|(_, source)| source);
    }
    #[cfg(feature = "eternal-fixtures")]
    if let Some(question) = crate::eternal_vintage_v1::turn_question(state) {
        return Some(question.vault.object);
    }
    if state.pending_legend_rule_v1.is_some() {
        return None;
    }
    if crate::attack_target_v1::has_pending(state) {
        return crate::attack_target_v1::pending_decision_source_v1(state);
    }
    if crate::combat_damage_v1::has_pending_assignment(state) {
        return crate::combat_damage_v1::pending_decision_source_v1(state);
    }
    if let Some(source) = super::muldrotha_v1::pending_decision_source_v1(state) {
        return Some(source);
    }
    if let Some(play) = &engine.pending_land_play {
        return Some(play.source);
    }
    #[cfg(feature = "eternal-fixtures")]
    if let Some(source) = eternal_owner(state) {
        return Some(source);
    }
    if let Some(copy) = &engine.pending_spell_copy {
        return match copy.stage {
            SpellCopyStage::Payment | SpellCopyStage::Copy => Some(copy.resolving_source),
            SpellCopyStage::Retarget | SpellCopyStage::Target => copy.copy_source,
        };
    }
    if let Some(effect) = &engine.pending_effect {
        if let Some(discard) = engine.pending_discard.as_ref().filter(|discard| {
            matches!(
                discard.resume,
                DiscardResume::FinishEffectContinuation { .. }
            )
        }) {
            return discard_owner(state, &discard.resume);
        }
        // A continuation between choices supplies the pending-effect
        // fallback. It still blocks the later priority and placement menus.
        return effect.choice.as_ref().map(|_| effect.resolving_item.source);
    }
    if let Some(discard) = &engine.pending_discard {
        return discard_owner(state, &discard.resume);
    }
    if let Some(cast) = &engine.pending_cast {
        return Some(cast.spell);
    }
    if let Some(activation) = &engine.pending_activation {
        return Some(activation.source);
    }
    if let Some(cost) = &engine.pending_optional_cost {
        return Some(cost.source);
    }
    if let Some(cost) = &engine.pending_optional_cost_sacrifice {
        return Some(cost.source);
    }
    if let Some(trigger) = engine.pending_triggers.first() {
        // Only a trigger selected for placement can own a prompt. An
        // unmarked batch can first require the player's APNAP order.
        return trigger.placement_ordered.then_some(trigger.source);
    }
    if (state.step == Step::DeclareAttackers && !engine.combat.attackers_declared)
        || (state.step == Step::DeclareBlockers && !engine.combat.blockers_declared)
    {
        return None;
    }
    // Both players passed and the actual resolving row is the Madness
    // prompt. Its saved stack item is itself the decision record.
    if engine.priority_passes == [true, true] {
        return state
            .stack
            .last()
            .filter(|item| item.madness_offer || item.kind == StackItemKind::MadnessOffer)
            .map(|item| item.source);
    }
    None
}
