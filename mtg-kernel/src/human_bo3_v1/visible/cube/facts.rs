//! Optional details derived from the same immutable session as the menu.
//! A lookup failure loses only the detail, never the executable row.
use super::modes::summary;
use super::*;
use crate::card_def::{
    self, CardDef, CostComponent as Cost, PermanentFilter as Filter, PermanentFilterDef as Return,
    Subtype,
};
use crate::engine;
use crate::ids::ObjectId;
use crate::state::GameState;
use labels::mana;

#[derive(Default)]
pub(super) struct Facts {
    pub(super) activations: Vec<Option<String>>,
    pub(super) triggers: Vec<Option<String>>,
    pub(super) mightstone: bool,
    pub(super) options: Vec<String>,
}

impl Facts {
    pub(super) fn read(menu: &CubeMenu<'_>, handles: &Handles) -> Self {
        let state = menu.session.game_state();
        let mut facts = Self::default();
        let Some(first) = menu.actions.first() else {
            return facts;
        };
        if matches!(first, A::ChooseEffectOption { .. }) {
            facts.options = options(state, first, handles).unwrap_or_default();
        }
        if matches!(
            first,
            A::OrderTriggers { .. } | A::ChooseTriggerOrderNext { .. } | A::ChooseSpellMode { .. }
        ) {
            for (i, pending) in state.engine.pending_triggers.iter().enumerate() {
                let visible = menu
                    .observation
                    .projection
                    .surface
                    .engine_context
                    .pending_triggers
                    .get(i)
                    .filter(|t| t.controller == menu.observation.acting_player)
                    .and_then(|t| t.source.as_ref())
                    .filter(|s| {
                        s.zone != Zone::Hand && s.zone != Zone::Library && handles.get(s).is_ok()
                    });
                let def = visible.filter(|s| {
                    pending.source_contract.is_some_and(|saved| {
                        saved.source.0 == s.arena_id && saved.card_def == s.card_db_id
                    })
                });
                if i == 0
                    && matches!(first, A::ChooseSpellMode { .. })
                    && engine::pending_trigger_choose_mode_active_v1(state)
                {
                    facts.mightstone = def
                        .and_then(|s| {
                            crate::eternal_cube_c3c_v1::trigger_modes(
                                card_def::CARD_DEFS.get(usize::from(s.card_db_id))?.name,
                                &pending.effect,
                            )
                        })
                        .is_some();
                }
                facts
                    .triggers
                    .push(def.and_then(|s| summary(s.card_db_id, &pending.effect)));
            }
        }
        // A granted or copied ability without a proven printed slot gets
        // an ordinal among this permanent's live activations.
        for (index, action) in menu.actions.iter().enumerate() {
            if let A::ActivateAbility {
                source,
                ability_index,
                granted_ability,
                ..
            } = action
            {
                facts.activations.resize(index + 1, None);
                let ordinal = menu.actions[..=index]
                    .iter()
                    .filter(|a| matches!(a, A::ActivateAbility { source: s, .. } if s == source))
                    .count();
                let detail = activation(
                    menu,
                    handles,
                    source,
                    *ability_index,
                    granted_ability,
                    ordinal,
                );
                facts.activations[index] =
                    Some(detail.unwrap_or_else(|| format!("available ability {ordinal}")));
            }
        }
        facts
    }
}

