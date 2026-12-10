//! Printed recipes for the first December 2026 coverage lane.
use super::{
    AbilityCostRecipe::{ManaCost, SacrificeSelf, Tap},
    AbilityEffectRecipe, ActivatedAbilityRecipe, Special,
};

pub(super) fn activated_ability_recipes_for(name: &str) -> &'static [ActivatedAbilityRecipe] {
    match name {
        "Dalkovan Encampment" => &[ActivatedAbilityRecipe {
            cost: &[ManaCost("{2}{W}"), Tap],
            effect: AbilityEffectRecipe::StandardProgram("crate::popular_w01_v1::encampment"),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Undergrowth Leopard" => &[ActivatedAbilityRecipe {
            cost: &[ManaCost("{1}"), SacrificeSelf],
            effect: AbilityEffectRecipe::DestroyTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "ArtifactOrEnchantmentPermanent",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Ranger-Captain of Eos" => &[ActivatedAbilityRecipe {
            cost: &[SacrificeSelf],
            effect: AbilityEffectRecipe::StandardProgram("crate::popular_w01_v1::ranger_silence"),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        _ => &[],
    }
}

pub(super) fn keywords_for(name: &str) -> &'static [&'static str] {
    match name {
        "Undergrowth Leopard" => &["Keywords::VIGILANCE"],
        _ => &[],
    }
}

pub(super) fn alt_cost_for(name: &str) -> &'static str {
    match name {
        "Haliya, Guided by Light" => "Some(AltCostDef { components: &[CostComponent::Mana(Cost { pips: &[Pip::Colored(ManaColor::W)], generic: 0, x_count: 0 })], condition: AltCostCondition::WarpFromHand })",
        _ => "None",
    }
}

pub(super) fn special_for(name: &str) -> Option<Special> {
    match name {
        "Molten Rain" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::Land",
            program: "crate::popular_w01_v1::molten_rain",
        }),
        _ => None,
    }
}

pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "Captain James T. Kirk" => "etb_or_attack:choose_one_or_if_empty_hand_one_or_more:discard_1_draw_1:create_red_officer_1_1:controlled_creatures_plus_1_0_eot",
        "Dalkovan Encampment" => "enters_tapped_unless_swamp_or_mountain;activated:2w_tap:each_attack_this_turn:create_two_tapped_attacking_red_warriors_1_1:sacrifice_next_end_step",
        "Undergrowth Leopard" => "vigilance;activated:1_sacrifice_self:destroy_target_artifact_or_enchantment",
        "Anthropological Mission" => "cast_noncreature:quest_counter_self:draw_1:discard_1_unless_quest_at_least_3",
        "Ranger-Captain of Eos" => "etb:may_search_reveal_creature_mv_le_1_to_hand_shuffle;activated:sacrifice_self:opponent_no_noncreature_spells_this_turn",
        "Haliya, Guided by Light" => "warp:w;self_or_other_controlled_creature_or_artifact_enters:gain_1;own_end_step:draw_1_if_gained_3_life",
        "Molten Rain" => "spell:destroy_target_land:if_nonbasic_damage_2_to_controller",
        _ => "",
    }
}
