//! Printed rules for the December 2026 W07 cards.
use super::{AbilityCostRecipe, AbilityEffectRecipe, ActivatedAbilityRecipe, Special};
use AbilityCostRecipe::{ManaCost, Tap};

pub(super) fn special_for(name: &str) -> Option<Special> {
    let (target_spec, program) = match name {
        "Outrageous Robbery" => (
            "TargetSpec::TargetOpponent",
            "crate::popular_w07_v1::outrageous_robbery",
        ),
        "Strategic Betrayal" => (
            "TargetSpec::TargetOpponent",
            "crate::popular_w07_v1::strategic_betrayal",
        ),
        "Day of Black Sun" => ("TargetSpec::None", "crate::popular_w07_v1::black_sun"),
        "We Say Thee Nay!" => (
            "TargetSpec::AnySpellOnStack",
            "crate::popular_w07_v1::we_say_thee_nay",
        ),
        "Deadly Cover-Up" => ("TargetSpec::None", "crate::popular_w07_v1::deadly_cover_up"),
        "Spider-Sense" => (
            "crate::popular_w07_v1::SPIDER_TARGET",
            "crate::popular_w07_v1::spider_sense",
        ),
        _ => return None,
    };
    Some(Special::StandardProgram {
        target_spec,
        program,
    })
}

pub(super) fn keywords_for(name: &str) -> &'static [&'static str] {
    match name {
        "Dream Beavers" | "Thor, God of Thunder" => &["Keywords::FLYING"],
        "Head of the Hunt" => &["Keywords::FLASH"],
        _ => &[],
    }
}

pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "Thor, God of Thunder" => "flying;etb:exile_own_equipment_instant_or_sorcery_play_through_next_turn;cast_noncreature:damage_any_target_spell_mana_value",
        "Tablet of Discovery" => "etb:mill_one_play_this_turn;mana:tap_r;mana:tap_rr_for_instant_or_sorcery",
        "Beza, the Bounding Spring" => "etb:compare_lands_life_creatures_hand:treasure_gain_four_two_fish_draw",
        "Outrageous Robbery" => "spell:exile_opponent_top_x_face_down_play_any_mana",
        "Strategic Betrayal" => "spell:opponent_exiles_creature_and_graveyard",
        "Day of Black Sun" => "spell:creatures_mv_at_most_x_lose_abilities_eot_then_destroy",
        "Dream Beavers" => "flying;etb:each_opponent_loses_one_gain_one_scry_one",
        "We Say Thee Nay!" => "teamwork:2;spell:counter_unless_pays_two_or_four",
        "Deadly Cover-Up" => "collect_evidence:6;spell:destroy_all_creatures_if_collected_exile_card_and_search_for_copies_draw_for_hand",
        "Head of the Hunt" => "flash;replacement:exile_opposing_dying_creature;when_you_do:create_wolf",
        "Spider-Sense" => "web_slinging:u;spell:counter_instant_sorcery_or_triggered_ability",
        "Riverchurn Monument" => "activate:tap_mill_each_target_two;exhaust:tap_mill_each_target_graveyard_size",
        _ => "",
    }
}

pub(super) fn alt_cost_for(name: &str) -> &'static str {
    match name {
        "We Say Thee Nay!" => "Some(AltCostDef { components: &[CostComponent::Mana(Cost { pips: &[Pip::Colored(ManaColor::U)], generic: 1, x_count: 0 })], condition: AltCostCondition::TeamworkV1(2) })",
        "Spider-Sense" => "Some(AltCostDef { components: &[CostComponent::Mana(Cost { pips: &[Pip::Colored(ManaColor::U)], generic: 0, x_count: 0 }), CostComponent::ReturnControlledPermanentToOwnersHand(PermanentFilterDef::TappedCreatureV1)], condition: AltCostCondition::WebSlingingV1 })",
        _ => "None",
    }
}

pub(super) fn optional_additional_cost_for(name: &str) -> &'static str {
    match name {
        "Deadly Cover-Up" => {
            "Some(OptionalAdditionalCostDef::CollectEvidence { minimum_mana_value: 6 })"
        }
        _ => "None",
    }
}

const RIVER: [ActivatedAbilityRecipe; 2] = [
    ActivatedAbilityRecipe {
        cost: &[ManaCost("{1}"), Tap],
        effect: AbilityEffectRecipe::StandardProgram("crate::popular_w07_v1::riverchurn_two"),
        activation_zone: "Battlefield",
        sorcery_speed_only: false,
        target_spec: "UpToTwoPlayers",
        activation_target_filter: "TargetSpecOnly",
        max_activations_per_turn: None,
    },
    ActivatedAbilityRecipe {
        cost: &[ManaCost("{2}{U}{U}"), Tap],
        effect: AbilityEffectRecipe::StandardProgram("crate::popular_w07_v1::riverchurn_exhaust"),
        activation_zone: "Battlefield",
        sorcery_speed_only: false,
        target_spec: "UpToTwoPlayers",
        activation_target_filter: "TargetSpecOnly",
        max_activations_per_turn: None,
    },
];

pub(super) fn activated_ability_recipes_for(name: &str) -> &'static [ActivatedAbilityRecipe] {
    match name {
        "Riverchurn Monument" => &RIVER,
        _ => &[],
    }
}