fn activation(
    menu: &CubeMenu<'_>,
    handles: &Handles,
    source: &Card,
    index: u8,
    grant: &GrantedAbilityPublicV1,
    ordinal: usize,
) -> Option<String> {
    let state = menu.session.game_state();
    let id = ObjectId(source.arena_id);
    let live = state.objects.try_get(id)?;
    if live.v4.face_down_v1.is_some()
        || &crate::rl::card_ref(state, id).ok()? != source
        || handles.get(source).is_err()
        || !matches!(
            source.zone,
            Zone::Battlefield | Zone::Graveyard | Zone::Hand
        )
        || (source.zone == Zone::Hand && source.owner != menu.observation.acting_player)
    {
        return None;
    }
    let def = card_def::CARD_DEFS.get(usize::from(source.card_db_id))?;
    let ability = engine::resolved_activated_ability(source.card_db_id, index, state, id)?;
    if ability.activation_zone != source.zone
        || !engine::activated_ability_face_active(state, id, &ability)
    {
        return None;
    }
    let slot = if let Some((donor, local)) = grant.as_ref() {
        if donor.zone != Zone::Exile {
            return None;
        }
        let donor_name = handles.name(donor).ok()?;
        let granted = crate::standard_cards_v1::cauldron_ability_of(donor.card_db_id, *local)?;
        if granted.cost != ability.cost || (granted.effect)() != (ability.effect)() {
            return None;
        }
        format!("ability {} from {donor_name}", u32::from(*local) + 1)
    } else if usize::from(index) < def.activated_abilities.len() {
        let slots: Vec<_> = def
            .activated_abilities
            .iter()
            .enumerate()
            .filter(|(_, a)| engine::activated_ability_face_active(state, id, a))
            .map(|(i, _)| i)
            .collect();
        let pos = slots.iter().position(|&i| i == usize::from(index))? + 1;
        format!("ability {pos} of {}", slots.len())
    } else {
        match index {
            crate::eternal_vintage_v1::SAGA_MANA_INDEX => {
                let crate::effect::EffectOp::AddMana {
                    player: crate::effect::PlayerRef::Controller,
                    colors,
                } = (ability.effect)()
                else {
                    return None;
                };
                if ability.cost != [Cost::Tap] || colors != [ManaColor::C] {
                    return None;
                }
                return Some("tap to add {C} (Urza's Saga chapter I)".into());
            }
            crate::eternal_vintage_v1::SAGA_CONSTRUCT_INDEX => {
                let crate::effect::EffectOp::CreateToken {
                    token_def,
                    controller: crate::effect::PlayerRef::Controller,
                } = (ability.effect)()
                else {
                    return None;
                };
                let token = card_def::CARD_DEFS.get(usize::from(token_def))?;
                format!("create {} (Urza's Saga chapter II)", token.name)
            }
            _ => format!("available ability {ordinal}"),
        }
    };
    let mut pieces = vec![slot];
    let costs = ability.cost;
    let variable = costs
        .iter()
        .any(|c| matches!(c, Cost::Mana(m) if m.x_count > 0))
        || crate::waterbend_v1::printed_cost(state, id, costs).is_some();
    if !variable {
        if let Some(total) = engine::activation_mana_payment(costs, live.controller, id, state) {
            pieces.push(format!("pay {}", mana(total)));
        }
    }
    for cost in costs {
        if matches!(cost, Cost::Mana(_)) && !variable {
            continue;
        }
        if let Some(text) = component(*cost, def) {
            pieces.push(text);
        }
    }
    if let Some(search) = labels::cube_fetchland(def, source, index, &ability, menu.observation) {
        pieces.push(search);
    }
    if ability.sorcery_speed_only {
        pieces.push("sorcery speed".into());
    }
    Some(pieces.join(", "))
}

