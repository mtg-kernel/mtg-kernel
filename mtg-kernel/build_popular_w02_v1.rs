//! Card recipes for the December field extension, lane 02.
use super::{
    AbilityCostRecipe::{DiscardSelf, ManaCost, SacrificeSelf, Tap},
    AbilityEffectRecipe, ActivatedAbilityRecipe, Special,
};
pub(super) fn activated_ability_recipes_for(name: &str) -> &'static [ActivatedAbilityRecipe] {
    match name {
        "Fiery Islet" => &[ActivatedAbilityRecipe {
            cost: &[ManaCost("{1}"), Tap, SacrificeSelf],
            effect: AbilityEffectRecipe::DrawCards(1),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Pest Control" => &[ActivatedAbilityRecipe {
            cost: &[ManaCost("{2}"), DiscardSelf],
            effect: AbilityEffectRecipe::DrawCards(1),
            activation_zone: "Hand",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        _ => &[],
    }
}
pub(super) fn additional_mana_abilities_for(name: &str) -> &'static str {
    match name {
        "Fiery Islet" => "&[AdditionalManaAbilityDef { colors: &[ManaColor::U, ManaColor::R], mana_cost: Cost { pips: &[], generic: 0, x_count: 0 }, ability: ManaAbilityDef { cost: ManaAbilityCostDef::TapSelfPayLife(1), amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 0, max_activations_per_turn: None } }]",
        _ => "",
    }
}
pub(super) fn special_for(name: &str) -> Option<Special> {
    match name {
        "Persist" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::CreatureCardInOwnGraveyard",
            program: "crate::popular_w02_v1::persist",
        }),
        "Violent Urge" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::Creature",
            program: "crate::popular_w02_v1::violent_urge",
        }),
        "Pest Control" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::None",
            program: "crate::popular_w02_v1::pest_control",
        }),
        _ => None,
    }
}
pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "Persist" => "spell:return_own_nonlegendary_creature_with_minus_one_counter",
        "Fiery Islet" => "mana:u_or_r_tap_pay_1_life;activated:1_tap_sacrifice_self:draw_1",
        "Violent Urge" => "spell:pump_1_0_first_strike_delirium_double_strike_eot",
        "Pest Control" => "spell:destroy_nonlands_mv_le_1;cycling:2",
        _ => "",
    }
}
