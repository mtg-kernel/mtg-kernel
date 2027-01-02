//! Human labels from validated visible facts and pinned definition metadata.
//! Unsupported meanings reject the complete prompt. Ordinals and Debug text
//! are never substituted for an ability, spell mode, or effect description.

use super::visible::Handles;
use super::HumanDecisionErrorV1 as Error;
use crate::card_def::{self, CostComponent, ManaAbilityAmountDef, ManaAbilityCostDef};
use crate::effect::{
    CreatureFilter, EffectCond, EffectOp, ImpulseDuration, ObjectRef, PlayerRef, TargetRef,
};
use crate::engine::{CastMode, ChosenCreatureCostZoneV1, CostKind, OptionalCostChoice};
use crate::mana::{Cost, ManaColor, Pip};
use crate::policy_observation_v6::{HistoricalSourceContextV6, ObservationV6};
use crate::rl::{
    ActionSemanticV1 as A, BooleanChoicePurposeV4, CardStableRefV1, PendingEffectChoiceSemanticV4,
    PendingTriggerKindV2, PlayerSeatV1, SpellCopyStageV2, StackItemKindV2, TargetRefV1,
};
use crate::state::Zone;

// Borrow only the common typed facts used by labels. A successor observation
// is never converted into a V6 observation or assigned a predecessor identity.
struct LabelInput<'a> {
    projection: &'a crate::rl::PublicObservationProjectionV5,
    pending_chosen_creature_cost:
        Option<&'a crate::policy_observation_v6::PendingChosenCreatureCostV6>,
    pending_ward_payment: Option<&'a crate::policy_observation_v6::WardPaymentV6>,
    resolving_spell_sources: Vec<&'a CardStableRefV1>,
    resolving_trigger_sources: Vec<&'a CardStableRefV1>,
}

impl<'a> LabelInput<'a> {
    fn from_history(
        observation: &'a crate::heartfire_history_v1::HeartfireHistoryObservationV1,
    ) -> Self {
        Self {
            projection: &observation.projection,
            pending_chosen_creature_cost: observation
                .extensions
                .pending_chosen_creature_cost
                .as_ref(),
            pending_ward_payment: observation.extensions.pending_ward_payment.as_ref(),
            resolving_spell_sources: observation
                .extensions
                .historical_public_sources
                .iter()
                .filter(|record| {
                    record.context
                        == crate::policy_observation_v7::HistoricalSourceContextV7::PendingEffect
                        && record.stack_item_kind == StackItemKindV2::Spell
                })
                .map(|record| &record.source)
                .collect(),
            resolving_trigger_sources: observation
                .extensions
                .historical_public_sources
                .iter()
                .filter(|record| {
                    record.context
                        == crate::policy_observation_v7::HistoricalSourceContextV7::PendingEffect
                        && record.stack_item_kind == StackItemKindV2::TriggeredAbility
                })
                .map(|record| &record.source)
                .collect(),
        }
    }

    fn from_v6(observation: &'a ObservationV6) -> Self {
        Self {
            projection: &observation.projection,
            pending_chosen_creature_cost: observation
                .extensions
                .pending_chosen_creature_cost
                .as_ref(),
            pending_ward_payment: observation.extensions.pending_ward_payment.as_ref(),
            resolving_spell_sources: observation
                .extensions
                .historical_public_sources
                .iter()
                .filter(|record| {
                    record.context == HistoricalSourceContextV6::PendingEffect
                        && record.stack_item_kind == StackItemKindV2::Spell
                })
                .map(|record| &record.source)
                .collect(),
            resolving_trigger_sources: observation
                .extensions
                .historical_public_sources
                .iter()
                .filter(|record| {
                    record.context == HistoricalSourceContextV6::PendingEffect
                        && record.stack_item_kind == StackItemKindV2::TriggeredAbility
                })
                .map(|record| &record.source)
                .collect(),
        }
    }

    fn from_parts_v8(observation: &super::life_ward_v8::ProjectionPartsV8<'a>) -> Self {
        Self {
            projection: observation.projection,
            pending_chosen_creature_cost: observation
                .extensions
                .pending_chosen_creature_cost
                .as_ref(),
            pending_ward_payment: observation.extensions.pending_ward_payment.as_ref(),
            resolving_spell_sources: observation
                .extensions
                .historical_public_sources
                .iter()
                .filter(|record| {
                    record.context
                        == crate::policy_observation_v7::HistoricalSourceContextV7::PendingEffect
                        && record.stack_item_kind == StackItemKindV2::Spell
                })
                .map(|record| &record.source)
                .collect(),
            resolving_trigger_sources: observation
                .extensions
                .historical_public_sources
                .iter()
                .filter(|record| {
                    record.context
                        == crate::policy_observation_v7::HistoricalSourceContextV7::PendingEffect
                        && record.stack_item_kind == StackItemKindV2::TriggeredAbility
                })
                .map(|record| &record.source)
                .collect(),
        }
    }
}

pub(super) fn color(color: ManaColor) -> &'static str {
    match color {
        ManaColor::W => "W",
        ManaColor::U => "U",
        ManaColor::B => "B",
        ManaColor::R => "R",
        ManaColor::G => "G",
        ManaColor::C => "C",
    }
}

pub(super) fn mana(cost: Cost) -> String {
    let mut text = String::new();
    for _ in 0..cost.x_count {
        text.push_str("{X}");
    }
    if cost.generic != 0 {
        text.push_str(&format!("{{{}}}", cost.generic));
    }
    for pip in cost.pips {
        text.push_str(&match pip {
            Pip::Colored(c) => format!("{{{}}}", color(*c)),
            Pip::Hybrid(a, b) => format!("{{{}/{}}}", color(*a), color(*b)),
            Pip::Phyrexian(c) | Pip::PhyrexianAnyColor(c) => format!("{{{}/P}}", color(*c)),
        });
    }
    if text.is_empty() {
        "{0}".into()
    } else {
        text
    }
}

pub(super) fn definition(source: &CardStableRefV1) -> Result<&'static card_def::CardDef, Error> {
    card_def::CARD_DEFS
        .get(source.card_db_id as usize)
        .ok_or(Error::InvalidVisibleReference)
}

fn cost_components(components: &[CostComponent]) -> Result<String, Error> {
    let mut parts = Vec::new();
    for component in components {
        parts.push(match component {
            CostComponent::Mana(cost) => format!("pay {}", mana(*cost)),
            CostComponent::PayLife(n) => format!("pay {n} life"),
            CostComponent::SacrificeLands(n) => format!("sacrifice {n} lands"),
            CostComponent::SacrificeControlled {
                count: 1,
                filter: card_def::PermanentFilter::WithSubtypeV1(card_def::Subtype::Mountain),
            } => "sacrifice a Mountain".into(),
            CostComponent::SacrificeControlled {
                count,
                filter: card_def::PermanentFilter::WithSubtypeV1(card_def::Subtype::Mountain),
            } => format!("sacrifice {count} Mountains"),
            CostComponent::DiscardCards(n) => format!("discard {n} cards"),
            CostComponent::ExileOtherCardsFromOwnGraveyard(n) => {
                format!("exile {n} other cards from your graveyard")
            }
            // Filtered sacrifices and alternate costs need their exact
            // definition constraints. Never call every land a legal Mountain.
            _ => return Err(Error::UnsupportedPrompt),
        });
    }
    if parts.is_empty() {
        return Err(Error::UnsupportedPrompt);
    }
    Ok(parts.join("; "))
}

fn activation_cost(components: &[CostComponent], source: &str) -> Result<String, Error> {
    if components.is_empty() {
        return Ok("pay {0}".into());
    }
    components
        .iter()
        .map(|component| match component {
            CostComponent::Tap => Ok(format!("tap {source}")),
            CostComponent::SacrificeSelf => Ok(format!("sacrifice {source}")),
            CostComponent::ExileSelf => Ok(format!("exile {source}")),
            CostComponent::DiscardSelf => Ok(format!("discard {source}")),
            CostComponent::ReturnSelfToOwnersHandV1 => {
                Ok(format!("return {source} to its owner's hand"))
            }
            other => cost_components(std::slice::from_ref(other)),
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|parts| parts.join("; "))
}

// The owning V40 union can offer an ordinary Equipment's printed equip
// alongside a later family's granted abilities. Keep this exact supported
// root separate from the frozen common effect-description whitelist.
pub(super) fn label_printed_equip_v40(
    action: &A,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<Option<String>, Error> {
    let A::ActivateAbility {
        actor,
        source,
        ability_index,
        granted_ability,
        ..
    } = action
    else {
        return Ok(None);
    };
    if !granted_ability.is_none() {
        return Ok(None);
    }
    let def = definition(source)?;
    let Some(ability) = def.activated_abilities.get(usize::from(*ability_index)) else {
        return Ok(None);
    };
    if def.equipment.is_none()
        || def.capability != card_def::CardCapability::Full
        || source.zone != Zone::Battlefield
        || ability.activation_zone != Zone::Battlefield
        || ability.target_spec != card_def::TargetSpec::ControlledCreature
        || ability.activation_target_filter != card_def::ActivationTargetFilter::TargetSpecOnly
        || !ability.sorcery_speed_only
        || ability.max_activations_per_turn.is_some()
        || !matches!(ability.cost, [CostComponent::Mana(_)])
        || (ability.effect)()
            != (EffectOp::AttachSourceToTarget {
                object: ObjectRef::Target(0),
            })
    {
        return Ok(None);
    }
    if *actor != human {
        return Err(Error::NotHumanTurn);
    }
    Ok(Some(format!(
        "Activate {} equip: {}: attach this Equipment to target creature you control; activate only as a sorcery",
        handles.name(source)?,
        activation_cost(ability.cost, &handles.name(source)?)?
    )))
}

/// Ordinary search activation available to the complete V40 union. Frozen
/// predecessor effect descriptions still refuse this later native operation.
pub(super) fn label_printed_hart_v40(
    action: &A,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<Option<String>, Error> {
    let A::ActivateAbility {
        actor,
        source,
        ability_index: 0,
        granted_ability,
        ..
    } = action
    else {
        return Ok(None);
    };
    if !granted_ability.is_none()
        || card_def::card_id_by_name("Burnished Hart") != Some(source.card_db_id)
    {
        return Ok(None);
    }
    let def = definition(source)?;
    let [ability] = def.activated_abilities else {
        return Err(Error::UnsupportedPrompt);
    };
    if def.capability != card_def::CardCapability::Full
        || source.zone != Zone::Battlefield
        || ability.activation_zone != Zone::Battlefield
        || ability.cost
            != [
                CostComponent::Mana(Cost {
                    generic: 3,
                    pips: &[],
                    x_count: 0,
                }),
                CostComponent::SacrificeSelf,
            ]
        || ability.target_spec != card_def::TargetSpec::None
        || ability.activation_target_filter != card_def::ActivationTargetFilter::TargetSpecOnly
        || ability.sorcery_speed_only
        || ability.face.is_some()
        || ability.max_activations_per_turn.is_some()
        || (ability.effect)()
            != (EffectOp::SearchLibraryCardsToDestination {
                player: PlayerRef::Controller,
                filter: crate::effect::LibraryCardFilter::BasicLand,
                max_targets: 2,
                destination: crate::effect::LibrarySearchDestinationV1::Battlefield {
                    tapped: true,
                },
            })
    {
        return Err(Error::UnsupportedPrompt);
    }
    if *actor != human {
        return Err(Error::NotHumanTurn);
    }
    let name = handles.name(source)?;
    Ok(Some(format!("Activate {name}: pay {{3}}; sacrifice {name}; search your library for up to two basic land cards, put them onto the battlefield tapped, then shuffle")))
}

// Definition programs contain no runtime objects or hidden card identities.
// Unsupported operations deliberately have no Debug/string fallback.
fn effect_player(player: PlayerRef) -> Result<&'static str, Error> {
    match player {
        PlayerRef::Controller => Ok("its controller"),
        PlayerRef::Opponent => Ok("its controller's opponent"),
        PlayerRef::Target(0) => Ok("the chosen player"),
        _ => Err(Error::UnsupportedPrompt),
    }
}

fn effect_target(target: TargetRef) -> Result<&'static str, Error> {
    match target {
        TargetRef::ThisSource => Ok("this source"),
        TargetRef::Target(0) => Ok("the chosen target"),
        TargetRef::Opponent => Ok("its controller's opponent"),
        _ => Err(Error::UnsupportedPrompt),
    }
}

fn effect_object(object: ObjectRef) -> Result<&'static str, Error> {
    match object {
        ObjectRef::ThisSource => Ok("this source"),
        ObjectRef::Target(0) => Ok("the chosen object"),
        _ => Err(Error::UnsupportedPrompt),
    }
}

fn effect_condition(condition: &EffectCond) -> Result<String, Error> {
    Ok(match condition {
        EffectCond::WasKicked => "this spell was kicked".into(),
        EffectCond::ControlsArtifactCount(n) => {
            format!("its controller controls at least {n} artifacts")
        }
        EffectCond::TargetIsColor(0, c) => format!("the chosen target is {}", color(*c)),
        EffectCond::TargetInZone(0, Zone::Battlefield) => {
            "the chosen target is on the battlefield".into()
        }
        EffectCond::TargetInZone(0, Zone::Stack) => "the chosen target is on the stack".into(),
        EffectCond::And(a, b) => format!("{} and {}", effect_condition(a)?, effect_condition(b)?),
        _ => return Err(Error::UnsupportedPrompt),
    })
}

#[cfg(test)]
#[test]
fn frozen_human_labels_refuse_ooze_atomic_program() {
    assert!(matches!(
        describe_effect(&EffectOp::ExileGraveyardTargetThenGrowSourceIfCreature),
        Err(Error::UnsupportedPrompt)
    ));
}

fn describe_effect(effect: &EffectOp) -> Result<String, Error> {
    Ok(match effect {
        EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(first,second)) => format!("add {{{}}}{{{}}}; spend only on creature spells or abilities of creatures",color(*first),color(*second)),
        EffectOp::GrantKeywordToDeclaredTargetsUntilEndOfTurn { .. } => return Err(Error::UnsupportedPrompt),
        EffectOp::Sequence(ops) if ops.is_empty() => "do nothing".into(),
        EffectOp::Sequence(ops) => ops.iter().map(describe_effect).collect::<Result<Vec<_>, _>>()?.join("; then "),
        EffectOp::Conditional { cond, then, else_ } => format!("if {}, {}; otherwise {}", effect_condition(cond)?, describe_effect(then)?, describe_effect(else_)?),
        EffectOp::DealDamage { target, amount } => format!("deal {amount} damage to {}", effect_target(*target)?),
        EffectOp::DrawCards { player, count } => format!("{} draws {count} cards", effect_player(*player)?),
        EffectOp::DiscardCards { player, count } => format!("{} discards {count} cards", effect_player(*player)?),
        EffectOp::GainLife { player, amount } => format!("{} gains {amount} life", effect_player(*player)?),
        EffectOp::LoseLife { player, amount } => format!("{} loses {amount} life", effect_player(*player)?),
        EffectOp::LoseLifeEqualControllerTurnGainsV1 => {
            "the chosen opponent loses life equal to the total life you have gained this turn".into()
        }
        EffectOp::AddMana { player, colors } => format!("{} adds {}", effect_player(*player)?, colors.iter().map(|c| format!("{{{}}}", color(*c))).collect::<String>()),
        EffectOp::CreateToken { token_def, controller } => {
            let token = card_def::CARD_DEFS.get(*token_def as usize).ok_or(Error::UnsupportedPrompt)?;
            if !token.is_token { return Err(Error::UnsupportedPrompt); }
            let stats = match (token.power, token.toughness) {
                (Some(p), Some(t)) => format!(" ({p}/{t})"),
                (None, None) => String::new(),
                _ => return Err(Error::UnsupportedPrompt),
            };
            // The named token is an exact pinned definition, not a hidden
            // runtime card. Include its relevant printed keyword explicitly.
            let keyword = if token.keywords == card_def::Keywords::NONE { "" }
                else if token.keywords == card_def::Keywords::VIGILANCE { " with vigilance" }
                else if token.keywords == card_def::Keywords::HASTE { " with haste" }
                else if token.keywords == card_def::Keywords::FLYING { " with flying" }
                else { return Err(Error::UnsupportedPrompt); };
            format!("{} creates {}{stats}{keyword}", effect_player(*controller)?, token.name)
        }
        EffectOp::ImpulseDraw { count, duration } => format!("exile the top {count} cards of its controller's library; that player may play them {}", match duration {
            ImpulseDuration::EndOfTurn => "until end of turn",
            ImpulseDuration::UntilOwnersNextEndStep => "until their next end step",
            ImpulseDuration::UntilOwnersNextTurn => "until the end of their next turn",
        }),
        EffectOp::PumpControlled { filter, power, toughness, grant_haste } => {
            let creatures = match filter {
                CreatureFilter::AnyControlled => "creatures its controller controls",
                CreatureFilter::ControlledWithSubtype(card_def::Subtype::Human) => "Humans its controller controls",
                _ => return Err(Error::UnsupportedPrompt),
            };
            format!("{creatures} get {power:+}/{toughness:+}{} until end of turn", if *grant_haste { " and gain haste" } else { "" })
        }
        EffectOp::MoveObject { object, to_zone } => {
            let destination = match to_zone {
                Zone::Graveyard => "its owner's graveyard",
                Zone::Hand => "its owner's hand",
                Zone::Exile => "exile",
                _ => return Err(Error::UnsupportedPrompt),
            };
            format!("put {} into {destination}", effect_object(*object)?)
        }
        EffectOp::DestroyObject { object } => format!("destroy {}", effect_object(*object)?),
        EffectOp::Sacrifice { object } => format!("sacrifice {}", effect_object(*object)?),
        EffectOp::TapObject { object } => format!("tap {}", effect_object(*object)?),
        EffectOp::UntapObject { object } => format!("untap {}", effect_object(*object)?),
        EffectOp::DamageOpponentAndTheirCreatures { amount } => format!("deal {amount} damage to its controller's opponent and each creature that opponent controls"),
        EffectOp::OfferAffectedPlayerSpellCopy { affected: TargetRef::Target(0) } => "the affected player may pay {R}{R} to copy this spell and may choose a new target".into(),
        _ => return Err(Error::UnsupportedPrompt),
    })
}

fn program_at_path<'a>(mut program: &'a EffectOp, path: &[u16]) -> Result<&'a EffectOp, Error> {
    for component in path {
        program = match program {
            EffectOp::Sequence(ops) => ops.get(*component as usize),
            EffectOp::Choice { options, .. } => options.get(*component as usize),
            EffectOp::Conditional { then, else_, .. } => match component {
                0 => Some(then.as_ref()),
                1 => Some(else_.as_ref()),
                _ => None,
            },
            _ => None,
        }
        .ok_or(Error::UnsupportedPrompt)?;
    }
    Ok(program)
}

// The public DTO does not carry a runtime effect program or an ability
// selector for a resolving effect. Accept definition reconstruction only
// when every possible printed program agrees at this structural path.
fn pending_program(
    source: &CardStableRefV1,
    path: &[u16],
    observation: &LabelInput<'_>,
) -> Result<EffectOp, Error> {
    if !observation.resolving_spell_sources.contains(&source) {
        return Err(Error::UnsupportedPrompt);
    }
    let def = definition(source)?;
    // Alternate spell forms have distinct programs without a public form
    // selector on the resolving-effect DTO. Do not assume the front face.
    if def.omen.is_some() || def.adventure.is_some() || def.bestow.is_some() {
        return Err(Error::UnsupportedPrompt);
    }
    let mut roots = Vec::new();
    if let Some(root) = (def.spell_effect)() {
        roots.push(root);
    }
    for mode in [&def.mode2, &def.mode3].into_iter().flatten() {
        roots.push((mode.effect)());
    }
    let mut selected = None;
    for root in roots {
        let candidate = program_at_path(&root, path)?.clone();
        if selected
            .as_ref()
            .is_some_and(|previous| previous != &candidate)
        {
            return Err(Error::UnsupportedPrompt);
        }
        selected = Some(candidate);
    }
    selected.ok_or(Error::UnsupportedPrompt)
}

pub(super) fn target(
    target: &TargetRefV1,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    match target {
        TargetRefV1::Player { player } => Ok(if *player == human {
            "you"
        } else {
            "your opponent"
        }
        .into()),
        TargetRefV1::Object { object } => handles.name(object),
        TargetRefV1::StackItem {
            source,
            kind,
            stack_item_id,
            stack_index,
            ..
        } => Ok(format!(
            "{:?} of {} ({})",
            kind,
            handles.name(source)?,
            handles.stack_target_label(*stack_item_id, *stack_index)?
        )),
    }
}

fn names(cards: &[CardStableRefV1], handles: &Handles) -> Result<String, Error> {
    if cards.is_empty() {
        return Ok("none".into());
    }
    cards
        .iter()
        .map(|card| handles.name(card))
        .collect::<Result<Vec<_>, _>>()
        .map(|names| names.join(", "))
}

fn optional_source<'a>(observation: &LabelInput<'a>) -> Result<&'a CardStableRefV1, Error> {
    observation
        .projection
        .surface
        .engine_context
        .pending_optional_cost
        .as_ref()
        .and_then(|pending| pending.source.as_ref())
        .ok_or(Error::UnsupportedPrompt)
}

/// #1221: the life fee of a shockland's as-enters menu ("As this land enters,
/// you may pay 2 life. If you don't, it enters tapped."). The eternal C2a
/// entry hook issues it with the land's controller choosing, option 0
/// declining and option 1 paying. It offers both while that player has the
/// life. When paying for a land that entered together with this one left too
/// little, it offers option 0 alone. `None` unless every visible fact matches
/// that issuer and no pending cast, activation, discard, optional cost, spell
/// copy or effect could own the menu instead; an arbitrary menu is never read
/// as a payment.
fn shockland_entry_life_fee(
    source: &CardStableRefV1,
    option_count: u16,
    observation: &LabelInput<'_>,
    human: PlayerSeatV1,
) -> Option<i32> {
    let def = card_def::CARD_DEFS.get(source.card_db_id as usize)?;
    if !cfg!(feature = "eternal-fixtures")
        || !crate::eternal_cube_c2a_v1::SHOCKLANDS.contains(&def.name)
    {
        return None;
    }
    let fee = crate::eternal_cube_c2a_v1::as_enters_life_cost(def.name)?;
    let surface = &observation.projection.surface;
    let context = &surface.engine_context;
    let seat = match human {
        PlayerSeatV1::P0 => 0,
        PlayerSeatV1::P1 => 1,
    };
    let offered = if surface.life_totals[seat] >= fee {
        2
    } else {
        1
    };
    (option_count == offered
        && source.zone == Zone::Battlefield
        && source.controller == human
        && surface.battlefield[seat]
            .iter()
            .any(|card| card.stable == *source)
        && context.pending_cast.is_none()
        && context.pending_activation.is_none()
        && context.pending_discard.is_none()
        && context.pending_optional_cost.is_none()
        && context.pending_optional_cost_sacrifice.is_none()
        && context.pending_spell_copy.is_none()
        && context.pending_effect.is_none())
    .then_some(fee)
}

/// #1223: the basic land types of Multiversal Passage's as-enters menu ("As
/// this land enters, choose a basic land type."), in the order the eternal
/// C2a entry hook offers them, each with the color of the mana its
/// intrinsic ability adds (305.6).
const PASSAGE_BASIC_LAND_TYPES: [(card_def::Subtype, &str, ManaColor); 5] = [
    (card_def::Subtype::Plains, "Plains", ManaColor::W),
    (card_def::Subtype::Island, "Island", ManaColor::U),
    (card_def::Subtype::Swamp, "Swamp", ManaColor::B),
    (card_def::Subtype::Mountain, "Mountain", ManaColor::R),
    (card_def::Subtype::Forest, "Forest", ManaColor::G),
];

/// #1223: the human's visible Multiversal Passage: `source` is that exact
/// battlefield incarnation, under the human's control.
fn passage_card<'a>(
    source: &CardStableRefV1,
    observation: &LabelInput<'a>,
    human: PlayerSeatV1,
) -> Option<&'a crate::rl::CardPublicV2> {
    let def = card_def::CARD_DEFS.get(source.card_db_id as usize)?;
    if !cfg!(feature = "eternal-fixtures")
        || def.name != crate::eternal_cube_c2a_v1::MULTIVERSAL_PASSAGE
        || source.zone != Zone::Battlefield
        || source.controller != human
    {
        return None;
    }
    let projection: &'a crate::rl::PublicObservationProjectionV5 = observation.projection;
    let seat = match human {
        PlayerSeatV1::P0 => 0,
        PlayerSeatV1::P1 => 1,
    };
    projection.surface.battlefield[seat]
        .iter()
        .find(|card| card.stable == *source)
}

/// #1223: the human's visible Multiversal Passage whose as-enters menus the
/// eternal C2a entry hook issues with its controller choosing: first one
/// option per basic land type, then, while that player has the life, the
/// shockland life fee. `None` unless the source is that exact battlefield
/// incarnation and no pending cast, activation, discard, optional cost,
/// spell copy or effect could own the menu instead.
fn passage_entry_card<'a>(
    source: &CardStableRefV1,
    observation: &LabelInput<'a>,
    human: PlayerSeatV1,
) -> Option<&'a crate::rl::CardPublicV2> {
    let context = &observation.projection.surface.engine_context;
    if context.pending_cast.is_some()
        || context.pending_activation.is_some()
        || context.pending_discard.is_some()
        || context.pending_optional_cost.is_some()
        || context.pending_optional_cost_sacrifice.is_some()
        || context.pending_spell_copy.is_some()
        || context.pending_effect.is_some()
    {
        return None;
    }
    passage_card(source, observation, human)
}

/// #1223: the mana an engine-issued mana row of the human's Multiversal
/// Passage adds, when it is the intrinsic "{T}: Add [mana]." of a basic land
/// type the untapped visible incarnation has (305.6): its chosen type, or
/// one an effect such as Urborg, Tomb of Yawgmoth or Yavimaya, Cradle of
/// Growth adds. `None` for any other color (the any-color ability Alpine
/// Moon gives a land whose types it removed, or a replaced output) and for a
/// row with a cost target.
fn passage_land_type_mana(
    source: &CardStableRefV1,
    mana_choice: Option<ManaColor>,
    cost_target: Option<&CardStableRefV1>,
    observation: &LabelInput<'_>,
    human: PlayerSeatV1,
) -> Option<ManaColor> {
    let choice = mana_choice?;
    let card = passage_card(source, observation, human)?;
    (cost_target.is_none()
        && !card.tapped
        && PASSAGE_BASIC_LAND_TYPES.iter().any(|(subtype, _, adds)| {
            *adds == choice
                && card
                    .characteristics
                    .effective_subtype_ids
                    .contains(&subtype.stable_id())
        }))
    .then_some(choice)
}

/// #1223: Multiversal Passage's life fee, offered only after its type
/// choice. Its two options tell it from the five of that choice. Its visible
/// incarnation must also have a basic land type, as it does once one is
/// chosen. Its controller always has the life here: the land asks for its
/// type only when no other entry payment waits, and then enters tapped
/// without a menu if the life is gone.
fn passage_entry_life_fee(
    source: &CardStableRefV1,
    option_count: u16,
    observation: &LabelInput<'_>,
    human: PlayerSeatV1,
) -> Option<i32> {
    let card = passage_entry_card(source, observation, human)?;
    let fee = crate::eternal_cube_c2a_v1::as_enters_life_cost(
        crate::eternal_cube_c2a_v1::MULTIVERSAL_PASSAGE,
    )?;
    let seat = match human {
        PlayerSeatV1::P0 => 0,
        PlayerSeatV1::P1 => 1,
    };
    (option_count == 2
        && observation.projection.surface.life_totals[seat] >= fee
        && PASSAGE_BASIC_LAND_TYPES.iter().any(|(subtype, _, _)| {
            card.characteristics
                .effective_subtype_ids
                .contains(&subtype.stable_id())
        }))
    .then_some(fee)
}

/// #1224: the basic land types that Urborg, Tomb of Yawgmoth ("Each land is
/// a Swamp in addition to its other land types.") and Yavimaya, Cradle of
/// Growth ("Each land is a Forest ...") give every land of either seat, each
/// with the color its intrinsic "{T}: Add [mana]." adds (305.6).
const GRANTED_LAND_TYPE_MANA: [(card_def::Subtype, ManaColor); 2] = [
    (card_def::Subtype::Swamp, ManaColor::B),
    (card_def::Subtype::Forest, ManaColor::G),
];

/// #1224: the mana an engine-issued mana row of the human's untapped visible
/// land adds through such a type it visibly has, when its printed definition
/// has no ability of that color: the engine then grants the type's tap for
/// one mana. A printed ability of the color keeps its own row, cost and
/// restriction. `None` for any other color, a row with a cost target, or an
/// incarnation that is not the human's visible untapped land of that type.
fn land_type_granted_mana(
    source: &CardStableRefV1,
    mana_choice: Option<ManaColor>,
    cost_target: Option<&CardStableRefV1>,
    observation: &LabelInput<'_>,
    human: PlayerSeatV1,
) -> Option<ManaColor> {
    let choice = mana_choice?;
    let (subtype, _) = GRANTED_LAND_TYPE_MANA
        .iter()
        .find(|(_, adds)| *adds == choice)?;
    let def = card_def::CARD_DEFS.get(source.card_db_id as usize)?;
    if !cfg!(feature = "eternal-fixtures")
        || cost_target.is_some()
        || source.zone != Zone::Battlefield
        || source.controller != human
    {
        return None;
    }
    let seat = match human {
        PlayerSeatV1::P0 => 0,
        PlayerSeatV1::P1 => 1,
    };
    let card = observation.projection.surface.battlefield[seat]
        .iter()
        .find(|card| card.stable == *source)?;
    let printed = def
        .primary_mana_ability_choices(card.chosen_color)
        .contains(&choice)
        || def
            .additional_mana_abilities
            .iter()
            .any(|ability| ability.colors.contains(&choice))
        || def
            .restricted_mana_abilities
            .iter()
            .any(|ability| ability.colors.contains(&choice));
    (!printed
        && !card.tapped
        && card.characteristics.type_flags.land
        && card
            .characteristics
            .effective_subtype_ids
            .contains(&subtype.stable_id()))
    .then_some(choice)
}

/// The text of a mana row that taps its source for a granted ability although
/// the card has a mana ability of its own (#1651). The public observation
/// can't tell the two apart, so this asks the engine.
pub(super) fn granted_tap(
    state: &crate::state::GameState,
    action: &A,
    handles: &Handles,
) -> Option<String> {
    let A::ActivateManaAbility {
        source,
        mana_choice: Some(choice),
        cost_target: None,
        ..
    } = action
    else {
        return None;
    };
    let id = crate::ids::ObjectId(source.arena_id);
    state.objects.try_get(id)?;
    if !crate::engine::granted_taps_beside_printed_v1(state, id).contains(choice) {
        return None;
    }
    let name = handles.name(source).ok()?;
    Some(format!("Tap {name}: add 1 {{{}}}", color(*choice)))
}

/// The amount a printed simple tap adds when its definition carries a
/// conditional yield that the human label states: the fixed {C} of the fast
/// mana rocks and Monoliths, and Tolarian Academy's count of artifacts.
/// Every other tap keeps its one-mana label.
fn stated_tap_yield(def: &card_def::CardDef) -> Option<ManaAbilityAmountDef> {
    use card_def::{CardType, DynamicValueDef as V};
    let value = def.conditional_tap_yield?;
    let stated = matches!(
        (def.name, value),
        ("Sol Ring" | "Mana Crypt", V::Fixed(2))
            | (
                "Mana Vault" | "Grim Monolith" | "Basalt Monolith",
                V::Fixed(3)
            )
            | (
                "Tolarian Academy",
                V::ControlledPermanentsWithType(CardType::Artifact)
            )
    );
    (cfg!(feature = "eternal-fixtures") && stated).then_some(ManaAbilityAmountDef::Dynamic(value))
}

/// Whether a printed rich mana amount other than a fixed one has a human
/// label: Gaea's Cradle's count of creatures and Everflowing Chalice's count
/// of its charge counters. Other board-dependent amounts stay unsupported.
fn stated_rich_amount(def: &card_def::CardDef, amount: ManaAbilityAmountDef) -> bool {
    use card_def::{CardType, DynamicValueDef as V};
    cfg!(feature = "eternal-fixtures")
        && matches!(
            (def.name, amount),
            (
                "Gaea's Cradle",
                ManaAbilityAmountDef::Dynamic(V::ControlledPermanentsWithType(CardType::Creature))
            ) | (
                "Everflowing Chalice",
                ManaAbilityAmountDef::ChargeCountersOnSourceV1
            )
        )
}

/// The mana one activation adds, as its printed amount or the public rule
/// that counts it when the ability resolves.
fn printed_mana_added(
    amount: ManaAbilityAmountDef,
    choice: ManaColor,
    source_name: &str,
) -> Result<String, Error> {
    use card_def::{CardType, DynamicValueDef as V};
    let mana = color(choice);
    Ok(match amount {
        ManaAbilityAmountDef::Fixed(amount) => format!("{amount} {{{mana}}}"),
        ManaAbilityAmountDef::Dynamic(V::Fixed(amount)) if amount > 0 => {
            format!("{amount} {{{mana}}}")
        }
        // Tolarian Academy counts artifacts as the tap resolves.
        ManaAbilityAmountDef::Dynamic(V::ControlledPermanentsWithType(CardType::Artifact)) => {
            format!("{{{mana}}} for each artifact you control")
        }
        ManaAbilityAmountDef::Dynamic(V::ControlledPermanentsWithType(CardType::Creature)) => {
            format!("{{{mana}}} for each creature you control")
        }
        ManaAbilityAmountDef::ChargeCountersOnSourceV1 => {
            format!("{{{mana}}} for each charge counter on {source_name}")
        }
        _ => return Err(Error::UnsupportedPrompt),
    })
}

/// The spending rule a runtime hook gives the mana of these printed
/// abilities (`eternal_vintage_v1::restrict_produced_mana` and
/// `eternal_cube_c3c_v1::restrict_produced_mana`). Their definitions list no
/// restricted mana ability, so the definition alone reads as unrestricted.
/// Mana a land type grants never reaches these hooks.
fn produced_mana_restriction(def: &card_def::CardDef) -> &'static str {
    if !cfg!(feature = "eternal-fixtures") {
        ""
    } else if def.name == "Mishra's Workshop" {
        ", spend only to cast artifact spells"
    } else if def.name == crate::eternal_cube_c3c_v1::MIGHTSTONE {
        ", can't be spent to cast nonartifact spells but can pay for abilities"
    } else {
        ""
    }
}

