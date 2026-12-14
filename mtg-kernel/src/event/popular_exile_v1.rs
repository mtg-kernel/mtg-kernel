//! CR 616.1 for the December graveyard replacements. A plain exile, a
//! void counter and each Head's reflexive trigger are distinct outcomes.
//! Equivalent destination-only replacements produce a single menu option.
//! Only the live commit path can ask for an answer. The scene probes need
//! only the common destination and must never spend one.

use super::{GraveyardReplacementV1, ProposedEvent, ReplacementEffectKind};
use crate::card_def::{CardType, CARD_DEFS};
use crate::eternal_legacy_e9a_v1::{active_named, battlefield};
use crate::ids::{ObjectId, PlayerId};
use crate::state::{AbilitySourceContractV4, GameState, Zone};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutcomeV1 {
    Exile,
    Void,
    Hunt(AbilitySourceContractV4),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoiceV1 {
    victim: AbilitySourceContractV4,
    pub(crate) source: ObjectId,
    pub(crate) outcomes: Vec<OutcomeV1>,
}

fn affected_player(zone: Zone, controller: PlayerId, owner: PlayerId) -> PlayerId {
    match zone {
        Zone::Battlefield | Zone::Stack => controller,
        _ => owner,
    }
}

impl ChoiceV1 {
    pub(crate) fn chooser(&self) -> PlayerId {
        affected_player(self.victim.zone, self.victim.controller, self.victim.owner)
    }
}

/// The i-th outcome is the meaning of ChooseEffectOption(i). Never publish
/// a hidden victim's printing, arena id, zone generation or earlier answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicMenuV1 {
    pub player: PlayerId,
    pub source: ObjectId,
    pub outcomes: Vec<PublicOutcomeV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PublicOutcomeV1 {
    Exile,
    ExileWithVoidCounter,
    ExileWithWolfTrigger { source: ObjectId },
}

pub fn public_menu(state: &GameState, viewer: PlayerId) -> Option<PublicMenuV1> {
    let choice = crate::linked_aura_operation_v1::pending_exile_order(state)?;
    if choice.chooser() != viewer {
        return None;
    }
    Some(PublicMenuV1 {
        player: viewer,
        source: choice.source,
        outcomes: choice
            .outcomes
            .iter()
            .map(|outcome| match outcome {
                OutcomeV1::Exile => PublicOutcomeV1::Exile,
                OutcomeV1::Void => PublicOutcomeV1::ExileWithVoidCounter,
                OutcomeV1::Hunt(head) => PublicOutcomeV1::ExileWithWolfTrigger {
                    source: head.source,
                },
            })
            .collect(),
    })
}

/// Keep the ordinary driver for games without a possible December interaction.
pub(crate) fn may_need_choice(state: &GameState) -> bool {
    let mut voidwalker = false;
    let mut plain = false;
    for id in battlefield(state).chain(state.stack.iter().map(|item| item.source)) {
        let Some(live) = state.objects.try_get(id) else {
            continue;
        };
        match CARD_DEFS.get(usize::from(live.card_def)).map(|d| d.name) {
            Some(crate::popular_w07_v1::HEAD) => return true,
            Some("Dauthi Voidwalker") => voidwalker = true,
            Some("Vren, the Relentless" | "Sanctifier en-Vec") => plain = true,
            _ => {}
        }
    }
    voidwalker && plain
}

pub(super) fn menu(state: &GameState, event: &ProposedEvent) -> Option<ChoiceV1> {
    let ProposedEvent::ZoneChange(change) = event else {
        return None;
    };
    if change.to_zone != Zone::Graveyard {
        return None;
    }
    let live = state.objects.try_get(change.object)?;
    if live.spell_copy_origin.is_some() {
        return None;
    }
    let void_source = crate::eternal_e9b_v1::void_source(state, change);
    // Only a battlefield creature can die. Sanctifier and Voidwalker
    // also compete for spells and for cards in zones without controllers.
    let heads = if live.zone == Zone::Battlefield {
        state.players[live.controller.opponent().index()]
            .battlefield
            .iter()
            .copied()
            .filter(|&id| active_named(state, id, crate::popular_w07_v1::HEAD))
            .filter(|_| crate::engine::object_has_type(state, change.object, CardType::Creature))
            .map(|id| OutcomeV1::Hunt(AbilitySourceContractV4::capture(state, id)))
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let voided = void_source.is_some();
    if heads.is_empty()
        && !(voided
            && (crate::popular_w08_v1::vren_replaces_death(state, change.object)
                || crate::popular_w03_v1::replaces_graveyard_entry(state, change.object)))
    {
        return None;
    }

    let mut other = change.clone();
    crate::standard_keywords_v1::unearth_exile_instead(state, &mut other);
    crate::eternal_e5a_v1::permissions::replace_zone_change(state, &mut other);
    crate::eternal_pauper_e6b_v1::adjust_zone_change(state, &mut other);
    crate::eternal_sideboard_s1a_v1::statics::replace_zone_change(state, &mut other);
    let plain = other.to_zone == Zone::Exile
        || (live.zone == Zone::Battlefield
            && live
                .v4
                .creature_upgrade
                .as_ref()
                .is_some_and(|u| u.finality > 0))
        || state.engine.active_replacements.iter().any(|r| {
            matches!(
                r.kind,
                ReplacementEffectKind::ExileIfDiesUntilEndOfTurnV1 { .. }
            ) && super::replacement_applies(r, event, state)
        });
    let mut outcomes = Vec::new();
    if plain {
        outcomes.push(OutcomeV1::Exile);
    }
    if voided {
        outcomes.push(OutcomeV1::Void);
    }
    outcomes.extend(heads);
    if outcomes.len() < 2 {
        return None;
    }
    let source = match live.zone {
        Zone::Battlefield | Zone::Stack => change.object,
        _ => void_source?,
    };
    Some(ChoiceV1 {
        victim: AbilitySourceContractV4::capture(state, change.object),
        source,
        outcomes,
    })
}

/// Freeze every menu and consume all answers before any event or counter
/// changes the battlefield. The APNAP order leaves event order intact.
pub(super) fn select(
    state: &mut GameState,
    events: &[ProposedEvent],
    replacements: &mut [Option<GraveyardReplacementV1>],
) -> bool {
    for player in [state.active_player, state.active_player.opponent()] {
        for (event, slot) in events.iter().zip(replacements.iter_mut()) {
            let ProposedEvent::ZoneChange(change) = event else {
                continue;
            };
            if change.to_zone != Zone::Graveyard
                || state
                    .objects
                    .try_get(change.object)
                    .is_none_or(|o| affected_player(o.zone, o.controller, o.owner) != player)
            {
                continue;
            }
            let Some(choice) = menu(state, event) else {
                continue;
            };
            let selected = match crate::linked_aura_operation_v1::choose_exile(state, choice) {
                Ok(Some(selected)) => selected,
                Ok(None) => return false,
                Err(_) => {
                    state.engine.halted = Some((
                        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                        change.object,
                    ));
                    return false;
                }
            };
            *slot = Some(GraveyardReplacementV1 {
                object: change.object,
                to_zone: Zone::Exile,
                voided: selected == OutcomeV1::Void,
                hunt: match selected {
                    OutcomeV1::Hunt(source) => Some(source),
                    _ => None,
                },
            });
        }
    }
    true
}
