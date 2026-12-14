//! Card programs for the December field sample, lane W03.
use super::{
    AbilityCostRecipe as Cost, AbilityEffectRecipe as Effect, ActivatedAbilityRecipe,
    PermanentFilterRecipe as Filter, Special,
};

pub(super) fn activated_ability_recipes_for(name: &str) -> &'static [ActivatedAbilityRecipe] {
    match name {
        "Salvage Titan" => &[ActivatedAbilityRecipe {
            cost: &[Cost::ExileGraveyardCards(3)],
            effect: Effect::StandardProgram("crate::popular_w03_v1::return_titan"),
            activation_zone: "Graveyard",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Arcbound Ravager" => &[ActivatedAbilityRecipe {
            cost: &[Cost::SacrificeControlled {
                count: 1,
                filter: Filter::Artifact,
            }],
            effect: Effect::StandardProgram("crate::popular_w03_v1::ravager_counter"),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Claws of Gix" => &[ActivatedAbilityRecipe {
            cost: &[
                Cost::ManaCost("{1}"),
                Cost::SacrificeControlled {
                    count: 1,
                    filter: Filter::Any,
                },
            ],
            effect: Effect::GainLife(1),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Welding Jar" => &[ActivatedAbilityRecipe {
            cost: &[Cost::SacrificeSelf],
            effect: Effect::StandardProgram("crate::popular_w03_v1::regenerate_artifact"),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "ArtifactPermanent",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "The Legend of Roku" => &[ActivatedAbilityRecipe {
            cost: &[Cost::ManaCost("{8}")],
            effect: Effect::StandardProgram("crate::popular_w03_v1::create_dragon"),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "High Noon" => &[ActivatedAbilityRecipe {
            cost: &[Cost::ManaCost("{4}{R}"), Cost::SacrificeSelf],
            effect: Effect::DealDamageAnyTarget(5),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "AnyTarget",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        _ => &[],
    }
}

pub(super) fn keywords_for(name: &str) -> &'static [&'static str] {
    match name {
        "Ketramose, the New Dawn" => &[
            "Keywords::MENACE",
            "Keywords::LIFELINK",
            "Keywords::INDESTRUCTIBLE",
        ],
        "Obsidian Charmaw" | "Dragon Firebending 4 Token" => &["Keywords::FLYING"],
        _ => &[],
    }
}

pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "High Noon" => "static:one_spell_per_player_per_turn;activated:4r_sacrifice_self:damage_5_any_target",
        "Obsidian Charmaw" => "flying;cost:reduce_per_opposing_land_capable_of_colorless;etb:destroy_opposing_nonbasic_land",
        "Sanctifier en-Vec" => "protection:black_red;etb:exile_black_red_graveyard_cards;replacement:black_red_to_graveyard_exile",
        "The Legend of Roku" => "saga:impulse_3_through_next_turn:any_color_1:exile_return_transformed;back:legendary_firebending_4:activated_8_dragon",
        "Dragon Firebending 4 Token" => "flying;firebending:4",
        "Ketramose, the New Dawn" => "menace;lifelink;indestructible;requires:7_cards_in_exile_to_attack_or_block;trigger:exile_from_battlefield_or_graveyard_your_turn_draw_1_lose_1",
        "Winter Moon" => "static:untap_step_one_nonbasic_land",
        "Claws of Gix" => "activated:1_sacrifice_permanent:gain_1",
        "Shattering Spree" => "replicate:r;spell:destroy_target_artifact",
        "Weapons Manufacturing" => "trigger:controlled_nontoken_artifact_enters:create_munitions",
        "Munitions" => "leaves:damage_2_any_target",
        "Welding Jar" => "activated:sacrifice_self:regenerate_artifact",
        "Salvage Titan" => "alternate:sacrifice_3_artifacts;activated:exile_3_artifact_cards_from_graveyard:return_self_to_hand",
        "Arcbound Ravager" => "activated:sacrifice_artifact:plus_one_counter_self;modular:1",
        _ => "",
    }
}

pub(super) fn saga_for(name: &str) -> &'static str {
    match name {
        "The Legend of Roku" => "Some(SagaDef { chapter_effects: &[crate::popular_w03_v1::roku_one, crate::popular_w03_v1::roku_two, crate::popular_w03_v1::roku_three] })",
        _ => "None",
    }
}

pub(super) fn transform_face_for(name: &str) -> &'static str {
    match name {
        "The Legend of Roku" => "Some(TransformFaceDef { name: \"Avatar Roku\", types: &[CardType::Creature], subtypes: &[Subtype::Avatar], colors: &[], power: Some(4), toughness: Some(4), keywords: Keywords::NONE })",
        _ => "None",
    }
}

pub(super) fn transform_face_name_for(name: &str) -> Option<&'static str> {
    (name == "The Legend of Roku").then_some("Avatar Roku")
}

pub(super) fn activated_ability_face_for(name: &str, index: usize) -> Option<u8> {
    (name == "The Legend of Roku" && index == 0).then_some(1)
}

pub(super) fn object_name_for(name: &str) -> Option<&'static str> {
    (name == "Dragon Firebending 4 Token").then_some("Dragon Token")
}

pub(super) fn special_for(name: &str) -> Option<Special> {
    match name {
        "Shattering Spree" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::ArtifactPermanent",
            program: "crate::popular_w03_v1::destroy_target",
        }),
        _ => None,
    }
}

pub(super) fn alt_cost_for(name: &str) -> &'static str {
    match name {
        "Salvage Titan" => "Some(AltCostDef { components: &[CostComponent::SacrificeControlled { count: 3, filter: PermanentFilter::Artifact }], condition: AltCostCondition::Always })",
        _ => "None",
    }
}

pub(super) fn enters_with_plus_one_counters_for(name: &str) -> &'static str {
    match name {
        "Arcbound Ravager" => "Some(EntersWithPlusOneCountersDef { count: 1, if_kicked: false })",
        _ => "None",
    }
}