fn component(cost: Cost, def: &CardDef) -> Option<String> {
    Some(match cost {
        Cost::Mana(c) => format!("base {}", mana(c)),
        Cost::Loyalty(0) => "loyalty 0".into(),
        Cost::Loyalty(n) => format!("loyalty {n:+}"),
        Cost::LoyaltyX => "loyalty -X".into(),
        Cost::Tap => "tap".into(),
        Cost::SacrificeSelf => "sacrifice this".into(),
        Cost::ExileSelf => "exile this".into(),
        Cost::DiscardSelf => "discard this".into(),
        Cost::ReturnSelfToOwnersHandV1 => "return this to hand".into(),
        Cost::Crew(n) => format!("crew {n}"),
        Cost::RemoveChargeCounterFromSelf => "remove a charge counter".into(),
        Cost::RemoveNetCounterFromSelf => "remove a net counter".into(),
        Cost::RemovePlusOneCounterFromSelfV1 => "remove a +1/+1 counter".into(),
        Cost::PayLife(n) => format!("pay {n} life"),
        Cost::PayEnergyV1(n) => format!("pay {n} energy"),
        Cost::DiscardCards(n) => format!("discard {n}"),
        Cost::ExileCardFromHandWithColorV1(c) => format!("exile a {} card from hand", color(c)),
        Cost::ExileOtherGraveyardCardsWithCardTypesV1(n) => {
            format!("exile other graveyard cards covering at least {n} card types")
        }
        Cost::ExileOtherCardsFromOwnGraveyard(n) => {
            format!("exile {n} other cards from your graveyard")
        }
        Cost::ReturnControlledPermanentToOwnersHand(Return::LandWithSubtype(Subtype::Island)) => {
            "return an Island to hand".into()
        }
        Cost::ReturnControlledPermanentsToOwnersHandV1 {
            count,
            filter: Return::LandWithSubtype(Subtype::Island),
        } => format!("return {count} Islands to hand"),
        Cost::ConvokeMana(m) => format!(
            "{} {}",
            if def.name == "Kappa Cannoneer" {
                "improvise"
            } else {
                "convoke"
            },
            mana(m)
        ),
        Cost::SacrificeOtherControlledCreatures(n) => format!("sacrifice {n} other creature(s)"),
        Cost::SacrificeLands(n) => format!("sacrifice {n} land(s)"),
        Cost::SacrificeControlled { count, filter } => {
            let object = match filter {
                Filter::Artifact => "artifact",
                Filter::Creature => "creature",
                Filter::Land => "land",
                Filter::AnotherArtifact => "other artifact",
                Filter::AnotherArtifactOrCreatureV1 => "other artifact or creature",
                Filter::ArtifactOrCreature => "artifact or creature",
                Filter::Token => "token",
                Filter::NonlandV1 => "nonland permanent",
                Filter::ForestOrPlainsV1 => "Forest or Plains",
                Filter::GreenCreatureV1 => "green creature",
                Filter::NontokenArtifactV1 => "nontoken artifact",
                Filter::WithSubtypeV1(Subtype::Mountain) => "Mountain",
                Filter::WithSubtypeV1(Subtype::Goblin) => "Goblin",
                _ => "permanent",
            };
            format!(
                "sacrifice {count} {object}{}",
                if count == 1 { "" } else { "s" }
            )
        }
        Cost::TapOtherUntappedControlledCreatureV1 => "tap another creature".into(),
        Cost::ExileTopCardOfLibraryV1 => "exile the top card of your library".into(),
        Cost::ReturnControlledUnblockedAttackerToOwnersHand => {
            "return an unblocked attacker to hand".into()
        }
        _ => return None,
    })
}

fn components(cost: &[Cost], def: &CardDef) -> Option<String> {
    let parts = cost
        .iter()
        .map(|c| component(*c, def))
        .collect::<Option<Vec<_>>>()?;
    Some(parts.join(", "))
}

pub(super) fn cast_cost(def: &CardDef, mode: CastMode) -> Option<String> {
    match mode {
        CastMode::Normal => Some(format!("base {}", mana(def.cost))),
        CastMode::Alternative => components(def.alt_cost.as_ref()?.components, def),
    }
}