/// Basalt Monolith's "{3}: Untap this artifact." and Grim Monolith's "{4}:
/// Untap this artifact.": a mana cost alone, untapping its own source. The
/// same program on any other card has no label here. This is the printed
/// cost, and the label says so: Forensic Gadgeteer and Zirda, the Dawnwaker
/// lower what the engine charges, and the observation does not show whether
/// their abilities are active.
fn monolith_untap_cost(
    def: &card_def::CardDef,
    ability: &card_def::ActivatedAbilityDef,
) -> Option<Cost> {
    let generic = match def.name {
        crate::eternal_cube_c2c_v1::BASALT_MONOLITH => 3,
        crate::eternal_e5a_v1::GRIM_MONOLITH => 4,
        _ => return None,
    };
    let cost = Cost {
        generic,
        pips: &[],
        x_count: 0,
    };
    (cfg!(feature = "eternal-fixtures")
        && def.capability == card_def::CardCapability::Full
        && ability.activation_zone == Zone::Battlefield
        && ability.cost == [CostComponent::Mana(cost)]
        && ability.target_spec == card_def::TargetSpec::None
        && ability.activation_target_filter == card_def::ActivationTargetFilter::TargetSpecOnly
        && !ability.sorcery_speed_only
        && ability.face.is_none()
        && ability.max_activations_per_turn.is_none()
        && (ability.effect)() == crate::eternal_e5a_v1::untap_source())
    .then_some(cost)
}

/// The ten fetchlands of the eternal catalog, each with the two land types
/// its printed ability searches for: "{T}, Pay 1 life, Sacrifice this land:
/// Search your library for a <first> or <second> card, put it onto the
/// battlefield, then shuffle." Any card with either land type qualifies,
/// basic or not.
const FETCHLAND_LAND_TYPES: [(&str, card_def::Subtype, card_def::Subtype); 10] = [
    (
        "Arid Mesa",
        card_def::Subtype::Mountain,
        card_def::Subtype::Plains,
    ),
    (
        "Bloodstained Mire",
        card_def::Subtype::Swamp,
        card_def::Subtype::Mountain,
    ),
    (
        "Flooded Strand",
        card_def::Subtype::Plains,
        card_def::Subtype::Island,
    ),
    (
        "Marsh Flats",
        card_def::Subtype::Plains,
        card_def::Subtype::Swamp,
    ),
    (
        "Misty Rainforest",
        card_def::Subtype::Forest,
        card_def::Subtype::Island,
    ),
    (
        "Polluted Delta",
        card_def::Subtype::Island,
        card_def::Subtype::Swamp,
    ),
    (
        "Scalding Tarn",
        card_def::Subtype::Island,
        card_def::Subtype::Mountain,
    ),
    (
        "Verdant Catacombs",
        card_def::Subtype::Swamp,
        card_def::Subtype::Forest,
    ),
    (
        "Windswept Heath",
        card_def::Subtype::Forest,
        card_def::Subtype::Plains,
    ),
    (
        "Wooded Foothills",
        card_def::Subtype::Mountain,
        card_def::Subtype::Forest,
    ),
];

/// The two land type names of the human's own fetchland activation, when
/// the row is that card's only printed ability with exactly the printed
/// costs, timing and search, and its source is the exact current untapped
/// incarnation on a visible battlefield. A frozen stack source or a tapped
/// land keeps its handle but has no label here. The same program on any
/// other card, or any other shape, has no label here either.
fn fetchland_land_types(
    def: &card_def::CardDef,
    source: &CardStableRefV1,
    ability_index: u8,
    ability: &card_def::ActivatedAbilityDef,
    observation: &LabelInput<'_>,
    human: PlayerSeatV1,
) -> Option<(&'static str, &'static str)> {
    let land_type = |subtype| {
        PASSAGE_BASIC_LAND_TYPES
            .iter()
            .find(|(basic, _, _)| *basic == subtype)
            .map(|(_, name, _)| *name)
    };
    let &(_, first, second) = FETCHLAND_LAND_TYPES
        .iter()
        .find(|(name, _, _)| *name == def.name)?;
    let search = EffectOp::SearchLibraryCardsToDestination {
        player: PlayerRef::Controller,
        filter: crate::effect::LibraryCardFilter::CardWithAnySubtypeV1([first, second]),
        max_targets: 1,
        destination: crate::effect::LibrarySearchDestinationV1::Battlefield { tapped: false },
    };
    if !(cfg!(feature = "eternal-fixtures")
        && card_def::card_id_by_name(def.name) == Some(source.card_db_id)
        && def.capability == card_def::CardCapability::Full
        && def.activated_abilities.len() == 1
        && ability_index == 0
        && source.zone == Zone::Battlefield
        && source.controller == human
        && observation
            .projection
            .surface
            .battlefield
            .iter()
            .flatten()
            .any(|card| card.stable == *source && !card.tapped)
        && ability.activation_zone == Zone::Battlefield
        && ability.cost
            == [
                CostComponent::Tap,
                CostComponent::PayLife(1),
                CostComponent::SacrificeSelf,
            ]
        && ability.target_spec == card_def::TargetSpec::None
        && ability.activation_target_filter == card_def::ActivationTargetFilter::TargetSpecOnly
        && !ability.sorcery_speed_only
        && ability.face.is_none()
        && ability.max_activations_per_turn.is_none()
        && (ability.effect)() == search)
    {
        return None;
    }
    Some((land_type(first)?, land_type(second)?))
}

pub(super) fn actor(action: &A) -> Option<PlayerSeatV1> {
    match action {
        A::Pass { actor }
        | A::PlayLand { actor, .. }
        | A::CastSpell { actor, .. }
        | A::ActivateManaAbility { actor, .. }
        | A::ActivateLandTypeManaV1 { actor, .. }
        | A::ActivateReplacedManaAbilityV1 { actor, .. }
        | A::ActivateManaAbilityWithTwoCostTargetsV1 { actor, .. }
        | A::ActivateAbility { actor, .. }
        | A::TurnFaceUp { actor, .. }
        | A::PlotSpell { actor, .. }
        | A::ChooseTarget { actor, .. }
        | A::ChooseCostTarget { actor, .. }
        | A::ChooseCastMode { actor, .. }
        | A::ChooseKicker { actor, .. }
        | A::ChooseSpellMode { actor, .. }
        | A::ChooseEffectOption { actor, .. }
        | A::ChooseFullRangeCastXValueV59 { actor, .. }
        | A::ChooseEffectTarget { actor, .. }
        | A::FinishEffectSelection { actor, .. }
        | A::ChooseEffectColor { actor, .. }
        | A::ChooseEffectNumber { actor, .. }
        | A::ChooseEffectBoolean { actor, .. }
        | A::FinishTargetSelection { actor, .. }
        | A::ChooseOptionalCostUse { actor, .. }
        | A::ChooseOptionalCostWhich { actor, .. }
        | A::ChooseSpellCopyPayment { actor, .. }
        | A::ChooseSpellCopyRetarget { actor, .. }
        | A::ChooseMadnessCast { actor, .. }
        | A::Discard { actor, .. }
        | A::DeclareAttackers { actor, .. }
        | A::DeclareBlockersForAttacker { actor, .. }
        | A::ChooseAttackerInclusion { actor, .. }
        | A::ChooseBlockerInclusion { actor, .. }
        | A::OrderTriggers { actor, .. }
        | A::ChooseCombatDamageRange { actor, .. }
        | A::ChooseLondonMulligan { actor, .. }
        | A::ChooseLondonBottom { actor, .. }
        | A::ChooseAttackTarget { actor, .. }
        | A::ChooseLegendPermanent { actor, .. }
        | A::ChooseEntryColorV36 { actor, .. }
        | A::ChooseEntryCreatureTypeV60 { actor, .. }
        | A::ChooseDivineKickerV44 { actor, .. }
        | A::ChooseDivineTargetV44 { actor, .. }
        | A::FinishDivineTargetsV44 { actor, .. }
        | A::ChooseMeddlingMageNameV1 { actor, .. }
        | A::ChooseTextColorWordV1 { actor, .. } => Some(*actor),
        #[cfg(feature = "limited-fdn-fixtures")]
        A::ChooseTriggerOrderNext { actor, .. } => Some(*actor),
        A::Ambiguous { .. } => None,
    }
}

#[cfg(feature = "eternal-fixtures")]
pub(super) fn cube_fetchland(
    def: &card_def::CardDef,
    source: &CardStableRefV1,
    index: u8,
    ability: &card_def::ActivatedAbilityDef,
    obs: &ObservationV6,
) -> Option<String> {
    let (first, second) = fetchland_land_types(
        def,
        source,
        index,
        ability,
        &LabelInput::from_v6(obs),
        obs.acting_player,
    )?;
    Some(format!("search for a {first} or {second}"))
}

/// These questions share the generic OptionalEffect action. The pending
/// effect identifies the objects. Only the chooser's view supplies names.
/// Cube sorts the final wording and keeps the old No, Yes display indexes.
pub(super) fn named_boolean(
    state: &crate::state::GameState,
    action: &A,
    observation: &ObservationV6,
    handles: &Handles,
    cube: bool,
) -> Result<Option<String>, Error> {
    use crate::effect::{EffectBooleanChoicePurpose as Purpose, PendingEffectChoice};
    let A::ChooseEffectBoolean {
        actor,
        source,
        value,
        ..
    } = action
    else {
        return Ok(None);
    };
    let Some(pending) = &state.engine.pending_effect else {
        return Ok(None);
    };
    let Some(PendingEffectChoice::ChooseBoolean {
        player, purpose, ..
    }) = &pending.choice
    else {
        return Ok(None);
    };
    if !matches!(
        purpose,
        Purpose::StandardSacrificePileV1 { .. }
            | Purpose::ExilePlay { .. }
            | Purpose::StandardMayBecomeEverflameV1 { .. }
    ) {
        return Ok(None);
    }
    if PlayerSeatV1::from(*player) != *actor
        || *actor != observation.acting_player
        || pending.resolving_item.source.0 != source.arena_id
    {
        return Err(Error::UnsupportedPrompt);
    }
    let bound = |card: &CardStableRefV1, binding: &crate::effect::EffectObjectBinding| {
        card.arena_id == binding.object.0
            && card.zone == binding.expected_zone
            && card.zone_change_count == binding.expected_zone_change_count
    };
    let (pile_a, pile_b) = match purpose {
        Purpose::ExilePlay { choice } => {
            let binding = choice.card.ok_or(Error::InvalidVisibleReference)?;
            let card = observation
                .projection
                .surface
                .exile
                .iter()
                .map(|card| &card.stable)
                .find(|card| bound(card, &binding))
                .ok_or(Error::InvalidVisibleReference)?;
            return Ok(Some(if choice.limit.is_some() {
                let name = handles.name(card)?;
                if *value {
                    format!("Cast {name} without paying its mana cost")
                } else if cube {
                    format!("Add {name} to your hand")
                } else {
                    format!("Put {name} into your hand")
                }
            } else {
                // The public reference names only a face-down card. Never
                // look up its printed face in the game or its saved history.
                let known = observation
                    .known_face_down_cards
                    .iter()
                    .find(|known| &known.object == card)
                    .ok_or(Error::InvalidVisibleReference)?;
                let face = card_def::CARD_DEFS
                    .get(usize::from(known.card_db_id))
                    .ok_or(Error::InvalidVisibleReference)?;
                let name = format!("{} [{}]", face.object_name, handles.get(card)?.handle);
                if *value {
                    format!("Play {name} without paying its mana cost")
                } else {
                    format!("Leave {name} in exile")
                }
            }));
        }
        Purpose::StandardMayBecomeEverflameV1 {
            player: chooser,
            source: binding,
            ..
        } if player == chooser && bound(source, binding) => {
            let name = handles.name(source)?;
            return Ok(Some(if *value {
                format!("Turn {name} into Everflame, Heroes' Legacy")
            } else {
                format!("Leave {name} as it is")
            }));
        }
        Purpose::StandardSacrificePileV1 {
            player: chooser,
            pile_a,
            pile_b,
            ..
        } if player == chooser => (pile_a, pile_b),
        _ => return Err(Error::UnsupportedPrompt),
    };
    let (which, kept, pile) = if *value {
        ("first", "second", pile_a)
    } else {
        ("second", "first", pile_b)
    };
    let mut names = Vec::with_capacity(pile.len());
    for binding in pile {
        let card = observation
            .projection
            .surface
            .battlefield
            .iter()
            .flatten()
            .map(|card| &card.stable)
            .find(|card| bound(card, binding) && card.controller == *actor)
            .ok_or(Error::InvalidVisibleReference)?;
        names.push(handles.name(card)?);
    }
    names.sort_unstable();
    let sacrifice = if names.is_empty() {
        format!("Sacrifice the {which} pile, which is empty")
    } else {
        format!("Sacrifice the {which} pile: {}", names.join(", "))
    };
    Ok(Some(if cube {
        format!("Keep the {kept} pile. {sacrifice}")
    } else {
        sacrifice
    }))
}

pub(super) fn label(
    action: &A,
    observation: &ObservationV6,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    label_common(action, &LabelInput::from_v6(observation), handles, human)
}

#[cfg(all(test, feature = "eternal-fixtures"))]
#[test]
fn each_free_land_tap_beside_a_life_payment_has_a_fixed_seat_human_prompt() {
    use crate::engine::{self, Action};
    use crate::ids::PlayerId;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::policy_surface_v5::PolicySurfaceV5;
    use crate::rl::{legal_action_candidates_v1, observe_policy_v6};
    use crate::surface::{SurfaceAction, SurfaceDecision};

    for actor in [PlayerId::P0, PlayerId::P1] {
        for (name, choice) in [
            ("Horizon Canopy", ManaColor::G),
            ("Waterlogged Grove", ManaColor::G),
            ("Mana Confluence", ManaColor::G),
            ("Mana Confluence", ManaColor::B),
            ("Starting Town", ManaColor::G),
            ("Starting Town", ManaColor::B),
        ] {
            let mut state = ready_state_for(actor);
            let land = put(&mut state, actor, name, Zone::Battlefield);
            let grant = if choice == ManaColor::G {
                "Yavimaya, Cradle of Growth"
            } else {
                "Urborg, Tomb of Yawgmoth"
            };
            put(&mut state, actor.opponent(), grant, Zone::Battlefield);
            let decision = SurfaceDecision::Decision(engine::advance_until_decision(&mut state));
            let rows = legal_action_candidates_v1(&decision, &state).unwrap();
            let actions = rows
                .iter()
                .map(|row| row.record.semantic.clone())
                .collect::<Vec<_>>();
            let observation =
                observe_policy_v6(&state, &PolicySurfaceV5::new(), actor, 0, 0, 0, 1).unwrap();
            let (prompt, indices) =
                super::visible::project_decision(&observation, &actions, actor.into(), 1).unwrap();
            assert!(matches!(
                super::visible::project_decision(
                    &observation,
                    &actions,
                    actor.opponent().into(),
                    1
                ),
                Err(Error::NotHumanTurn)
            ));
            for (action, life) in [
                (Action::ActivateManaAbilityChoice(land, choice), 1),
                (Action::ActivateLandTypeManaV1(land, choice), 0),
            ] {
                let selected = indices
                    .iter()
                    .position(|&i| {
                        rows[i as usize].surface_action == SurfaceAction::Action(action.clone())
                    })
                    .unwrap();
                let label = &prompt.actions[selected].label;
                assert!(label.starts_with(&format!("Tap {name} [")), "{label}");
                assert!(
                    label.ends_with(&format!("add 1 {{{}}}", color(choice))),
                    "{label}"
                );
                assert_eq!(label.contains("pay 1 life"), life == 1, "{label}");
                let mut submitted = state.clone();
                let SurfaceAction::Action(answer) =
                    rows[indices[selected] as usize].surface_action.clone()
                else {
                    unreachable!()
                };
                engine::issue_and_step_for_test(&mut submitted, answer).unwrap();
                assert_eq!(
                    submitted.players[actor.index()].life,
                    state.players[actor.index()].life - life
                );
                assert_eq!(
                    submitted.players[actor.index()].mana_pool[choice.pool_index()],
                    1
                );
            }
        }
    }
}

#[cfg(all(test, feature = "eternal-fixtures"))]
#[test]
fn birchlore_pair_has_a_fixed_seat_human_prompt() {
    use crate::engine::{self, Action};
    use crate::ids::PlayerId;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::policy_surface_v5::PolicySurfaceV5;
    use crate::rl::{legal_action_candidates_v1, observe_policy_v6};
    use crate::surface::{SurfaceAction, SurfaceDecision};

    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state_for(actor);
        let ranger = put(&mut state, actor, "Birchlore Rangers", Zone::Battlefield);
        let elf = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        for object in [ranger, elf] {
            state.objects.get_mut(object).summoning_sick = true;
        }
        let decision = SurfaceDecision::Decision(engine::advance_until_decision(&mut state));
        let rows = legal_action_candidates_v1(&decision, &state).unwrap();
        let actions = rows
            .iter()
            .map(|row| row.record.semantic.clone())
            .collect::<Vec<_>>();
        let expected =
            Action::ActivateManaAbilityWithTwoCostTargetsV1(ranger, ManaColor::R, [ranger, elf]);
        let original = rows
            .iter()
            .position(|row| row.surface_action == SurfaceAction::Action(expected.clone()))
            .unwrap() as u32;
        let observation =
            observe_policy_v6(&state, &PolicySurfaceV5::new(), actor, 0, 0, 0, 1).unwrap();
        let (prompt, indices) =
            super::visible::project_decision(&observation, &actions, actor.into(), 1).unwrap();
        let selected = indices.iter().position(|&index| index == original).unwrap();
        let label = &prompt.actions[selected].label;
        assert!(label.starts_with("Activate Birchlore Rangers ["));
        assert!(label.contains("to add {R} by tapping Birchlore Rangers ["));
        assert!(label.contains("and Llanowar Elves ["));
        assert!(matches!(
            super::visible::project_decision(&observation, &actions, actor.opponent().into(), 1),
            Err(Error::NotHumanTurn)
        ));

        let SurfaceAction::Action(action) = rows[indices[selected] as usize].surface_action.clone()
        else {
            unreachable!();
        };
        engine::issue_and_step_for_test(&mut state, action).unwrap();
        assert!(state.objects.get(ranger).tapped && state.objects.get(elf).tapped);
        assert_eq!(
            state.players[actor.index()].mana_pool[ManaColor::R.pool_index()],
            1
        );
        assert!(state.stack.is_empty());
    }
}

#[cfg(all(test, feature = "eternal-fixtures"))]
#[test]
fn thornscape_white_kicker_has_a_fixed_seat_human_prompt() {
    use crate::engine::{self, Action, Decision};
    use crate::ids::PlayerId;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::policy_surface_v5::PolicySurfaceV5;
    use crate::rl::{legal_action_candidates_v1, observe_policy_v6};
    use crate::surface::SurfaceDecision;

    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state_for(actor);
        let spell = put(&mut state, actor, "Thornscape Battlemage", Zone::Hand);
        put(&mut state, actor, "Aluren", Zone::Battlefield);
        let pool = &mut state.players[actor.index()].mana_pool;
        for color in [ManaColor::G, ManaColor::R, ManaColor::W] {
            pool[color.pool_index()] = 1;
        }
        pool[ManaColor::C.pool_index()] = 2;
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::ChooseKicker { spell: source, .. } if source == spell
        ));
        engine::issue_and_step_for_test(&mut state, Action::ChooseKicker(true)).unwrap();
        let decision = engine::advance_until_decision(&mut state);
        assert!(matches!(
            decision,
            Decision::ChooseEffectOption { source, option_count: 2, .. } if source == spell
        ));
        let actions = legal_action_candidates_v1(&SurfaceDecision::Decision(decision), &state)
            .unwrap()
            .into_iter()
            .map(|row| row.record.semantic)
            .collect::<Vec<_>>();
        let observation =
            observe_policy_v6(&state, &PolicySurfaceV5::new(), actor, 0, 0, 0, 1).unwrap();
        let (prompt, indices) =
            super::visible::project_decision(&observation, &actions, actor.into(), 1).unwrap();
        assert_eq!(indices, [0, 1]);
        assert!(prompt.actions[0]
            .label
            .starts_with("Decline the additional kicker cost {W} for Thornscape Battlemage ["));
        assert!(prompt.actions[1]
            .label
            .starts_with("Pay the additional kicker cost {W} for Thornscape Battlemage ["));

        engine::issue_and_step_for_test(&mut state, Action::ChooseEffectOption(indices[1] as u16))
            .unwrap();
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::ChooseEffectOption { source, option_count: 2, .. } if source == spell
        ));
        assert_eq!(
            state
                .engine
                .pending_cast
                .as_ref()
                .unwrap()
                .thornscape_white_kicker_v1,
            Some(true)
        );
        engine::issue_and_step_for_test(&mut state, Action::ChooseEffectOption(1)).unwrap();
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(state.stack.last().unwrap().v4.battlemage_kickers_v1.0, 3);
    }
}

/// #715: Bone Shards' two modes have the same effect, so each label names the
/// additional cost that mode pays.
#[cfg(all(test, feature = "eternal-fixtures"))]
#[test]
fn bone_shards_cost_choice_has_a_fixed_seat_human_prompt() {
    use crate::engine::{self, Action, Decision};
    use crate::ids::PlayerId;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::policy_surface_v5::PolicySurfaceV5;
    use crate::rl::{legal_action_candidates_v1, observe_policy_v6};
    use crate::surface::SurfaceDecision;

    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state_for(actor);
        let spell = put(&mut state, actor, "Bone Shards", Zone::Hand);
        put(&mut state, actor, "Island", Zone::Hand);
        put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 1;
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
        let decision = engine::advance_until_decision(&mut state);
        let Decision::ChooseSpellMode { legal_modes, .. } = &decision else {
            panic!("{decision:?}");
        };
        assert_eq!(legal_modes, &[0, 1]);
        let actions = legal_action_candidates_v1(&SurfaceDecision::Decision(decision), &state)
            .unwrap()
            .into_iter()
            .map(|row| row.record.semantic)
            .collect::<Vec<_>>();
        let observation =
            observe_policy_v6(&state, &PolicySurfaceV5::new(), actor, 0, 0, 0, 1).unwrap();
        let (prompt, indices) =
            super::visible::project_decision(&observation, &actions, actor.into(), 1).unwrap();
        assert_eq!(indices.len(), 2);
        let labels = prompt
            .actions
            .iter()
            .map(|action| action.label.as_str())
            .collect::<Vec<_>>();
        for cost in ["sacrifice a creature", "discard a card"] {
            let ending = format!(", {cost} as its additional cost; destroy the chosen object");
            let matching = labels
                .iter()
                .filter(|label| label.starts_with("For Bone Shards [") && label.ends_with(&ending))
                .count();
            assert_eq!(matching, 1, "{labels:?}");
        }
    }
}

/// #1221: an ordinary Blood Crypt land play issues the shockland's as-enters
/// life payment (eternal wave C2a) as a two-choice menu with no pending effect.
#[cfg(all(test, feature = "eternal-fixtures"))]
#[test]
fn blood_crypt_entry_life_payment_has_a_fixed_seat_human_prompt() {
    use crate::engine::{self, Action, Decision};
    use crate::ids::PlayerId;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::policy_surface_v5::PolicySurfaceV5;
    use crate::rl::{legal_action_candidates_v1, observe_policy_v6};
    use crate::surface::{SurfaceAction, SurfaceDecision};

    fn edited(
        actions: &[A],
        edit: impl Fn(&mut PlayerSeatV1, &mut CardStableRefV1, &mut u16),
    ) -> Vec<A> {
        actions
            .iter()
            .cloned()
            .map(|mut action| {
                let A::ChooseEffectOption {
                    actor,
                    source,
                    option_count,
                    ..
                } = &mut action
                else {
                    panic!("{action:?}");
                };
                edit(actor, source, option_count);
                action
            })
            .collect()
    }

    fn handle(label: &str) -> &str {
        label.split('[').nth(1).unwrap().split(']').next().unwrap()
    }

    for actor in [PlayerId::P0, PlayerId::P1] {
        let seat = actor.index();
        let human: PlayerSeatV1 = actor.into();
        // (starting life, Root Maze makes the land enter tapped, pay)
        for (life, root_maze, pay) in [
            (20, false, true),
            (20, false, false),
            (20, true, true),
            (20, true, false),
            (2, false, true),
            (2, false, false),
        ] {
            let mut state = ready_state_for(actor);
            state.players[seat].life = life;
            let land = put(&mut state, actor, "Blood Crypt", Zone::Hand);
            put(&mut state, actor, "Blood Crypt", Zone::Hand);
            put(&mut state, actor, "Mountain", Zone::Battlefield);
            put(
                &mut state,
                actor.opponent(),
                "Blood Crypt",
                Zone::Battlefield,
            );
            if root_maze {
                put(&mut state, actor.opponent(), "Root Maze", Zone::Battlefield);
            }

            // The land play itself is an issued engine row.
            let decision = SurfaceDecision::Decision(engine::advance_until_decision(&mut state));
            let play = Action::PlayLand(land);
            assert!(legal_action_candidates_v1(&decision, &state)
                .unwrap()
                .iter()
                .any(|row| row.surface_action == SurfaceAction::Action(play.clone())));
            engine::issue_and_step_for_test(&mut state, play).unwrap();
            let decision = engine::advance_until_decision(&mut state);
            assert_eq!(
                decision,
                Decision::ChooseEffectOption {
                    player: actor,
                    source: land,
                    option_count: 2,
                }
            );
            assert!(state.stack.is_empty());
            assert!(state.engine.pending_effect.is_none());
            assert!(state.engine.pending_cast.is_none());
            assert_eq!(state.objects.get(land).tapped, root_maze);

            let rows =
                legal_action_candidates_v1(&SurfaceDecision::Decision(decision), &state).unwrap();
            let actions = rows
                .iter()
                .map(|row| row.record.semantic.clone())
                .collect::<Vec<_>>();
            let observation =
                observe_policy_v6(&state, &PolicySurfaceV5::new(), actor, 0, 0, 0, 1).unwrap();
            let context = &observation.projection.surface.engine_context;
            assert!(context.pending_effect.is_none() && context.pending_cast.is_none());
            let visible = observation.projection.surface.battlefield[seat]
                .iter()
                .find(|card| card.card_name == "Blood Crypt")
                .unwrap();
            assert_eq!(visible.tapped, root_maze);

            let (prompt, indices) =
                super::visible::project_decision(&observation, &actions, human, 1).unwrap();
            assert_eq!(indices.len(), 2);
            let labels = prompt
                .actions
                .iter()
                .map(|action| action.label.as_str())
                .collect::<Vec<_>>();
            assert!(
                labels[0].starts_with("Do not pay 2 life for Blood Crypt [")
                    && labels[0].ends_with("] (enters tapped)"),
                "{labels:?}"
            );
            assert!(
                labels[1].starts_with("Pay 2 life for Blood Crypt [")
                    && labels[1].ends_with("] as it enters"),
                "{labels:?}"
            );
            assert_eq!(handle(labels[0]), handle(labels[1]));
            assert!(labels.iter().all(|label| !label.contains("untap")));
            // Each human label binds to the engine row with that option.
            for (position, option) in [(0usize, 0u16), (1, 1)] {
                let row = &rows[indices[position] as usize];
                assert_eq!(
                    row.surface_action,
                    SurfaceAction::Action(Action::ChooseEffectOption(option))
                );
                assert!(matches!(
                    &row.record.semantic,
                    A::ChooseEffectOption {
                        actor: owner,
                        option_index,
                        option_count: 2,
                        ..
                    } if *owner == human && *option_index == option
                ));
            }

            // The opponent seat never receives this menu.
            assert!(matches!(
                super::visible::project_decision(
                    &observation,
                    &actions,
                    actor.opponent().into(),
                    1
                ),
                Err(Error::NotHumanTurn)
            ));
            // Conflicting or unrelated choices keep the complete prompt
            // unsupported instead of inferring a payment.
            let unsupported = |actions: &[A], observation: &ObservationV6| {
                matches!(
                    super::visible::project_decision(observation, actions, human, 1),
                    Err(Error::UnsupportedPrompt)
                )
            };
            let mountain = observation.projection.surface.battlefield[seat]
                .iter()
                .find(|card| card.card_name == "Mountain")
                .unwrap()
                .stable
                .clone();
            let in_hand = observation
                .own_hand
                .iter()
                .find(|card| card.card_name == "Blood Crypt")
                .unwrap()
                .stable
                .clone();
            let theirs = observation.projection.surface.battlefield[1 - seat]
                .iter()
                .find(|card| card.card_name == "Blood Crypt")
                .unwrap()
                .stable
                .clone();
            for unrelated in [mountain, in_hand, theirs] {
                assert!(unsupported(
                    &edited(&actions, |_, source, _| *source = unrelated.clone()),
                    &observation
                ));
            }
            assert!(unsupported(
                &edited(&actions, |_, _, count| *count = 3),
                &observation
            ));
            assert!(unsupported(
                &edited(&actions, |owner, _, _| *owner = actor.opponent().into()),
                &observation
            ));
            let mut too_low = observation.clone();
            too_low.projection.surface.life_totals[seat] = 1;
            assert!(unsupported(&actions, &too_low));
            let mut invalid = actions.clone();
            let A::ChooseEffectOption { option_index, .. } = &mut invalid[1] else {
                unreachable!();
            };
            *option_index = 2;
            assert!(unsupported(&invalid, &observation));
            assert!(unsupported(
                &edited(&actions, |_, source, _| source.zone_change_count += 1),
                &observation
            ));
            let mut discarding = observation.clone();
            discarding.projection.surface.engine_context.pending_discard =
                Some(crate::rl::PendingDiscardSemanticV2 {
                    player: human,
                    count: 1,
                    resume_stage: crate::rl::DiscardResumeSemanticV2::None,
                    resume_source: None,
                });
            assert!(unsupported(&actions, &discarding));

            // Answer through the human-chosen engine row.
            let SurfaceAction::Action(action) = rows[indices[usize::from(pay)] as usize]
                .surface_action
                .clone()
            else {
                unreachable!();
            };
            engine::issue_and_step_for_test(&mut state, action).unwrap();
            assert_eq!(state.players[seat].life, if pay { life - 2 } else { life });
            // Paying never untaps a land that already entered tapped.
            assert_eq!(state.objects.get(land).tapped, root_maze || !pay);
            assert!(state.stack.is_empty());
            if state.players[seat].life > 0 {
                let decision = engine::advance_until_decision(&mut state);
                assert!(
                    matches!(decision, Decision::CastSpellOrPass { .. }),
                    "{decision:?}"
                );
            }
        }
    }
}

/// #1221: below its life fee a shockland simply enters tapped; no entry
/// menu is issued, so there is nothing to label.
#[cfg(all(test, feature = "eternal-fixtures"))]
#[test]
fn blood_crypt_below_its_life_fee_enters_tapped_without_an_entry_menu() {
    use crate::engine::{self, Action, Decision};
    use crate::ids::PlayerId;
    use crate::policy_observation_v6::tests::{put, ready_state_for};

    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state_for(actor);
        state.players[actor.index()].life = 1;
        let land = put(&mut state, actor, "Blood Crypt", Zone::Hand);
        engine::issue_and_step_for_test(&mut state, Action::PlayLand(land)).unwrap();
        let decision = engine::advance_until_decision(&mut state);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{decision:?}"
        );
        assert_eq!(state.objects.get(land).zone, Zone::Battlefield);
        assert!(state.objects.get(land).tapped);
        assert_eq!(state.players[actor.index()].life, 1);
    }
}

