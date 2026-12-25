//! Card programs for the December 2026 two-player extension, lane 10: the
//! Vintage cards of `src/popular_vintage_v1.rs`.

use super::{AbilityCostRecipe, AbilityEffectRecipe, ActivatedAbilityRecipe, Special};

pub(super) fn special_for(name: &str) -> Option<Special> {
    match name {
        "Gifts Ungiven" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::TargetOpponent",
            program: "crate::popular_vintage_v1::gifts_ungiven",
        }),
        "Transmute Artifact" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::None",
            program: "crate::popular_vintage_v1::transmute_artifact",
        }),
        _ => None,
    }
}

pub(super) fn activated_ability_recipes_for(name: &str) -> &'static [ActivatedAbilityRecipe] {
    match name {
        "Necropotence" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::PayLife(1)],
            effect: AbilityEffectRecipe::StandardProgram(
                "crate::popular_vintage_v1::necropotence_exile",
            ),
            activation_zone: "Battlefield",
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
        "Gifts Ungiven" => {
            "spell:search_up_to_4_different_names:reveal:target_opponent_chooses_2_to_graveyard:rest_to_hand:shuffle"
        }
        "Necropotence" => {
            "static:skip_draw_step;discard:exile_discarded_card_from_graveyard;activation:pay_1_life:exile_top_card_face_down:to_hand_at_next_own_end_step"
        }
        "Transmute Artifact" => {
            "spell:sacrifice_artifact:search_artifact_to_battlefield:pay_mana_value_difference_or_graveyard:shuffle"
        }
        _ => "",
    }
}
