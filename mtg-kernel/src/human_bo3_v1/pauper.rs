//! Pauper-only labels over a validated actor menu. Look at the chooser's
//! continuation only to distinguish stages or the exact effect being offered.
//! All card references must resolve through the current visible inventory.

use super::{
    labels::{self, definition},
    visible::Handles,
    HumanDecisionErrorV1 as Error,
};
use crate::card_def::{CardType, Subtype};
use crate::effect::{
    EffectBooleanChoicePurpose as Bool, EffectOp as Op, EffectOptionChoicePurpose as OptionKind,
    EffectTargetSelectionPurpose as Selection, LibraryCardFilter,
    LibraryPartitionSelectionStage as Partition, PendingEffectChoice as Choice, PlayerRef,
    ScrySelectionStage as Scry,
};
use crate::engine::CastMode;
use crate::mana::ManaColor;
use crate::policy_observation_v6::ObservationV6;
use crate::rl::{ActionSemanticV1 as Action, CardStableRefV1, PlayerSeatV1};
use crate::state::Zone;

// These cards have exactly one printed activated ability other than mana
// abilities. Check its live activation zone and program before naming it.
fn activated(source: &CardStableRefV1, handles: &Handles) -> Result<Option<String>, Error> {
    let name = handles.name(source)?;
    let def = definition(source)?;
    let [ability] = def.activated_abilities else {
        return Ok(None);
    };
    if ability.activation_zone != source.zone {
        return Err(Error::UnsupportedPrompt);
    }
    let text = match (def.name, (ability.effect)()) {
        ("Lorien Revealed" | "Generous Ent" | "Troll of Khazad-dum",
            Op::SearchLibraryToHand { filter: LibraryCardFilter::LandWithSubtype(kind), .. }) => {
            let land = match kind {
                Subtype::Island => "Island",
                Subtype::Forest => "Forest",
                Subtype::Swamp => "Swamp",
                _ => return Err(Error::UnsupportedPrompt),
            };
            format!("{land}cycling {{1}}: discard {name} to search for a land of type {land}")
        }
        ("Ninja of the Deep Hours" | "Moon-Circuit Hacker", Op::PutSourceOntoBattlefieldTappedAndAttacking) => {
            let [crate::card_def::CostComponent::Mana(cost), _] = ability.cost else {
                return Err(Error::UnsupportedPrompt);
            };
            format!("Ninjutsu {}: return an unblocked attacker and put {name} onto the battlefield tapped and attacking", labels::mana(*cost))
        }
        ("Basilisk Gate", Op::PumpTargetByControlledSubtypeCount { subtype: Subtype::Gate, .. }) =>
            format!("Activate {name}: pay {{2}} and tap it to give a creature +1/+1 per Gate you control until end of turn"),
        ("Heap Gate", Op::CreateToken { .. }) =>
            format!("Activate {name}: pay {{1}}, tap it and another Gate to create a Treasure"),
        ("Quirion Ranger", Op::UntapObject { .. }) =>
            format!("Activate {name}: return a Forest you control to its owner's hand to untap a creature"),
        ("Sacred Cat", Op::CreateToken { .. }) =>
            format!("Embalm {name}: pay {{W}} and exile it from your graveyard to create a token copy"),
        ("Krark-Clan Shaman", Op::DamageAllCreatures { amount: 1, .. }) =>
            format!("Activate {name}: sacrifice an artifact to deal 1 damage to each creature without flying"),
        ("Makeshift Munitions", Op::DealDamage { amount: 1, .. }) =>
            format!("Activate {name}: pay {{1}} and sacrifice an artifact or creature to deal 1 damage to any target"),
        ("Nihil Spellbomb", Op::ExilePlayersGraveyard { .. }) =>
            format!("Activate {name}: tap and sacrifice it to exile a player's graveyard"),
        ("Blood Fountain", Op::MoveAllTargets { to_zone: Zone::Hand }) =>
            format!("Activate {name}: pay {{3}}{{B}}, tap and sacrifice it to return up to two creature cards from your graveyard to your hand"),
        ("Cryogen Relic", Op::AddCountersToTarget { .. }) =>
            format!("Activate {name}: pay {{1}}{{U}} and sacrifice it to put a stun counter on up to one tapped creature"),
        ("Map Token", Op::ExploreTarget { .. }) =>
            format!("Activate {name}: pay {{1}}, tap and sacrifice it to have a creature you control explore"),
        _ => return Ok(None),
    };
    Ok(Some(text))
}