/// #1221: two shocklands that enter together ask one after the other.
/// Petradon exiles both and returns them at once when it dies. At 3 life,
/// paying for the first leaves too little for the second, whose menu then
/// offers only the choice not to pay. Declining the first keeps both choices
/// for the second.
#[cfg(all(test, feature = "eternal-fixtures"))]
#[test]
fn second_shockland_without_its_life_fee_has_a_fixed_seat_human_prompt() {
    use crate::engine::{self, Action, Decision};
    use crate::ids::{ObjectId, PlayerId};
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::policy_surface_v5::PolicySurfaceV5;
    use crate::rl::{legal_action_candidates_v1, observe_policy_v6};
    use crate::state::{GameState, Target};
    use crate::surface::{SurfaceAction, SurfaceDecision};

    /// Casts `spell` from the pool, gives it and its triggers `targets` in
    /// turn, and passes until `settled`.
    fn cast_until(
        state: &mut GameState,
        spell: ObjectId,
        targets: &[ObjectId],
        settled: impl Fn(&GameState, &Decision) -> bool,
    ) {
        let mut targets = targets.iter();
        let mut action = Action::CastSpell(spell);
        for _ in 0..24 {
            engine::issue_and_step_for_test(state, action).unwrap();
            let decision = engine::advance_until_decision(state);
            if settled(state, &decision) {
                assert!(targets.next().is_none());
                return;
            }
            action = match decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::ChooseTargets { legal_targets, .. } => {
                    let target = Target::Object(*targets.next().unwrap());
                    assert!(legal_targets.contains(&target), "{legal_targets:?}");
                    Action::ChooseTarget(target)
                }
                other => panic!("{other:?}"),
            };
        }
        panic!("the line did not settle");
    }

    /// The complete entry menu issued for `land`: its labels with the engine
    /// option behind each, its engine rows and the human's observation.
    fn entry_menu(
        state: &mut GameState,
        actor: PlayerId,
        land: ObjectId,
        option_count: u16,
    ) -> (Vec<(String, Action)>, Vec<A>, ObservationV6) {
        let decision = engine::advance_until_decision(state);
        assert_eq!(
            decision,
            Decision::ChooseEffectOption {
                player: actor,
                source: land,
                option_count,
            }
        );
        let rows = legal_action_candidates_v1(&SurfaceDecision::Decision(decision), state).unwrap();
        let actions = rows
            .iter()
            .map(|row| row.record.semantic.clone())
            .collect::<Vec<_>>();
        let observation =
            observe_policy_v6(state, &PolicySurfaceV5::new(), actor, 0, 0, 0, 1).unwrap();
        let (prompt, indices) =
            super::visible::project_decision(&observation, &actions, actor.into(), 1).unwrap();
        let labels = prompt
            .actions
            .iter()
            .zip(&indices)
            .map(|(action, &index)| {
                let SurfaceAction::Action(issued) = &rows[index as usize].surface_action else {
                    unreachable!();
                };
                (action.label.clone(), issued.clone())
            })
            .collect();
        (labels, actions, observation)
    }

    fn assert_declines(row: &(String, Action), name: &str) {
        assert!(
            row.0
                .starts_with(&format!("Do not pay 2 life for {name} ["))
                && row.0.ends_with("] (enters tapped)"),
            "{row:?}"
        );
        assert_eq!(row.1, Action::ChooseEffectOption(0));
    }

    fn assert_pays(row: &(String, Action), name: &str) {
        assert!(
            row.0.starts_with(&format!("Pay 2 life for {name} ["))
                && row.0.ends_with("] as it enters"),
            "{row:?}"
        );
        assert_eq!(row.1, Action::ChooseEffectOption(1));
    }

    for actor in [PlayerId::P0, PlayerId::P1] {
        let seat = actor.index();
        let human: PlayerSeatV1 = actor.into();
        let mut state = ready_state_for(actor);
        state.players[seat].life = 3;
        let lands = [
            put(&mut state, actor, "Blood Crypt", Zone::Battlefield),
            put(&mut state, actor, "Temple Garden", Zone::Battlefield),
        ];
        let petradon = put(&mut state, actor, "Petradon", Zone::Hand);
        let cast_down = put(&mut state, actor, "Cast Down", Zone::Hand);
        state.players[seat].mana_pool[ManaColor::C.pool_index()] = 6;
        state.players[seat].mana_pool[ManaColor::R.pool_index()] = 2;
        cast_until(&mut state, petradon, &lands, |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && state.stack.is_empty()
                && lands
                    .iter()
                    .all(|&land| state.objects.get(land).zone == Zone::Exile)
        });
        state.players[seat].mana_pool[ManaColor::C.pool_index()] = 1;
        state.players[seat].mana_pool[ManaColor::B.pool_index()] = 1;
        cast_until(&mut state, cast_down, &[petradon], |_, decision| {
            matches!(decision, Decision::ChooseEffectOption { .. })
        });
        assert!(lands
            .iter()
            .all(|&land| state.objects.get(land).zone == Zone::Battlefield));
        assert_eq!(state.players[seat].life, 3);

        let Decision::ChooseEffectOption { source: first, .. } =
            engine::advance_until_decision(&mut state)
        else {
            unreachable!();
        };
        let second = lands[usize::from(first == lands[0])];
        let name = |land: ObjectId| ["Blood Crypt", "Temple Garden"][usize::from(land == lands[1])];
        let (labels, _, _) = entry_menu(&mut state, actor, first, 2);
        assert_eq!(labels.len(), 2, "{labels:?}");
        assert_declines(&labels[0], name(first));
        assert_pays(&labels[1], name(first));

        // Declining keeps the life, so the second menu offers both choices.
        let mut declined = state.clone();
        engine::issue_and_step_for_test(&mut declined, labels[0].1.clone()).unwrap();
        assert!(declined.objects.get(first).tapped);
        let (both, _, _) = entry_menu(&mut declined, actor, second, 2);
        assert_eq!(both.len(), 2, "{both:?}");
        assert_declines(&both[0], name(second));
        assert_pays(&both[1], name(second));

        // Paying leaves 1 life, so the second menu has one choice.
        engine::issue_and_step_for_test(&mut state, labels[1].1.clone()).unwrap();
        assert_eq!(state.players[seat].life, 1);
        assert!(!state.objects.get(first).tapped);
        let (labels, actions, observation) = entry_menu(&mut state, actor, second, 1);
        assert_eq!(labels.len(), 1, "{labels:?}");
        assert_declines(&labels[0], name(second));

        // One choice with enough life, or a second option, matches no entry.
        let unsupported = |actions: &[A], observation: &ObservationV6| {
            matches!(
                super::visible::project_decision(observation, actions, human, 1),
                Err(Error::UnsupportedPrompt)
            )
        };
        let mut richer = observation.clone();
        richer.projection.surface.life_totals[seat] = 2;
        assert!(unsupported(&actions, &richer));
        let mut invalid = actions.clone();
        let A::ChooseEffectOption { option_index, .. } = &mut invalid[0] else {
            unreachable!();
        };
        *option_index = 1;
        assert!(unsupported(&invalid, &observation));

        engine::issue_and_step_for_test(&mut state, labels[0].1.clone()).unwrap();
        assert_eq!(state.players[seat].life, 1);
        assert!(state.objects.get(second).tapped);
        assert!(!state.objects.get(first).tapped);
        let decision = engine::advance_until_decision(&mut state);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { player, .. } if player == actor),
            "{decision:?}"
        );
    }
}

/// #1223: Multiversal Passage asks its controller for a basic land type and
/// then, while that player has 2 life, for the shockland life fee. Both
/// menus reach the fixed-seat human projector from the engine's own rows,
/// each label submitting the option with its meaning; wrong, stale or
/// conflicting evidence keeps the complete prompt unsupported.
#[cfg(all(test, feature = "eternal-fixtures"))]
#[test]
fn multiversal_passage_entry_choices_have_a_fixed_seat_human_prompt() {
    use crate::card_def::Subtype;
    use crate::engine::{self, Action, Decision};
    use crate::ids::{ObjectId, PlayerId};
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::policy_surface_v5::PolicySurfaceV5;
    use crate::rl::{legal_action_candidates_v1, observe_policy_v6};
    use crate::state::GameState;
    use crate::surface::{SurfaceAction, SurfaceDecision};

    const PASSAGE: &str = "Multiversal Passage";
    const TYPES: [(&str, Subtype); 5] = [
        ("Plains", Subtype::Plains),
        ("Island", Subtype::Island),
        ("Swamp", Subtype::Swamp),
        ("Mountain", Subtype::Mountain),
        ("Forest", Subtype::Forest),
    ];

    /// The issued menu's observation and engine rows, the handle of the
    /// human's visible Passage and, in prompt order, each label with the
    /// engine option its row submits.
    fn prompt(
        state: &mut GameState,
        actor: PlayerId,
        land: ObjectId,
        option_count: u16,
    ) -> (ObservationV6, Vec<A>, String, Vec<(String, u16)>) {
        let decision = engine::advance_until_decision(state);
        assert_eq!(
            decision,
            Decision::ChooseEffectOption {
                player: actor,
                source: land,
                option_count,
            }
        );
        assert!(state.stack.is_empty());
        assert!(state.engine.pending_effect.is_none() && state.engine.pending_cast.is_none());
        let human: PlayerSeatV1 = actor.into();
        let rows = legal_action_candidates_v1(&SurfaceDecision::Decision(decision), state).unwrap();
        let actions = rows
            .iter()
            .map(|row| row.record.semantic.clone())
            .collect::<Vec<_>>();
        let observation =
            observe_policy_v6(state, &PolicySurfaceV5::new(), actor, 0, 0, 0, 1).unwrap();
        let (prompt, indices) =
            super::visible::project_decision(&observation, &actions, human, 1).unwrap();
        let handle = |seat: usize| {
            prompt.state.public.battlefield[seat]
                .iter()
                .find(|card| card.stable.name == PASSAGE)
                .unwrap()
                .stable
                .handle
                .clone()
        };
        let own = handle(actor.index());
        assert_ne!(own, handle(actor.opponent().index()));
        let bound = prompt
            .actions
            .iter()
            .zip(&indices)
            .map(|(action, &index)| {
                let row = &rows[index as usize];
                let SurfaceAction::Action(Action::ChooseEffectOption(option)) = &row.surface_action
                else {
                    panic!("{:?}", row.surface_action);
                };
                assert!(matches!(
                    &row.record.semantic,
                    A::ChooseEffectOption {
                        actor: owner,
                        option_index,
                        option_count: count,
                        ..
                    } if *owner == human && option_index == option && *count == option_count
                ));
                (action.label.clone(), *option)
            })
            .collect();
        (observation, actions, own, bound)
    }

    fn edited(
        actions: &[A],
        edit: impl Fn(&mut PlayerSeatV1, &mut CardStableRefV1, &mut u16),
    ) -> Vec<A> {
        actions
            .iter()
            .cloned()
            .map(|mut action| {
                let A::ChooseEffectOption {
                    actor,
                    source,
                    option_count,
                    ..
                } = &mut action
                else {
                    panic!("{action:?}");
                };
                edit(actor, source, option_count);
                action
            })
            .collect()
    }

    /// The rejections both menus share: the opponent seat never receives
    /// the menu, and another source, a wrong width, actor or option, a stale
    /// incarnation or a pending discard keeps the prompt unsupported.
    fn assert_rejected(
        observation: &ObservationV6,
        actions: &[A],
        human: PlayerSeatV1,
        opponent: PlayerSeatV1,
        wrong_widths: &[u16],
    ) {
        let unsupported = |actions: &[A], observation: &ObservationV6| {
            matches!(
                super::visible::project_decision(observation, actions, human, 1),
                Err(Error::UnsupportedPrompt)
            )
        };
        assert!(matches!(
            super::visible::project_decision(observation, actions, opponent, 1),
            Err(Error::NotHumanTurn)
        ));
        let seat = usize::from(human == PlayerSeatV1::P1);
        let surface = &observation.projection.surface;
        let on_battlefield = |seat: usize, name: &str| {
            surface.battlefield[seat]
                .iter()
                .find(|card| card.card_name == name)
                .unwrap()
                .stable
                .clone()
        };
        let in_hand = observation
            .own_hand
            .iter()
            .find(|card| card.card_name == PASSAGE)
            .unwrap()
            .stable
            .clone();
        for unrelated in [
            on_battlefield(seat, "Mountain"),
            in_hand,
            on_battlefield(1 - seat, PASSAGE),
        ] {
            assert!(unsupported(
                &edited(actions, |_, source, _| *source = unrelated.clone()),
                observation
            ));
        }
        for &width in wrong_widths {
            assert!(unsupported(
                &edited(actions, |_, _, count| *count = width),
                observation
            ));
        }
        assert!(unsupported(
            &edited(actions, |owner, _, _| *owner = opponent),
            observation
        ));
        let mut invalid = actions.to_vec();
        let Some(A::ChooseEffectOption {
            option_index,
            option_count,
            ..
        }) = invalid.last_mut()
        else {
            unreachable!();
        };
        *option_index = *option_count;
        assert!(unsupported(&invalid, observation));
        assert!(unsupported(
            &edited(actions, |_, source, _| source.zone_change_count += 1),
            observation
        ));
        let mut discarding = observation.clone();
        discarding.projection.surface.engine_context.pending_discard =
            Some(crate::rl::PendingDiscardSemanticV2 {
                player: human,
                count: 1,
                resume_stage: crate::rl::DiscardResumeSemanticV2::None,
                resume_source: None,
            });
        assert!(unsupported(actions, &discarding));
    }

    for actor in [PlayerId::P0, PlayerId::P1] {
        let seat = actor.index();
        let human: PlayerSeatV1 = actor.into();
        let opponent: PlayerSeatV1 = actor.opponent().into();
        // (starting life, Root Maze makes the land enter tapped, chosen
        // type, pay); 1 life is below the fee, 2 is exactly the fee.
        for (life, root_maze, chosen, pay) in [
            (20, false, "Plains", true),
            (20, false, "Island", false),
            (20, true, "Swamp", true),
            (20, true, "Mountain", false),
            (2, false, "Forest", true),
            (2, false, "Mountain", false),
            (1, false, "Island", false),
        ] {
            let mut state = ready_state_for(actor);
            state.players[seat].life = life;
            let land = put(&mut state, actor, PASSAGE, Zone::Hand);
            put(&mut state, actor, PASSAGE, Zone::Hand);
            put(&mut state, actor, "Mountain", Zone::Battlefield);
            put(&mut state, actor.opponent(), PASSAGE, Zone::Battlefield);
            if root_maze {
                put(&mut state, actor.opponent(), "Root Maze", Zone::Battlefield);
            }
            let decision = SurfaceDecision::Decision(engine::advance_until_decision(&mut state));
            let play = Action::PlayLand(land);
            assert!(legal_action_candidates_v1(&decision, &state)
                .unwrap()
                .iter()
                .any(|row| row.surface_action == SurfaceAction::Action(play.clone())));
            engine::issue_and_step_for_test(&mut state, play).unwrap();

            // First the basic land type, whatever the life total.
            let (observation, actions, handle, bound) = prompt(&mut state, actor, land, 5);
            assert_eq!(state.objects.get(land).tapped, root_maze);
            let passage = |observation: &ObservationV6| {
                observation.projection.surface.battlefield[seat]
                    .iter()
                    .find(|card| card.card_name == PASSAGE)
                    .unwrap()
                    .clone()
            };
            assert!(passage(&observation)
                .characteristics
                .effective_subtype_ids
                .is_empty());
            let expected = [
                ("Forest", 4),
                ("Island", 1),
                ("Mountain", 3),
                ("Plains", 0),
                ("Swamp", 2),
            ]
            .map(|(name, option)| {
                (
                    format!("Choose {name} as the basic land type of {PASSAGE} [{handle}]"),
                    option,
                )
            });
            assert_eq!(bound, expected);
            // The type rows read as a 1- or 2-option menu are no payment:
            // the visible Passage has no basic land type yet.
            assert_rejected(&observation, &actions, human, opponent, &[1, 2, 4, 6]);
            let (_, option) = bound
                .iter()
                .find(|(label, _)| label.starts_with(&format!("Choose {chosen} ")))
                .unwrap();
            engine::issue_and_step_for_test(&mut state, Action::ChooseEffectOption(*option))
                .unwrap();
            // The labeled type is the type the Passage now has, and only it.
            for (name, subtype) in TYPES {
                assert_eq!(
                    engine::has_effective_subtype(&state, land, subtype),
                    name == chosen,
                    "{chosen}: {name}"
                );
            }
            let (_, chosen_type) = TYPES.iter().find(|(name, _)| *name == chosen).unwrap();

            if life < 2 {
                // Below the fee no life menu is issued: the land enters tapped.
                assert!(matches!(
                    engine::advance_until_decision(&mut state),
                    Decision::CastSpellOrPass { .. }
                ));
                assert!(state.objects.get(land).tapped);
                assert_eq!(state.players[seat].life, life);
                continue;
            }

            // Then the life fee, on the Passage that now shows its type.
            let (observation, actions, handle, bound) = prompt(&mut state, actor, land, 2);
            assert_eq!(state.objects.get(land).tapped, root_maze);
            assert_eq!(
                passage(&observation).characteristics.effective_subtype_ids,
                vec![chosen_type.stable_id()]
            );
            assert_eq!(
                bound,
                [
                    (
                        format!("Do not pay 2 life for {PASSAGE} [{handle}] (enters tapped)"),
                        0
                    ),
                    (
                        format!("Pay 2 life for {PASSAGE} [{handle}] as it enters"),
                        1
                    ),
                ]
            );
            assert!(bound.iter().all(|(label, _)| !label.contains("untap")));
            assert_rejected(&observation, &actions, human, opponent, &[1, 3]);
            let unsupported = |observation: &ObservationV6| {
                matches!(
                    super::visible::project_decision(observation, &actions, human, 1),
                    Err(Error::UnsupportedPrompt)
                )
            };
            let mut too_low = observation.clone();
            too_low.projection.surface.life_totals[seat] = 1;
            assert!(unsupported(&too_low));
            // A Passage visibly without a basic land type has not made its
            // type choice, so the menu cannot be its payment.
            let mut untyped = observation.clone();
            let row = untyped.projection.surface.battlefield[seat]
                .iter_mut()
                .find(|card| card.card_name == PASSAGE)
                .unwrap();
            row.characteristics.effective_subtype_ids.clear();
            assert!(unsupported(&untyped));

            engine::issue_and_step_for_test(
                &mut state,
                Action::ChooseEffectOption(bound[usize::from(pay)].1),
            )
            .unwrap();
            assert_eq!(state.players[seat].life, if pay { life - 2 } else { life });
            // Paying never untaps a land that already entered tapped.
            assert_eq!(state.objects.get(land).tapped, root_maze || !pay);
            assert!(engine::has_effective_subtype(&state, land, *chosen_type));
            assert!(state.stack.is_empty());
            if state.players[seat].life > 0 {
                let decision = engine::advance_until_decision(&mut state);
                assert!(
                    matches!(decision, Decision::CastSpellOrPass { .. }),
                    "{decision:?}"
                );
            }
        }
    }
}

/// `actions` with the source, color and cost target of the mana row at `index`
/// changed by `edit`.
#[cfg(all(test, feature = "eternal-fixtures"))]
fn edited_mana_row(
    actions: &[A],
    index: usize,
    edit: impl FnOnce(&mut CardStableRefV1, &mut Option<ManaColor>, &mut Option<CardStableRefV1>),
) -> Vec<A> {
    let mut edited = actions.to_vec();
    let A::ActivateManaAbility {
        source,
        mana_choice,
        cost_target,
        ..
    } = &mut edited[index]
    else {
        unreachable!();
    };
    edit(source, mana_choice, cost_target);
    edited
}

/// #1223: after its entry choices, the human's untapped Multiversal Passage
/// offers the mana ability of the basic land type it now visibly has. The
/// next priority prompt labels that engine row, and submitting it taps the
/// land for one mana of that type's color; conflicting evidence keeps the
/// complete prompt unsupported.
#[cfg(all(test, feature = "eternal-fixtures"))]
#[test]
fn multiversal_passage_typed_mana_has_a_fixed_seat_human_prompt() {
    use crate::engine::{self, Action, Decision};
    use crate::ids::PlayerId;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::policy_surface_v5::PolicySurfaceV5;
    use crate::rl::{legal_action_candidates_v1, observe_policy_v6};
    use crate::surface::{SurfaceAction, SurfaceDecision};

    const PASSAGE: &str = "Multiversal Passage";
    // The engine's type options with the color of each type's mana.
    const TYPES: [(card_def::Subtype, ManaColor); 5] = [
        (card_def::Subtype::Plains, ManaColor::W),
        (card_def::Subtype::Island, ManaColor::U),
        (card_def::Subtype::Swamp, ManaColor::B),
        (card_def::Subtype::Mountain, ManaColor::R),
        (card_def::Subtype::Forest, ManaColor::G),
    ];

    for actor in [PlayerId::P0, PlayerId::P1] {
        let seat = actor.index();
        let human: PlayerSeatV1 = actor.into();
        // Every type with its 2 life paid, then Plains entering tapped.
        for (option, pay) in [
            (0, true),
            (1, true),
            (2, true),
            (3, true),
            (4, true),
            (0, false),
        ] {
            let (subtype, mana_color) = TYPES[usize::from(option)];
            let mut state = ready_state_for(actor);
            state.players[seat].life = 20;
            let land = put(&mut state, actor, PASSAGE, Zone::Hand);
            put(&mut state, actor.opponent(), PASSAGE, Zone::Battlefield);
            engine::issue_and_step_for_test(&mut state, Action::PlayLand(land)).unwrap();
            for answer in [option, u16::from(pay)] {
                assert!(matches!(
                    engine::advance_until_decision(&mut state),
                    Decision::ChooseEffectOption { player, source, .. }
                        if player == actor && source == land
                ));
                engine::issue_and_step_for_test(&mut state, Action::ChooseEffectOption(answer))
                    .unwrap();
            }

            // The next actual priority of the human.
            let decision = engine::advance_until_decision(&mut state);
            assert!(
                matches!(decision, Decision::CastSpellOrPass { player, .. } if player == actor),
                "{decision:?}"
            );
            assert_eq!(state.players[seat].life, if pay { 18 } else { 20 });
            assert_eq!(state.objects.get(land).tapped, !pay);
            let rows =
                legal_action_candidates_v1(&SurfaceDecision::Decision(decision), &state).unwrap();
            let actions = rows
                .iter()
                .map(|row| row.record.semantic.clone())
                .collect::<Vec<_>>();
            let observation =
                observe_policy_v6(&state, &PolicySurfaceV5::new(), actor, 0, 0, 0, 1).unwrap();
            let visible = observation.projection.surface.battlefield[seat]
                .iter()
                .find(|card| card.card_name == PASSAGE)
                .unwrap();
            assert_eq!(
                visible.characteristics.effective_subtype_ids,
                vec![subtype.stable_id()]
            );
            let (prompt, indices) =
                super::visible::project_decision(&observation, &actions, human, 1).unwrap();
            let labels = prompt
                .actions
                .iter()
                .map(|action| action.label.as_str())
                .collect::<Vec<_>>();
            if !pay {
                // A tapped Passage offers no mana row; the prompt still stands.
                assert_eq!(labels, ["Pass priority"]);
                assert!(!actions
                    .iter()
                    .any(|action| matches!(action, A::ActivateManaAbility { .. })));
                continue;
            }
            let handle = &prompt.state.public.battlefield[seat]
                .iter()
                .find(|card| card.stable.name == PASSAGE)
                .unwrap()
                .stable
                .handle;
            assert_eq!(
                labels,
                [
                    "Pass priority".to_string(),
                    format!("Tap {PASSAGE} [{handle}]: add 1 {{{}}}", color(mana_color)),
                ]
            );
            // The label binds to the engine's own mana row for this land.
            let index = indices[1] as usize;
            assert_eq!(
                rows[index].surface_action,
                SurfaceAction::Action(Action::ActivateManaAbility(land))
            );
            assert_eq!(
                actions[index],
                A::ActivateManaAbility {
                    actor: human,
                    source: visible.stable.clone(),
                    mana_choice: Some(mana_color),
                    cost_target: None,
                }
            );

            assert!(matches!(
                super::visible::project_decision(
                    &observation,
                    &actions,
                    actor.opponent().into(),
                    1
                ),
                Err(Error::NotHumanTurn)
            ));
            let unsupported = |actions: &[A], observation: &ObservationV6| {
                matches!(
                    super::visible::project_decision(observation, actions, human, 1),
                    Err(Error::UnsupportedPrompt)
                )
            };
            let theirs = observation.projection.surface.battlefield[1 - seat]
                .iter()
                .find(|card| card.card_name == PASSAGE)
                .unwrap()
                .stable
                .clone();
            let other_color = TYPES[usize::from(option + 1) % TYPES.len()].1;
            // Another color, no color, a cost target, the opponent's Passage
            // or a stale incarnation is no mana of this land's type.
            for actions in [
                edited_mana_row(&actions, index, |_, choice, _| {
                    *choice = Some(other_color);
                }),
                edited_mana_row(&actions, index, |_, choice, _| *choice = None),
                edited_mana_row(&actions, index, |_, _, target| {
                    *target = Some(theirs.clone());
                }),
                edited_mana_row(&actions, index, |source, _, _| *source = theirs.clone()),
                edited_mana_row(&actions, index, |source, _, _| {
                    source.zone_change_count += 1;
                }),
            ] {
                assert!(unsupported(&actions, &observation));
            }
            // A visibly tapped Passage, or one of another type, conflicts.
            let conflicting = |edit: &dyn Fn(&mut crate::rl::CardPublicV2)| {
                let mut conflicting = observation.clone();
                edit(
                    conflicting.projection.surface.battlefield[seat]
                        .iter_mut()
                        .find(|card| card.card_name == PASSAGE)
                        .unwrap(),
                );
                conflicting
            };
            let other_type = TYPES[usize::from(option + 1) % TYPES.len()].0;
            for observation in [
                conflicting(&|card| card.tapped = true),
                conflicting(&|card| {
                    card.characteristics.effective_subtype_ids = vec![other_type.stable_id()];
                }),
                conflicting(&|card| card.characteristics.effective_subtype_ids.clear()),
            ] {
                assert!(unsupported(&actions, &observation));
            }

            // Submitting the human's row taps the land for that one mana.
            let SurfaceAction::Action(action) = rows[index].surface_action.clone() else {
                unreachable!();
            };
            engine::issue_and_step_for_test(&mut state, action).unwrap();
            assert!(state.objects.get(land).tapped);
            let pool = state.players[seat].mana_pool;
            assert_eq!(pool[mana_color.pool_index()], 1);
            assert_eq!(pool.iter().map(|&amount| u32::from(amount)).sum::<u32>(), 1);
        }
    }
}

/// #1224: Urborg, Tomb of Yawgmoth makes each land a Swamp and Yavimaya,
/// Cradle of Growth makes each land a Forest, so the human's untapped
/// Mountain also has that type's "{T}: Add {B}." or "{T}: Add {G}." beside its
/// own red, whichever seat controls the grant. The priority prompt labels
/// every engine mana row, and submitting a granted row taps the land for that
/// one mana. A printed ability of the same color keeps its single printed
/// row, a removed grant removes its row, and stale or conflicting evidence
/// keeps the complete prompt unsupported.
#[cfg(all(test, feature = "eternal-fixtures"))]
#[test]
fn land_type_grant_mana_has_a_fixed_seat_human_prompt() {
    use crate::engine::{self, Action, Decision};
    use crate::ids::PlayerId;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::policy_surface_v5::PolicySurfaceV5;
    use crate::rl::{legal_action_candidates_v1, observe_policy_v6};
    use crate::surface::{SurfaceAction, SurfaceDecision};

    const URBORG: &str = "Urborg, Tomb of Yawgmoth";
    const YAVIMAYA: &str = "Yavimaya, Cradle of Growth";
    const MOUNTAIN: &str = "Mountain";
    const CRYPT: &str = "Blood Crypt";
    const B: ManaColor = ManaColor::B;
    const G: ManaColor = ManaColor::G;
    const R: ManaColor = ManaColor::R;
    /// The grants (true: the human controls it), a further land of the human,
    /// and the mana of each of the human's lands.
    type Case = (
        &'static [(&'static str, bool)],
        Option<&'static str>,
        &'static [(&'static str, &'static [ManaColor])],
    );
    let cases: [Case; 6] = [
        (&[(URBORG, false)], None, &[(MOUNTAIN, &[B, R])]),
        (&[(YAVIMAYA, false)], None, &[(MOUNTAIN, &[G, R])]),
        (
            &[(URBORG, true)],
            None,
            &[(MOUNTAIN, &[B, R]), (URBORG, &[B])],
        ),
        (
            &[(YAVIMAYA, true)],
            None,
            &[(MOUNTAIN, &[G, R]), (YAVIMAYA, &[G])],
        ),
        (
            &[(URBORG, true), (YAVIMAYA, false)],
            None,
            &[(MOUNTAIN, &[B, G, R]), (URBORG, &[B, G])],
        ),
        // Blood Crypt's printed {B} is its one black row; Yavimaya adds {G}.
        (
            &[(URBORG, false), (YAVIMAYA, true)],
            Some(CRYPT),
            &[
                (MOUNTAIN, &[B, G, R]),
                (YAVIMAYA, &[B, G]),
                (CRYPT, &[B, G, R]),
            ],
        ),
    ];

    for actor in [PlayerId::P0, PlayerId::P1] {
        let seat = actor.index();
        let human: PlayerSeatV1 = actor.into();
        // The human's next actual priority, its engine rows and observation.
        let issue = |state: &mut crate::state::GameState| {
            let decision = engine::advance_until_decision(state);
            assert!(
                matches!(decision, Decision::CastSpellOrPass { player, .. } if player == actor),
                "{decision:?}"
            );
            let rows =
                legal_action_candidates_v1(&SurfaceDecision::Decision(decision), state).unwrap();
            let actions = rows
                .iter()
                .map(|row| row.record.semantic.clone())
                .collect::<Vec<_>>();
            let observation =
                observe_policy_v6(state, &PolicySurfaceV5::new(), actor, 0, 0, 0, 1).unwrap();
            (rows, actions, observation)
        };
        let unsupported = |actions: &[A], observation: &ObservationV6| {
            matches!(
                super::visible::project_decision(observation, actions, human, 1),
                Err(Error::UnsupportedPrompt)
            )
        };
        for (grants, further, lands) in cases {
            let mut state = ready_state_for(actor);
            let mountain = put(&mut state, actor, MOUNTAIN, Zone::Battlefield);
            put(&mut state, actor.opponent(), MOUNTAIN, Zone::Battlefield);
            if let Some(name) = further {
                put(&mut state, actor, name, Zone::Battlefield);
            }
            let grant_ids = grants
                .iter()
                .map(|&(name, mine)| {
                    let controller = if mine { actor } else { actor.opponent() };
                    (
                        put(&mut state, controller, name, Zone::Battlefield),
                        controller,
                    )
                })
                .collect::<Vec<_>>();
            let base = state.clone();
            let (rows, actions, observation) = issue(&mut state);
            let (prompt, indices) =
                super::visible::project_decision(&observation, &actions, human, 1).unwrap();
            let handle = |name: &str| {
                prompt.state.public.battlefield[seat]
                    .iter()
                    .find(|card| card.stable.name == name)
                    .unwrap()
                    .stable
                    .handle
                    .clone()
            };
            let mut expected = vec!["Pass priority".to_string()];
            for &(name, colors) in lands {
                for &mana in colors {
                    expected.push(format!(
                        "Tap {name} [{}]: add 1 {{{}}}",
                        handle(name),
                        color(mana)
                    ));
                }
            }
            expected.sort();
            let labels = prompt
                .actions
                .iter()
                .map(|action| action.label.clone())
                .collect::<Vec<_>>();
            assert_eq!(labels, expected);
            // Each sorted label binds to the engine's own row for that land
            // and color, and the human cannot answer the other seat's prompt.
            for (action, &index) in prompt.actions.iter().zip(&indices) {
                let index = index as usize;
                match &actions[index] {
                    A::Pass { .. } => assert_eq!(action.label, "Pass priority"),
                    A::ActivateManaAbility {
                        actor: owner,
                        source,
                        mana_choice: Some(mana),
                        cost_target: None,
                    } => {
                        assert_eq!(*owner, human);
                        let card = observation.projection.surface.battlefield[seat]
                            .iter()
                            .find(|card| card.stable == *source)
                            .unwrap();
                        assert_eq!(
                            action.label,
                            format!(
                                "Tap {} [{}]: add 1 {{{}}}",
                                card.card_name,
                                handle(card.card_name.as_str()),
                                color(*mana)
                            )
                        );
                    }
                    other => panic!("{other:?}"),
                }
            }
            assert!(matches!(
                super::visible::project_decision(
                    &observation,
                    &actions,
                    actor.opponent().into(),
                    1
                ),
                Err(Error::NotHumanTurn)
            ));

            let visible = observation.projection.surface.battlefield[seat]
                .iter()
                .find(|card| card.card_name == MOUNTAIN)
                .unwrap()
                .clone();
            let theirs = observation.projection.surface.battlefield[1 - seat]
                .iter()
                .find(|card| card.card_name == MOUNTAIN)
                .unwrap()
                .stable
                .clone();
            for &(subtype, mana) in [
                (card_def::Subtype::Swamp, B),
                (card_def::Subtype::Forest, G),
            ]
            .iter()
            .filter(|(_, mana)| lands[0].1.contains(mana))
            {
                assert!(visible
                    .characteristics
                    .effective_subtype_ids
                    .contains(&subtype.stable_id()));
                let index = actions
                    .iter()
                    .position(|action| {
                        *action
                            == A::ActivateManaAbility {
                                actor: human,
                                source: visible.stable.clone(),
                                mana_choice: Some(mana),
                                cost_target: None,
                            }
                    })
                    .unwrap();
                assert_eq!(
                    rows[index].surface_action,
                    SurfaceAction::Action(Action::ActivateManaAbilityChoice(mountain, mana))
                );

                // Another color, a cost target, the opponent's Mountain or a
                // stale incarnation is no mana of this land's granted type.
                for actions in [
                    edited_mana_row(&actions, index, |_, choice, _| {
                        *choice = Some(ManaColor::W);
                    }),
                    edited_mana_row(&actions, index, |_, _, target| {
                        *target = Some(theirs.clone());
                    }),
                    edited_mana_row(&actions, index, |source, _, _| *source = theirs.clone()),
                    edited_mana_row(&actions, index, |source, _, _| {
                        source.zone_change_count += 1;
                    }),
                ] {
                    assert!(unsupported(&actions, &observation));
                }
                // A visibly tapped Mountain, one without the granted type, or
                // one that is not a land conflicts with the row.
                let conflicting = |edit: &dyn Fn(&mut crate::rl::CardPublicV2)| {
                    let mut conflicting = observation.clone();
                    edit(
                        conflicting.projection.surface.battlefield[seat]
                            .iter_mut()
                            .find(|card| card.card_name == MOUNTAIN)
                            .unwrap(),
                    );
                    conflicting
                };
                for observation in [
                    conflicting(&|card| card.tapped = true),
                    conflicting(&|card| {
                        card.characteristics
                            .effective_subtype_ids
                            .retain(|id| *id != subtype.stable_id());
                    }),
                    conflicting(&|card| card.characteristics.type_flags.land = false),
                ] {
                    assert!(unsupported(&actions, &observation));
                }

                // Submitting the human's row taps the Mountain for that one
                // mana and costs nothing else.
                let mut submitted = base.clone();
                let (rows, actions, _) = issue(&mut submitted);
                let row = actions
                    .iter()
                    .position(|action| {
                        matches!(action, A::ActivateManaAbility { source, mana_choice: Some(choice), .. }
                            if *source == visible.stable && *choice == mana)
                    })
                    .unwrap();
                let SurfaceAction::Action(action) = rows[row].surface_action.clone() else {
                    unreachable!();
                };
                let life = submitted.players[seat].life;
                engine::issue_and_step_for_test(&mut submitted, action).unwrap();
                assert!(submitted.objects.get(mountain).tapped);
                let pool = submitted.players[seat].mana_pool;
                assert_eq!(pool[mana.pool_index()], 1);
                assert_eq!(pool.iter().map(|&amount| u32::from(amount)).sum::<u32>(), 1);
                assert_eq!(submitted.players[seat].life, life);
            }

            // Removing each grant removes its row; the old row then conflicts.
            for &(grant, controller) in &grant_ids {
                let mut removed = base.clone();
                removed.players[controller.index()]
                    .battlefield
                    .retain(|&id| id != grant);
                removed.objects.get_mut(grant).zone = Zone::Graveyard;
                removed.players[controller.index()].graveyard.push(grant);
                let (_, after, observation) = issue(&mut removed);
                let lost = if removed.objects.get(grant).name == URBORG {
                    B
                } else {
                    G
                };
                let lost_by_mountain = |action: &A| {
                    matches!(action, A::ActivateManaAbility { source, mana_choice: Some(choice), .. }
                        if source.card_db_id == visible.stable.card_db_id
                            && source.controller == human
                            && *choice == lost)
                };
                assert!(!after.iter().any(&lost_by_mountain));
                assert!(super::visible::project_decision(&observation, &after, human, 1).is_ok());
                let mut stale = after.clone();
                stale.push(
                    actions
                        .iter()
                        .find(|action| lost_by_mountain(action))
                        .unwrap()
                        .clone(),
                );
                assert!(unsupported(&stale, &observation));
            }
        }
    }
}

