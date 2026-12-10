//! Printed abilities and card programs for the December 2026 extension, W08.

pub(super) fn keywords_for(name: &str) -> &'static [&'static str] {
    match name {
        "Mockingbird" => &["Keywords::FLYING"],
        "The Unagi of Kyoshi Island" => &["Keywords::FLASH"],
        "Salt Vampire" => &["Keywords::LIFELINK"],
        "Captain Marvel, Earth's Protector" => {
            &["Keywords::FLASH", "Keywords::FLYING", "Keywords::LIFELINK"]
        }
        "Qarsi Revenant" => &[
            "Keywords::FLYING",
            "Keywords::DEATHTOUCH",
            "Keywords::LIFELINK",
        ],
        _ => &[],
    }
}

pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "Mockingbird" => "flying;as_enters:may_copy_creature_mv_le_mana_spent:plus_bird_flying",
        "Salt Vampire" => {
            "lifelink;etb:look_target_opponent_hand:may_exile_nonland_then_they_draw_1"
        }
        "Pinnacle Starcage" => "etb:exile_artifacts_creatures_mv_le_2_until_leaves;activated:6ww:linked_exile_to_graveyard:robots:sacrifice",
        "Professor Dellian Fel" => "loyalty:+2:gain_life_3;0:draw_1_lose_1;-3:destroy_creature;-6:emblem_gain_life_target_opponent_loses_that_much",
        "Vren, the Relentless" => "ward:2;replace:opposing_creature_death_exile;each_end_step:rats_per_opposing_creature_exiled_this_turn",
        "Vren Rat Token" => "static:plus_1_1_per_other_controlled_rat",
        "Captain Marvel, Earth's Protector" => "flash;flying;lifelink;power_up:5ww:plus_one_and_indestructible_counters",
        "Qarsi Revenant" => "flying;deathtouch;lifelink;renew:2b:target_creature_flying_deathtouch_lifelink_counters",
        "The Unagi of Kyoshi Island" => "flash;ward:waterbend_4;opponent_draws_second_card:draw_2",
        _ => "",
    }
}

use super::{AbilityCostRecipe, AbilityEffectRecipe, ActivatedAbilityRecipe};

const fn ability(
    cost: &'static [AbilityCostRecipe],
    program: &'static str,
    target_spec: &'static str,
) -> ActivatedAbilityRecipe {
    ActivatedAbilityRecipe {
        cost,
        effect: AbilityEffectRecipe::StandardProgram(program),
        activation_zone: "Battlefield",
        sorcery_speed_only: false,
        target_spec,
        activation_target_filter: "TargetSpecOnly",
        max_activations_per_turn: None,
    }
}

const STARCAGE: [ActivatedAbilityRecipe; 1] = [ability(
    &[AbilityCostRecipe::ManaCost("{6}{W}{W}")],
    "crate::popular_w08_v1::starcage_recycle",
    "None",
)];

const fn loyalty(
    cost: &'static [AbilityCostRecipe],
    program: &'static str,
    target: &'static str,
) -> ActivatedAbilityRecipe {
    ActivatedAbilityRecipe {
        sorcery_speed_only: true,
        ..ability(cost, program, target)
    }
}

const DELLIAN: [ActivatedAbilityRecipe; 4] = [
    loyalty(
        &[AbilityCostRecipe::Loyalty(2)],
        "crate::popular_w08_v1::dellian_gain",
        "None",
    ),
    loyalty(
        &[AbilityCostRecipe::Loyalty(0)],
        "crate::popular_w08_v1::dellian_draw",
        "None",
    ),
    loyalty(
        &[AbilityCostRecipe::Loyalty(-3)],
        "crate::popular_w08_v1::dellian_destroy",
        "Creature",
    ),
    loyalty(
        &[AbilityCostRecipe::Loyalty(-6)],
        "crate::popular_w08_v1::dellian_emblem",
        "None",
    ),
];

const CAPTAIN: [ActivatedAbilityRecipe; 1] = [ability(
    &[AbilityCostRecipe::ManaCost("{5}{W}{W}")],
    "crate::popular_w08_v1::power_up",
    "None",
)];
const QARSI: [ActivatedAbilityRecipe; 1] = [ActivatedAbilityRecipe {
    activation_zone: "Graveyard",
    sorcery_speed_only: true,
    ..ability(
        &[
            AbilityCostRecipe::ManaCost("{2}{B}"),
            AbilityCostRecipe::ExileSelf,
        ],
        "crate::popular_w08_v1::renew",
        "Creature",
    )
}];

pub(super) fn activated_ability_recipes_for(name: &str) -> &'static [ActivatedAbilityRecipe] {
    match name {
        "Captain Marvel, Earth's Protector" => &CAPTAIN,
        "Qarsi Revenant" => &QARSI,
        "Professor Dellian Fel" => &DELLIAN,
        "Pinnacle Starcage" => &STARCAGE,
        _ => &[],
    }
}

pub(super) fn ward_cost_for(name: &str) -> &'static str {
    match name {
        "Vren, the Relentless" => "Some(WardCostDef::Generic(2))",
        _ => "None",
    }
}

pub(super) fn object_name_for(name: &str) -> Option<&'static str> {
    (name == "Vren Rat Token").then_some("Rat")
}