fn option(choice: &Choice, index: u16, count: u16) -> Result<&'static str, Error> {
    let Choice::ChooseOption {
        purpose, options, ..
    } = choice
    else {
        return Err(Error::UnsupportedPrompt);
    };
    if options.len() != usize::from(count) || index >= count {
        return Err(Error::UnsupportedPrompt);
    }
    match (purpose, &options[usize::from(index)]) {
        (
            OptionKind::Generic,
            Op::RevealTopAndPartitionByType {
                card_type: CardType::Creature,
                ..
            },
        ) => Ok("choose creature"),
        (
            OptionKind::Generic,
            Op::RevealTopAndPartitionByType {
                card_type: CardType::Land,
                ..
            },
        ) => Ok("choose land"),
        (OptionKind::Generic, Op::Sequence(ops)) if ops.is_empty() => Ok("decline"),
        (
            OptionKind::Generic,
            Op::DrawCards {
                player: PlayerRef::Controller,
                count: 1,
            },
        ) => Ok("draw a card"),
        (OptionKind::Generic, Op::Sequence(ops)) => match ops.as_slice() {
            [Op::DrawCards {
                player: PlayerRef::Controller,
                count: 1,
            }, Op::Sequence(after)]
                if after.is_empty() =>
            {
                Ok("draw a card")
            }
            [Op::DrawCards {
                player: PlayerRef::Controller,
                count: 1,
            }, Op::DiscardCards {
                player: PlayerRef::Controller,
                count: 1,
            }] => Ok("draw a card, then discard a card"),
            _ => Err(Error::UnsupportedPrompt),
        },
        (OptionKind::ExploreNonlandTop { .. }, Op::Sequence(ops)) if ops.is_empty() => {
            Ok("leave the revealed card on top")
        }
        (
            OptionKind::ExploreNonlandTop { .. },
            Op::MoveBoundObject {
                to_zone: Zone::Graveyard,
                ..
            },
        ) => Ok("put the revealed card into your graveyard"),
        _ => Err(Error::UnsupportedPrompt),
    }
}

fn selection(purpose: &Selection, card: &str) -> Option<String> {
    Some(match purpose {
        Selection::ScryLibrary {
            stage: Scry::ChooseBottomSubset,
            ..
        } => format!("Choose {card} for the bottom of your library"),
        Selection::ScryLibrary {
            stage: Scry::OrderBottom { .. },
            ..
        }
        | Selection::LookTopSelectByTypeToHandBottomRest {
            stage: Partition::OrderRest { .. },
            ..
        } => format!("Order {card} next on the bottom (first chosen is drawn first)"),
        Selection::ScryLibrary {
            stage: Scry::OrderRetainedTop { .. },
            ..
        }
        | Selection::OrderLookedLibraryTop { .. } => {
            format!("Order {card} next on top (first chosen is drawn first)")
        }
        Selection::PutHandCardOnLibraryTop { remaining, .. } => format!(
            "Put {card} on top of your library ({remaining} left, last chosen is drawn first)"
        ),
        Selection::LookTopSelectByTypeToHandBottomRest {
            stage: Partition::ChooseMatchingSubset,
            ..
        }
        | Selection::SearchLibraryToHand { .. }
        | Selection::SearchLibraryToHandMany { .. } => format!("Choose {card} for your hand"),
        Selection::UntapLands { .. } => format!("Untap {card}"),
        Selection::ExileOneMatchingFromGraveyard { .. }
        | Selection::ExileOneFromGraveyard { .. }
        | Selection::LinkedExileNonlandFromRevealedHand { .. } => format!("Exile {card}"),
        Selection::OrderIntoGraveyard { .. }
        | Selection::OrderMilledIntoGraveyard
        | Selection::OrderRevealedIntoGraveyard { .. } => {
            format!("Put {card} next into your graveyard")
        }
        _ => return None,
    })
}

