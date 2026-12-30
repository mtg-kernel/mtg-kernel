//! Card programs for the December 2026 two-player extension, lane 09.

use super::{AbilityCostRecipe, AbilityEffectRecipe, ActivatedAbilityRecipe, Special};

pub(super) fn special_for(name: &str) -> Option<Special> {
    match name {
        "Jolted Awake" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::UpToOneCardInGraveyards",
            program: "crate::popular_w09_v1::jolted_awake",
        }),
        "Culling Ritual" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::None",
            program: "crate::popular_w09_v1::culling_ritual",
        }),
        "Extinction Event" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::None",
            program: "crate::popular_w09_v1::extinction_event",
        }),
        "Ashiok, Dream Render" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::None",
            program: "crate::eternal_cube_c9c_v1::planeswalker_enter",
        }),
        _ => None,
    }
}

pub(super) fn activated_ability_recipes_for(name: &str) -> &'static [ActivatedAbilityRecipe] {
    match name {
        "Okiba-Gang Shinobi" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: Some("B"),
                    generic: 3,
                },
                AbilityCostRecipe::ReturnControlledUnblockedAttacker,
            ],
            effect: AbilityEffectRecipe::PutSourceOntoBattlefieldTappedAndAttacking,
            activation_zone: "Hand",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Jolted Awake" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::ManaCost("{2}"),
                AbilityCostRecipe::DiscardSelf,
            ],
            effect: AbilityEffectRecipe::DrawCards(1),
            activation_zone: "Hand",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Hopeless Nightmare" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::ManaCost("{2}{B}")],
            effect: AbilityEffectRecipe::StandardProgram(
                "crate::popular_w09_v1::sacrifice_nightmare",
            ),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Ashiok, Dream Render" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Loyalty(-1)],
            effect: AbilityEffectRecipe::StandardProgram("crate::popular_w09_v1::ashiok_minus_one"),
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "AnyPlayer",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        _ => &[],
    }
}

pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "Okiba-Gang Shinobi" => "combat_damage_player:damaged_player_discards_2",
        "Ashiok, Dream Render" => "static:opponent_spells_and_abilities_cant_cause_their_controller_to_search_own_library;loyalty:-1_mill_target_player_4_then_exile_opposing_graveyard",
        "Culling Ritual" => "spell:destroy_nonland_mv_le_2:add_black_or_green_for_each_destroyed",
        "Extinction Event" => "spell:choose_odd_or_even:exile_creatures_of_chosen_mana_value_parity",
        "Aviary Mechanic" => "etb:may_return_another_controlled_permanent_to_owners_hand",
        "Hopeless Nightmare" => "etb:opponent_discards_1_loses_2;left_battlefield_to_graveyard:scry_2;activation:sacrifice_source",
        "Jolted Awake" => "spell:up_to_one_own_graveyard_artifact_or_creature:gain_energy_2:may_pay_mv_energy_to_return;cycling:2",
        _ => "",
    }
}
