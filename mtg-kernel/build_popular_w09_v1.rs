//! Card programs for the December 2026 two-player extension, lane 09.

use super::{AbilityCostRecipe, AbilityEffectRecipe, ActivatedAbilityRecipe};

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
        _ => &[],
    }
}

pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "Okiba-Gang Shinobi" => "combat_damage_player:damaged_player_discards_2",
        _ => "",
    }
}