/// The printed taps of the public cube's fast mana and the Monoliths'
/// untaps, on the human's real priority for either seat. Each failure group
/// has its own test, so a first run shows every group: fixed yields of
/// simple taps, both Monoliths with their untap rows, a counted simple
/// yield, counted rich amounts, and the two spending restrictions a runtime
/// hook adds.
#[cfg(all(test, feature = "eternal-fixtures"))]
mod printed_tap_mana_tests {
    use super::*;
    use crate::engine::{self, Action, Decision};
    use crate::ids::{ObjectId, PlayerId};
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::policy_surface_v5::PolicySurfaceV5;
    use crate::rl::{legal_action_candidates_v1, observe_policy_v6};
    use crate::state::GameState;
    use crate::surface::{SurfaceAction, SurfaceDecision};

    const MOUNTAIN: &str = "Mountain";
    const C: ManaColor = ManaColor::C;
    const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];

    /// The human's next actual priority: the engine's semantic rows, the
    /// engine action each row issues, and the human's observation.
    fn issue(
        state: &mut GameState,
        actor: PlayerId,
    ) -> (Vec<A>, Vec<Option<Action>>, ObservationV6) {
        let decision = engine::advance_until_decision(state);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { player, .. } if player == actor),
            "{decision:?}"
        );
        let rows = legal_action_candidates_v1(&SurfaceDecision::Decision(decision), state).unwrap();
        let actions = rows.iter().map(|row| row.record.semantic.clone()).collect();
        let engine_actions = rows
            .iter()
            .map(|row| match &row.surface_action {
                SurfaceAction::Action(action) => Some(action.clone()),
                _ => None,
            })
            .collect();
        let observation =
            observe_policy_v6(state, &PolicySurfaceV5::new(), actor, 0, 0, 0, 1).unwrap();
        (actions, engine_actions, observation)
    }

    /// Projects the human's complete issued prompt and checks it exactly:
    /// "Pass priority" and one label per expected row, where `SELF` in the
    /// template is the named permanent's visible name and handle. Each
    /// sorted label binds to the engine's own row of that permanent, and the
    /// other seat cannot answer the prompt. Returns each label's row.
    fn assert_prompt(
        actions: &[A],
        observation: &ObservationV6,
        actor: PlayerId,
        expected: &[(&str, &str)],
    ) -> Vec<(String, usize)> {
        let seat = actor.index();
        let human: PlayerSeatV1 = actor.into();
        let (prompt, indices) =
            super::super::visible::project_decision(observation, actions, human, 1).unwrap();
        let shown = |name: &str| {
            let card = prompt.state.public.battlefield[seat]
                .iter()
                .find(|card| card.stable.name == name)
                .unwrap_or_else(|| panic!("visible {name}"));
            format!("{name} [{}]", card.stable.handle)
        };
        let mut wanted = vec!["Pass priority".to_string()];
        for &(name, template) in expected {
            wanted.push(template.replace("SELF", &shown(name)));
        }
        wanted.sort();
        let labels = prompt
            .actions
            .iter()
            .map(|action| action.label.clone())
            .collect::<Vec<_>>();
        assert_eq!(labels, wanted);
        let mut rows = Vec::new();
        for (action, &index) in prompt.actions.iter().zip(&indices) {
            let index = index as usize;
            let named = |source: &CardStableRefV1| {
                observation.projection.surface.battlefield[seat]
                    .iter()
                    .find(|card| card.stable == *source)
                    .unwrap()
                    .card_name
                    .clone()
            };
            match &actions[index] {
                A::Pass { .. } => assert_eq!(action.label, "Pass priority"),
                A::ActivateManaAbility {
                    actor: owner,
                    source,
                    cost_target: None,
                    ..
                } => {
                    assert_eq!(*owner, human);
                    let prefix = format!("Tap {} [", named(source));
                    assert!(action.label.starts_with(&prefix), "{}", action.label);
                }
                A::ActivateAbility {
                    actor: owner,
                    source,
                    ability_index: 0,
                    granted_ability,
                    ..
                } => {
                    assert_eq!(*owner, human);
                    assert!(granted_ability.is_none());
                    let prefix = format!("Activate {} [", named(source));
                    assert!(action.label.starts_with(&prefix), "{}", action.label);
                }
                other => panic!("{other:?}"),
            }
            rows.push((action.label.clone(), index));
        }
        assert!(matches!(
            super::super::visible::project_decision(
                observation,
                actions,
                actor.opponent().into(),
                1
            ),
            Err(Error::NotHumanTurn)
        ));
        rows
    }

    /// Submits the human's real row of its permanent `name` (`object`)
    /// adding `mana`, from a fresh copy of `base`. The permanent is tapped
    /// and the human's life unchanged.
    fn submit(
        base: &GameState,
        actor: PlayerId,
        name: &str,
        object: ObjectId,
        mana: ManaColor,
    ) -> GameState {
        let seat = actor.index();
        let mut state = base.clone();
        let (actions, engine_actions, observation) = issue(&mut state, actor);
        let visible = observation.projection.surface.battlefield[seat]
            .iter()
            .find(|card| card.card_name == name)
            .unwrap()
            .stable
            .clone();
        // A row naming this color, else the source's one unnamed row.
        let rows_for = |named: Option<ManaColor>| {
            actions
                .iter()
                .enumerate()
                .filter(|(_, action)| {
                    matches!(action, A::ActivateManaAbility { source, mana_choice, cost_target: None, .. }
                        if *source == visible && *mana_choice == named)
                })
                .map(|(index, _)| index)
                .collect::<Vec<_>>()
        };
        let mut rows = rows_for(Some(mana));
        if rows.is_empty() {
            rows = rows_for(None);
        }
        assert_eq!(rows.len(), 1, "{name} {mana:?}: {actions:?}");
        let life = state.players[seat].life;
        engine::issue_and_step_for_test(&mut state, engine_actions[rows[0]].clone().unwrap())
            .unwrap();
        assert!(state.objects.get(object).tapped);
        assert_eq!(state.players[seat].life, life);
        state
    }

    /// The human's ordinary pool holds exactly `ordinary`, and its
    /// restricted pool exactly that many {C} units with that rule.
    fn assert_pool(
        state: &GameState,
        actor: PlayerId,
        ordinary: Option<(ManaColor, u32)>,
        restricted: Option<(usize, card_def::ManaSpendRestrictionDef)>,
    ) {
        let player = &state.players[actor.index()];
        let pool = player.mana_pool;
        let total = pool.iter().map(|&amount| u32::from(amount)).sum::<u32>();
        match ordinary {
            Some((mana, amount)) => {
                assert_eq!(u32::from(pool[mana.pool_index()]), amount, "{pool:?}");
                assert_eq!(total, amount, "{pool:?}");
            }
            None => assert_eq!(total, 0, "{pool:?}"),
        }
        let units = &player.restricted_mana_pool.0;
        match restricted {
            Some((amount, restriction)) => {
                assert_eq!(units.len(), amount, "{units:?}");
                assert!(
                    units
                        .iter()
                        .all(|unit| unit.color == C && unit.restriction == restriction),
                    "{units:?}"
                );
            }
            None => assert!(units.is_empty(), "{units:?}"),
        }
    }

    /// Advances to the next decision and checks it is `player`'s priority.
    fn next_priority(state: &mut GameState, player: PlayerId) {
        let decision = engine::advance_until_decision(state);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { player: next, .. } if next == player),
            "{decision:?}"
        );
    }

    #[test]
    fn canyon_and_grove_show_only_the_tap_and_life_cost_for_both_seats() {
        for actor in SEATS {
            for (name, colors) in [
                ("Sunbaked Canyon", [ManaColor::R, ManaColor::W]),
                ("Waterlogged Grove", [ManaColor::G, ManaColor::U]),
            ] {
                let mut state = ready_state_for(actor);
                let land = put(&mut state, actor, name, Zone::Battlefield);
                let (prompt, rows) = project(&mut state, actor);
                let shown = shown_in(&prompt, name, Zone::Battlefield);
                for mana in colors {
                    let label = format!("Tap {shown} and pay 1 life: add 1 {{{}}}", color(mana));
                    assert_eq!(
                        issued(&rows, &label),
                        Action::ActivateManaAbilityChoice(land, mana)
                    );
                }
            }
        }
    }

    // Sol Ring and Mana Crypt: "{T}: Add {C}{C}." Mana Vault: "{T}: Add
    // {C}{C}{C}." Mountain is the ordinary control.
    #[test]
    fn fixed_yield_rocks_label_their_printed_amounts_for_both_seats() {
        for actor in SEATS {
            for (name, amount) in [("Sol Ring", 2), ("Mana Crypt", 2), ("Mana Vault", 3)] {
                let mut state = ready_state_for(actor);
                let rock = put(&mut state, actor, name, Zone::Battlefield);
                let mountain = put(&mut state, actor, MOUNTAIN, Zone::Battlefield);
                put(&mut state, actor.opponent(), MOUNTAIN, Zone::Battlefield);
                let base = state.clone();
                let (actions, _, observation) = issue(&mut state, actor);
                let template = format!("Tap SELF: add {amount} {{C}}");
                assert_prompt(
                    &actions,
                    &observation,
                    actor,
                    &[(name, template.as_str()), (MOUNTAIN, "Tap SELF: add 1 {R}")],
                );
                let after = submit(&base, actor, name, rock, C);
                assert_pool(&after, actor, Some((C, amount)), None);
                let after = submit(&base, actor, MOUNTAIN, mountain, ManaColor::R);
                assert_pool(&after, actor, Some((ManaColor::R, 1)), None);
            }
        }
    }

    // Basalt Monolith: "{T}: Add {C}{C}{C}." and "{3}: Untap this artifact."
    // Grim Monolith: "{T}: Add {C}{C}{C}." and "{4}: Untap this artifact."
    // Four floating {C} make each untap affordable from the pool, so the
    // untapped Monolith's complete prompt offers both rows. The tap adds
    // three; each untap spends its own cost from the pool, and resolving it
    // untaps that Monolith after its tap. Forensic Gadgeteer lowers that cost
    // by {1} and Zirda, the Dawnwaker by {2}. The label keeps the printed cost
    // and says that it is the printed one.
    #[test]
    fn monoliths_label_their_tap_and_untap_rows_for_both_seats() {
        const GADGETEER: &str = "Forensic Gadgeteer";
        const ZIRDA: &str = "Zirda, the Dawnwaker";
        for actor in SEATS {
            let seat = actor.index();
            // (Monolith, printed cost, card that lowers it, cost charged)
            for (name, untap, reducer, charged) in [
                ("Basalt Monolith", 3, None, 3),
                ("Grim Monolith", 4, None, 4),
                ("Basalt Monolith", 3, Some(GADGETEER), 2),
                ("Grim Monolith", 4, Some(GADGETEER), 3),
                ("Basalt Monolith", 3, Some(ZIRDA), 1),
                ("Grim Monolith", 4, Some(ZIRDA), 2),
            ] {
                let floating = 4;
                let mut state = ready_state_for(actor);
                let monolith = put(&mut state, actor, name, Zone::Battlefield);
                if let Some(reducer) = reducer {
                    // Tapped, so that Zirda's own ability is not offered.
                    let reducer = put(&mut state, actor, reducer, Zone::Battlefield);
                    state.objects.get_mut(reducer).tapped = true;
                }
                put(&mut state, actor.opponent(), MOUNTAIN, Zone::Battlefield);
                state.players[seat].mana_pool[C.pool_index()] = floating;
                let base = state.clone();
                let floating = u32::from(floating);
                let untap_template = format!(
                    "Activate SELF: pay {{{untap}}} (printed cost, other cards can change it): untap SELF"
                );
                let untap_label = |rows: &[(String, usize)]| {
                    rows.iter()
                        .find(|(label, _)| label.starts_with("Activate "))
                        .unwrap()
                        .1
                };
                // Announces the untap row of this exact prompt, checking the
                // engine action is the Monolith's own ability. The
                // announcement only stages it. The human's next priority
                // follows its payment from the pool and its stack entry, and
                // after one pass by each player it resolves.
                let activate = |state: &mut GameState,
                                engine_actions: &[Option<Action>],
                                row: usize,
                                pool_before: u32| {
                    assert!(matches!(
                        engine_actions[row],
                        Some(Action::ActivateAbility(source, 0)) if source == monolith
                    ));
                    let tapped = state.objects.get(monolith).tapped;
                    let life = state.players[seat].life;
                    engine::issue_and_step_for_test(state, engine_actions[row].clone().unwrap())
                        .unwrap();
                    let pending = state.engine.pending_activation.as_ref().unwrap();
                    assert_eq!(
                        (pending.source, pending.controller, pending.ability_index),
                        (monolith, actor, 0)
                    );
                    assert!(state.stack.is_empty());
                    assert_eq!(state.objects.get(monolith).tapped, tapped);
                    assert_eq!(state.players[seat].life, life);
                    assert_pool(state, actor, Some((C, pool_before)), None);

                    next_priority(state, actor);
                    assert!(state.engine.pending_activation.is_none());
                    assert_eq!(state.stack.len(), 1);
                    assert_eq!(state.stack[0].source, monolith);
                    assert_eq!(state.objects.get(monolith).tapped, tapped);
                    assert_eq!(state.players[seat].life, life);
                    assert_pool(state, actor, Some((C, pool_before - charged)), None);

                    engine::issue_and_step_for_test(state, Action::Pass).unwrap();
                    next_priority(state, actor.opponent());
                    assert_eq!(state.stack.len(), 1);
                    engine::issue_and_step_for_test(state, Action::Pass).unwrap();
                    next_priority(state, actor);
                    assert!(state.stack.is_empty());
                    assert!(!state.objects.get(monolith).tapped);
                    assert_eq!(state.players[seat].life, life);
                    assert_pool(state, actor, Some((C, pool_before - charged)), None);
                };

                // Untapped: the complete prompt has the tap and the untap.
                let mut state = base.clone();
                let (actions, engine_actions, observation) = issue(&mut state, actor);
                let rows = assert_prompt(
                    &actions,
                    &observation,
                    actor,
                    &[
                        (name, "Tap SELF: add 3 {C}"),
                        (name, untap_template.as_str()),
                    ],
                );
                let row = untap_label(&rows);
                activate(&mut state, &engine_actions, row, floating);

                // The tap adds three to the floating four.
                let tapped = submit(&base, actor, name, monolith, C);
                assert_pool(&tapped, actor, Some((C, floating + 3)), None);

                // Tapped: the complete prompt has only the untap, which
                // untaps it.
                let mut state = tapped;
                let (actions, engine_actions, observation) = issue(&mut state, actor);
                let rows = assert_prompt(
                    &actions,
                    &observation,
                    actor,
                    &[(name, untap_template.as_str())],
                );
                let row = untap_label(&rows);
                activate(&mut state, &engine_actions, row, floating + 3);
            }
        }
    }

    // Tolarian Academy: "{T}: Add {U} for each artifact you control." The
    // opponent's artifact is not counted. Zero artifacts add nothing.
    #[test]
    fn tolarian_academy_labels_blue_for_each_artifact_you_control_for_both_seats() {
        const ACADEMY: &str = "Tolarian Academy";
        const ARTIFACT: &str = "Myr Enforcer";
        for actor in SEATS {
            for artifacts in [0_u32, 1, 3, 8, 9] {
                let mut state = ready_state_for(actor);
                let academy = put(&mut state, actor, ACADEMY, Zone::Battlefield);
                for _ in 0..artifacts {
                    put(&mut state, actor, ARTIFACT, Zone::Battlefield);
                }
                put(&mut state, actor.opponent(), ARTIFACT, Zone::Battlefield);
                let mountain = put(&mut state, actor, MOUNTAIN, Zone::Battlefield);
                let base = state.clone();
                let (actions, _, observation) = issue(&mut state, actor);
                assert_prompt(
                    &actions,
                    &observation,
                    actor,
                    &[
                        (ACADEMY, "Tap SELF: add {U} for each artifact you control"),
                        (MOUNTAIN, "Tap SELF: add 1 {R}"),
                    ],
                );
                let after = submit(&base, actor, ACADEMY, academy, ManaColor::U);
                assert_pool(&after, actor, Some((ManaColor::U, artifacts)), None);
                let after = submit(&base, actor, MOUNTAIN, mountain, ManaColor::R);
                assert_pool(&after, actor, Some((ManaColor::R, 1)), None);
            }
        }
    }

    // Gaea's Cradle: "{T}: Add {G} for each creature you control." Everflowing
    // Chalice: "{T}: Add {C} for each charge counter on this artifact." Both
    // are offered, and add nothing, at zero.
    #[test]
    fn cradle_and_chalice_label_their_counting_rules_for_both_seats() {
        const CRADLE: &str = "Gaea's Cradle";
        const CREATURE: &str = "Guardian of the Guildpact";
        const CHALICE: &str = "Everflowing Chalice";
        for actor in SEATS {
            for count in [0, 1, 3] {
                let mut state = ready_state_for(actor);
                let cradle = put(&mut state, actor, CRADLE, Zone::Battlefield);
                for _ in 0..count {
                    put(&mut state, actor, CREATURE, Zone::Battlefield);
                }
                put(&mut state, actor.opponent(), CREATURE, Zone::Battlefield);
                let base = state.clone();
                let (actions, _, observation) = issue(&mut state, actor);
                assert_prompt(
                    &actions,
                    &observation,
                    actor,
                    &[(CRADLE, "Tap SELF: add {G} for each creature you control")],
                );
                let after = submit(&base, actor, CRADLE, cradle, ManaColor::G);
                assert_pool(&after, actor, Some((ManaColor::G, count)), None);

                let mut state = ready_state_for(actor);
                let chalice = put(&mut state, actor, CHALICE, Zone::Battlefield);
                state.objects.get_mut(chalice).counters.charge = i32::try_from(count).unwrap();
                put(&mut state, actor.opponent(), MOUNTAIN, Zone::Battlefield);
                let base = state.clone();
                let (actions, _, observation) = issue(&mut state, actor);
                assert_prompt(
                    &actions,
                    &observation,
                    actor,
                    &[(CHALICE, "Tap SELF: add {C} for each charge counter on SELF")],
                );
                let after = submit(&base, actor, CHALICE, chalice, C);
                assert_pool(&after, actor, Some((C, count)), None);
            }
        }
    }

    // Mishra's Workshop: "{T}: Add {C}{C}{C}. Spend this mana only to cast
    // artifact spells." Under the opponent's Urborg, Tomb of Yawgmoth it is
    // also a Swamp, whose granted {B} is one unrestricted mana. The Mightstone
    // and Weakstone: "{T}: Add {C}{C}. This mana can't be spent to cast
    // nonartifact spells." Its mana still pays for abilities.
    #[test]
    fn workshop_and_mightstone_labels_carry_their_spending_rules_for_both_seats() {
        use card_def::ManaSpendRestrictionDef as R;
        const WORKSHOP: &str = "Mishra's Workshop";
        const MIGHTSTONE: &str = "The Mightstone and Weakstone";
        for actor in SEATS {
            let mut state = ready_state_for(actor);
            let workshop = put(&mut state, actor, WORKSHOP, Zone::Battlefield);
            put(
                &mut state,
                actor.opponent(),
                "Urborg, Tomb of Yawgmoth",
                Zone::Battlefield,
            );
            let base = state.clone();
            let (actions, _, observation) = issue(&mut state, actor);
            assert_prompt(
                &actions,
                &observation,
                actor,
                &[
                    (
                        WORKSHOP,
                        "Tap SELF: add 3 {C}, spend only to cast artifact spells",
                    ),
                    (WORKSHOP, "Tap SELF: add 1 {B}"),
                ],
            );
            let after = submit(&base, actor, WORKSHOP, workshop, C);
            assert_pool(&after, actor, None, Some((3, R::ArtifactSpellV1)));
            let after = submit(&base, actor, WORKSHOP, workshop, ManaColor::B);
            assert_pool(&after, actor, Some((ManaColor::B, 1)), None);

            let mut state = ready_state_for(actor);
            let stone = put(&mut state, actor, MIGHTSTONE, Zone::Battlefield);
            let mountain = put(&mut state, actor, MOUNTAIN, Zone::Battlefield);
            let base = state.clone();
            let (actions, _, observation) = issue(&mut state, actor);
            assert_prompt(
                &actions,
                &observation,
                actor,
                &[
                    (
                        MIGHTSTONE,
                        "Tap SELF: add 2 {C}, can't be spent to cast nonartifact spells but can pay for abilities",
                    ),
                    (MOUNTAIN, "Tap SELF: add 1 {R}"),
                ],
            );
            let after = submit(&base, actor, MIGHTSTONE, stone, C);
            assert_pool(&after, actor, None, Some((2, R::PowerstoneV1)));
            let after = submit(&base, actor, MOUNTAIN, mountain, ManaColor::R);
            assert_pool(&after, actor, Some((ManaColor::R, 1)), None);
        }
    }

    type Prompt = super::super::visible::HumanDecisionV1;

    /// The human's complete projected prompt at its next actual decision,
    /// each sorted label with the engine action its row issues. The other
    /// seat cannot answer that prompt.
    fn project(state: &mut GameState, actor: PlayerId) -> (Prompt, Vec<(String, Action)>) {
        let decision = engine::advance_until_decision(state);
        let rows = legal_action_candidates_v1(&SurfaceDecision::Decision(decision), state).unwrap();
        let actions = rows
            .iter()
            .map(|row| row.record.semantic.clone())
            .collect::<Vec<_>>();
        let observation =
            observe_policy_v6(state, &PolicySurfaceV5::new(), actor, 0, 0, 0, 1).unwrap();
        let (prompt, indices) =
            super::super::visible::project_decision(&observation, &actions, actor.into(), 1)
                .unwrap();
        assert!(matches!(
            super::super::visible::project_decision(
                &observation,
                &actions,
                actor.opponent().into(),
                1
            ),
            Err(Error::NotHumanTurn)
        ));
        let mapped = prompt
            .actions
            .iter()
            .zip(&indices)
            .map(
                |(action, &index)| match &rows[index as usize].surface_action {
                    SurfaceAction::Action(issued) => (action.label.clone(), issued.clone()),
                    _ => panic!("{}", action.label),
                },
            )
            .collect();
        (prompt, mapped)
    }

    /// The prompt's labels are exactly `expected`, in sorted order.
    fn assert_labels(rows: &[(String, Action)], expected: &[String]) {
        let mut wanted = expected.to_vec();
        wanted.sort();
        let labels = rows
            .iter()
            .map(|(label, _)| label.clone())
            .collect::<Vec<_>>();
        assert_eq!(labels, wanted);
    }

    /// The engine action of the row labelled `label`.
    fn issued(rows: &[(String, Action)], label: &str) -> Action {
        rows.iter()
            .find(|(shown, _)| shown == label)
            .unwrap_or_else(|| panic!("{label}: {rows:?}"))
            .1
            .clone()
    }

    /// The one card named `name` in `zone` that the prompt shows, as its
    /// labels name it.
    fn shown_in(prompt: &Prompt, name: &str, zone: Zone) -> String {
        let public = &prompt.state.public;
        let library = prompt
            .state
            .extensions
            .decision_local_library
            .iter()
            .flat_map(|search| &search.cards)
            .map(|card| &card.stable);
        let cards = public
            .battlefield
            .iter()
            .chain(&public.graveyards)
            .flatten()
            .map(|card| &card.stable)
            .chain(library)
            .filter(|card| card.name == name && card.zone == zone)
            .collect::<Vec<_>>();
        assert_eq!(cards.len(), 1, "{name} {zone:?}");
        format!("{name} [{}]", cards[0].handle)
    }

    /// No card in `hidden` is named anywhere in the projected prompt.
    fn assert_hidden(prompt: &Prompt, hidden: &[&str]) {
        let text = serde_json::to_string(prompt).unwrap();
        for name in hidden {
            assert!(!text.contains(name), "{name}: {text}");
        }
    }

    /// The ten fetchlands: "{T}, Pay 1 life, Sacrifice this land: Search
    /// your library for a <first> or <second> card, put it onto the
    /// battlefield, then shuffle."
    const FETCHLANDS: [(&str, &str, &str); 10] = [
        ("Arid Mesa", "Mountain", "Plains"),
        ("Bloodstained Mire", "Swamp", "Mountain"),
        ("Flooded Strand", "Plains", "Island"),
        ("Marsh Flats", "Plains", "Swamp"),
        ("Misty Rainforest", "Forest", "Island"),
        ("Polluted Delta", "Island", "Swamp"),
        ("Scalding Tarn", "Island", "Mountain"),
        ("Verdant Catacombs", "Swamp", "Forest"),
        ("Windswept Heath", "Forest", "Plains"),
        ("Wooded Foothills", "Mountain", "Forest"),
    ];

    fn fetch_label(source: &str, first: &str, second: &str) -> String {
        format!(
            "Activate {source}: tap {source}, pay 1 life, sacrifice {source}: search your library for a card with land type {first} or {second}, put it onto the battlefield, then shuffle"
        )
    }

    // All ten untapped fetchlands share one complete priority prompt, each
    // row naming both land types its own printed search takes. The frozen
    // effect description still refuses the program. Rows edited to another
    // ability, incarnation, card, zone or controller are refused.
    #[test]
    fn fetchlands_label_their_printed_search_for_both_seats() {
        for actor in SEATS {
            let seat = actor.index();
            let human: PlayerSeatV1 = actor.into();
            let mut state = ready_state_for(actor);
            for (name, _, _) in FETCHLANDS {
                put(&mut state, actor, name, Zone::Battlefield);
                let def = definition(&CardStableRefV1 {
                    arena_id: 0,
                    card_db_id: card_def::card_id_by_name(name).unwrap(),
                    owner: human,
                    controller: human,
                    zone: Zone::Battlefield,
                    zone_change_count: 0,
                })
                .unwrap();
                let [ability] = def.activated_abilities else {
                    panic!("{name}");
                };
                assert!(matches!(
                    describe_effect(&(ability.effect)()),
                    Err(Error::UnsupportedPrompt)
                ));
            }
            put(&mut state, actor.opponent(), MOUNTAIN, Zone::Battlefield);
            let base = state.clone();
            let (actions, engine_actions, observation) = issue(&mut state, actor);
            let templates =
                FETCHLANDS.map(|(name, first, second)| (name, fetch_label("SELF", first, second)));
            let expected = templates
                .iter()
                .map(|(name, template)| (*name, template.as_str()))
                .collect::<Vec<_>>();
            let rows = assert_prompt(&actions, &observation, actor, &expected);
            assert_eq!(rows.len(), FETCHLANDS.len() + 1);
            for (label, index) in &rows {
                if label != "Pass priority" {
                    assert!(matches!(
                        engine_actions[*index],
                        Some(Action::ActivateAbility(_, 0))
                    ));
                }
            }

            let visible = |name: &str| {
                observation.projection.surface.battlefield[seat]
                    .iter()
                    .find(|card| card.card_name == name)
                    .unwrap()
                    .stable
                    .clone()
            };
            let delta = visible("Polluted Delta");
            let tarn = visible("Scalding Tarn");
            assert!(actions.iter().any(
                |action| matches!(action, A::ActivateAbility { source, .. } if *source == delta)
            ));
            let refused = |edit: &dyn Fn(&mut CardStableRefV1, &mut u8)| {
                let edited = actions
                    .iter()
                    .cloned()
                    .map(|mut action| {
                        if let A::ActivateAbility {
                            source,
                            ability_index,
                            ..
                        } = &mut action
                        {
                            if *source == delta {
                                edit(source, ability_index);
                            }
                        }
                        action
                    })
                    .collect::<Vec<_>>();
                super::super::visible::project_decision(&observation, &edited, human, 1).err()
            };
            assert!(matches!(
                refused(&|_, index| *index = 1),
                Some(Error::UnsupportedPrompt)
            ));
            assert!(matches!(
                refused(&|source, _| source.zone = Zone::Graveyard),
                Some(Error::UnsupportedPrompt)
            ));
            assert!(matches!(
                refused(&|source, _| source.zone_change_count += 1),
                Some(Error::InvalidVisibleReference)
            ));
            assert!(matches!(
                refused(&|source, _| source.card_db_id = tarn.card_db_id),
                Some(Error::InvalidVisibleReference)
            ));
            assert!(matches!(
                refused(&|source, _| source.controller = actor.opponent().into()),
                Some(Error::InvalidVisibleReference)
            ));

            // Once the same Delta is tapped its incarnation and handle
            // stay visible but its printed tap cannot be paid. The engine
            // offers no Delta row, and the untapped row replayed beside
            // the genuine rows is refused.
            let object = base.players[seat]
                .battlefield
                .iter()
                .copied()
                .find(|&id| id.0 == delta.arena_id)
                .unwrap();
            let mut tapped = base.clone();
            tapped.objects.get_mut(object).tapped = true;
            let (live, _, tapped_view) = issue(&mut tapped, actor);
            assert!(tapped_view.projection.surface.battlefield[seat]
                .iter()
                .any(|card| card.stable == delta && card.tapped));
            assert!(!live.iter().any(|action| matches!(
                action,
                A::ActivateAbility { source, .. } if source.arena_id == delta.arena_id
            )));
            assert_eq!(live.len(), FETCHLANDS.len());
            assert!(super::super::visible::project_decision(&tapped_view, &live, human, 1).is_ok());
            let mut replay = live.clone();
            replay.extend(
                actions
                    .iter()
                    .filter(|action| {
                        matches!(action, A::ActivateAbility { source, .. } if *source == delta)
                    })
                    .cloned(),
            );
            assert_eq!(replay.len(), live.len() + 1);
            assert!(matches!(
                super::super::visible::project_decision(&tapped_view, &replay, human, 1),
                Err(Error::UnsupportedPrompt)
            ));
        }
    }

    // Polluted Delta with Watery Grave (a nonbasic Island Swamp), a basic
    // Island and Sacred Foundry (a Mountain Plains that never qualifies) in
    // its controller's library. Each real step is projected for the seat
    // that acts: the activation, its paid costs and stack entry, the
    // opponent's priority, the search, the fetched shockland's entry life
    // and the return to priority. Taking nothing is also followed.
    #[test]
    fn polluted_delta_activation_and_search_label_each_real_step_for_both_seats() {
        use crate::state::Target;
        const DELTA: &str = "Polluted Delta";
        const GRAVE: &str = "Watery Grave";
        const ISLAND: &str = "Island";
        const FOUNDRY: &str = "Sacred Foundry";
        for actor in SEATS {
            let seat = actor.index();
            let human: PlayerSeatV1 = actor.into();
            let mut state = ready_state_for(actor);
            let delta = put(&mut state, actor, DELTA, Zone::Battlefield);
            let grave = put(&mut state, actor, GRAVE, Zone::Library);
            let island = put(&mut state, actor, ISLAND, Zone::Library);
            let foundry = put(&mut state, actor, FOUNDRY, Zone::Library);
            put(&mut state, actor.opponent(), MOUNTAIN, Zone::Battlefield);
            let life = state.players[seat].life;

            // The human's priority offers the activation and a pass.
            let (prompt, rows) = project(&mut state, actor);
            let shown = shown_in(&prompt, DELTA, Zone::Battlefield);
            let activate = fetch_label(&shown, "Island", "Swamp");
            assert_labels(&rows, &[activate.clone(), "Pass priority".into()]);
            assert_eq!(issued(&rows, &activate), Action::ActivateAbility(delta, 0));
            assert_eq!(issued(&rows, "Pass priority"), Action::Pass);
            assert_hidden(&prompt, &[GRAVE, FOUNDRY]);
            // The actual activation semantic of this prompt, frozen before
            // its costs are paid.
            let (before, _, _) = issue(&mut state, actor);
            let frozen = before
                .iter()
                .find(|action| matches!(action, A::ActivateAbility { .. }))
                .unwrap()
                .clone();
            let original = match &frozen {
                A::ActivateAbility { source, .. } => source.clone(),
                other => panic!("{other:?}"),
            };
            assert_eq!(
                (original.zone, original.arena_id),
                (Zone::Battlefield, delta.0)
            );
            engine::issue_and_step_for_test(&mut state, issued(&rows, &activate)).unwrap();

            // Its costs are paid and it waits on the stack.
            let (prompt, rows) = project(&mut state, actor);
            assert_eq!(state.stack.len(), 1);
            assert_eq!(state.stack[0].source, delta);
            assert_eq!(state.objects.get(delta).zone, Zone::Graveyard);
            assert_eq!(state.players[seat].life, life - 1);
            assert_eq!(prompt.state.public.life_totals[seat], life - 1);
            assert!(prompt.state.public.battlefield[seat].is_empty());
            shown_in(&prompt, DELTA, Zone::Graveyard);
            let item = &prompt.state.public.stack[0];
            assert_eq!(prompt.state.public.stack.len(), 1);
            assert_eq!(item.source.name, DELTA);
            assert_eq!(item.controller, human);
            assert_eq!(item.stack_item_kind, StackItemKindV2::ActivatedAbility);
            assert_labels(&rows, &["Pass priority".into()]);
            assert_hidden(&prompt, &[GRAVE, FOUNDRY]);

            // The stack item keeps the frozen battlefield incarnation as
            // its source, so that handle stays visible while only the
            // graveyard incarnation is live. Replaying the pre-payment
            // activation beside the genuine pass is refused, and the
            // genuine prompt still projects.
            let (after, _, observation) = issue(&mut state, actor);
            let surface = &observation.projection.surface;
            assert_eq!(surface.stack[0].source, original);
            assert_eq!(item.source.zone, Zone::Battlefield);
            assert_ne!(
                format!("{DELTA} [{}]", item.source.handle),
                shown_in(&prompt, DELTA, Zone::Graveyard)
            );
            assert!(surface
                .battlefield
                .iter()
                .flatten()
                .all(|card| card.stable.arena_id != original.arena_id));
            assert!(surface.graveyards[seat].iter().any(|card| {
                card.stable.arena_id == original.arena_id
                    && card.stable.zone == Zone::Graveyard
                    && card.stable.zone_change_count != original.zone_change_count
            }));
            assert!(
                super::super::visible::project_decision(&observation, &after, human, 1).is_ok()
            );
            let mut replay = after.clone();
            replay.push(frozen.clone());
            assert!(matches!(
                super::super::visible::project_decision(&observation, &replay, human, 1),
                Err(Error::UnsupportedPrompt)
            ));
            engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();

            // The opponent sees the same stack item and passes.
            let (prompt, rows) = project(&mut state, actor.opponent());
            let mountain = shown_in(&prompt, MOUNTAIN, Zone::Battlefield);
            assert_labels(
                &rows,
                &[
                    "Pass priority".into(),
                    format!("Tap {mountain}: add 1 {{R}}"),
                ],
            );
            assert_eq!(prompt.state.public.stack.len(), 1);
            assert_eq!(prompt.state.public.stack[0].source.name, DELTA);
            assert_eq!(prompt.state.public.life_totals[seat], life - 1);
            assert!(prompt.state.extensions.decision_local_library.is_none());
            assert_hidden(&prompt, &[GRAVE, FOUNDRY]);
            engine::issue_and_step_for_test(&mut state, issued(&rows, "Pass priority")).unwrap();
            let searching = state;

            for take in [Some((grave, GRAVE)), Some((island, ISLAND)), None] {
                // The search offers each qualifying card and taking nothing.
                // Sacred Foundry is neither offered nor shown.
                let mut state = searching.clone();
                let (prompt, rows) = project(&mut state, actor);
                let source = shown_in(&prompt, DELTA, Zone::Graveyard);
                let search = prompt
                    .state
                    .extensions
                    .decision_local_library
                    .as_ref()
                    .unwrap();
                assert_eq!(search.chooser, human);
                assert_eq!(search.library_owner, human);
                let mut found = search
                    .cards
                    .iter()
                    .map(|card| card.stable.name.as_str())
                    .collect::<Vec<_>>();
                found.sort_unstable();
                assert_eq!(found, [ISLAND, GRAVE]);
                let select = |name| {
                    format!(
                        "Select {} for {source} (already selected 0; choose 0 to 1)",
                        shown_in(&prompt, name, Zone::Library)
                    )
                };
                let finish = format!("Finish selection for {source} with 0 selected");
                assert_labels(&rows, &[select(GRAVE), select(ISLAND), finish.clone()]);
                assert_eq!(
                    issued(&rows, &select(GRAVE)),
                    Action::ChooseEffectTarget(Target::Object(grave))
                );
                assert_eq!(
                    issued(&rows, &select(ISLAND)),
                    Action::ChooseEffectTarget(Target::Object(island))
                );
                assert_eq!(issued(&rows, &finish), Action::FinishEffectSelection);
                assert_hidden(&prompt, &[FOUNDRY]);
                let answer = match take {
                    Some((_, name)) => select(name),
                    None => finish,
                };
                // An independent reference of this search on a clone: only
                // the chosen card leaves the ordered library, then one
                // shuffle. Its unshuffled copy keeps the old randomness.
                let mut shuffled = state.clone();
                if let Some((object, _)) = take {
                    shuffled.players[seat]
                        .library
                        .retain(|&card| card != object);
                }
                let unshuffled = shuffled.clone();
                shuffled.shuffle_library(actor).unwrap();
                engine::issue_and_step_for_test(&mut state, issued(&rows, &answer)).unwrap();

                // The search ends with the fetched card on the battlefield,
                // the rest shuffled back, and the human at priority again.
                let settled = |state: &mut GameState, paid: i32, untapped: &[&str]| {
                    next_priority(state, actor);
                    let fetched = take.map(|(object, _)| object);
                    // The ordered library is the reference's, and the
                    // randomness advanced by exactly that one shuffle, even
                    // when the permutation is the identity. Each token is
                    // committed only on an isolated clone.
                    assert_eq!(state.players[seat].library, shuffled.players[seat].library);
                    let advanced = shuffled.preflight_library_shuffle(actor).unwrap();
                    assert!(state
                        .clone()
                        .commit_library_shuffle(actor, advanced)
                        .is_ok());
                    let stale = unshuffled.preflight_library_shuffle(actor).unwrap();
                    assert!(state.clone().commit_library_shuffle(actor, stale).is_err());
                    let mut library = state.players[seat].library.clone();
                    library.sort_unstable_by_key(|object| object.0);
                    let mut rest = [grave, island, foundry]
                        .into_iter()
                        .filter(|object| Some(*object) != fetched)
                        .collect::<Vec<_>>();
                    rest.sort_unstable_by_key(|object| object.0);
                    assert_eq!(library, rest);
                    assert_eq!(state.players[seat].life, life - 1 - paid);
                    assert!(state.stack.is_empty());
                    assert!(state.engine.pending_effect.is_none());
                    assert_eq!(state.objects.get(delta).zone, Zone::Graveyard);
                    let (prompt, rows) = project(state, actor);
                    assert!(prompt.state.extensions.decision_local_library.is_none());
                    assert!(prompt.state.known_library_cards.iter().all(Vec::is_empty));
                    assert_eq!(prompt.state.public.library_counts[seat], rest.len());
                    assert_eq!(prompt.state.public.life_totals[seat], life - 1 - paid);
                    assert_hidden(&prompt, &[FOUNDRY]);
                    let mut expected = vec!["Pass priority".to_string()];
                    if let Some((object, name)) = take {
                        assert_eq!(state.objects.get(object).zone, Zone::Battlefield);
                        let land = shown_in(&prompt, name, Zone::Battlefield);
                        let tapped = untapped.is_empty();
                        assert_eq!(state.objects.get(object).tapped, tapped);
                        assert_eq!(prompt.state.public.battlefield[seat].len(), 1);
                        assert_eq!(prompt.state.public.battlefield[seat][0].tapped, tapped);
                        for mana in untapped {
                            expected.push(format!("Tap {land}: add 1 {mana}"));
                        }
                    } else {
                        assert!(prompt.state.public.battlefield[seat].is_empty());
                    }
                    assert_labels(&rows, &expected);
                };
                match take {
                    Some((object, GRAVE)) => {
                        // Watery Grave's entry life fee is the existing
                        // shockland menu, shown with the land on the
                        // battlefield and the search finished.
                        let (prompt, rows) = project(&mut state, actor);
                        assert!(state.engine.pending_effect.is_none());
                        assert_eq!(state.objects.get(object).zone, Zone::Battlefield);
                        assert!(prompt.state.extensions.decision_local_library.is_none());
                        assert_eq!(prompt.state.public.library_counts[seat], 2);
                        let land = shown_in(&prompt, GRAVE, Zone::Battlefield);
                        assert!(!prompt.state.public.battlefield[seat][0].tapped);
                        assert_hidden(&prompt, &[FOUNDRY]);
                        let decline = format!("Do not pay 2 life for {land} (enters tapped)");
                        let pay = format!("Pay 2 life for {land} as it enters");
                        assert_labels(&rows, &[decline.clone(), pay.clone()]);
                        assert_eq!(issued(&rows, &decline), Action::ChooseEffectOption(0));
                        assert_eq!(issued(&rows, &pay), Action::ChooseEffectOption(1));
                        let mut declined = state.clone();
                        engine::issue_and_step_for_test(&mut declined, issued(&rows, &decline))
                            .unwrap();
                        settled(&mut declined, 0, &[]);
                        engine::issue_and_step_for_test(&mut state, issued(&rows, &pay)).unwrap();
                        settled(&mut state, 2, &["{B}", "{U}"]);
                    }
                    Some(_) => settled(&mut state, 0, &["{U}"]),
                    None => settled(&mut state, 0, &[]),
                }
            }
        }
    }
}

