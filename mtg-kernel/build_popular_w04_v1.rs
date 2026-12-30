//! Recipes for December 2026 W04.
use super::{AbilityCostRecipe, AbilityEffectRecipe, ActivatedAbilityRecipe, Special};

pub(super) fn special_for(name: &str) -> Option<Special> {
    let (target_spec, program) = match name {
        "Wear // Tear" => (
            "TargetSpec::ArtifactPermanent",
            "crate::popular_w04_v1::destroy",
        ),
        "End of the Hunt" => ("TargetSpec::TargetOpponent", "crate::popular_w04_v1::hunt"),
        "Glistening Deluge" => ("TargetSpec::None", "crate::popular_w04_v1::deluge"),
        "March of Otherworldly Light" => (
            "crate::popular_w04_v1::MARCH_TARGET",
            "crate::popular_w04_v1::march",
        ),
        "Strix Serenade" => (
            "crate::popular_w04_v1::STRIX_TARGET",
            "crate::eternal_sideboard_s1a_v1::swan_song",
        ),
        "Ob Nixilis, the Adversary" | "The Theorist, Jace Beleren" => {
            ("TargetSpec::None", "crate::eternal_cube_c6c_v1::jace")
        }
        "Ancient Vendetta" => (
            "TargetSpec::TargetOpponent",
            "crate::popular_w04_v1::vendetta",
        ),
        "Avengers Disassembled" => ("TargetSpec::None", "crate::popular_w04_v1::avengers_damage"),
        "Ultima" => ("TargetSpec::None", "crate::popular_w04_v1::ultima"),
        _ => return None,
    };
    Some(Special::StandardProgram {
        target_spec,
        program,
    })
}

pub(super) fn mode2_for(name: &str) -> &'static str {
    match name {
        "Wear // Tear" => "Some(ModeDef { target_spec: TargetSpec::EnchantmentPermanent, effect: crate::popular_w04_v1::destroy })",
        "Avengers Disassembled" => "Some(ModeDef { target_spec: TargetSpec::Land, effect: crate::popular_w04_v1::avengers_land })",
        _ => "None",
    }
}

pub(super) fn mode3_for(name: &str) -> &'static str {
    match name {
        "Avengers Disassembled" => "Some(ModeDef { target_spec: TargetSpec::Land, effect: crate::popular_w04_v1::avengers_both })",
        "Wear // Tear" => "Some(ModeDef { target_spec: crate::popular_w04_v1::FUSED_TARGETS, effect: crate::popular_w04_v1::fused })",
        _ => "None",
    }
}

pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "Wear // Tear" => {
            "split:wear_1r_destroy_artifact:tear_w_destroy_enchantment:fuse_from_hand"
        }
        "End of the Hunt" => "spell:opponent_exiles_greatest_mv_creature_or_planeswalker",
        "Glistening Deluge" => "spell:all_creatures_minus_1:green_or_white_minus_2_eot",
        "Ingot Chewer" => "etb:destroy_target_artifact;etb_if_evoked:sacrifice_source",
        "Mox Amber" => "mana:tap_add_color_of_controlled_legendary_creature_or_planeswalker",
        "March of Otherworldly Light" => "spell:xw_exile_artifact_creature_enchantment_mv_at_most_x:exile_white_hand_cards_reduce_two_each",
        "Strix Serenade" => "spell:counter_artifact_creature_or_planeswalker:its_controller_creates_2_2_blue_flying_bird",
        "The Theorist, Jace Beleren" => "loyalty_start:3;opponent_draw_step:draw_1;plus1:illusion;minus2:bounce_up_to_one_opposing_artifact_or_creature;minus6:draw3_then_team_counters_hand_size",
        "Blue Illusion Token" => "token:1_1_blue_illusion",
        "Devil Token" => "token:1_1_red_devil;dies:one_damage_any_target",
        "Ob Nixilis, the Adversary" => "loyalty_start:3;casualty_x:nonlegendary_copy_loyalty_x;plus1:opponent_discard_or_lose2_gain2_if_demon_or_devil;minus2:devil;minus7:target_draw7_lose7",
        "Ancient Vendetta" => "spell:name_then_search_opponent_graveyard_hand_library_exile_up_to_4_shuffle",
        "Avengers Disassembled" => "spell:choose_one_or_both:3_each_creature:destroy_land_controller_may_find_basic_tapped",
        "Ultima" => "spell:destroy_all_artifacts_and_creatures_then_end_turn",
        _ => "",
    }
}

pub(super) fn alt_cost_for(name: &str) -> &'static str {
    match name {
        "Ingot Chewer" => "Some(AltCostDef { components: &[CostComponent::Mana(Cost { pips: &[Pip::Colored(ManaColor::R)], generic: 0, x_count: 0 })], condition: AltCostCondition::Always })",
        _ => "None",
    }
}

const fn loyalty(
    cost: &'static [AbilityCostRecipe],
    program: &'static str,
    target_spec: &'static str,
) -> ActivatedAbilityRecipe {
    ActivatedAbilityRecipe {
        cost,
        effect: AbilityEffectRecipe::StandardProgram(program),
        activation_zone: "Battlefield",
        sorcery_speed_only: true,
        target_spec,
        activation_target_filter: "TargetSpecOnly",
        max_activations_per_turn: None,
    }
}

const THEORIST: [ActivatedAbilityRecipe; 3] = [
    loyalty(&[AbilityCostRecipe::Loyalty(1)], "crate::popular_w04_v1::illusion", "None"),
    loyalty(&[AbilityCostRecipe::Loyalty(-2)], "crate::eternal_cube_c6c_v1::jace_minus_one",
        "StandardV1(crate::standard_cards_v1::StandardTargetV1::S1dV1(crate::eternal_sideboard_s1d_v1::targets::S1dTargetV1::PopularW04V1(crate::popular_w04_v1::TargetV1::UpToOneOpposingArtifactOrCreature)))"),
    loyalty(&[AbilityCostRecipe::Loyalty(-6)], "crate::popular_w04_v1::theorist_ultimate", "None"),
];

pub(super) fn activated_ability_recipes_for(name: &str) -> &'static [ActivatedAbilityRecipe] {
    match name {
        "Ob Nixilis, the Adversary" => &ADVERSARY,
        "The Theorist, Jace Beleren" => &THEORIST,
        _ => &[],
    }
}

pub(super) fn object_name_for(name: &str) -> Option<&'static str> {
    match name {
        "Blue Illusion Token" => Some("Illusion Token"),
        _ => None,
    }
}

const ADVERSARY: [ActivatedAbilityRecipe; 3] = [
    loyalty(
        &[AbilityCostRecipe::Loyalty(1)],
        "crate::popular_w04_v1::adversary_plus",
        "None",
    ),
    loyalty(
        &[AbilityCostRecipe::Loyalty(-2)],
        "crate::popular_w04_v1::adversary_devil",
        "None",
    ),
    loyalty(
        &[AbilityCostRecipe::Loyalty(-7)],
        "crate::popular_w04_v1::adversary_ultimate",
        "AnyPlayer",
    ),
];

pub(super) fn optional_additional_cost_for(name: &str) -> &'static str {
    match name {
        "Ob Nixilis, the Adversary" => "Some(OptionalAdditionalCostDef::Casualty(0))",
        _ => "None",
    }
}