// Recover only validated, public Equipment grants for the current group.
// The source of a ceased Hero is absent from the live zone inventory. Its
// captured battlefield incarnation can still be named in this trigger row.
pub(super) fn trigger_grants(
    state: &crate::state::GameState,
    observation: &mut ObservationV6,
    actions: &mut [Action],
) -> Result<Vec<Option<CardStableRefV1>>, Error> {
    let Some(Action::OrderTriggers {
        pending_sources, ..
    }) = actions.first()
    else {
        return Ok(Vec::new());
    };
    let count = pending_sources.len();
    let mut grants = vec![None; count];
    let visible = &mut observation
        .projection
        .surface
        .engine_context
        .pending_triggers;
    for (index, grant) in grants.iter_mut().enumerate() {
        let trigger = state
            .engine
            .pending_triggers
            .get(index)
            .ok_or(Error::UnsupportedPrompt)?;
        let Some(equipment) = trigger.granted_by else {
            continue;
        };
        let host = trigger.source_contract.ok_or(Error::UnsupportedPrompt)?;
        let row = visible.get_mut(index).ok_or(Error::UnsupportedPrompt)?;
        if trigger.source != host.source
            || trigger.is_madness_offer
            || row.controller != PlayerSeatV1::from(trigger.controller)
            || row.controller != observation.acting_player
        {
            return Err(Error::UnsupportedPrompt);
        }
        crate::engine::validate_equipment_granted_trigger_contract(
            state,
            host,
            equipment,
            trigger.controller,
            &trigger.effect,
        )
        .map_err(|_| Error::UnsupportedPrompt)?;
        let rod = observation
            .projection
            .surface
            .battlefield
            .iter()
            .flatten()
            .map(|card| &card.stable)
            .find(|card| {
                card.arena_id == equipment.source.0
                    && card.zone_change_count == equipment.zone_change_count
                    && card.card_db_id == equipment.card_def
            })
            .ok_or(Error::InvalidVisibleReference)?;
        if definition(rod)?.name != "Black Mage's Rod" {
            return Err(Error::UnsupportedPrompt);
        }
        *grant = Some(rod.clone());
        let live =
            crate::rl::card_ref(state, host.source).map_err(|_| Error::InvalidVisibleReference)?;
        if row.source.is_some() {
            if row.source.as_ref() != Some(&live) {
                return Err(Error::InvalidVisibleReference);
            }
            continue;
        }
        if !crate::trigger::pending_trigger_ceased_source_v1(state, trigger)
            || live.zone != Zone::Graveyard
            || live.card_db_id != host.card_def
            || definition(&live)?.name != "Hero Token"
            || Some(live.zone_change_count) != host.zone_change_count.checked_add(1)
        {
            return Err(Error::InvalidVisibleReference);
        }
        let captured = CardStableRefV1 {
            arena_id: host.source.0,
            card_db_id: host.card_def,
            owner: host.owner.into(),
            controller: host.controller.into(),
            zone: host.zone,
            zone_change_count: host.zone_change_count,
        };
        // Edit only the local copies used for display. The V4 binding and
        // submission continue to use the engine's original action rows.
        for action in actions.iter_mut() {
            let Action::OrderTriggers {
                pending_sources, ..
            } = action
            else {
                return Err(Error::UnsupportedPrompt);
            };
            let source = pending_sources
                .get_mut(index)
                .ok_or(Error::UnsupportedPrompt)?;
            if *source != live {
                return Err(Error::InvalidVisibleReference);
            }
            *source = captured.clone();
        }
        row.source = Some(captured);
    }
    Ok(grants)
}