pub(super) fn label_v8(
    action: &A,
    observation: &crate::policy_observation_v8::ObservationV8,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    label_parts_v8(
        action,
        &super::life_ward_v8::ProjectionPartsV8::from(observation),
        handles,
        human,
    )
}

pub(super) fn label_parts_v8(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    if let Some(payment) = &observation.extensions.pending_ward_life_payment {
        let A::ChooseEffectBoolean {
            actor,
            source,
            value,
        } = action
        else {
            return Err(Error::UnsupportedPrompt);
        };
        let pending = observation
            .projection
            .surface
            .engine_context
            .pending_effect
            .as_ref()
            .ok_or(Error::UnsupportedPrompt)?;
        let Some(PendingEffectChoiceSemanticV4::Boolean {
            player, purpose, ..
        }) = &pending.choice
        else {
            return Err(Error::UnsupportedPrompt);
        };
        if *actor != human
            || *player != human
            || payment.payer != human
            || *purpose != BooleanChoicePurposeV4::PayCost
            || pending.source.as_ref() != Some(source)
            || observation.extensions.pending_ward_payment.is_some()
        {
            return Err(Error::UnsupportedPrompt);
        }
        let targeter = observation
            .projection
            .surface
            .stack
            .get(payment.targeting_stack_index as usize)
            .ok_or(Error::InvalidVisibleReference)?;
        if targeter.stack_index != payment.targeting_stack_index
            || !crate::policy_observation_v6::ward_payer_fits_v6(targeter.controller, human)
        {
            return Err(Error::InvalidVisibleReference);
        }
        return Ok(format!(
            "{} {} life for Ward from {}, which targets stack item #{} ({}){}",
            if *value { "Pay" } else { "Decline to pay" },
            payment.life,
            handles.name(source)?,
            payment.targeting_stack_index + 1,
            handles.name(&targeter.source)?,
            if *value {
                ""
            } else {
                "; Ward will attempt to counter that item"
            },
        ));
    }
    label_common(
        action,
        &LabelInput::from_parts_v8(observation),
        handles,
        human,
    )
}

/// Opt-in successor for the five next-printing labels. Facts are supplied by
/// the V59 owner; predecessor V8 callers never synthesize or reinterpret them.
pub(super) fn label_parts_v59(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
    facts: &crate::next_five_public_v59::FactsV59,
) -> Result<String, Error> {
    use crate::{
        next_five_public_v59 as public,
        rules_meaning_next_five_v59::{self as meaning, FamilyV59},
    };

    if facts.schema != public::SCHEMA
        || facts.producer_sha256 != public::producer_sha256()
        || facts.viewer != human
        || facts.meanings.len() != FamilyV59::ALL.len()
    {
        return Err(Error::UnsupportedPrompt);
    }
    for family in FamilyV59::ALL {
        let mut rows = facts.meanings.iter().filter(|row| row.family == family);
        let Some(row) = rows.next() else {
            return Err(Error::UnsupportedPrompt);
        };
        if rows.next().is_some()
            || meaning::validate(row).is_err()
            || row.producer_sha256 != meaning::producer_sha256()
        {
            return Err(Error::UnsupportedPrompt);
        }
    }
    let result = label_parts_next_five(action, observation, handles, human, facts);
    #[cfg(test)]
    if result.is_err() {
        eprintln!(
            "Human V59 label rejected action {:?}",
            std::mem::discriminant(action)
        );
    }
    result
}

pub(super) fn label_parts_call_v62(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
    complete: &crate::call_observation_v62::CallObservationV62,
) -> Result<String, Error> {
    // The private complete V61 menu builder validated this immutable envelope
    // before registering references. Do not hash the whole envelope per label.
    if complete.graveyard_return.viewer != human
        || observation.projection != &complete.common.common.projection
    {
        return Err(Error::InvalidVisibleReference);
    }
    label_parts_next_five(action, observation, handles, human, &complete.next_five)
}

pub(super) fn label_parts_end_turn_v68(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
    complete: &crate::end_turn_observation_v68::EndTurnObservationV68,
) -> Result<String, Error> {
    // The private complete V61 menu builder validated this immutable envelope
    // before registering references. Do not hash the whole envelope per label.
    if complete.graveyard_return.viewer != human
        || observation.projection != &complete.common.common.projection
    {
        return Err(Error::InvalidVisibleReference);
    }
    label_parts_next_five(action, observation, handles, human, &complete.next_five)
}

pub(super) fn label_parts_genesis_wave_v69(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
    complete: &crate::genesis_wave_observation_v69::GenesisWaveObservationV69,
) -> Result<String, Error> {
    // The private complete V61 menu builder validated this immutable envelope
    // before registering references. Do not hash the whole envelope per label.
    if complete.graveyard_return.viewer != human
        || observation.projection != &complete.common.common.projection
    {
        return Err(Error::InvalidVisibleReference);
    }
    label_parts_next_five(action, observation, handles, human, &complete.next_five)
}
pub(super) fn label_parts_vivien_v70(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
    complete: &crate::vivien_observation_v70::VivienObservationV70,
) -> Result<String, Error> {
    // The private complete V61 menu builder validated this immutable envelope
    // before registering references. Do not hash the whole envelope per label.
    if complete.graveyard_return.viewer != human
        || observation.projection != &complete.common.common.projection
    {
        return Err(Error::InvalidVisibleReference);
    }
    label_parts_next_five(action, observation, handles, human, &complete.next_five)
}
pub(super) fn label_parts_muldrotha_v71(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
    complete: &crate::muldrotha_observation_v71::MuldrothaObservationV71,
) -> Result<String, Error> {
    // The private complete V61 menu builder validated this immutable envelope
    // before registering references. Do not hash the whole envelope per label.
    if complete.graveyard_return.viewer != human
        || observation.projection != &complete.common.common.projection
    {
        return Err(Error::InvalidVisibleReference);
    }
    label_parts_next_five(action, observation, handles, human, &complete.next_five)
}

pub(super) fn label_parts_tinybones_v72(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
    complete: &crate::tinybones_observation_v72::TinybonesObservationV72,
) -> Result<String, Error> {
    // The private complete V61 menu builder validated this immutable envelope
    // before registering references. Do not hash the whole envelope per label.
    if complete.graveyard_return.viewer != human
        || observation.projection != &complete.common.common.projection
    {
        return Err(Error::InvalidVisibleReference);
    }
    label_parts_next_five(action, observation, handles, human, &complete.next_five)
}

pub(super) fn label_parts_liliana_v73(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
    complete: &crate::liliana_observation_v73::LilianaObservationV73,
) -> Result<String, Error> {
    // The private complete V61 menu builder validated this immutable envelope
    // before registering references. Do not hash the whole envelope per label.
    if complete.graveyard_return.viewer != human
        || observation.projection != &complete.common.common.projection
    {
        return Err(Error::InvalidVisibleReference);
    }
    label_parts_next_five(action, observation, handles, human, &complete.next_five)
}

pub(super) fn label_parts_chandra_v74(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
    complete: &crate::chandra_observation_v74::ChandraObservationV74,
) -> Result<String, Error> {
    // The private complete V61 menu builder validated this immutable envelope
    // before registering references. Do not hash the whole envelope per label.
    if complete.graveyard_return.viewer != human
        || observation.projection != &complete.common.common.projection
    {
        return Err(Error::InvalidVisibleReference);
    }
    label_parts_next_five(action, observation, handles, human, &complete.next_five)
}

pub(super) fn label_parts_kaito_v75(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
    complete: &crate::kaito_observation_v75::KaitoObservationV75,
) -> Result<String, Error> {
    // The private complete V61 menu builder validated this immutable envelope
    // before registering references. Do not hash the whole envelope per label.
    if complete.graveyard_return.viewer != human
        || observation.projection != &complete.common.common.projection
    {
        return Err(Error::InvalidVisibleReference);
    }
    label_parts_next_five(action, observation, handles, human, &complete.next_five)
}

pub(super) fn label_parts_graveyard_return_v61(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
    complete: &crate::graveyard_return_observation_v61::GraveyardReturnObservationV61,
) -> Result<String, Error> {
    // The private complete V61 menu builder validated this immutable envelope
    // before registering references. Do not hash the whole envelope per label.
    if complete.graveyard_return.viewer != human
        || observation.projection != &complete.common.common.projection
    {
        return Err(Error::InvalidVisibleReference);
    }
    label_parts_next_five(action, observation, handles, human, &complete.next_five)
}

fn successor_keyword_names(keywords: card_def::Keywords) -> Result<String, Error> {
    use card_def::Keywords as K;
    let known = [
        (K::FLYING, "flying"),
        (K::REACH, "reach"),
        (K::HASTE, "haste"),
        (K::VIGILANCE, "vigilance"),
        (K::TRAMPLE, "trample"),
        (K::FIRST_STRIKE, "first strike"),
        (K::DOUBLE_STRIKE, "double strike"),
        (K::DEATHTOUCH, "deathtouch"),
        (K::MENACE, "menace"),
        (K::DEFENDER, "defender"),
        (K::LIFELINK, "lifelink"),
        (K::HEXPROOF, "hexproof"),
        (K::INDESTRUCTIBLE, "indestructible"),
        (
            K::PROTECTION_FROM_MONOCOLORED,
            "protection from monocolored",
        ),
        (K::ISLANDWALK, "islandwalk"),
        (K::FLASH, "flash"),
        (K::CANT_BE_BLOCKED, "unblockability"),
        (K::TOXIC_1, "toxic 1"),
        (K::SHROUD, "shroud"),
        (K::PROTECTION_FROM_EVERYTHING, "protection from everything"),
        (K::INFECT, "infect"),
    ];
    let mask = known.iter().fold(0, |mask, (keyword, _)| mask | keyword.0);
    if keywords == K::NONE || keywords.0 & !mask != 0 {
        return Err(Error::UnsupportedPrompt);
    }
    Ok(known
        .iter()
        .filter_map(|(keyword, name)| keywords.has(*keyword).then_some(*name))
        .collect::<Vec<_>>()
        .join(", "))
}

// Pure inherited field mapping after the caller's distinct complete validator.
fn label_parts_next_five(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
    facts: &crate::next_five_public_v59::FactsV59,
) -> Result<String, Error> {
    use crate::{
        next_five_public_v59::{TargetV59, TriggerStageV59},
        optional_trigger_public_v1::{IdentityV1, ReferenceV1},
        rules_meaning_next_five_v59::FamilyV59,
    };
    if actor(action) != Some(human) {
        return Err(Error::NotHumanTurn);
    }

    if let A::ActivateAbility {
        source,
        ability_index,
        granted_ability,
        ..
    } = action
    {
        if granted_ability.is_none()
            && source.zone == Zone::Battlefield
            && source.controller == human
        {
            let def = definition(source)?;
            if def.capability == card_def::CardCapability::Full {
                if let Some(ability) = def.activated_abilities.get(usize::from(*ability_index)) {
                    if let EffectOp::GrantKeywordTargetUntilEndOfTurn { object, keyword } =
                        (ability.effect)()
                    {
                        if ability.activation_zone != source.zone {
                            return Err(Error::UnsupportedPrompt);
                        }
                        let name = handles.name(source)?;
                        return Ok(format!(
                            "Activate {name}: {}: grant {} to {} until end of turn{}",
                            activation_cost(ability.cost, &name)?,
                            successor_keyword_names(keyword)?,
                            effect_object(object)?,
                            if ability.sorcery_speed_only {
                                "; activate only as a sorcery"
                            } else {
                                ""
                            }
                        ));
                    }
                }
            }
        }
    }

    let ref_matches = |stable: &CardStableRefV1, public: &ReferenceV1| {
        matches!(&public.identity, IdentityV1::Known { card_id }
            if stable.card_db_id == *card_id)
            && stable.arena_id == public.object
            && stable.zone_change_count == public.generation
            && stable.owner == public.owner
            && stable.controller == public.controller
            && stable.zone == public.zone
    };
    // A Creature target remains the same legal target across a control change.
    // Goblin's quote captures the announcement controller, while its ordering
    // stage captures the target's resolution-time controller for the affected-
    // player menu. Bind those records by public incarnation and identity only.
    let target_incarnation_matches = |stable: &CardStableRefV1, public: &ReferenceV1| {
        matches!(&public.identity, IdentityV1::Known { card_id }
            if stable.card_db_id == *card_id)
            && stable.arena_id == public.object
            && stable.zone_change_count == public.generation
            && stable.owner == public.owner
            && stable.zone == public.zone
    };
    let stable_refs_match = |left: &CardStableRefV1, right: &CardStableRefV1| {
        left.arena_id == right.arena_id
            && left.card_db_id == right.card_db_id
            && left.owner == right.owner
            && left.controller == right.controller
            && left.zone == right.zone
            && left.zone_change_count == right.zone_change_count
    };
    let source_authorized = |source: &CardStableRefV1, family: FamilyV59| {
        facts
            .authorized
            .iter()
            .any(|row| row.family == family && ref_matches(source, &row.card))
    };
    let meaning_for = |source: &CardStableRefV1| {
        facts
            .meanings
            .iter()
            .find(|row| row.card_id == source.card_db_id)
    };
    let public_name = |reference: &ReferenceV1| -> Result<String, Error> {
        match &reference.identity {
            IdentityV1::Known { card_id } => handles.name(&CardStableRefV1 {
                arena_id: reference.object,
                card_db_id: *card_id,
                owner: reference.owner,
                controller: reference.controller,
                zone: reference.zone,
                zone_change_count: reference.generation,
            }),
            IdentityV1::FaceDown { .. } => Ok("the face-down permanent".into()),
        }
    };
    let target_name = |target: &TargetRefV1| -> Result<String, Error> {
        match target {
            TargetRefV1::Object { object } => handles.name(object),
            _ => Err(Error::UnsupportedPrompt),
        }
    };
    let root_matches = |source: &CardStableRefV1,
                        root: &crate::optional_trigger_public_v1::RootV1| {
        ref_matches(source, &root.original_source)
            || root
                .current_original_source
                .as_ref()
                .is_some_and(|current| ref_matches(source, current))
    };

    match action {
        A::ChooseTarget { source, target, .. }
            if meaning_for(source).is_some_and(|row| row.family == FamilyV59::Goblin)
                && source_authorized(source, FamilyV59::Goblin) =>
        {
            let name = target_name(target)?;
            let Some(cast) = facts
                .casts
                .iter()
                .find(|row| row.family == FamilyV59::Goblin && ref_matches(source, &row.source))
            else {
                return Err(Error::InvalidVisibleReference);
            };
            if !cast.payment_pending || cast.original_controller != human {
                return Err(Error::InvalidVisibleReference);
            }
            let x = cast.x.map_or_else(
                || "X is not selected yet".to_string(),
                |value| format!("X = {value}"),
            );
            return Ok(format!(
                "Choose {name} as the creature target for Goblin Negotiation ({x})"
            ));
        }
        A::ChooseTarget {
            actor,
            source,
            target,
            ..
        } if *actor == human
            && meaning_for(source).is_some_and(|row| row.family == FamilyV59::Replication)
            && facts.triggers.iter().any(|row| {
                row.family == FamilyV59::Replication
                    && row.stage == TriggerStageV59::Held
                    && row.source.captured_controller == human
                    && root_matches(source, &row.source)
            }) =>
        {
            let TargetRefV1::Object { object } = target else {
                return Err(Error::UnsupportedPrompt);
            };
            if object.controller != human || object.zone != Zone::Battlefield {
                return Err(Error::InvalidVisibleReference);
            }
            return Ok(format!(
                "Choose {} as another nonland permanent you control for the Extravagant Replication trigger",
                handles.name(object)?
            ));
        }
        A::ChooseEffectTarget {
            actor,
            source,
            target,
            selected_count,
            min_targets,
            max_targets,
        } if *actor == human
            && meaning_for(source).is_some_and(|row| row.family == FamilyV59::Replication) =>
        {
            let Some(copy) = facts.aura_copy.as_ref() else {
                return label_parts_v8(action, observation, handles, human);
            };
            if !copy.untargeted
                || copy.chooser != human
                || !root_matches(source, &copy.source)
                || *selected_count != 0
                || *min_targets != 1
                || *max_targets != 1
                || copy.remaining_count == 0
                || copy.accepted_host_awaiting_advance.is_some()
                || !copy.candidate_hosts.iter().any(|host| match target {
                    TargetRefV1::Object { object } => ref_matches(object, host),
                    _ => false,
                })
            {
                return Err(Error::InvalidVisibleReference);
            }
            let TargetRefV1::Object { object } = target else {
                return Err(Error::UnsupportedPrompt);
            };
            return Ok(format!(
                "Choose {} as an Aura host for the Extravagant Replication copy",
                handles.name(object)?
            ));
        }
        A::ChooseFullRangeCastXValueV59 {
            actor,
            source,
            x_value,
        } if *actor == human => {
            let cast = facts
                .casts
                .iter()
                .find(|row| row.family == FamilyV59::Goblin && ref_matches(source, &row.source))
                .ok_or(Error::InvalidVisibleReference)?;
            if !cast.payment_pending
                || cast.original_controller != human
                || cast.x.is_some()
                || facts.goblin_ordering.is_some()
            {
                return Err(Error::InvalidVisibleReference);
            }
            let [TargetV59::Object(target)] = cast.targets.as_slice() else {
                return Err(Error::InvalidVisibleReference);
            };
            return Ok(format!("Cast Goblin Negotiation with X = {x_value}, targeting {}; choose from the complete native range 0 through 65535", public_name(target)?));
        }
        A::ChooseEffectOption {
            actor,
            source,
            option_index,
            option_count,
        } if *actor == human
            && meaning_for(source).is_some_and(|row| row.family == FamilyV59::Goblin)
            && facts.goblin_ordering.is_none() =>
        {
            let Some(cast) = facts
                .casts
                .iter()
                .find(|row| row.family == FamilyV59::Goblin && ref_matches(source, &row.source))
            else {
                return Err(Error::InvalidVisibleReference);
            };
            if !cast.payment_pending
                || cast.original_controller != human
                || cast.x.is_some()
                || usize::from(*option_index) >= usize::from(*option_count)
            {
                return Err(Error::InvalidVisibleReference);
            }
            let [TargetV59::Object(target)] = cast.targets.as_slice() else {
                return Err(Error::InvalidVisibleReference);
            };
            return Ok(format!(
                "Cast Goblin Negotiation with X = {option_index}, targeting {}; it deals X damage and creates Goblins only for actual damage in excess of lethal after replacement and prevention",
                public_name(target)?
            ));
        }
        A::ChooseEffectOption {
            actor,
            source,
            option_index,
            option_count,
        } if *actor == human
            && meaning_for(source).is_some_and(|row| row.family == FamilyV59::Goblin)
            && facts.goblin_ordering.is_some() =>
        {
            let stage = facts.goblin_ordering.as_ref().unwrap();
            let Some(option) = facts.goblin_ordering_options.get(*option_index as usize) else {
                return Err(Error::InvalidVisibleReference);
            };
            let quote_matches = facts.goblin_quotes.iter().any(|quote| {
                quote.original_controller == stage.controller
                    && quote.original_x == stage.original_x
                    && quote.target_legal_now
                    && ref_matches(source, &quote.source)
                    && ref_matches(&stage.source, &quote.source)
                    && matches!(&quote.target, TargetV59::Object(target)
                        if target_incarnation_matches(&stage.target, target))
            });
            if stage.chooser != human
                || !quote_matches
                || !stable_refs_match(source, &stage.source)
                || usize::from(*option_count) != facts.goblin_ordering_options.len()
                || *option_count == 0
            {
                return Err(Error::InvalidVisibleReference);
            }
            let operation = match option.kind.as_str() {
                "multiplier" => "double the remaining damage",
                "barricade" => "prevent all remaining damage",
                "protection" => "prevent all remaining damage through protection",
                "shield" => "use the remaining damage shield",
                "color" => "apply color-based damage prevention",
                _ => return Err(Error::UnsupportedPrompt),
            };
            let shield = option
                .shield_remaining
                .map(|amount| format!(" ({amount} shield damage remains)"))
                .unwrap_or_default();
            return Ok(format!(
                "For Goblin Negotiation (X = {}), {operation} from {}{shield} against the {} remaining damage to {}",
                stage.original_x,
                handles.name(&option.source)?,
                stage.remaining_damage,
                handles.name(&stage.target)?
            ));
        }
        A::OrderTriggers {
            actor,
            pending_sources,
            order,
        } if *actor == human => {
            let mut sorted = order.clone();
            sorted.sort_unstable();
            if sorted != (0..order.len()).collect::<Vec<_>>()
                || pending_sources.len() != order.len()
                || pending_sources.len() < 2
            {
                return Err(Error::InvalidVisibleReference);
            }
            let held = facts
                .triggers
                .iter()
                .filter(|row| {
                    row.stage == TriggerStageV59::Held && row.source.captured_controller == human
                })
                .collect::<Vec<_>>();
            if held.len() != pending_sources.len() {
                return label_parts_v8(action, observation, handles, human);
            }
            let assigned = pending_sources
                .iter()
                .zip(&held)
                .map(|(source, row)| {
                    if !root_matches(source, &row.source) {
                        return Err(Error::InvalidVisibleReference);
                    }
                    Ok(*row)
                })
                .collect::<Result<Vec<_>, _>>()?;
            if assigned
                .iter()
                .any(|row| !matches!(row.family, FamilyV59::Replication | FamilyV59::Infernal))
            {
                return label_parts_v8(action, observation, handles, human);
            }
            let mut descriptions = Vec::with_capacity(order.len());
            for &position in order {
                let row = assigned
                    .get(position)
                    .ok_or(Error::InvalidVisibleReference)?;
                let source = pending_sources
                    .get(position)
                    .ok_or(Error::InvalidVisibleReference)?;
                let name = handles.name(source)?;
                let description = match row.family {
                    FamilyV59::Replication => {
                        if !row.targets.is_empty() {
                            return Err(Error::UnsupportedPrompt);
                        }
                        format!(
                            "{name} trigger: create a token copy of a nonland permanent you control"
                        )
                    }
                    FamilyV59::Infernal => {
                        let death = facts
                            .infernal_deaths
                            .iter()
                            .find(|death| {
                                death.source.original_source == row.source.original_source
                            })
                            .ok_or(Error::UnsupportedPrompt)?;
                        if !death.captured_not_demon || !death.collection_completed {
                            return Err(Error::UnsupportedPrompt);
                        }
                        if death.return_incarnation_available_now {
                            format!(
                                "{name} trigger: return the original non-token card from its owner's graveyard to the battlefield under its owner's control with two +1/+1 counters, entering as a Demon if that same incarnation is still there on resolution"
                            )
                        } else {
                            format!(
                                "{name} trigger: the original non-token card is no longer returnable from its owner's graveyard, so this trigger will do nothing"
                            )
                        }
                    }
                    _ => return Err(Error::UnsupportedPrompt),
                };
                descriptions.push(description);
            }
            return Ok(format!(
                "Put triggers on the stack from bottom to top (last resolves first): {}",
                descriptions.join("; then ")
            ));
        }
        _ => {}
    }

    label_parts_v8(action, observation, handles, human)
}

/// Opt-in label successor. Predecessor entry points never call this function.
pub(super) fn label_ooze_v11(
    action: &A,
    observation: &crate::policy_observation_v8::ObservationV8,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    if let A::ActivateAbility {
        source,
        ability_index,
        granted_ability,
        ..
    } = action
    {
        let (card_id, index) = granted_ability
            .as_ref()
            .map(|(donor, local)| (donor.card_db_id, u32::from(*local)))
            .unwrap_or((source.card_db_id, u32::from(*ability_index)));
        if crate::rules_meaning_ooze_v1::root_meaning(card_id, index).is_ok() {
            if actor(action) != Some(human) || source.zone != Zone::Battlefield {
                return Err(Error::UnsupportedPrompt);
            }
            let name = handles.name(source)?;
            return Ok(format!("Activate {name}: pay {{G}}: exile one target card from either graveyard; if it was a creature card before the move, put a +1/+1 counter on this same permanent and gain 1 life. You still gain life if this permanent has left the battlefield"));
        }
    }
    label_v8(action, observation, handles, human)
}

/// Definition-owned Sower opt-in. No predecessor entry point calls this.
pub(super) fn label_frenzied_v15(
    action: &A,
    observation: &crate::frenzied_public_v1::FrenziedObservationV1,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    if let A::ChooseEffectBoolean {
        actor,
        source,
        value,
    } = action
    {
        let rows: Vec<_> = observation
            .resolutions
            .iter()
            .filter(|row| row.phase == "optional_red_payment")
            .collect();
        if let [row] = rows.as_slice() {
            let pending = observation
                .projection
                .surface
                .engine_context
                .pending_effect
                .as_ref()
                .ok_or(Error::UnsupportedPrompt)?;
            let Some(PendingEffectChoiceSemanticV4::Boolean {
                player, purpose, ..
            }) = &pending.choice
            else {
                return Err(Error::UnsupportedPrompt);
            };
            if *actor != human
                || row.captured_payer != human
                || *player != human
                || *purpose != BooleanChoicePurposeV4::PayCost
                || source.arena_id != row.source_at_attack.arena_id
                || pending.controller != human
                || row.live_stack_index.is_none()
                || observation.extensions.pending_ward_life_payment.is_some()
                || observation.extensions.pending_ward_payment.is_some()
            {
                return Err(Error::UnsupportedPrompt);
            }
            let selector = crate::rules_meaning_frenzied_goblin_v1::live_selector()
                .map_err(|_| Error::UnsupportedPrompt)?;
            crate::rules_meaning_frenzied_goblin_v1::meaning(
                &selector,
                row.source_at_attack.card_db_id,
                0,
            )
            .map_err(|_| Error::UnsupportedPrompt)?;
            return Ok(format!(
                "{} {{R}} for {}: {}",
                if *value { "Pay" } else { "Decline to pay" },
                handles.name(&row.source_at_attack)?,
                if *value {
                    format!(
                        "{} cannot block until the next cleanup",
                        handles.name(&row.target_at_placement)?
                    )
                } else {
                    "do not install a restriction".into()
                }
            ));
        }
    }
    let parts = super::life_ward_v8::ProjectionPartsV8 {
        projection: &observation.projection,
        own_hand: &observation.own_hand,
        known_library_cards: &observation.known_library_cards,
        known_hand_cards: &observation.known_hand_cards,
        known_face_down_cards: &observation.known_face_down_cards,
        extensions: &observation.extensions,
    };
    label_parts_v8(action, &parts, handles, human)
}