fn options(state: &GameState, action: &A, handles: &Handles) -> Option<Vec<String>> {
    use crate::eternal_cards_v1::e3::{entry_choice_issuer_v1, EntryChoiceIssuerV1 as I};
    let A::ChooseEffectOption {
        source,
        option_count,
        actor,
        ..
    } = action
    else {
        return None;
    };
    if handles.get(source).is_err()
        || source.zone == Zone::Library
        || (source.zone == Zone::Hand && source.owner != *actor)
    {
        return None;
    }
    // The first route can be a legacy fixed cost or printed flashback.
    // Read the bound menu here, independently of its provisional payment.
    if let Some(choice) = state
        .engine
        .pending_cast
        .as_ref()
        .and_then(|p| p.sphinx_lore_v1)
        .filter(|c| c.selected.is_none())
    {
        use engine::sphinx_lore_cast_v1::{options_record, RouteV1 as R};
        let menu = options_record(state, choice.options_history_index).ok()?;
        if menu.routes.len() != usize::from(*option_count)
            || PlayerSeatV1::from(menu.controller) != *actor
            || crate::rl::card_ref(state, menu.spell).ok()? != *source
        {
            return None;
        }
        let def = card_def::CARD_DEFS.get(usize::from(menu.card_def))?;
        let printed = |cost: &[Cost]| components(cost, def);
        let base = if crate::eternal_lurrus_v1::granted_escape_cost_form1(def).is_some() {
            "the chosen spell's mana cost".into()
        } else {
            format!("base {}", mana(def.cost))
        };
        return menu
            .routes
            .iter()
            .map(|r| {
                Some(match r {
                    R::PrintedFlashback => format!(
                        "Printed flashback ({})",
                        printed(def.flashback.as_ref()?.cost)?
                    ),
                    R::Escape => {
                        format!("Printed escape ({})", printed(def.escape.as_ref()?.cost)?)
                    }
                    R::Breach => {
                        format!("Underworld Breach escape ({base}, exile 3 other graveyard cards)")
                    }
                    R::Normal => format!("Cast with graveyard permission ({base})"),
                    R::Retrace => format!("Retrace ({base}, discard a land)"),
                    R::Snapcaster => format!("Granted flashback (base {})", mana(def.cost)),
                    R::Granted { .. } | R::BeamMeUp => return None,
                })
            })
            .collect();
    }
    if let Some((
        issuer,
        engine::Decision::ChooseEffectOption {
            player,
            source: id,
            option_count: count,
        },
    )) = entry_choice_issuer_v1(state)
    {
        if count != *option_count
            || PlayerSeatV1::from(player) != *actor
            || &crate::rl::card_ref(state, id).ok()? != source
        {
            return None;
        }
        let mut result = Vec::new();
        let targets = match issuer {
            I::EntryLifePayment { fee } => {
                return Some(vec!["Enter tapped".into(), format!("Pay {fee} life")])
            }
            I::MultiversalPassageType => {
                return Some(
                    ["Plains", "Island", "Swamp", "Mountain", "Forest"]
                        .map(|ty| format!("Choose {ty}"))
                        .into(),
                )
            }
            I::ViviOrnitier => {
                let combo = crate::eternal_cube_c7b_v1::pending_combo_mana_v1(state)?;
                return Some(
                    (combo.min_second..=combo.max_second)
                        .map(|second| {
                            format!(
                                "Add {} {{{}}} and {second} {{{}}}",
                                combo.amount - second,
                                labels::color(combo.first),
                                labels::color(combo.second)
                            )
                        })
                        .collect(),
                );
            }
            I::MoxDiamond => {
                result.push("Put Mox Diamond into the graveyard".into());
                crate::eternal_legacy_e7a_v1::hand_land_cards(state, player)
            }
            I::PhantasmalImageCopy | I::SuperiorSpiderManCopy => {
                result.push("Do not copy".into());
                crate::eternal_cube_c8b_v1::entry_copy_choice_v1(state)?.1
            }
            I::Painter => {
                return Some(
                    crate::eternal_legacy_e9a_v1::statics::COLORS
                        .iter()
                        .map(|&c| format!("Choose {}", color(c)))
                        .collect(),
                )
            }
            _ => return None,
        };
        for target in targets {
            let card = crate::rl::card_ref(state, target).ok()?;
            let verb = if matches!(issuer, I::MoxDiamond) {
                if card.zone != Zone::Hand || card.owner != *actor {
                    return None;
                }
                "Discard"
            } else {
                if !matches!(card.zone, Zone::Battlefield | Zone::Graveyard) {
                    return None;
                }
                "Copy"
            };
            result.push(format!("{verb} {}", handles.name(&card).ok()?));
        }
        return (result.len() == usize::from(count)).then_some(result);
    }
    if let Some(copy) = &state.engine.pending_spell_copy {
        if copy.stage == engine::SpellCopyStage::Copy && copy.resolving_source.0 == source.arena_id
        {
            return Some(vec!["Decline to copy".into(), "Copy the spell".into()]);
        }
    }
    if state.engine.pending_cast.is_some() || state.engine.pending_activation.is_some() {
        return None;
    }
    if let Some(pending) = &state.engine.pending_effect {
        if pending.resolving_item.source.0 != source.arena_id {
            return None;
        }
        if let Some(crate::effect::PendingEffectChoice::ChooseOption { purpose, .. }) =
            &pending.choice
        {
            use crate::effect::EffectOptionChoicePurpose as P;
            match purpose {
                P::SurveilTopCard { .. } | P::ExploreNonlandTop { .. } => {
                    return Some(vec!["Keep on top".into(), "Put into the graveyard".into()])
                }
                P::OwnerLibrarySecondOrBottom { .. } => {
                    return Some(vec![
                        "Put second from the top".into(),
                        "Put on the bottom".into(),
                    ])
                }
                P::OwnerLibraryTopOrBottom { .. } => {
                    return Some(vec!["Put on top".into(), "Put on the bottom".into()])
                }
                _ => {}
            }
        }
    }
    None
}