pub(super) fn label(
    action: &Action,
    observation: &ObservationV6,
    handles: &Handles,
    human: PlayerSeatV1,
    choice: Option<&Choice>,
    grants: &[Option<CardStableRefV1>],
) -> Result<String, Error> {
    if labels::actor(action) != Some(human) {
        return Err(Error::UnsupportedPrompt);
    }
    let legacy = || labels::label(action, observation, handles, human);
    match action {
        Action::OrderTriggers {
            pending_sources,
            order,
            ..
        } => labels::trigger_order(
            &observation
                .projection
                .surface
                .engine_context
                .pending_triggers,
            pending_sources,
            order,
            handles,
            human,
            Some(grants),
        ),
        Action::ChooseLondonMulligan {
            mulligan_count,
            mulligan,
            ..
        } if *mulligan_count < 7 => {
            let size = 7 - *mulligan_count;
            if observation.own_hand.len() != usize::from(size) {
                return Err(Error::UnsupportedPrompt);
            }
            Ok(if *mulligan {
                format!("Mulligan to {}", size - 1)
            } else {
                format!("Keep {size}")
            })
        }
        Action::ChooseLondonBottom {
            card, remaining, ..
        } if *remaining > 0 && observation.own_hand.iter().any(|row| row.stable == *card) => {
            Ok(format!(
                "Put {} on the bottom of your library ({remaining} left)",
                handles.name(card)?
            ))
        }
        Action::ActivateManaAbility {
            source,
            mana_choice: None | Some(ManaColor::G),
            cost_target: None,
            ..
        } if definition(source)?.name == "Overgrown Battlement" => Ok(format!(
            "Tap {}: add {{G}} for each creature with defender you control",
            handles.name(source)?
        )),
        Action::ActivateAbility {
            source,
            ability_index: 0,
            granted_ability,
            ..
        } if granted_ability.is_none() => {
            if let Some(text) = labels::label_printed_equip_v40(action, handles, human)? {
                return Ok(text);
            }
            activated(source, handles)?.map_or_else(legacy, Ok)
        }
        Action::ChooseCastMode {
            source,
            mode: CastMode::Alternative,
            ..
        } if definition(source)?.name == "Land Grant" => Ok(format!(
            "Reveal your hand instead of paying the mana cost of {}",
            handles.name(source)?
        )),
        Action::ChooseSpellMode {
            source,
            mode_index,
            mode_count,
            ..
        } => {
            let def = definition(source)?;
            let text = match (def.name, *mode_count, *mode_index) {
                ("Sagu Wildling", 2, 0) => "cast the creature",
                ("Sagu Wildling", 2, 1) => "cast Roost Seek for {G} to search for a basic land",
                ("Thraben Charm", 3, 0) => {
                    "deal twice the number of creatures you control in damage to a creature"
                }
                ("Thraben Charm", 3, 1) => "destroy an enchantment",
                ("Thraben Charm", 3, 2) => "exile the graveyards of up to two players",
                _ => return legacy(),
            };
            Ok(format!("For {}, {text}", handles.name(source)?))
        }
        Action::ChooseEffectOption {
            source,
            option_index,
            option_count,
            ..
        } => {
            let Some(choice) = choice else {
                return legacy();
            };
            let name = handles.name(source)?;
            if let Ok(text) = option(choice, *option_index, *option_count) {
                return Ok(format!("For {name}, {text}"));
            }
            legacy()
        }
        Action::ChooseEffectTarget { source, target, .. } => {
            let Some(Choice::SelectTargets { purpose, .. }) = choice else {
                return legacy();
            };
            let card = labels::target(target, handles, human)?;
            let Some(text) = selection(purpose, &card) else {
                return legacy();
            };
            Ok(format!("{text} for {}", handles.name(source)?))
        }
        Action::ChooseEffectBoolean { source, value, .. } => {
            let Some(Choice::ChooseBoolean { purpose, .. }) = choice else {
                return legacy();
            };
            let name = handles.name(source)?;
            let pay = if *value { "Pay" } else { "Decline to pay" };
            match purpose {
                Bool::CounterTargetUnlessPaysGeneric { generic, .. } => Ok(format!(
                    "{pay} {{{generic}}} to prevent {name} from countering the targeted spell"
                )),
                Bool::PayManaThen {
                    colored,
                    generic: 0,
                    then,
                    ..
                } if colored.as_slice() == [ManaColor::B]
                    && matches!(
                        then.as_ref(),
                        Op::DrawCards {
                            player: PlayerRef::Controller,
                            count: 1
                        }
                    ) =>
                {
                    Ok(format!("{pay} {{B}} to draw a card with {name}"))
                }
                Bool::PayExileFromGraveyardThen {
                    card_type: CardType::Creature,
                    ..
                } if definition(source)?.name == "Masked Vandal" => {
                    Ok(if *value {
                        format!("Exile a creature card from your graveyard to exile the target of {name}")
                    } else {
                        format!("Decline to exile a card for {name}")
                    })
                }
                _ => legacy(),
            }
        }
        _ => legacy(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauper_v4_hacker_labels_follow_the_actual_trigger_program() {
        for (after, expected) in [
            (Op::Sequence(vec![]), "draw a card"),
            (
                Op::DiscardCards {
                    player: PlayerRef::Controller,
                    count: 1,
                },
                "draw a card, then discard a card",
            ),
        ] {
            let choice = Choice::ChooseOption {
                player: crate::ids::PlayerId::P0,
                path: vec![],
                purpose: OptionKind::Generic,
                options: vec![
                    Op::Sequence(vec![]),
                    Op::Sequence(vec![
                        Op::DrawCards {
                            player: PlayerRef::Controller,
                            count: 1,
                        },
                        after,
                    ]),
                ],
            };
            assert_eq!(option(&choice, 0, 2), Ok("decline"));
            assert_eq!(option(&choice, 1, 2), Ok(expected));
            assert_eq!(option(&choice, 2, 2), Err(Error::UnsupportedPrompt));
            assert_eq!(option(&choice, 1, 3), Err(Error::UnsupportedPrompt));
        }
    }
}