pub(super) fn label_librarian_v20(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    let selected = match action {
        A::CastSpell { source, .. } if definition(source)?.name == "Mild-Mannered Librarian" => {
            Some((
                source,
                crate::rules_meaning_librarian_v1::RootV1::PrintedCreatureSpell,
            ))
        }
        A::ActivateAbility {
            source,
            ability_index,
            granted_ability,
            ..
        } if granted_ability.is_none() && definition(source)?.name == "Mild-Mannered Librarian" => {
            Some((
                source,
                crate::rules_meaning_librarian_v1::RootV1::PrintedActivation {
                    ability_index: u16::from(*ability_index),
                },
            ))
        }
        _ => None,
    };
    if let Some((source, root)) = selected {
        let selector = crate::rules_meaning_librarian_v1::live_selector()
            .map_err(|_| Error::UnsupportedPrompt)?;
        crate::rules_meaning_librarian_v1::meaning(&selector, source.card_db_id, root)
            .map_err(|_| Error::UnsupportedPrompt)?;
        if actor(action) != Some(human) {
            return Err(Error::UnsupportedPrompt);
        }
        return Ok(match root {
            crate::rules_meaning_librarian_v1::RootV1::PrintedCreatureSpell => format!(
                "Begin casting {} (printed cost {{G}}): a green 1/1 Human creature",
                handles.name(source)?
            ),
            crate::rules_meaning_librarian_v1::RootV1::PrintedActivation { .. } => {
                if source.zone != Zone::Battlefield {
                    return Err(Error::UnsupportedPrompt);
                }
                format!("Activate {} (printed cost {{3}}{{G}}; activate only once): replace its creature types with Werewolf and put two +1/+1 counters on the original permanent, then you draw a card. The captured controller draws even if the source departs. Payment consumes the once allowance even if countered", handles.name(source)?)
            }
        });
    }
    label_parts_v8(action, observation, handles, human)
}

pub(super) fn label_sower_v14(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    if let A::ActivateAbility {
        source,
        ability_index,
        granted_ability,
        ..
    } = action
    {
        if granted_ability.is_none() && definition(source)?.name == "Sower of Chaos" {
            let selector = crate::rules_meaning_sower_v1::live_selector_v1()
                .map_err(|_| Error::UnsupportedPrompt)?;
            crate::rules_meaning_sower_v1::meaning_v1(
                &selector,
                source.card_db_id,
                u16::from(*ability_index),
            )
            .map_err(|_| Error::UnsupportedPrompt)?;
            if actor(action) != Some(human) || source.zone != Zone::Battlefield {
                return Err(Error::UnsupportedPrompt);
            }
            return Ok(format!("Activate {}: pay {{2}}{{R}}; one target creature cannot block until the next cleanup. Control changes and ability removal do not end the restriction; this source need not remain on the battlefield", handles.name(source)?));
        }
    }
    label_parts_v8(action, observation, handles, human)
}

/// Definition-owned Heartfire label opt-in. Predecessors retain their refusal.
pub(super) fn label_heartfire_v12(
    action: &A,
    observation: &crate::policy_observation_v8::ObservationV8,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    if let A::ActivateAbility {
        source,
        ability_index,
        granted_ability,
        ..
    } = action
    {
        if granted_ability.is_none()
            && crate::rules_meaning_heartfire_v1::root_meaning(
                source.card_db_id,
                u32::from(*ability_index),
            )
            .is_ok()
        {
            if actor(action) != Some(human) || source.zone != Zone::Battlefield {
                return Err(Error::UnsupportedPrompt);
            }
            let name = handles.name(source)?;
            return Ok(format!("Activate {name}: pay {{R}} and sacrifice this permanent: it deals damage equal to its power as it left the battlefield to one target creature or planeswalker. Negative power deals no damage; use its captured controller, color and damage keywords"));
        }
    }
    label_v8(action, observation, handles, human)
}

#[cfg(test)]
#[test]
fn frozen_human_labels_refuse_heartfire_historical_damage_program() {
    assert_eq!(
        describe_effect(&EffectOp::StandardV1(
            crate::standard_cards_v1::StandardOpV1::SourceLastPowerDamageV1
        )),
        Err(Error::UnsupportedPrompt)
    );
}

pub(super) fn label_heartfire_history_v1(
    action: &A,
    observation: &crate::heartfire_history_v1::HeartfireHistoryObservationV1,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    if let A::ActivateAbility {
        source,
        ability_index,
        granted_ability,
        ..
    } = action
    {
        if granted_ability.is_none()
            && crate::rules_meaning_heartfire_v1::root_meaning(
                source.card_db_id,
                u32::from(*ability_index),
            )
            .is_ok()
        {
            if actor(action) != Some(human) || source.zone != Zone::Battlefield {
                return Err(Error::UnsupportedPrompt);
            }
            let name = handles.name(source)?;
            return Ok(format!("Activate {name}: pay {{R}} and sacrifice this permanent: it deals damage equal to its power as it left the battlefield to one target creature or planeswalker. Negative power deals no damage; use its captured controller, color and damage keywords"));
        }
    }
    label_common(
        action,
        &LabelInput::from_history(observation),
        handles,
        human,
    )
}

// The engine asks for the first controller's group. Other players' pending
// triggers may follow it in the public observation.
pub(super) fn trigger_order(
    pending: &[crate::rl::PendingTriggerSemanticV2],
    pending_sources: &[CardStableRefV1],
    order: &[usize],
    handles: &Handles,
    human: PlayerSeatV1,
    pauper_grants: Option<&[Option<CardStableRefV1>]>,
) -> Result<String, Error> {
    if pending_sources.len() != order.len()
        || pending_sources.len() < 2
        || pending.len() < order.len()
    {
        return Err(Error::UnsupportedPrompt);
    }
    let mut sorted = order.to_vec();
    sorted.sort_unstable();
    if !sorted.into_iter().eq(0..order.len()) {
        return Err(Error::UnsupportedPrompt);
    }
    let mut descriptions = Vec::new();
    let mut seen = Vec::new();
    for &index in order {
        let source = &pending_sources[index];
        let trigger = &pending[index];
        let grant = match pauper_grants {
            Some(grants) => grants.get(index).ok_or(Error::UnsupportedPrompt)?.as_ref(),
            None => None,
        };
        if trigger.source.as_ref() != Some(source)
            || trigger.controller != human
            || seen.contains(&(source, grant))
        {
            return Err(Error::UnsupportedPrompt);
        }
        seen.push((source, grant));
        descriptions.push(match (trigger.trigger_kind, grant) {
            (PendingTriggerKindV2::TriggeredAbility, None) => {
                format!("Trigger from {}", handles.name(source)?)
            }
            (PendingTriggerKindV2::TriggeredAbility, Some(rod)) => format!(
                "Trigger from {} granted by {}",
                handles.name(source)?,
                handles.name(rod)?
            ),
            (PendingTriggerKindV2::MadnessOffer, None)
                if pauper_grants.is_some()
                    && source.zone == Zone::Exile
                    && source.owner == human
                    && definition(source)?.madness_cost.is_some() =>
            {
                format!("Madness offer for {}", handles.name(source)?)
            }
            (PendingTriggerKindV2::MadnessOffer, _) => return Err(Error::UnsupportedPrompt),
        });
    }
    Ok(format!(
        "Put triggers on the stack from bottom to top (last resolves first): {}",
        descriptions.join("; then ")
    ))
}

fn label_common(
    action: &A,
    observation: &LabelInput<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    if actor(action) != Some(human) {
        return Err(Error::UnsupportedPrompt);
    }
    Ok(match action {
        A::Pass { .. } => "Pass priority".into(),
        A::PlayLand { source, .. } => {
            format!("Play {} as your land for the turn", handles.name(source)?)
        }
        A::CastSpell { source, .. } => format!("Begin casting {}", handles.name(source)?),
        A::TurnFaceUp { source, .. } => format!("Turn {} face up", handles.name(source)?),
        A::ActivateAbility {
            source,
            ability_index,
            granted_ability,
            ..
        } => {
            let def = definition(source)?;
            let ability = if let Some((donor, local)) = granted_ability.as_ref() {
                crate::standard_cards_v1::cauldron_ability_of(donor.card_db_id, *local)
            } else {
                def.activated_abilities
                    .get(*ability_index as usize)
                    .copied()
            }
            .ok_or(Error::UnsupportedPrompt)?;
            if ability.activation_zone != source.zone {
                return Err(Error::UnsupportedPrompt);
            }
            let name = handles.name(source)?;
            if granted_ability.is_none() {
                if let Some(cost) = monolith_untap_cost(def, &ability) {
                    return Ok(format!(
                        "Activate {name}: pay {} (printed cost, other cards can change it): untap {name}",
                        mana(cost)
                    ));
                }
                if let Some((first, second)) =
                    fetchland_land_types(def, source, *ability_index, &ability, observation, human)
                {
                    return Ok(format!(
                        "Activate {name}: tap {name}, pay 1 life, sacrifice {name}: search your library for a card with land type {first} or {second}, put it onto the battlefield, then shuffle"
                    ));
                }
            }
            format!(
                "Activate {name}: {}: {}{}",
                activation_cost(ability.cost, &name)?,
                describe_effect(&(ability.effect)())?,
                if ability.sorcery_speed_only {
                    "; activate only as a sorcery"
                } else {
                    ""
                }
            )
        }
        A::PlotSpell { source, .. } => {
            let cost = definition(source)?
                .plot_cost
                .ok_or(Error::UnsupportedPrompt)?;
            format!(
                "Plot {} for {} (exile it to cast on a later turn)",
                handles.name(source)?,
                mana(cost)
            )
        }
        A::ActivateReplacedManaAbilityV1 { .. } => return Err(Error::UnsupportedPrompt),
        A::ActivateLandTypeManaV1 {
            source,
            mana_choice,
            ..
        } => {
            format!(
                "Tap {}: add 1 {{{}}}",
                handles.name(source)?,
                color(*mana_choice)
            )
        }
        A::ActivateManaAbilityWithTwoCostTargetsV1 {
            source,
            mana_choice,
            cost_targets: [first, second],
            ..
        } => {
            format!(
                "Activate {} to add {{{}}} by tapping {} and {}",
                handles.name(source)?,
                color(*mana_choice),
                handles.name(first)?,
                handles.name(second)?
            )
        }
        A::ActivateManaAbility {
            source,
            mana_choice,
            cost_target,
            ..
        } => {
            let def = definition(source)?;
            #[cfg(feature = "popular-202612-fixtures")]
            if def.name == crate::popular_w07_v1::TABLET
                && *mana_choice == Some(ManaColor::R)
                && cost_target.is_none()
            {
                return Ok(format!(
                    "Tap {} to add {{R}}{{R}}. Spend this mana only to cast an instant or sorcery spell.",
                    handles.name(source)?
                ));
            }
            if let Some(choice) = passage_land_type_mana(
                source,
                *mana_choice,
                cost_target.as_ref(),
                observation,
                human,
            ) {
                return Ok(format!(
                    "Tap {}: add 1 {{{}}}",
                    handles.name(source)?,
                    color(choice)
                ));
            }
            if let Some(choice) = land_type_granted_mana(
                source,
                *mana_choice,
                cost_target.as_ref(),
                observation,
                human,
            ) {
                return Ok(format!(
                    "Tap {}: add 1 {{{}}}",
                    handles.name(source)?,
                    color(choice)
                ));
            }
            let choice = mana_choice
                .or_else(|| {
                    (def.mana_ability_choices.len() == 1).then(|| def.mana_ability_choices[0])
                })
                .ok_or(Error::UnsupportedPrompt)?;
            let chosen_color = observation
                .projection
                .surface
                .battlefield
                .iter()
                .flatten()
                .find(|card| card.stable == *source)
                .and_then(|card| card.chosen_color);
            let primary = def
                .primary_mana_ability_choices(chosen_color)
                .contains(&choice);
            let additional = if primary {
                None
            } else {
                def.additional_mana_abilities
                    .iter()
                    .find(|ability| ability.colors.contains(&choice))
            };
            let restricted = if primary || additional.is_some() {
                None
            } else {
                def.restricted_mana_abilities
                    .iter()
                    .find(|ability| ability.colors.contains(&choice))
            };
            if !primary && additional.is_none() && restricted.is_none() {
                return Err(Error::UnsupportedPrompt);
            }
            if let Some(restricted) = restricted {
                if cost_target.is_some() {
                    return Err(Error::UnsupportedPrompt);
                }
                let restriction = match restricted.restriction {
                    card_def::ManaSpendRestrictionDef::SpellWithSubtype(
                        card_def::Subtype::Angel,
                    ) => "spend this mana only to cast Angel spells",
                    _ => return Err(Error::UnsupportedPrompt),
                };
                return Ok(format!(
                    "Tap {}: add {{{}}}; {restriction}",
                    handles.name(source)?,
                    color(choice)
                ));
            }
            let (ability, extra_cost) = match additional {
                Some(additional) => (Some(additional.ability), Some(additional.mana_cost)),
                None => (def.mana_ability_def, None),
            };
            let source_name = handles.name(source)?;
            let (mut costs, amount, damage) = match ability {
                None => {
                    if cost_target.is_some() {
                        return Err(Error::UnsupportedPrompt);
                    }
                    let amount = stated_tap_yield(def).unwrap_or(ManaAbilityAmountDef::Fixed(1));
                    (
                        format!("Tap {source_name}"),
                        printed_mana_added(amount, choice, &source_name)?,
                        0,
                    )
                }
                Some(ability) => {
                    if !matches!(ability.amount, ManaAbilityAmountDef::Fixed(_))
                        && !stated_rich_amount(def, ability.amount)
                    {
                        return Err(Error::UnsupportedPrompt);
                    }
                    let amount = printed_mana_added(ability.amount, choice, &source_name)?;
                    let cost = match ability.cost {
                        ManaAbilityCostDef::TapSelf => format!("Tap {source_name}"),
                        ManaAbilityCostDef::SacrificeSelf => format!("Sacrifice {source_name}"),
                        ManaAbilityCostDef::TapAndSacrificeSelf => {
                            format!("Tap and sacrifice {source_name}")
                        }
                        ManaAbilityCostDef::PutMinus0Minus1CounterOnSelf => {
                            format!("Put a -0/-1 counter on {source_name}")
                        }
                        ManaAbilityCostDef::TapSelfAndOtherUntappedControlledCreature => {
                            format!(
                                "Tap {source_name} and {}",
                                handles
                                    .name(cost_target.as_ref().ok_or(Error::UnsupportedPrompt)?)?
                            )
                        }
                        // No object cost beyond the ability's own mana cost
                        // (Barrels of Blasting Jelly's "{1}: Add one mana of
                        // any color"); `extra_cost` below supplies the "pay"
                        // phrase, so this base clause stays empty.
                        ManaAbilityCostDef::None => String::new(),
                        ManaAbilityCostDef::TapSelfPayLife(life) => {
                            format!("Tap {source_name} and pay {life} life")
                        }
                        ManaAbilityCostDef::DiscardHandAndSacrificeSelfV1 => {
                            format!("Discard your hand and sacrifice {source_name}")
                        }
                        ManaAbilityCostDef::TapSelfSacrificeControlledCreatureV1 => {
                            format!(
                                "Tap {source_name} and sacrifice {}",
                                handles
                                    .name(cost_target.as_ref().ok_or(Error::UnsupportedPrompt)?)?
                            )
                        }
                        ManaAbilityCostDef::SacrificeControlledWithSubtypeV1(_) => {
                            format!(
                                "Sacrifice {}",
                                handles
                                    .name(cost_target.as_ref().ok_or(Error::UnsupportedPrompt)?)?
                            )
                        }
                        ManaAbilityCostDef::TapTwoControlledPermanentsWithSubtypeV1(_) => {
                            return Err(Error::UnsupportedPrompt);
                        }
                        ManaAbilityCostDef::TapSelfSacrificeControlledWithSubtypeV1(_) => {
                            format!(
                                "Tap {source_name} and sacrifice {}",
                                handles
                                    .name(cost_target.as_ref().ok_or(Error::UnsupportedPrompt)?)?
                            )
                        }
                        ManaAbilityCostDef::TapUntappedControlledArtifactV1 => {
                            format!(
                                "Tap {}",
                                handles
                                    .name(cost_target.as_ref().ok_or(Error::UnsupportedPrompt)?)?
                            )
                        }
                        ManaAbilityCostDef::NoneOwnTurnOnlyV1 => String::new(),
                    };
                    if !matches!(
                        ability.cost,
                        ManaAbilityCostDef::TapSelfAndOtherUntappedControlledCreature
                            | ManaAbilityCostDef::TapSelfSacrificeControlledCreatureV1
                            | ManaAbilityCostDef::SacrificeControlledWithSubtypeV1(_)
                            | ManaAbilityCostDef::TapSelfSacrificeControlledWithSubtypeV1(_)
                            | ManaAbilityCostDef::TapUntappedControlledArtifactV1
                    ) && cost_target.is_some()
                    {
                        return Err(Error::UnsupportedPrompt);
                    }
                    (cost, amount, ability.controller_damage)
                }
            };
            if let Some(extra) = extra_cost {
                if costs.is_empty() {
                    costs = format!("Pay {}", mana(extra));
                } else if extra != Cost::zero() {
                    costs.push_str(&format!("; pay {}", mana(extra)));
                }
            }
            let suffix = if damage == 0 {
                String::new()
            } else {
                format!("; it deals {damage} damage to you")
            };
            let restriction = if additional.is_none() {
                produced_mana_restriction(def)
            } else {
                ""
            };
            format!("{costs}: add {amount}{restriction}{suffix}")
        }
        A::ChooseTarget {
            source,
            remaining,
            target: chosen,
            ..
        } => {
            format!(
                "Target {} with {} ({remaining} target choices remaining)",
                target(chosen, handles, human)?,
                handles.name(source)?
            )
        }
        A::ChooseCostTarget {
            source,
            cost_kind,
            remaining,
            candidate,
            ..
        } => {
            let verb = match cost_kind {
                CostKind::SacrificeLands
                | CostKind::SacrificePermanents
                | CostKind::SacrificeCreatures
                | CostKind::SacrificeArtifacts => "Sacrifice",
                CostKind::DiscardCards => "Discard",
                CostKind::ExileFromGraveyard => "Exile from your graveyard",
                CostKind::ExileCraftMaterial => "Exile as craft material",
                CostKind::ExileFromHandV1 => "Exile from your hand",
                CostKind::TapPermanents => "Tap",
                CostKind::ReturnPermanentsToHand => "Return to its owner's hand",
                CostKind::ChooseCreatureOrRevealCreature => {
                    match observation
                        .pending_chosen_creature_cost
                        .as_ref()
                        .ok_or(Error::UnsupportedPrompt)?
                        .selected_zone
                    {
                        ChosenCreatureCostZoneV1::Battlefield => "Choose the creature",
                        ChosenCreatureCostZoneV1::Hand => "Reveal the creature card",
                    }
                }
                CostKind::PayLife | CostKind::RemoveCounters | CostKind::PutCounters => {
                    return Err(Error::UnsupportedPrompt)
                }
            };
            format!(
                "{verb} {} to pay for {} ({remaining} choices remaining)",
                handles.name(candidate)?,
                handles.name(source)?
            )
        }
        A::ChooseCastMode { source, mode, .. } => {
            let def = definition(source)?;
            let cost = match mode {
                CastMode::Normal => format!("pay the printed mana cost {}", mana(def.cost)),
                CastMode::Alternative => cost_components(
                    def.alt_cost
                        .as_ref()
                        .ok_or(Error::UnsupportedPrompt)?
                        .components,
                )?,
            };
            format!("For {}, {cost}", handles.name(source)?)
        }
        A::ChooseKicker { source, pay, .. } => {
            let cost = definition(source)?
                .kicker_cost
                .ok_or(Error::UnsupportedPrompt)?;
            format!(
                "{} the additional kicker cost {} for {}",
                if *pay { "Pay" } else { "Decline" },
                mana(cost),
                handles.name(source)?
            )
        }
        A::ChooseSpellMode {
            source,
            mode_index,
            mode_count,
            ..
        } => {
            let def = definition(source)?;
            let count = 1 + u8::from(def.mode2.is_some()) + u8::from(def.mode3.is_some());
            if count != *mode_count || *mode_index >= count {
                return Err(Error::UnsupportedPrompt);
            }
            let effect = match mode_index {
                0 => (def.spell_effect)().ok_or(Error::UnsupportedPrompt)?,
                1 => (def.mode2.as_ref().ok_or(Error::UnsupportedPrompt)?.effect)(),
                2 => (def.mode3.as_ref().ok_or(Error::UnsupportedPrompt)?.effect)(),
                _ => return Err(Error::UnsupportedPrompt),
            };
            // A choice between two additional costs (#715): both modes have
            // the same effect, so the label names the cost each one pays.
            match crate::eternal_cost_choice_v1::cost_words(def, *mode_index) {
                Some(cost) => format!(
                    "For {}, {cost} as its additional cost; {}",
                    handles.name(source)?,
                    describe_effect(&effect)?
                ),
                None => format!(
                    "For {}, {}",
                    handles.name(source)?,
                    describe_effect(&effect)?
                ),
            }
        }
        A::ChooseEffectOption {
            source,
            option_index,
            option_count,
            ..
        } => {
            let context = &observation.projection.surface.engine_context;
            if context.pending_effect.is_none()
                && *option_count == 2
                && *option_index < *option_count
                && crate::eternal_premodern_p2b_v1::is_thornscape(definition(source)?)
                && context.pending_cast.as_ref().is_some_and(|pending| {
                    pending.source.as_ref() == Some(source)
                        && pending.controller == human
                        && pending.kicked.is_some()
                        && pending.thornscape_white_kicker_v1.is_none()
                })
            {
                let payment = if *option_index == 1 { "Pay" } else { "Decline" };
                return Ok(format!(
                    "{payment} the additional kicker cost {} for {}",
                    mana(crate::eternal_premodern_p2b_v1::THORNSCAPE_WHITE_KICKER),
                    handles.name(source)?
                ));
            }
            if let Some(fee) = shockland_entry_life_fee(source, *option_count, observation, human)
                .or_else(|| passage_entry_life_fee(source, *option_count, observation, human))
            {
                return match *option_index {
                    0 => Ok(format!(
                        "Do not pay {fee} life for {} (enters tapped)",
                        handles.name(source)?
                    )),
                    1 if *option_count == 2 => Ok(format!(
                        "Pay {fee} life for {} as it enters",
                        handles.name(source)?
                    )),
                    _ => Err(Error::UnsupportedPrompt),
                };
            }
            if usize::from(*option_count) == PASSAGE_BASIC_LAND_TYPES.len()
                && passage_entry_card(source, observation, human).is_some()
            {
                let (_, land_type, _) = PASSAGE_BASIC_LAND_TYPES
                    .get(usize::from(*option_index))
                    .ok_or(Error::UnsupportedPrompt)?;
                return Ok(format!(
                    "Choose {land_type} as the basic land type of {}",
                    handles.name(source)?
                ));
            }
            let pending = context
                .pending_effect
                .as_ref()
                .ok_or(Error::UnsupportedPrompt)?;
            let Some(PendingEffectChoiceSemanticV4::Options {
                player,
                structural_path,
                option_count: count,
                creature_options,
            }) = &pending.choice
            else {
                return Err(Error::UnsupportedPrompt);
            };
            if pending.source.as_ref() != Some(source) || *player != human || count != option_count
            {
                return Err(Error::UnsupportedPrompt);
            }
            if let Some(options) = creature_options {
                let option = options
                    .get(*option_index as usize)
                    .ok_or(Error::UnsupportedPrompt)?;
                return Ok(format!("For {}, {}", handles.name(source)?, option.label()));
            }
            // The native delayed trigger validator authenticates this exact
            // paid source and its three options before public projection.
            // Its program is intentionally absent from the public DTO.
            if observation.resolving_trigger_sources.contains(&source)
                && definition(source)?.object_name == "Arcane Denial"
                && (definition(source)?.spell_effect)()
                    == Some(crate::eternal_e9b_v1::arcane_denial())
                && structural_path.is_empty()
                && *option_count == 3
                && *option_index < 3
            {
                return Ok(format!(
                    "For {}, draw {option_index} cards",
                    handles.name(source)?
                ));
            }
            let program = pending_program(source, structural_path, observation)?;
            if matches!(
                program,
                EffectOp::OfferAffectedPlayerSpellCopy {
                    affected: TargetRef::Target(0)
                }
            ) && structural_path == crate::engine::SPELL_COPY_CHOICE_PATH
                && *option_count == 2
            {
                return match *option_index {
                    0 => Ok(format!("Decline to copy {}", handles.name(source)?)),
                    1 => Ok(format!("Copy {}", handles.name(source)?)),
                    _ => Err(Error::UnsupportedPrompt),
                };
            }
            let EffectOp::Choice { options, .. } = program else {
                return Err(Error::UnsupportedPrompt);
            };
            if options.len() != *option_count as usize {
                return Err(Error::UnsupportedPrompt);
            }
            let selected = options
                .get(*option_index as usize)
                .ok_or(Error::UnsupportedPrompt)?;
            format!(
                "For {}, {}",
                handles.name(source)?,
                describe_effect(selected)?
            )
        }
        A::ChooseEffectTarget {
            source,
            target: chosen,
            selected_count,
            min_targets,
            max_targets,
            ..
        } => {
            format!("Select {} for {} (already selected {selected_count}; choose {min_targets} to {max_targets})", target(chosen, handles, human)?, handles.name(source)?)
        }
        A::FinishEffectSelection {
            source,
            selected_count,
            ..
        }
        | A::FinishTargetSelection {
            source,
            selected_count,
            ..
        } => {
            format!(
                "Finish selection for {} with {selected_count} selected",
                handles.name(source)?
            )
        }
        A::ChooseEffectColor {
            source,
            color: choice,
            ..
        } => format!(
            "Choose {{{}}} for {}",
            color(*choice),
            handles.name(source)?
        ),
        A::ChooseEffectBoolean { source, value, .. } => {
            let pending = observation
                .projection
                .surface
                .engine_context
                .pending_effect
                .as_ref()
                .ok_or(Error::UnsupportedPrompt)?;
            let Some(PendingEffectChoiceSemanticV4::Boolean {
                player,
                structural_path,
                purpose,
                ..
            }) = &pending.choice
            else {
                return Err(Error::UnsupportedPrompt);
            };
            if pending.source.as_ref() != Some(source) || *player != human {
                return Err(Error::UnsupportedPrompt);
            }
            if *purpose == BooleanChoicePurposeV4::Shuffle {
                return Ok(format!(
                    "{} your library for {}",
                    if *value { "Shuffle" } else { "Do not shuffle" },
                    handles.name(source)?
                ));
            }
            let Some(ward) = observation.pending_ward_payment.as_ref() else {
                if *purpose != BooleanChoicePurposeV4::PayCost {
                    return Err(Error::UnsupportedPrompt);
                }
                let EffectOp::MayPayManaThen {
                    player: PlayerRef::Controller,
                    colored,
                    generic,
                    then,
                } = pending_program(source, structural_path, observation)?
                else {
                    return Err(Error::UnsupportedPrompt);
                };
                if pending.controller != human {
                    return Err(Error::UnsupportedPrompt);
                }
                let mut cost = if generic == 0 {
                    String::new()
                } else {
                    format!("{{{generic}}}")
                };
                for c in colored {
                    cost.push_str(&format!("{{{}}}", color(c)));
                }
                if cost.is_empty() {
                    cost.push_str("{0}");
                }
                return Ok(format!(
                    "{} {cost} for {}{}{}",
                    if *value { "Pay" } else { "Decline to pay" },
                    handles.name(source)?,
                    if *value { ": " } else { "; do not " },
                    describe_effect(&then)?
                ));
            };
            if ward.payer != human {
                return Err(Error::UnsupportedPrompt);
            }
            let targeter = observation
                .projection
                .surface
                .stack
                .get(ward.targeting_stack_index as usize)
                .ok_or(Error::InvalidVisibleReference)?;
            format!(
                "{} {{{}}} for Ward from {}, which targets stack item #{} ({}){}",
                if *value { "Pay" } else { "Decline to pay" },
                ward.generic,
                handles.name(source)?,
                ward.targeting_stack_index + 1,
                handles.name(&targeter.source)?,
                if *value {
                    ""
                } else {
                    "; Ward will attempt to counter that item"
                }
            )
        }
        A::ChooseOptionalCostUse { use_cost, .. } => {
            format!(
                "{} the optional cost for {}{}",
                if *use_cost { "Pay" } else { "Decline" },
                handles.name(optional_source(observation)?)?,
                if *use_cost {
                    "; choose payment next"
                } else {
                    ""
                }
            )
        }
        A::ChooseOptionalCostWhich { choice, .. } => {
            let pending = observation
                .projection
                .surface
                .engine_context
                .pending_optional_cost
                .as_ref()
                .ok_or(Error::UnsupportedPrompt)?;
            let payment = match choice {
                OptionalCostChoice::Decline => "Decline payment".into(),
                OptionalCostChoice::Discard => format!("Discard {} cards", pending.discard_cards),
                OptionalCostChoice::SacrificeLand => {
                    format!("Sacrifice {} lands", pending.sacrifice_lands)
                }
                OptionalCostChoice::ReturnPermanent => {
                    "Return a permanent to its owner's hand".into()
                }
            };
            format!(
                "{payment} for {}",
                handles.name(optional_source(observation)?)?
            )
        }
        A::ChooseSpellCopyRetarget {
            source,
            change_target,
            ..
        } => format!(
            "{} for the copy of {}",
            if *change_target {
                "Choose a new target"
            } else {
                "Keep the inherited target"
            },
            handles.name(source)?
        ),
        A::ChooseSpellCopyPayment { source, pay, .. } => {
            let pending = observation
                .projection
                .surface
                .engine_context
                .pending_spell_copy
                .as_ref()
                .ok_or(Error::UnsupportedPrompt)?;
            if pending.player != human
                || pending.parent.as_ref() != Some(source)
                || pending.stage != SpellCopyStageV2::Payment
            {
                return Err(Error::UnsupportedPrompt);
            }
            let root = (definition(source)?.spell_effect)().ok_or(Error::UnsupportedPrompt)?;
            let EffectOp::Sequence(ops) = root else {
                return Err(Error::UnsupportedPrompt);
            };
            if !matches!(
                ops.last(),
                Some(EffectOp::OfferAffectedPlayerSpellCopy {
                    affected: TargetRef::Target(0)
                })
            ) {
                return Err(Error::UnsupportedPrompt);
            }
            format!(
                "{} {{R}}{{R}} for the option to copy {} (inherited target: {})",
                if *pay {
                    "Attempt to pay"
                } else {
                    "Decline to pay"
                },
                handles.name(source)?,
                target(&pending.inherited_target, handles, human)?
            )
        }
        A::ChooseMadnessCast { card, cast_it, .. } => {
            if *cast_it {
                let cost = definition(card)?
                    .madness_cost
                    .ok_or(Error::UnsupportedPrompt)?;
                format!(
                    "Cast {} for its madness cost {}",
                    handles.name(card)?,
                    mana(cost)
                )
            } else {
                format!(
                    "Decline madness; put {} into its owner's graveyard",
                    handles.name(card)?
                )
            }
        }
        A::Discard { cards, .. } => format!("Discard {}", names(cards, handles)?),
        A::DeclareAttackers { attackers, .. } => {
            format!("Declare attackers: {}", names(attackers, handles)?)
        }
        A::DeclareBlockersForAttacker {
            attacker, blockers, ..
        } => format!(
            "Block {} with {}",
            handles.name(attacker)?,
            names(blockers, handles)?
        ),
        A::ChooseAttackerInclusion {
            attacker, include, ..
        } => format!(
            "{} {}",
            if *include {
                "Attack with"
            } else {
                "Do not attack with"
            },
            handles.name(attacker)?
        ),
        A::ChooseBlockerInclusion {
            attacker,
            blocker,
            include,
            ..
        } => format!(
            "{} {} to block {}",
            if *include { "Assign" } else { "Do not assign" },
            handles.name(blocker)?,
            handles.name(attacker)?
        ),
        A::OrderTriggers {
            pending_sources,
            order,
            ..
        } => trigger_order(
            &observation
                .projection
                .surface
                .engine_context
                .pending_triggers,
            pending_sources,
            order,
            handles,
            human,
            None,
        )?,
        #[cfg(feature = "limited-fdn-fixtures")]
        A::ChooseTriggerOrderNext { .. } => return Err(Error::UnsupportedPrompt),
        // These visible records do not contain enough human meaning. In
        // particular effect option paths do not describe their outcomes, and
        // same-source triggers require frozen ability provenance, not an index.
        // Foundations custom-game mulligan, combat damage and legend-rule choices
        // never reach a Pauper Bo3 human prompt.
        A::ChooseEffectNumber { .. }
        | A::ChooseCombatDamageRange { .. }
        | A::ChooseLondonMulligan { .. }
        | A::ChooseLondonBottom { .. }
        | A::ChooseLegendPermanent { .. }
        | A::ChooseAttackTarget { .. }
        | A::Ambiguous { .. }
        | A::ChooseEntryColorV36 { .. }
        | A::ChooseEntryCreatureTypeV60 { .. }
        | A::ChooseDivineKickerV44 { .. }
        | A::ChooseDivineTargetV44 { .. }
        | A::ChooseFullRangeCastXValueV59 { .. }
        | A::FinishDivineTargetsV44 { .. }
        | A::ChooseMeddlingMageNameV1 { .. }
        | A::ChooseTextColorWordV1 { .. } => return Err(Error::UnsupportedPrompt),
    })
}

/// Separate exact printed control label; predecessor labels are unchanged.
pub(super) fn label_employment_v18(
    action: &A,
    observation: &super::life_ward_v8::ProjectionPartsV8<'_>,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    if let A::CastSpell { source, .. } = action {
        if definition(source)?.name == "Involuntary Employment" {
            let selector = crate::rules_meaning_employment_v1::live_selector()
                .map_err(|_| Error::UnsupportedPrompt)?;
            crate::rules_meaning_employment_v1::meaning(
                &selector,
                source.card_db_id,
                crate::rules_meaning_employment_v1::RootV1::PrintedSpell,
            )
            .map_err(|_| Error::UnsupportedPrompt)?;
            if actor(action) != Some(human) {
                return Err(Error::UnsupportedPrompt);
            }
            return Ok(format!("Begin casting {} (printed cost {{3}}{{R}}): gain control of one target creature until cleanup, untap it, grant haste until cleanup, then create a Treasure. An illegal target stops the entire spell", handles.name(source)?));
        }
    }
    label_parts_v8(action, observation, handles, human)
}

