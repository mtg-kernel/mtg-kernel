//! Classify each ability before checking restrictions and quoting its cost.
//! A borrowed ability uses the donor's text and the host's current name.

use super::{
    activation_target_prefix_can_complete, can_pay_activation_components, can_pay_components,
};
#[cfg(feature = "eternal-fixtures")]
use super::{can_pay_effect_mana, replaced_mana_v1};
#[cfg(feature = "eternal-fixtures")]
use crate::card_def::CostComponent;
use crate::card_def::{self, ActivatedAbilityDef};
use crate::effect::EffectOp;
#[cfg(feature = "eternal-fixtures")]
use crate::eternal_legacy_e7a_v1::ManaActivation;
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
#[cfg(feature = "eternal-fixtures")]
use crate::state::CastMethodV4;
use crate::state::GameState;

pub(super) enum Activation {
    Nonmana,
    Gwenna,
    BorrowedTap(ManaColor),
    Unlock,
    #[cfg(feature = "eternal-fixtures")]
    Mana(ManaActivation),
    #[cfg(feature = "eternal-fixtures")]
    Foretell,
    #[cfg(feature = "eternal-fixtures")]
    Suspend,
}

impl Activation {
    pub(super) fn printed(
        state: &GameState,
        source: ObjectId,
        index: u8,
        def: &card_def::CardDef,
    ) -> Self {
        if crate::standard_cards_v1::is_special_action(def, index) {
            return Self::Unlock;
        }
        #[cfg(feature = "eternal-fixtures")]
        {
            if let Some(mana) =
                crate::eternal_legacy_e7a_v1::printed_mana_activation(def.name, index.into())
            {
                return Self::Mana(mana);
            }
            if crate::eternal_pauper_e6a_v1::is_foretell_action(state, source, index) {
                return Self::Foretell;
            }
            if crate::eternal_legacy_e7a_v1::is_special_activation(state, source, index) {
                // Arena and the Guides were classified above.
                return Self::Suspend;
            }
        }
        #[cfg(not(feature = "eternal-fixtures"))]
        let _ = (state, source);
        Self::creature_ability(def, index.into())
    }

    // Only called for a real printed slot or a validated Cauldron donor.
    // Cauldron synthesizes the donor's plain mana taps after its printed list.
    pub(super) fn creature_ability(def: &card_def::CardDef, local: usize) -> Self {
        if let Some(ability) = def.activated_abilities.get(local) {
            if def.name == "Gwenna, Eyes of Gaea"
                && matches!(
                    (ability.effect)(),
                    EffectOp::StandardLegendV1(
                        crate::standard_legends_v1::LegendEffectV1::GwennaMana(..)
                    )
                )
            {
                return Self::Gwenna;
            }
        } else if let Some(&color) = def
            .mana_ability_choices
            .get(local - def.activated_abilities.len())
        {
            return Self::BorrowedTap(color);
        }
        Self::Nonmana
    }

    pub(super) fn uses_announcement(&self) -> bool {
        matches!(self, Self::Nonmana | Self::Unlock)
    }

    pub(super) fn allowed(&self, state: &GameState, player: PlayerId, source: ObjectId) -> bool {
        match self {
            Self::Nonmana => nonmana_allowed(state, player, source),
            Self::Unlock => true,
            #[cfg(feature = "eternal-fixtures")]
            Self::Foretell => state.objects.get(source).owner == player,
            // Suspend needs permission to begin casting the card (702.62a).
            // Neither the absent mana cost of Gaea's Will nor a cost increase
            // on a later cast changes what it costs to suspend.
            #[cfg(feature = "eternal-fixtures")]
            Self::Suspend => {
                state.objects.get(source).owner == player
                    && !crate::eternal_vintage_v1::cast_prohibited(state, player)
                    && !crate::eternal_sideboard_s1a_v1::statics::cast_prohibited(
                        state,
                        player,
                        source,
                        CastMethodV4::Normal,
                        0,
                        0,
                    )
            }
            _ => !crate::standard_cards_v1::activations_locked(state, source),
        }
    }

    pub(super) fn payable(
        &self,
        state: &GameState,
        player: PlayerId,
        source: ObjectId,
        ability: &ActivatedAbilityDef,
    ) -> bool {
        match self {
            // These activations tap immediately. Check the tap, including
            // summoning sickness, without quoting a nonmana activation tax.
            Self::Gwenna => can_pay_components(ability.cost, player, source, state),
            Self::BorrowedTap(color) => {
                state.players[player.index()].mana_pool[color.pool_index()] < u8::MAX
                    && can_pay_components(ability.cost, player, source, state)
            }
            #[cfg(feature = "eternal-fixtures")]
            Self::Mana(ManaActivation::ExertArena) => {
                replaced_mana_v1::arena_exert_payment(state, player, source).is_some()
            }
            #[cfg(feature = "eternal-fixtures")]
            Self::Mana(ManaActivation::ExileGuide(color)) => {
                state.players[player.index()].mana_pool[color.pool_index()] < u8::MAX
            }
            // Match the noncast payer used when the card leaves the hand.
            #[cfg(feature = "eternal-fixtures")]
            Self::Foretell => can_pay_effect_mana(player, &[], 2, state),
            #[cfg(feature = "eternal-fixtures")]
            Self::Suspend => can_pay_effect_mana(player, &[ManaColor::G], 0, state),
            Self::Nonmana | Self::Unlock => {
                can_pay_activation_components(ability.cost, player, source, state)
                    && activation_target_prefix_can_complete(source, ability, &[], state)
            }
        }
    }
}

pub(super) fn nonmana_allowed(state: &GameState, player: PlayerId, source: ObjectId) -> bool {
    if crate::standard_cards_v1::activations_locked(state, source) {
        return false;
    }
    #[cfg(feature = "eternal-fixtures")]
    {
        !crate::eternal_legacy_e9a_v1::statics::split_second_active(state)
            && !crate::eternal_premodern_p3d_v1::abeyance_active(state, player)
            && crate::eternal_lurrus_v1::activation_allowed(state, source)
            && crate::eternal_legacy_e5b_v1::activation_allowed(state, source)
            && crate::eternal_sideboard_s1a_v1::statics::activation_allowed(state, source)
    }
    #[cfg(not(feature = "eternal-fixtures"))]
    {
        let _ = player;
        true
    }
}

/// Room doors pass through ordinary staged payment. The public cost
/// reader also asks for the printed cost of immediate special actions.
/// A grant with the same price must still pay its own activation costs.
#[cfg(feature = "eternal-fixtures")]
pub(super) fn uses_printed_cost(
    state: &GameState,
    source: ObjectId,
    components: &[CostComponent],
) -> bool {
    if crate::eternal_lurrus_v1::is_companion_source(state, source) {
        return true;
    }
    let live = state.objects.get(source);
    let def = &card_def::CARD_DEFS[live.card_def as usize];
    def.activated_abilities
        .iter()
        .enumerate()
        .any(|(i, ability)| {
            ability.activation_zone == live.zone
                && std::ptr::eq(ability.cost, components)
                && !matches!(
                    Activation::printed(state, source, i as u8, def),
                    Activation::Nonmana
                )
        })
}
