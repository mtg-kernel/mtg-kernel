//! Card programs for the December 2026 two-player extension, lane 10: the
//! Vintage cards of `src/popular_vintage_v1.rs`.

use super::{ActivatedAbilityRecipe, Special};

pub(super) fn special_for(name: &str) -> Option<Special> {
    match name {
        "Gifts Ungiven" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::TargetOpponent",
            program: "crate::popular_vintage_v1::gifts_ungiven",
        }),
        _ => None,
    }
}

pub(super) fn activated_ability_recipes_for(_name: &str) -> &'static [ActivatedAbilityRecipe] {
    &[]
}

pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "Gifts Ungiven" => {
            "spell:search_up_to_4_different_names:reveal:target_opponent_chooses_2_to_graveyard:rest_to_hand:shuffle"
        }
        _ => "",
    }
}