/// Exact optional sacrifice wording is available only through the V29 producer.
pub(super) fn label_gourmand_v29(
    action: &A,
    observation: &crate::gourmand_public_v1::GourmandObservationV1,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    if let Some(menu) = &observation.sacrifice_menu {
        let selector = crate::rules_meaning_gourmand_v1::live_selector()
            .map_err(|_| Error::UnsupportedPrompt)?;
        crate::rules_meaning_gourmand_v1::meaning(&selector, menu.source_at_attack.card_db_id, 0)
            .map_err(|_| Error::UnsupportedPrompt)?;
        match action {
            A::ChooseEffectTarget {actor,source,target:crate::rl::TargetRefV1::Object {object:card},selected_count,min_targets,max_targets}
                if *actor==human && menu.payer==human && *source==menu.source_at_attack
                    && *selected_count as usize==menu.selected.len() && *min_targets==menu.minimum && *max_targets==menu.maximum
                    && menu.legal.contains(card) => return Ok(format!("Sacrifice {} for {}: draw one card; the original attacking incarnation cannot be blocked until cleanup",handles.name(card)?,handles.name(source)?)),
            A::FinishEffectSelection {actor,source,selected_count}
                if *actor==human && menu.payer==human && *source==menu.source_at_attack && *selected_count as usize==menu.selected.len()
                    && menu.can_finish && menu.selected.is_empty() => return Ok(format!("Decline the sacrifice for {}: do not draw or add an evasion rule",handles.name(source)?)),
            A::ChooseEffectTarget { .. } | A::FinishEffectSelection { .. }=>return Err(Error::UnsupportedPrompt),
            _=>{},
        }
    }
    if let A::CastSpell { actor, source } = action {
        if definition(source)?.name == "Vampire Gourmand" {
            if *actor != human {
                return Err(Error::UnsupportedPrompt);
            }
            let selector = crate::rules_meaning_gourmand_v1::live_selector()
                .map_err(|_| Error::UnsupportedPrompt)?;
            crate::rules_meaning_gourmand_v1::meaning(&selector, source.card_db_id, 0)
                .map_err(|_| Error::UnsupportedPrompt)?;
            return Ok(format!("Begin casting {} (printed cost {{1}}{{B}}): its attack offers an optional sacrifice of another controlled creature for one draw and original-incarnation evasion until cleanup",handles.name(source)?));
        }
    }
    let parts = super::life_ward_v8::ProjectionPartsV8 {
        projection: &observation.projection,
        own_hand: &observation.own_hand,
        known_library_cards: &observation.known_library_cards,
        known_hand_cards: &observation.known_hand_cards,
        known_face_down_cards: &observation.known_face_down_cards,
        extensions: &observation.extensions,
    };
    label_parts_v8(action, &parts, handles, human)
}

pub(super) fn label_strongbox_v32(
    action: &A,
    observation: &crate::strongbox_public_v1::StrongboxObservationV1,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    if let Some(menu) = &observation.selection_menu {
        let selector = crate::rules_meaning_strongbox_v1::live_selector()
            .map_err(|_| Error::UnsupportedPrompt)?;
        crate::rules_meaning_strongbox_v1::meaning(&selector, menu.source_at_entry.card_db_id, 0)
            .map_err(|_| Error::UnsupportedPrompt)?;
        match action {
            A::ChooseEffectTarget {actor,source,target:crate::rl::TargetRefV1::Object {object:card},selected_count,min_targets,max_targets}
                if *actor==human && menu.chooser==human && *source==menu.source_at_entry && *selected_count as usize==menu.selected.len()
                    && *min_targets==menu.minimum && *max_targets==menu.maximum && menu.legal.contains(card) =>
                return Ok(format!("Choose {} from {}'s newly exiled cards: may play it with ordinary timing and costs until the end of your next turn",handles.name(card)?,handles.name(source)?)),
            A::FinishEffectSelection {actor,source,selected_count}
                if *actor==human && menu.chooser==human && *source==menu.source_at_entry && menu.can_finish && *selected_count==1 && menu.selected.len()==1 =>
                return Ok(format!("Confirm {} for {}: ordinary play permission until the end of your next turn",handles.name(&menu.selected[0])?,handles.name(source)?)),
            A::ChooseEffectTarget {..}|A::FinishEffectSelection {..}=>return Err(Error::UnsupportedPrompt),_=>{}
        }
    }
    if let A::CastSpell { actor, source } = action {
        if definition(source)?.name == "Strongbox Raider" {
            if *actor != human {
                return Err(Error::UnsupportedPrompt);
            }
            let selector = crate::rules_meaning_strongbox_v1::live_selector()
                .map_err(|_| Error::UnsupportedPrompt)?;
            crate::rules_meaning_strongbox_v1::meaning(&selector, source.card_db_id, 0)
                .map_err(|_| Error::UnsupportedPrompt)?;
            return Ok(format!("Begin casting {} (printed cost {{2}}{{R}}{{R}}): its Raid entry exiles two cards and grants ordinary play permission to one until the end of your next turn",handles.name(source)?));
        }
    }
    let parts = super::life_ward_v8::ProjectionPartsV8 {
        projection: &observation.projection,
        own_hand: &observation.own_hand,
        known_library_cards: &observation.known_library_cards,
        known_hand_cards: &observation.known_hand_cards,
        known_face_down_cards: &observation.known_face_down_cards,
        extensions: &observation.extensions,
    };
    label_parts_v8(action, &parts, handles, human)
}

pub(super) fn label_fiery_v33(
    action: &A,
    observation: &crate::fiery_observation_v1::FieryObservationV1,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    if let Some(menu) = &observation.cast_menu {
        match action {
            A::ChooseTarget {
                actor,
                source,
                remaining,
                target: crate::rl::TargetRefV1::Object { object },
            } if *actor == human
                && menu.caster == human
                && *source == menu.source
                && *remaining == menu.remaining
                && menu.legal.contains(object) =>
            {
                return Ok(match menu.phase {
                    crate::fiery_public_v1::CastTargetPhaseV1::MandatoryCreature=>format!("Choose {} as the creature target of {}: five damage; if it would die this turn, exile it instead",handles.name(object)?,handles.name(source)?),
                    crate::fiery_public_v1::CastTargetPhaseV1::OptionalAttachedEquipment=>format!("Choose {} as the optional attached Equipment target of {}: exile only this selected Equipment",handles.name(object)?,handles.name(source)?),
                    _=>return Err(Error::UnsupportedPrompt),
                });
            }
            A::FinishTargetSelection {
                actor,
                source,
                selected_count: 1,
            } if *actor == human
                && menu.caster == human
                && *source == menu.source
                && menu.can_finish =>
            {
                return Ok(format!(
                    "Finish {} without an Equipment target",
                    handles.name(source)?
                ))
            }
            A::ChooseTarget { .. } | A::FinishTargetSelection { .. } => {
                return Err(Error::UnsupportedPrompt)
            }
            _ => {}
        }
    }
    if let A::CastSpell { actor, source } = action {
        if observation
            .roots
            .iter()
            .any(|root| root.card_id == source.card_db_id)
        {
            if *actor != human {
                return Err(Error::UnsupportedPrompt);
            }
            return Ok(format!("Begin casting {} (printed cost {{2}}{{R}}): five damage to one creature, exile up to one targeted Equipment attached to it, and exile that creature if it would die this turn",handles.name(source)?));
        }
    }
    let parts = super::life_ward_v8::ProjectionPartsV8 {
        projection: &observation.projection,
        own_hand: &observation.own_hand,
        known_library_cards: &observation.known_library_cards,
        known_hand_cards: &observation.known_hand_cards,
        known_face_down_cards: &observation.known_face_down_cards,
        extensions: &observation.extensions,
    };
    label_parts_v8(action, &parts, handles, human)
}

pub(super) fn label_krenko_v34(
    action: &A,
    observation: &crate::krenko_observation_v1::KrenkoObservationV1,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    match action {
        A::CastSpell { actor, source }
            if observation.roots.iter().any(|r| {
                r.card_id == source.card_db_id
                    && r.root == crate::rules_meaning_krenko_v1::RootV1::PrintedCreatureSpell
            }) =>
        {
            if *actor != human {
                return Err(Error::UnsupportedPrompt);
            }
            return Ok(format!(
                "Begin casting {} (printed cost {{2}}{{R}}{{R}}): legendary 3/3 Goblin Warrior",
                handles.name(source)?
            ));
        }
        A::ActivateAbility {
            actor,
            source,
            ability_index: 0,
            granted_ability,
        } if granted_ability.is_none()
            && observation.roots.iter().any(|r| {
                r.card_id == source.card_db_id
                    && r.root
                        == crate::rules_meaning_krenko_v1::RootV1::PrintedTapActivation {
                            ability_index: 0,
                        }
            }) =>
        {
            if *actor != human {
                return Err(Error::UnsupportedPrompt);
            }
            let row = observation
                .facts
                .sources
                .iter()
                .find(|r| r.source == *source)
                .ok_or(Error::UnsupportedPrompt)?;
            return Ok(format!("Tap {}: create 1/1 red Goblin tokens equal to your Goblin permanents at resolution (currently {})", handles.name(source)?, row.current_controlled_goblin_permanents));
        }
        _ => {}
    }
    let parts = super::life_ward_v8::ProjectionPartsV8 {
        projection: &observation.projection,
        own_hand: &observation.own_hand,
        known_library_cards: &observation.known_library_cards,
        known_hand_cards: &observation.known_hand_cards,
        known_face_down_cards: &observation.known_face_down_cards,
        extensions: &observation.extensions,
    };
    label_parts_v8(action, &parts, handles, human)
}

pub(super) fn label_fishing_pole_v39(
    action: &A,
    grant: Option<&crate::rl_session::fishing_pole_v39::GrantedLabelV39>,
    observation: &crate::fishing_pole_observation_v39::FishingPoleObservationV1,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<String, Error> {
    let pending_label = |index: usize,
                         source: &crate::rl::CardStableRefV1,
                         sources: &[crate::rl::CardStableRefV1]|
     -> Result<String, Error> {
        let occurrence = sources[..index]
            .iter()
            .filter(|previous| {
                previous.arena_id == source.arena_id
                    && previous.zone_change_count == source.zone_change_count
            })
            .count();
        let original = observation
            .facts
            .operations
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                row.trigger
                    && row.stage == crate::fishing_pole_public_v39::StageV39::Pending
                    && row.original_pole.arena_id == source.arena_id
                    && row.original_pole.zone_change_count == source.zone_change_count
            })
            .nth(occurrence);
        if let Some((ordinal, _)) = original {
            Ok(format!(
                "{} untap occurrence {}",
                handles.name(source)?,
                ordinal + 1
            ))
        } else {
            handles.name(source)
        }
    };
    if let A::OrderTriggers {
        actor,
        pending_sources,
        order,
    } = action
    {
        if *actor != human {
            return Err(Error::UnsupportedPrompt);
        }
        let names = order
            .iter()
            .map(|index| {
                pending_sources
                    .get(*index)
                    .ok_or(Error::InvalidVisibleReference)
                    .and_then(|source| pending_label(*index, source, pending_sources))
            })
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(format!(
            "Put triggers on the stack in this order (last resolves first): {}",
            names.join(", ")
        ));
    }
    if let A::CastSpell { actor, source } = action {
        if observation.roots.iter().any(|root| {
            root.card_id == source.card_db_id
                && root.root == crate::rules_meaning_fishing_pole_v39::RootV39::PrintedArtifactSpell
        }) {
            if *actor != human {
                return Err(Error::UnsupportedPrompt);
            }
            return Ok(format!("Begin casting {} (printed cost {{1}}): Equipment with equip {{2}}, a granted bait ability, and mandatory untap Fish trigger",handles.name(source)?));
        }
    }
    if let A::ActivateAbility {
        actor,
        source,
        ability_index,
        granted_ability,
        ..
    } = action
    {
        if granted_ability.is_none()
            && grant.is_none()
            && observation.roots.iter().any(|root| {
                root.card_id == source.card_db_id
                    && root.root
                        == crate::rules_meaning_fishing_pole_v39::RootV39::PrintedEquip {
                            ability_index: u16::from(*ability_index),
                        }
            })
        {
            if *actor != human {
                return Err(Error::UnsupportedPrompt);
            }
            return Ok(format!("Activate {} equip (printed cost {{2}}): attach this Equipment to target creature you control", handles.name(source)?));
        }
    }
    if let A::ActivateAbility { actor, source, .. } = action {
        if let Some(grant) = grant {
            if *actor != human {
                return Err(Error::UnsupportedPrompt);
            }
            let name = handles.name(source)?;
            if grant.fishing {
                return Ok(format!("Activate Fishing Pole-granted ability of {name}: printed cost {{1}}, tap this creature, and tap the chosen actual attached Fishing Pole; put one bait counter on that original Pole at resolution"));
            }
            return Ok(format!(
                "Activate granted ability of {name}: {}: {}",
                activation_cost(&grant.cost, &name)?,
                describe_effect(&grant.effect)?
            ));
        }
    }
    let parts = super::life_ward_v8::ProjectionPartsV8 {
        projection: &observation.projection,
        own_hand: &observation.own_hand,
        known_library_cards: &observation.known_library_cards,
        known_hand_cards: &observation.known_hand_cards,
        known_face_down_cards: &observation.known_face_down_cards,
        extensions: &observation.extensions,
    };
    label_parts_v8(action, &parts, handles, human)
}

#[cfg(test)]
mod variable_target_refusal_tests {
    use super::*;

    #[test]
    fn human_legacy_prompt_refuses_variable_declared_target_grant() {
        let op = EffectOp::GrantKeywordToDeclaredTargetsUntilEndOfTurn {
            target_spec: card_def::TargetSpec::KickerControlledCreatures,
            keyword: card_def::Keywords::INDESTRUCTIBLE,
        };
        assert!(matches!(
            describe_effect(&op),
            Err(Error::UnsupportedPrompt)
        ));
    }
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
mod next_five_native_label_tests {
    use super::*;
    use crate::{
        extra_turn_v1::tests::ready, ids::PlayerId, policy_observation_v6::tests::put,
        rl_session::FastActorSessionV1, state::Zone,
    };

    fn next_five_rows(
        session: &crate::rl_session::NextFiveSessionV59,
    ) -> (
        crate::next_five_observation_v59::NextFiveObservationV59,
        crate::rl_session::FastActorDecisionV1,
        Vec<A>,
    ) {
        let decision = session.decision_v59().unwrap();
        (
            decision.observation().clone(),
            decision.expected(),
            decision.actions().to_vec(),
        )
    }

    fn human_label(
        observation: &crate::next_five_observation_v59::NextFiveObservationV59,
        action: &A,
        human: PlayerSeatV1,
    ) -> Result<String, Error> {
        let handles = Handles::from_parts(
            &observation.common.common.projection,
            &observation.common.common.own_hand,
            &observation.common.common.known_hand_cards,
            &observation.common.common.known_library_cards,
            observation
                .common
                .common
                .extensions
                .decision_local_library
                .as_ref(),
        )?;
        let parts = super::super::life_ward_v8::ProjectionPartsV8 {
            projection: &observation.common.common.projection,
            own_hand: &observation.common.common.own_hand,
            known_library_cards: &observation.common.common.known_library_cards,
            known_hand_cards: &observation.common.common.known_hand_cards,
            known_face_down_cards: &observation.common.common.known_face_down_cards,
            extensions: &observation.common.common.extensions,
        };
        label_parts_v59(action, &parts, &handles, human, &observation.next_five)
    }

    fn human_label_v59(
        observation: &crate::next_five_observation_v59::NextFiveObservationV59,
        action: &A,
        human: PlayerSeatV1,
        facts: &crate::next_five_public_v59::FactsV59,
    ) -> Result<String, Error> {
        let mut handles = Handles::from_parts(
            &observation.common.common.projection,
            &observation.common.common.own_hand,
            &observation.common.common.known_hand_cards,
            &observation.common.common.known_library_cards,
            observation
                .common
                .common
                .extensions
                .decision_local_library
                .as_ref(),
        )?;
        // Match the owning projector: retained public death/trigger sources
        // need their own handles after the battlefield incarnation departs.
        super::super::next_five_v59::register(facts, &mut handles)?;
        let parts = super::super::life_ward_v8::ProjectionPartsV8 {
            projection: &observation.common.common.projection,
            own_hand: &observation.common.common.own_hand,
            known_library_cards: &observation.common.common.known_library_cards,
            known_hand_cards: &observation.common.common.known_hand_cards,
            known_face_down_cards: &observation.common.common.known_face_down_cards,
            extensions: &observation.common.common.extensions,
        };
        label_parts_v59(action, &parts, &handles, human, facts)
    }

    fn activate_and_restore(
        session: &mut crate::rl_session::NextFiveSessionV59,
        expected: crate::rl_session::FastActorDecisionV1,
        index: usize,
    ) {
        let saved = session.snapshot_v59();
        let decision = session.decision_v59().unwrap();
        assert_eq!(decision.expected(), expected);
        session.step_v59(&decision, index as u32).unwrap();
        session.restore_v59(&saved).unwrap();
    }

    fn step_next_five(
        session: &mut crate::rl_session::NextFiveSessionV59,
        expected: crate::rl_session::FastActorDecisionV1,
        index: u32,
    ) {
        let decision = session.decision_v59().unwrap();
        assert_eq!(decision.expected(), expected);
        session.step_v59(&decision, index).unwrap();
    }

    #[track_caller]
    fn owned_human_prompt(
        session: &mut crate::human_bo3_v1::HumanNextFiveSessionV59,
        projector: &mut crate::human_bo3_v1::HumanNextFiveProjectorV59,
        human: PlayerId,
    ) -> (
        crate::rl_session::FastActorDecisionV1,
        crate::human_bo3_v1::HumanDecisionNextFiveV59,
    ) {
        use crate::rl_session::FastActorResponseV1;
        for _ in 0..128 {
            let FastActorResponseV1::Decision(expected) = session.current_response() else {
                panic!("native Human fixture reached terminal unexpectedly");
            };
            if expected.acting_player == human.into() {
                return (
                    expected,
                    projector.project_current(session, expected).unwrap(),
                );
            }
            session
                .step_opponent_with(expected, |_, actions| {
                    actions
                        .iter()
                        .position(|action| {
                            matches!(action, A::Pass { actor } if *actor == expected.acting_player)
                        })
                        .map(|index| index as u32)
                        .ok_or_else(|| {
                            crate::rl::RlContractError(
                                "opponent fixture has no native pass action".into(),
                            )
                        })
                })
                .unwrap();
        }
        panic!("opponent fixture did not reach the Human decision");
    }

    fn submit_owned(
        session: &mut crate::human_bo3_v1::HumanNextFiveSessionV59,
        projector: &mut crate::human_bo3_v1::HumanNextFiveProjectorV59,
        visible: &crate::human_bo3_v1::HumanDecisionNextFiveV59,
        action_index: u32,
    ) {
        projector
            .submit(
                session,
                crate::human_bo3_v1::HumanActionRequestV1 {
                    prompt_seq: visible.prompt_seq,
                    action_index,
                },
            )
            .unwrap();
    }

    fn quiet_actual_step(state: &mut crate::state::GameState, decision: crate::engine::Decision) {
        use crate::engine::{Action, Decision};
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(vec![]),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(vec![]),
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            other => panic!("unexpected native Replication fixture decision: {other:?}"),
        };
        crate::engine::issue_and_step_for_test(state, action).unwrap();
    }

    fn paid_replication_at_own_upkeep(
        actor: PlayerId,
    ) -> (
        crate::state::GameState,
        crate::ids::ObjectId,
        crate::ids::ObjectId,
        crate::ids::ObjectId,
        crate::ids::ObjectId,
    ) {
        use crate::{
            engine::{self, Action, Decision},
            state::{Step, Target},
        };

        fn cast_native_fixture_spell(
            state: &mut crate::state::GameState,
            actor: PlayerId,
            spell: crate::ids::ObjectId,
            target: Option<crate::ids::ObjectId>,
        ) {
            let before = state.players[actor.index()]
                .battlefield
                .iter()
                .filter(|id| state.objects.get(**id).tapped)
                .count();
            let definition =
                &crate::card_def::CARD_DEFS[usize::from(state.objects.get(spell).card_def)];
            let (mana_value, spell_name) = (definition.mana_value, definition.name.to_string());
            assert!(matches!(
                engine::advance_until_decision(state),
                Decision::CastSpellOrPass { player, castable_spells, .. }
                    if player == actor && castable_spells.contains(&spell)
            ));
            engine::issue_and_step_for_test(state, Action::CastSpell(spell)).unwrap();
            if let Some(target) = target {
                assert!(matches!(
                    engine::advance_until_decision(state),
                    Decision::ChooseTargets { spell: source, legal_targets, .. }
                        if source == spell && legal_targets.contains(&Target::Object(target))
                ));
                engine::issue_and_step_for_test(
                    state,
                    Action::ChooseTarget(Target::Object(target)),
                )
                .unwrap();
            }
            assert!(matches!(
                engine::advance_until_decision(state),
                Decision::CastSpellOrPass { player, .. } if player == actor
            ));
            assert!(state.engine.pending_cast.is_none());
            assert_eq!(state.objects.get(spell).zone, Zone::Stack);
            // Payment has completed, but resolution can tap unrelated permanents
            // (Bind the Monster taps its host). Count the paid sources now.
            let after_payment = state.players[actor.index()]
                .battlefield
                .iter()
                .filter(|id| state.objects.get(**id).tapped)
                .count();
            assert_eq!(after_payment - before, usize::from(mana_value));

            for _ in 0..48 {
                let decision = engine::advance_until_decision(state);
                if state.objects.get(spell).zone == Zone::Battlefield
                    && state.stack.is_empty()
                    && state.engine.pending_cast.is_none()
                    && state.engine.pending_effect.is_none()
                    && state.engine.pending_triggers.is_empty()
                    && matches!(decision, Decision::CastSpellOrPass { player, .. } if player == actor)
                {
                    return;
                }
                quiet_actual_step(state, decision);
            }
            panic!("paid fixture spell did not resolve: {spell_name}");
        }

        let mut state = ready(actor);
        crate::combat_damage_v1::enable_foundations_combat_v1(&mut state).unwrap();
        // Native automatic generic payment takes earlier sources. Keep the
        // Islands for Bind's U and Replication's UU after paying for Season.
        for _ in 0..10 {
            put(&mut state, actor, "Forest", Zone::Battlefield);
        }
        for _ in 0..3 {
            put(&mut state, actor, "Island", Zone::Battlefield);
        }
        let host = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let other_host = put(&mut state, actor, "Axgard Cavalry", Zone::Battlefield);
        let aura = put(&mut state, actor, "Bind the Monster", Zone::Hand);
        cast_native_fixture_spell(&mut state, actor, aura, Some(host));
        assert_eq!(state.objects.get(aura).zone, Zone::Battlefield);
        assert_eq!(state.objects.get(aura).v4.attached_to.unwrap().object, host);
        assert!(state.objects.get(host).attachments.contains(&aura));

        let season = put(&mut state, actor, "Doubling Season", Zone::Hand);
        cast_native_fixture_spell(&mut state, actor, season, None);

        let target = aura;
        let source = put(&mut state, actor, "Extravagant Replication", Zone::Hand);
        cast_native_fixture_spell(&mut state, actor, source, None);

        let mut found_upkeep_target = false;
        for _ in 0..256 {
            let decision = engine::advance_until_decision(&mut state);
            if matches!(decision, Decision::ChooseTargets { spell, .. } if spell == source)
                && state.active_player == actor
                && state.step == Step::Upkeep
            {
                found_upkeep_target = true;
                break;
            }
            quiet_actual_step(&mut state, decision);
        }
        assert!(
            found_upkeep_target,
            "paid Replication upkeep target did not appear"
        );
        (state, source, target, host, other_host)
    }

    fn paid_infernal_pair(actor: PlayerId) -> (crate::state::GameState, [crate::ids::ObjectId; 2]) {
        use crate::engine::{self, Action, Decision};
        let mut state = ready(actor);
        crate::combat_damage_v1::enable_foundations_combat_v1(&mut state).unwrap();
        for _ in 0..12 {
            put(&mut state, actor, "Swamp", Zone::Battlefield);
        }
        let mut vessels = Vec::new();
        for _ in 0..2 {
            let vessel = put(&mut state, actor, "Infernal Vessel", Zone::Hand);
            let mana_value = crate::card_def::CARD_DEFS
                [usize::from(state.objects.get(vessel).card_def)]
            .mana_value;
            let tapped_before = state.players[actor.index()]
                .battlefield
                .iter()
                .filter(|id| state.objects.get(**id).tapped)
                .count();
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::CastSpellOrPass { player, castable_spells, .. }
                    if player == actor && castable_spells.contains(&vessel)
            ));
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(vessel)).unwrap();
            let mut resolved = false;
            for _ in 0..32 {
                let decision = engine::advance_until_decision(&mut state);
                if state.objects.get(vessel).zone == Zone::Battlefield
                    && state.stack.is_empty()
                    && state.engine.pending_cast.is_none()
                    && matches!(decision, Decision::CastSpellOrPass { player, .. } if player == actor)
                {
                    resolved = true;
                    break;
                }
                quiet_actual_step(&mut state, decision);
            }
            assert!(resolved, "paid Infernal Vessel did not resolve");
            let tapped_after = state.players[actor.index()]
                .battlefield
                .iter()
                .filter(|id| state.objects.get(**id).tapped)
                .count();
            assert_eq!(tapped_after - tapped_before, usize::from(mana_value));
            vessels.push(vessel);
        }
        let [first, second] = vessels.as_slice() else {
            unreachable!("exactly two paid Vessels were cast")
        };
        (state, [*first, *second])
    }

    fn paid_giada_entry(actor: PlayerId) -> crate::state::GameState {
        use crate::engine;
        use crate::state::Step;
        let mut state = ready(actor);
        for _ in 0..10 {
            put(&mut state, actor, "Plains", Zone::Battlefield);
        }
        put(&mut state, actor, "Serra Angel", Zone::Battlefield);
        put(&mut state, actor, "Doubling Season", Zone::Battlefield);
        let giada = put(&mut state, actor, "Giada, Font of Hope", Zone::Hand);
        let later_angel = put(&mut state, actor, "Serra Angel", Zone::Hand);

        fn paid_cast(
            state: &mut crate::state::GameState,
            actor: PlayerId,
            spell: crate::ids::ObjectId,
        ) {
            use crate::engine::{self, Action, Decision};
            let mana_value = crate::card_def::CARD_DEFS
                [usize::from(state.objects.get(spell).card_def)]
            .mana_value;
            let tapped_before = state.players[actor.index()]
                .battlefield
                .iter()
                .filter(|id| state.objects.get(**id).tapped)
                .count();
            let mut resolved = false;
            for _ in 0..96 {
                let decision = engine::advance_until_decision(state);
                if state.objects.get(spell).zone == Zone::Battlefield
                    && state.stack.is_empty()
                    && state.engine.pending_cast.is_none()
                    && state.engine.pending_effect.is_none()
                    && state.engine.pending_triggers.is_empty()
                {
                    resolved = true;
                    break;
                }
                match decision {
                    Decision::CastSpellOrPass {
                        player,
                        castable_spells,
                        ..
                    } if player == actor && castable_spells.contains(&spell) => {
                        engine::issue_and_step_for_test(state, Action::CastSpell(spell)).unwrap();
                    }
                    other => quiet_actual_step(state, other),
                }
            }
            assert!(resolved, "paid Angel spell did not enter the battlefield");
            let tapped_after = state.players[actor.index()]
                .battlefield
                .iter()
                .filter(|id| state.objects.get(**id).tapped)
                .count();
            assert_eq!(tapped_after - tapped_before, usize::from(mana_value));
        }

        paid_cast(&mut state, actor, giada);
        assert_eq!(state.objects.get(giada).counters.plus1_plus1, 0);
        paid_cast(&mut state, actor, later_angel);
        assert_eq!(state.objects.get(later_angel).counters.plus1_plus1, 4);

        // Giada cannot use a tap mana ability on the turn she entered. Advance
        // through native empty combat/priority decisions until her next turn.
        let mut ready_to_tap = false;
        for _ in 0..512 {
            let decision = engine::advance_until_decision(&mut state);
            if state.active_player == actor
                && state.step == Step::Main1
                && !state.objects.get(giada).summoning_sick
            {
                ready_to_tap = true;
                break;
            }
            quiet_actual_step(&mut state, decision);
        }
        assert!(
            ready_to_tap,
            "native turn progression clears Giada sickness"
        );
        state
    }

    #[test]
    fn restricted_giada_white_mana_labels_actual_paid_rows_and_restore_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(actor);
            let giada = put(&mut state, actor, "Giada, Font of Hope", Zone::Battlefield);
            let mut session = crate::rl_session::NextFiveSessionV59::from_session(
                FastActorSessionV1::from_next_five_v59_fixture_state(state),
            )
            .unwrap();
            let (observation, expected, actions) = next_five_rows(&session);
            let human = expected.acting_player;
            let (index, action) = actions
                .iter()
                .enumerate()
                .find(|(_, action)| matches!(action,
                    A::ActivateManaAbility { actor: owner, source, mana_choice: Some(ManaColor::W), .. }
                    if *owner == human && source.arena_id == giada.0
                ))
                .expect("native Giada white-mana row");
            let label = human_label(&observation, action, human).unwrap();
            assert!(label.contains("add {W}"), "{label}");
            assert!(label.contains("only to cast Angel spells"), "{label}");

            activate_and_restore(&mut session, expected, index);
            let (restored_observation, restored_expected, restored_actions) =
                next_five_rows(&session);
            let restored_human = restored_expected.acting_player;
            let (restored_index, restored_action) = restored_actions
                .iter()
                .enumerate()
                .find(|(_, action)| matches!(action,
                    A::ActivateManaAbility { actor: owner, source, mana_choice: Some(ManaColor::W), .. }
                    if *owner == restored_human && source.arena_id == giada.0
                ))
                .expect("restored native Giada white-mana row");
            assert_eq!(
                human_label(&restored_observation, restored_action, restored_human).unwrap(),
                label
            );
            activate_and_restore(&mut session, restored_expected, restored_index);
        }
    }

    #[test]
    fn midnight_snack_turn_gain_loss_labels_actual_activation_rows_and_restore_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(actor);
            let snack = put(&mut state, actor, "Midnight Snack", Zone::Battlefield);
            state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 1;
            state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 2;
            let mut session = crate::rl_session::NextFiveSessionV59::from_session(
                FastActorSessionV1::from_next_five_v59_fixture_state(state),
            )
            .unwrap();
            let (observation, expected, actions) = next_five_rows(&session);
            let human = expected.acting_player;
            let (index, action) = actions
                .iter()
                .enumerate()
                .find(|(_, action)| {
                    matches!(action,
                        A::ActivateAbility { actor: owner, source, ability_index: 0, .. }
                        if *owner == human && source.arena_id == snack.0
                    )
                })
                .expect("native Midnight Snack activation row");
            let label = human_label(&observation, action, human).unwrap();
            assert!(label.contains("sacrifice Midnight Snack"), "{label}");
            assert!(
                label.contains(
                    "chosen opponent loses life equal to the total life you have gained this turn"
                ),
                "{label}"
            );

            activate_and_restore(&mut session, expected, index);
            let (restored_observation, restored_expected, restored_actions) =
                next_five_rows(&session);
            let restored_human = restored_expected.acting_player;
            let (restored_index, restored_action) = restored_actions
                .iter()
                .enumerate()
                .find(|(_, action)| {
                    matches!(action,
                        A::ActivateAbility { actor: owner, source, ability_index: 0, .. }
                        if *owner == restored_human && source.arena_id == snack.0
                    )
                })
                .expect("restored native Midnight Snack activation row");
            assert_eq!(
                human_label(&restored_observation, restored_action, restored_human).unwrap(),
                label
            );
            activate_and_restore(&mut session, restored_expected, restored_index);
        }
    }

    #[test]
    fn goblin_pending_target_and_x_labels_bind_to_actual_paid_cast_both_seats_and_restore() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(actor);
            for _ in 0..10 {
                put(&mut state, actor, "Mountain", Zone::Battlefield);
            }
            let target = put(
                &mut state,
                actor.opponent(),
                "Axgard Cavalry",
                Zone::Battlefield,
            );
            let spell = put(&mut state, actor, "Goblin Negotiation", Zone::Hand);
            let mut session = crate::rl_session::NextFiveSessionV59::from_session(
                FastActorSessionV1::from_next_five_v59_fixture_state(state),
            )
            .unwrap();

            let (_, cast_decision, cast_actions) = next_five_rows(&session);
            let cast_index = cast_actions
                .iter()
                .position(|action| {
                    matches!(action,
                        A::CastSpell { actor: owner, source }
                        if *owner == cast_decision.acting_player && source.arena_id == spell.0
                    )
                })
                .expect("native Goblin Negotiation cast row");
            step_next_five(&mut session, cast_decision, cast_index as u32);

            let (target_observation, target_decision, target_actions) = next_five_rows(&session);
            let target_facts =
                crate::next_five_public_v59::capture(session.fixture_state_v59(), actor).unwrap();
            let target_index = target_actions
                .iter()
                .position(|action| matches!(action,
                    A::ChooseTarget { actor: owner, source, target: TargetRefV1::Object { object }, .. }
                    if *owner == target_decision.acting_player
                        && source.arena_id == spell.0
                        && object.arena_id == target.0
                ))
                .expect("native Goblin creature target row");
            let target_label = human_label_v59(
                &target_observation,
                &target_actions[target_index],
                target_decision.acting_player,
                &target_facts,
            )
            .unwrap();
            assert!(target_label.contains("creature target"), "{target_label}");
            assert!(
                target_label.contains("X is not selected yet"),
                "{target_label}"
            );
            step_next_five(&mut session, target_decision, target_index as u32);

            let (x_observation, x_decision, x_actions) = next_five_rows(&session);
            let x_facts =
                crate::next_five_public_v59::capture(session.fixture_state_v59(), actor).unwrap();
            let x_index = x_actions
                .iter()
                .position(|action| {
                    matches!(action,
                        A::ChooseEffectOption { actor: owner, source, option_index: 3, .. }
                        if *owner == x_decision.acting_player && source.arena_id == spell.0
                    )
                })
                .expect("native Goblin X=3 row");
            let x_label = human_label_v59(
                &x_observation,
                &x_actions[x_index],
                x_decision.acting_player,
                &x_facts,
            )
            .unwrap();
            assert!(x_label.contains("X = 3"), "{x_label}");
            assert!(x_label.contains("Axgard Cavalry"), "{x_label}");
            assert!(
                x_label.contains("actual damage in excess of lethal"),
                "{x_label}"
            );

            let saved = session.snapshot_v59();
            step_next_five(&mut session, x_decision, x_index as u32);
            assert!(session.fixture_state_v59().engine.pending_cast.is_none());
            assert_eq!(
                session.fixture_state_v59().objects.get(spell).zone,
                Zone::Stack
            );
            let paid_facts =
                crate::next_five_public_v59::capture(session.fixture_state_v59(), actor).unwrap();
            let paid_cast = paid_facts
                .casts
                .iter()
                .find(|row| row.source.object == spell.0)
                .expect("paid Goblin cast fact");
            assert!(!paid_cast.payment_pending);
            assert_eq!(paid_cast.x, Some(3));

            session.restore_v59(&saved).unwrap();
            let (restored_observation, restored_decision, restored_actions) =
                next_five_rows(&session);
            let restored_facts =
                crate::next_five_public_v59::capture(session.fixture_state_v59(), actor).unwrap();
            let restored_index = restored_actions
                .iter()
                .position(|action| {
                    matches!(action,
                        A::ChooseEffectOption { actor: owner, source, option_index: 3, .. }
                        if *owner == restored_decision.acting_player && source.arena_id == spell.0
                    )
                })
                .expect("restored native Goblin X=3 row");
            assert_eq!(
                human_label_v59(
                    &restored_observation,
                    &restored_actions[restored_index],
                    restored_decision.acting_player,
                    &restored_facts,
                )
                .unwrap(),
                x_label
            );
            step_next_five(&mut session, restored_decision, restored_index as u32);
            assert!(session.fixture_state_v59().engine.pending_cast.is_none());
        }
    }

    #[test]
    fn goblin_replacement_label_tracks_paid_control_response_and_restore_both_seats() {
        use crate::{
            engine::{self, Action, Decision},
            event,
            state::{Target, Zone},
        };

        for human in [PlayerId::P0, PlayerId::P1] {
            let caster = human.opponent();
            let mut state = ready(caster);
            crate::combat_damage_v1::enable_foundations_combat_v1(&mut state).unwrap();
            for seat in [PlayerId::P0, PlayerId::P1] {
                for _ in 0..10 {
                    put(&mut state, seat, "Mountain", Zone::Battlefield);
                }
            }
            put(&mut state, human, "High Fae Trickster", Zone::Battlefield);
            let employment = put(&mut state, human, "Involuntary Employment", Zone::Hand);
            let target = put(&mut state, caster, "Axgard Cavalry", Zone::Battlefield);
            let target_generation = state.objects.get(target).zone_change_count;
            let multiplier = put(&mut state, caster, "Twinflame Tyrant", Zone::Battlefield);

            // The existing native damage-choice fixture primitive supplies a
            // real shield replacement alongside the actual Tyrant multiplier.
            let replacement_id = state.engine.next_replacement_id;
            state.engine.next_replacement_id += 1;
            state
                .engine
                .active_replacements
                .push(event::ActiveReplacement {
                    id: replacement_id,
                    source: multiplier,
                    kind: event::ReplacementEffectKind::PreventNextDamage {
                        target: Target::Object(target),
                        remaining: 1,
                    },
                });

            let goblin = put(&mut state, caster, "Goblin Negotiation", Zone::Hand);
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::CastSpellOrPass { player, castable_spells, .. }
                    if player == caster && castable_spells.contains(&goblin)
            ));
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(goblin)).unwrap();
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::ChooseTargets { legal_targets, .. }
                    if legal_targets.contains(&Target::Object(target))
            ));
            engine::issue_and_step_for_test(
                &mut state,
                Action::ChooseTarget(Target::Object(target)),
            )
            .unwrap();
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::ChooseEffectOption { option_count, .. } if option_count > 3
            ));
            engine::issue_and_step_for_test(&mut state, Action::ChooseEffectOption(3)).unwrap();

            // High Fae Trickster makes the real sorcery a legal response. Both
            // spells pay through native cast decisions; the target's physical
            // incarnation stays fixed while its controller changes at resolve.
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::CastSpellOrPass { player, castable_spells, .. }
                    if player == caster && !castable_spells.contains(&employment)
            ));
            engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::CastSpellOrPass { player, castable_spells, .. }
                    if player == human && castable_spells.contains(&employment)
            ));
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(employment)).unwrap();
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::ChooseTargets { legal_targets, .. }
                    if legal_targets.contains(&Target::Object(target))
            ));
            engine::issue_and_step_for_test(
                &mut state,
                Action::ChooseTarget(Target::Object(target)),
            )
            .unwrap();
            for _ in 0..8 {
                let decision = engine::advance_until_decision(&mut state);
                if state.objects.get(employment).zone == Zone::Graveyard && state.stack.len() == 1 {
                    break;
                }
                assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            assert_eq!(state.objects.get(employment).zone, Zone::Graveyard);
            assert_eq!(state.stack.len(), 1);
            assert_eq!(state.stack[0].source, goblin);
            assert_eq!(state.objects.get(target).controller, human);
            assert_eq!(state.objects.get(target).owner, caster);
            assert_eq!(
                state.objects.get(target).zone_change_count,
                target_generation
            );

            let mut found_choice = false;
            for _ in 0..24 {
                let decision = engine::advance_until_decision(&mut state);
                if matches!(decision, Decision::ChooseEffectOption { .. })
                    && crate::effect::crystal_prevention_v1::is_choice(&state)
                {
                    found_choice = true;
                    break;
                }
                match decision {
                    Decision::CastSpellOrPass { .. } => {
                        engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
                    }
                    Decision::OrderTriggers { pending, .. } => {
                        engine::issue_and_step_for_test(
                            &mut state,
                            Action::OrderTriggers((0..pending.len()).collect()),
                        )
                        .unwrap();
                    }
                    other => panic!("unexpected native Goblin response resolution: {other:?}"),
                }
            }
            assert!(found_choice, "actual affected-player replacement choice");
            let ordering = crate::goblin_negotiation_v1::public_ordering_stage(&state)
                .unwrap()
                .expect("actual native Goblin ordering stage");
            assert_eq!(ordering.chooser, human.into());
            assert_eq!(ordering.controller, caster.into());
            assert_eq!(ordering.target.controller, human.into());

            let mut session = crate::human_bo3_v1::HumanNextFiveSessionV59::from_session(
                FastActorSessionV1::from_next_five_v59_fixture_state(state),
                human.into(),
            )
            .unwrap();
            let mut projector = crate::human_bo3_v1::HumanNextFiveProjectorV59::new(human.into());
            let (_, visible) = owned_human_prompt(&mut session, &mut projector, human);
            let multiplier_choice = visible
                .actions
                .iter()
                .find(|row| {
                    row.label.contains("double the remaining damage")
                        && row.label.contains("Twinflame Tyrant")
                        && row.label.contains("Axgard Cavalry")
                })
                .expect("Human label for actual post-control-change replacement choice");
            assert!(visible.state.next_five.goblin_quotes.iter().any(|quote| {
                matches!(&quote.target, crate::human_bo3_v1::HumanNextFiveTargetV59::Object(target)
                    if target.controller == caster.into()
                        && target.name == "Axgard Cavalry")
            }));
            assert_eq!(
                visible
                    .state
                    .next_five
                    .goblin_ordering
                    .as_ref()
                    .unwrap()
                    .target
                    .controller,
                human.into()
            );

            let label = multiplier_choice.label.clone();
            let saved = session.snapshot_v59();
            submit_owned(
                &mut session,
                &mut projector,
                &visible,
                multiplier_choice.action_index,
            );
            session.restore_v59(&saved).unwrap();
            let (_, restored) = owned_human_prompt(&mut session, &mut projector, human);
            let restored_choice = restored
                .actions
                .iter()
                .find(|row| row.label == label)
                .expect("restored native replacement choice preserves its label");
            submit_owned(
                &mut session,
                &mut projector,
                &restored,
                restored_choice.action_index,
            );
        }
    }

    #[test]
    fn replication_target_and_aura_host_label_actual_paid_upkeep_rows_and_restore_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let (state, source, copy_target, host, other_host) =
                paid_replication_at_own_upkeep(actor);
            let mut session = crate::rl_session::NextFiveSessionV59::from_session(
                FastActorSessionV1::from_next_five_v59_fixture_state(state),
            )
            .unwrap();
            let (target_observation, target_decision, target_actions) = next_five_rows(&session);
            let target_facts =
                crate::next_five_public_v59::capture(session.fixture_state_v59(), actor).unwrap();
            let target_index = target_actions
                .iter()
                .position(|action| matches!(action,
                    A::ChooseTarget { actor: owner, source: actual_source, target: TargetRefV1::Object { object }, .. }
                    if *owner == target_decision.acting_player
                        && actual_source.arena_id == source.0
                        && object.arena_id == copy_target.0
                ))
                .expect("native Replication upkeep target row");
            let target_label = human_label_v59(
                &target_observation,
                &target_actions[target_index],
                target_decision.acting_player,
                &target_facts,
            )
            .unwrap();
            assert!(
                target_label.contains("another nonland permanent"),
                "{target_label}"
            );
            assert!(target_label.contains("Bind the Monster"), "{target_label}");

            let saved_target = session.snapshot_v59();
            step_next_five(&mut session, target_decision, target_index as u32);
            session.restore_v59(&saved_target).unwrap();
            let (restored_observation, restored_decision, restored_actions) =
                next_five_rows(&session);
            let restored_facts =
                crate::next_five_public_v59::capture(session.fixture_state_v59(), actor).unwrap();
            let restored_target_index = restored_actions
                .iter()
                .position(|action| matches!(action,
                    A::ChooseTarget { actor: owner, source: actual_source, target: TargetRefV1::Object { object }, .. }
                    if *owner == restored_decision.acting_player
                        && actual_source.arena_id == source.0
                        && object.arena_id == copy_target.0
                ))
                .expect("restored native Replication upkeep target row");
            assert_eq!(
                human_label_v59(
                    &restored_observation,
                    &restored_actions[restored_target_index],
                    restored_decision.acting_player,
                    &restored_facts,
                )
                .unwrap(),
                target_label
            );
            step_next_five(
                &mut session,
                restored_decision,
                restored_target_index as u32,
            );

            for host_prompt in 0usize..2 {
                let mut found_host = false;
                for _ in 0..16 {
                    let (observation, decision, actions) = next_five_rows(&session);
                    let facts =
                        crate::next_five_public_v59::capture(session.fixture_state_v59(), actor)
                            .unwrap();
                    if let Some((index, action)) = actions.iter().enumerate().find(|(_, action)| {
                        matches!(action,
                            A::ChooseEffectTarget {
                                actor: owner,
                                source: actual_source,
                                target: TargetRefV1::Object { object },
                                ..
                            }
                            if *owner == decision.acting_player
                                && actual_source.arena_id == source.0
                                && object.arena_id == host.0
                        )
                    }) {
                        let copy = facts.aura_copy.as_ref().expect("public Aura-copy stage");
                        assert_eq!(copy.expanded_count, 2);
                        assert_eq!(copy.chosen_hosts.len(), host_prompt);
                        assert_eq!(copy.remaining_count, 2 - host_prompt as u64);
                        assert_eq!(copy.chooser, actor.into());
                        assert!(copy
                            .candidate_hosts
                            .iter()
                            .any(|candidate| candidate.object == other_host.0));
                        let other_host_index = actions
                            .iter()
                            .position(|candidate| {
                                matches!(candidate,
                                    A::ChooseEffectTarget {
                                        source: actual_source,
                                        target: TargetRefV1::Object { object },
                                        ..
                                    }
                                    if actual_source.arena_id == source.0
                                        && object.arena_id == other_host.0
                                )
                            })
                            .expect("other legal Aura-host row remains available");
                        assert!(human_label_v59(
                            &observation,
                            &actions[other_host_index],
                            decision.acting_player,
                            &facts,
                        )
                        .unwrap()
                        .contains("Axgard Cavalry"));
                        if host_prompt == 1 {
                            assert!(copy
                                .chosen_hosts
                                .iter()
                                .any(|chosen| chosen.object == host.0));
                        }
                        let label =
                            human_label_v59(&observation, action, decision.acting_player, &facts)
                                .unwrap();
                        assert!(label.contains("Aura host"), "{label}");

                        let saved = session.snapshot_v59();
                        step_next_five(&mut session, decision, index as u32);
                        if host_prompt == 1 {
                            session.restore_v59(&saved).unwrap();
                            let (restored_observation, restored_decision, restored_actions) =
                                next_five_rows(&session);
                            let restored_facts = crate::next_five_public_v59::capture(
                                session.fixture_state_v59(),
                                actor,
                            )
                            .unwrap();
                            let restored_index = restored_actions
                                .iter()
                                .position(|candidate| candidate == action)
                                .expect("restored second native Aura-host row");
                            assert_eq!(
                                human_label_v59(
                                    &restored_observation,
                                    &restored_actions[restored_index],
                                    restored_decision.acting_player,
                                    &restored_facts,
                                )
                                .unwrap(),
                                label
                            );
                            step_next_five(&mut session, restored_decision, restored_index as u32);
                        }
                        found_host = true;
                        break;
                    }
                    let pass_index = actions
                        .iter()
                        .position(|action| matches!(action, A::Pass { actor } if *actor == decision.acting_player))
                        .expect("priority pass before Replication resolves");
                    step_next_five(&mut session, decision, pass_index as u32);
                }
                assert!(found_host, "native Replication Aura-host choice absent");
            }
            let copied_aura = crate::card_def::card_id_by_name("Bind the Monster").unwrap();
            let copies = session
                .fixture_state_v59()
                .objects
                .iter()
                .filter(|(_, object)| {
                    object.zone == Zone::Battlefield
                        && object.v4.is_token
                        && object.card_def == copied_aura
                        && object
                            .v4
                            .attached_to
                            .is_some_and(|link| link.object == host)
                })
                .count();
            assert_eq!(
                copies, 2,
                "both Season-expanded Aura copies use the chosen host"
            );
        }
    }

    #[test]
    fn infernal_death_order_labels_two_paid_native_triggers_and_restores_both_seats() {
        use crate::{
            engine::{self, Decision},
            event::{self, ProposedEvent},
        };

        for actor in [PlayerId::P0, PlayerId::P1] {
            let (mut state, vessels) = paid_infernal_pair(actor);
            for vessel in vessels {
                let object = state.objects.get(vessel);
                assert_eq!(object.owner, actor);
                assert_eq!(object.controller, actor);
                assert_eq!(object.zone, Zone::Battlefield);
            }

            event::propose_and_commit_batch(
                &mut state,
                vessels
                    .into_iter()
                    .map(|vessel| ProposedEvent::zone_change(vessel, Zone::Graveyard))
                    .collect(),
            );
            assert!(vessels
                .iter()
                .all(|vessel| state.objects.get(*vessel).zone == Zone::Graveyard));
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::OrderTriggers { player, pending } if player == actor && pending.len() == 2
            ));

            let mut session = crate::rl_session::NextFiveSessionV59::from_session(
                FastActorSessionV1::from_next_five_v59_fixture_state(state),
            )
            .unwrap();
            let (observation, decision, actions) = next_five_rows(&session);
            let facts =
                crate::next_five_public_v59::capture(session.fixture_state_v59(), actor).unwrap();
            let held = facts
                .triggers
                .iter()
                .filter(|row| {
                    row.family == crate::rules_meaning_next_five_v59::FamilyV59::Infernal
                        && row.stage == crate::next_five_public_v59::TriggerStageV59::Held
                })
                .collect::<Vec<_>>();
            assert_eq!(held.len(), 2);
            for vessel in vessels {
                let trigger = held
                    .iter()
                    .find(|row| row.source.original_source.object == vessel.0)
                    .expect("actual Infernal death produced a held source-bound trigger");
                assert_eq!(trigger.source.captured_controller, actor.into());
                let death = facts
                    .infernal_deaths
                    .iter()
                    .find(|row| row.source.original_source.object == vessel.0)
                    .expect("actual Infernal death public fact");
                assert!(death.captured_not_demon && death.collection_completed);
                assert!(death.return_incarnation_available_now);
                assert_eq!(death.owner_on_return, actor.into());
                assert_eq!(death.source.original_source.owner, actor.into());
            }

            let order_index = actions
                .iter()
                .position(|action| matches!(action,
                    A::OrderTriggers { actor: chooser, pending_sources, order }
                    if *chooser == actor.into()
                        && pending_sources.len() == 2
                        && pending_sources.iter().map(|source| source.arena_id).collect::<Vec<_>>()
                            == vessels.iter().map(|vessel| vessel.0).collect::<Vec<_>>()
                        && order == &[0, 1]
                ))
                .expect("authentic native Infernal trigger-order action");
            let label = human_label_v59(
                &observation,
                &actions[order_index],
                decision.acting_player,
                &facts,
            )
            .unwrap();
            assert!(label.contains("bottom to top"), "{label}");
            assert_eq!(label.matches("Infernal Vessel [").count(), 2, "{label}");
            assert_eq!(
                label
                    .matches("trigger: return the original non-token card")
                    .count(),
                2,
                "{label}"
            );
            assert!(label.contains("under its owner's control"), "{label}");

            let saved = session.snapshot_v59();
            step_next_five(&mut session, decision, order_index as u32);
            let placed =
                crate::next_five_public_v59::capture(session.fixture_state_v59(), actor).unwrap();
            assert_eq!(placed.triggers.len(), 2);
            assert!(placed.triggers.iter().all(|row| row.family
                == crate::rules_meaning_next_five_v59::FamilyV59::Infernal
                && row.stage == crate::next_five_public_v59::TriggerStageV59::Published
                && row.placement_ordered
                && row.source.captured_controller == actor.into()));

            session.restore_v59(&saved).unwrap();
            let (restored_observation, restored_decision, restored_actions) =
                next_five_rows(&session);
            let restored_facts =
                crate::next_five_public_v59::capture(session.fixture_state_v59(), actor).unwrap();
            let restored_index = restored_actions
                .iter()
                .position(|action| action == &actions[order_index])
                .expect("restored native Infernal order action");
            assert_eq!(
                human_label_v59(
                    &restored_observation,
                    &restored_actions[restored_index],
                    restored_decision.acting_player,
                    &restored_facts,
                )
                .unwrap(),
                label
            );
            step_next_five(&mut session, restored_decision, restored_index as u32);
            let restored_placed =
                crate::next_five_public_v59::capture(session.fixture_state_v59(), actor).unwrap();
            assert_eq!(restored_placed.triggers, placed.triggers);
        }
    }

    #[test]
    fn owning_next_five_human_projects_paid_infernal_order_without_private_meaning_metadata() {
        use crate::rl_session::FastActorResponseV1;

        for actor in [PlayerId::P0, PlayerId::P1] {
            let (mut state, vessels) = paid_infernal_pair(actor);
            // The casts above are paid gameplay. Commit the same explicit
            // simultaneous-death primitive used by the native label case.
            crate::event::propose_and_commit_batch(
                &mut state,
                vessels
                    .into_iter()
                    .map(|vessel| crate::event::ProposedEvent::zone_change(vessel, Zone::Graveyard))
                    .collect(),
            );
            assert!(matches!(
                crate::engine::advance_until_decision(&mut state),
                crate::engine::Decision::OrderTriggers { player, pending }
                    if player == actor && pending.len() == 2
            ));
            let inner = FastActorSessionV1::from_next_five_v59_fixture_state(state);
            let mut session =
                crate::human_bo3_v1::HumanNextFiveSessionV59::from_session(inner, actor.into())
                    .unwrap();
            let mut foreign = crate::human_bo3_v1::HumanNextFiveSessionV59::from_session(
                FastActorSessionV1::from_next_five_v59_fixture_state(ready(actor)),
                actor.into(),
            )
            .unwrap();
            let snapshot = session.snapshot_v59();
            assert_eq!(foreign.restore_v59(&snapshot), Err(Error::StaleDecision));

            let FastActorResponseV1::Decision(expected) = session.current_response() else {
                panic!("paid Infernal fixture should have an ordering decision");
            };
            let mut projector = crate::human_bo3_v1::HumanNextFiveProjectorV59::new(actor.into());
            let visible = projector.project_current(&session, expected).unwrap();
            let death_facts = &visible.state.next_five.infernal_deaths;
            assert_eq!(death_facts.len(), 2);
            assert_eq!(vessels.len(), 2);
            for death in death_facts {
                assert_eq!(death.source.original_source.name, "Infernal Vessel");
                assert_eq!(death.source.original_source.owner, actor.into());
                assert_eq!(death.owner_on_return, actor.into());
                assert!(death.captured_not_demon && death.collection_completed);
            }
            let encoded = serde_json::to_string(&visible).unwrap();
            for private_field in [
                "producer_sha256",
                "card_db_hash",
                "root_sha256",
                "selector",
                "capability",
                "model_admitted",
                "sampler_admitted",
                "full_engine_admitted",
                "card_id",
                "arena_id",
            ] {
                assert!(
                    !encoded.contains(private_field),
                    "Human V59 output leaked {private_field}"
                );
            }
            let order = visible
                .actions
                .iter()
                .find(|action| action.label.contains("bottom to top"))
                .expect("actual native trigger order is labeled");
            let receipt = projector
                .submit(
                    &mut session,
                    crate::human_bo3_v1::HumanActionRequestV1 {
                        prompt_seq: visible.prompt_seq,
                        action_index: order.action_index,
                    },
                )
                .unwrap();
            assert_eq!(receipt.action_index, order.action_index);
            session.restore_v59(&snapshot).unwrap();
            let FastActorResponseV1::Decision(restored_expected) = session.current_response()
            else {
                panic!("restored paid Infernal fixture should have an ordering decision");
            };
            let restored = projector
                .project_current(&session, restored_expected)
                .unwrap();
            assert_eq!(
                restored
                    .actions
                    .iter()
                    .map(|row| &row.label)
                    .collect::<Vec<_>>(),
                visible
                    .actions
                    .iter()
                    .map(|row| &row.label)
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                restored.state.next_five.infernal_deaths,
                visible.state.next_five.infernal_deaths
            );
        }
    }

    #[test]
    fn owning_v59_human_projects_and_submits_native_actions_for_four_families_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            // Giada's roster and restricted white mana are captured from the
            // current battlefield and the actual native mana-ability row.
            let state = paid_giada_entry(actor);
            let mut session = crate::human_bo3_v1::HumanNextFiveSessionV59::from_session(
                FastActorSessionV1::from_next_five_v59_fixture_state(state),
                actor.into(),
            )
            .unwrap();
            let mut projector = crate::human_bo3_v1::HumanNextFiveProjectorV59::new(actor.into());
            let (_, visible) = owned_human_prompt(&mut session, &mut projector, actor);
            let angel_row = visible
                .state
                .next_five
                .angel_replacements
                .iter()
                .find(|row| row.source.name == "Giada, Font of Hope")
                .expect("Giada's public entry roster");
            assert_eq!(angel_row.current_angels.len(), 3);
            assert!(angel_row
                .current_angels
                .iter()
                .any(|angel| angel.name == "Serra Angel"));
            assert!(angel_row
                .current_angels
                .iter()
                .any(|angel| angel.name == "Giada, Font of Hope"));
            assert_eq!(
                angel_row
                    .current_angels
                    .iter()
                    .filter(|angel| angel.name == "Serra Angel")
                    .count(),
                2
            );
            let mana = visible
                .actions
                .iter()
                .find(|row| row.label.contains("only to cast Angel spells"))
                .expect("native restricted Giada mana action");
            assert!(mana.label.contains("add {W}"));
            let mana_index = mana.action_index;
            let saved = session.snapshot_v59();
            submit_owned(&mut session, &mut projector, &visible, mana_index);
            session.restore_v59(&saved).unwrap();
            let (_, restored) = owned_human_prompt(&mut session, &mut projector, actor);
            assert!(restored.actions.iter().any(|row| row.label == mana.label));
            assert!(restored.state.next_five.angel_mana[actor.index()].is_empty());
            let restored_mana = restored
                .actions
                .iter()
                .find(|row| row.label == mana.label)
                .expect("restored native Giada mana ability");
            submit_owned(
                &mut session,
                &mut projector,
                &restored,
                restored_mana.action_index,
            );
            let (_, after_mana) = owned_human_prompt(&mut session, &mut projector, actor);
            assert!(after_mana.state.next_five.angel_mana[actor.index()]
                .iter()
                .any(|row| row
                    .current_original_source
                    .as_ref()
                    .is_some_and(|source| { source.name == "Giada, Font of Hope" })));

            // A native life-gain event supplies the exact current-turn public
            // total used by the actual Snack activation label.
            let mut state = ready(actor);
            put(&mut state, actor, "Midnight Snack", Zone::Battlefield);
            put(
                &mut state,
                actor.opponent(),
                "Goblin Negotiation",
                Zone::Hand,
            );
            state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 1;
            state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 2;
            crate::event::propose_and_commit(
                &mut state,
                crate::event::ProposedEvent::life_gain(actor, 3),
            );
            let mut session = crate::human_bo3_v1::HumanNextFiveSessionV59::from_session(
                FastActorSessionV1::from_next_five_v59_fixture_state(state),
                actor.into(),
            )
            .unwrap();
            let mut projector = crate::human_bo3_v1::HumanNextFiveProjectorV59::new(actor.into());
            let (_, visible) = owned_human_prompt(&mut session, &mut projector, actor);
            assert_eq!(
                visible.state.next_five.snack.gained_this_turn[actor.index()],
                3
            );
            assert!(
                !serde_json::to_string(&visible)
                    .unwrap()
                    .contains("Goblin Negotiation"),
                "opponent's private card identity is absent from the Human DTO"
            );
            let activation = visible
                .actions
                .iter()
                .find(|row| row.label.contains("sacrifice Midnight Snack"))
                .expect("native paid Snack activation row");
            assert!(activation
                .label
                .contains("total life you have gained this turn"));
            let saved = session.snapshot_v59();
            submit_owned(
                &mut session,
                &mut projector,
                &visible,
                activation.action_index,
            );
            session.restore_v59(&saved).unwrap();
            let (_, restored) = owned_human_prompt(&mut session, &mut projector, actor);
            assert!(restored
                .actions
                .iter()
                .any(|row| row.label == activation.label));

            // Drive Goblin Negotiation through its real cast, target, and X
            // prompts using the owning Human projection and action index.
            let mut state = ready(actor);
            for _ in 0..10 {
                put(&mut state, actor, "Mountain", Zone::Battlefield);
            }
            put(&mut state, actor, "Twinflame Tyrant", Zone::Battlefield);
            put(
                &mut state,
                actor.opponent(),
                "Axgard Cavalry",
                Zone::Battlefield,
            );
            put(&mut state, actor, "Goblin Negotiation", Zone::Hand);
            let mut session = crate::human_bo3_v1::HumanNextFiveSessionV59::from_session(
                FastActorSessionV1::from_next_five_v59_fixture_state(state),
                actor.into(),
            )
            .unwrap();
            let mut projector = crate::human_bo3_v1::HumanNextFiveProjectorV59::new(actor.into());
            let (_, cast) = owned_human_prompt(&mut session, &mut projector, actor);
            let cast_action = cast
                .actions
                .iter()
                .find(|row| row.label.contains("Begin casting Goblin Negotiation"))
                .expect("native Goblin cast action");
            submit_owned(
                &mut session,
                &mut projector,
                &cast,
                cast_action.action_index,
            );
            let (_, target) = owned_human_prompt(&mut session, &mut projector, actor);
            let target_action = target
                .actions
                .iter()
                .find(|row| {
                    row.label.contains("creature target for Goblin Negotiation")
                        && row.label.contains("Axgard Cavalry")
                })
                .expect("native Goblin creature target action");
            submit_owned(
                &mut session,
                &mut projector,
                &target,
                target_action.action_index,
            );
            let (_, x_choice) = owned_human_prompt(&mut session, &mut projector, actor);
            let x_action = x_choice
                .actions
                .iter()
                .find(|row| row.label.contains("X = 3"))
                .expect("native Goblin X choice");
            let saved = session.snapshot_v59();
            let x_label = x_action.label.clone();
            submit_owned(
                &mut session,
                &mut projector,
                &x_choice,
                x_action.action_index,
            );
            session.restore_v59(&saved).unwrap();
            let (_, restored_x) = owned_human_prompt(&mut session, &mut projector, actor);
            assert!(restored_x.actions.iter().any(|row| row.label == x_label));
            submit_owned(
                &mut session,
                &mut projector,
                &restored_x,
                restored_x
                    .actions
                    .iter()
                    .find(|row| row.label == x_label)
                    .unwrap()
                    .action_index,
            );
            let completed = (0..16).find_map(|_| {
                let (_, prompt) = owned_human_prompt(&mut session, &mut projector, actor);
                if !prompt.state.next_five.goblin_completed.is_empty() {
                    return Some(prompt.state.next_five.goblin_completed.clone());
                }
                let pass = prompt
                    .actions
                    .iter()
                    .find(|row| row.label == "Pass priority")
                    .expect("native priority pass while Goblin spell resolves");
                submit_owned(&mut session, &mut projector, &prompt, pass.action_index);
                None
            });
            let completed = completed.expect("actual Goblin damage completion fact");
            assert_eq!(completed.len(), 1);
            assert_eq!(completed[0].original_x, 3);
            assert_eq!(completed[0].lethal_damage, 2);
            assert_eq!(completed[0].actual_damage, 6);
            assert_eq!(completed[0].excess, 4);
            assert_eq!(completed[0].tokens_created, 4);

            // This fixture begins at the paid native Replication upkeep
            // target. Restore must preserve the real payment and target menu.
            let (state, source, target, _, _) = paid_replication_at_own_upkeep(actor);
            let mut session = crate::human_bo3_v1::HumanNextFiveSessionV59::from_session(
                FastActorSessionV1::from_next_five_v59_fixture_state(state),
                actor.into(),
            )
            .unwrap();
            let mut projector = crate::human_bo3_v1::HumanNextFiveProjectorV59::new(actor.into());
            let (_, visible) = owned_human_prompt(&mut session, &mut projector, actor);
            let target_action = visible
                .actions
                .iter()
                .find(|row| row.label.contains("Bind the Monster"))
                .expect("actual paid Replication upkeep target");
            assert!(target_action.label.contains("another nonland permanent"));
            assert!(visible.state.next_five.current.iter().any(|row| {
                row.family == crate::rules_meaning_next_five_v59::FamilyV59::Replication
                    && row.source.name == "Extravagant Replication"
            }));
            assert!(visible.state.next_five.triggers.iter().any(|row| {
                row.family == crate::rules_meaning_next_five_v59::FamilyV59::Replication
                    && row.source.original_source.name == "Extravagant Replication"
            }));
            let saved = session.snapshot_v59();
            submit_owned(
                &mut session,
                &mut projector,
                &visible,
                target_action.action_index,
            );
            session.restore_v59(&saved).unwrap();
            let (_, restored) = owned_human_prompt(&mut session, &mut projector, actor);
            assert!(restored
                .actions
                .iter()
                .any(|row| row.label == target_action.label));
            let restored_target_index = restored
                .actions
                .iter()
                .find(|row| row.label == target_action.label)
                .unwrap()
                .action_index;
            submit_owned(
                &mut session,
                &mut projector,
                &restored,
                restored_target_index,
            );
            let mut host_choices = 0;
            for _ in 0..32 {
                let (_, prompt) = owned_human_prompt(&mut session, &mut projector, actor);
                let copy = prompt.state.next_five.aura_copy.as_ref();
                if let Some(host_action) = prompt.actions.iter().find(|row| {
                    row.label.contains("Aura host") && row.label.contains("Llanowar Elves")
                }) {
                    let copy = copy.expect("public source-bound Aura-copy stage");
                    assert_eq!(copy.expanded_count, 2);
                    assert_eq!(copy.chosen_hosts.len(), host_choices);
                    assert_eq!(copy.remaining_count, (2 - host_choices) as u64);
                    assert!(copy
                        .candidate_hosts
                        .iter()
                        .any(|row| row.name == "Llanowar Elves"));
                    assert!(copy
                        .candidate_hosts
                        .iter()
                        .any(|row| row.name == "Axgard Cavalry"));
                    let host_index = host_action.action_index;
                    if host_choices == 1 {
                        let late_snapshot = session.snapshot_v59();
                        let late_label = host_action.label.clone();
                        submit_owned(&mut session, &mut projector, &prompt, host_index);
                        session.restore_v59(&late_snapshot).unwrap();
                        let (_, restored_late) =
                            owned_human_prompt(&mut session, &mut projector, actor);
                        assert!(restored_late
                            .actions
                            .iter()
                            .any(|row| row.label == late_label));
                        let same_host = restored_late
                            .actions
                            .iter()
                            .find(|row| row.label == late_label)
                            .unwrap()
                            .action_index;
                        submit_owned(&mut session, &mut projector, &restored_late, same_host);
                    } else {
                        submit_owned(&mut session, &mut projector, &prompt, host_index);
                    }
                    host_choices += 1;
                    if host_choices == 2 {
                        break;
                    }
                } else {
                    let cavalry = prompt
                        .actions
                        .iter()
                        .find(|row| row.label.starts_with("Activate Axgard Cavalry"))
                        .expect("the real priority menu includes Cavalry's printed activation");
                    assert!(cavalry.label.contains("haste"));
                    assert!(cavalry.label.contains("until end of turn"));
                    let pass = prompt
                        .actions
                        .iter()
                        .find(|row| row.label == "Pass priority")
                        .expect("native priority pass while Replication resolves");
                    submit_owned(&mut session, &mut projector, &prompt, pass.action_index);
                }
            }
            assert_eq!(
                host_choices, 2,
                "both Season-expanded host choices occurred"
            );
            assert_ne!(source, target);
        }
    }
}
