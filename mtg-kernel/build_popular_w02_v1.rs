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
        "Theorist's Sanctum" => &[ActivatedAbilityRecipe {
            cost: &[ManaCost("{2}{U}"), Tap],
            effect: AbilityEffectRecipe::StandardProgram("crate::popular_w02_v1::empower_jace"),
            activation_zone: "Battlefield",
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
        "Fiery Islet" => concat!(
            "&[AdditionalManaAbilityDef { colors: &[ManaColor::U, ManaColor::R], ",
            "mana_cost: Cost { pips: &[], generic: 0, x_count: 0 }, ability: ",
            "ManaAbilityDef { cost: ManaAbilityCostDef::TapSelfPayLife(1), amount: ",
            "ManaAbilityAmountDef::Fixed(1), controller_damage: 0, ",
            "max_activations_per_turn: None } }]",
        ),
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
        "Into the Flood Maw" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::OpponentControlledCreature",
            program: "crate::popular_w02_v1::flood_maw",
        }),
        "Cling to Dust" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::CardInGraveyards",
            program: "crate::popular_w02_v1::cling_to_dust",
        }),
        "Drown in the Loch" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::AnySpellOnStack",
            program: "crate::popular_w02_v1::drown_counter",
        }),
        "Break the Ice" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::Land",
            program: "crate::popular_w02_v1::break_the_ice",
        }),
        "Flare of Malice" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::None",
            program: "crate::popular_w02_v1::flare_of_malice",
        }),
        "Whispers of Emrakul" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::TargetOpponent",
            program: "crate::popular_w02_v1::whispers_of_emrakul",
        }),
        "Requiting Hex" => Some(Special::StandardProgram {
            target_spec: concat!(
                "TargetSpec::StandardV1(",
                "crate::standard_cards_v1::StandardTargetV1::CreatureManaValueAtMostV1(2))"
            ),
            program: "crate::popular_w02_v1::requiting_hex",
        }),
        "Peek" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::AnyPlayer",
            program: "crate::popular_w02_v1::peek",
        }),
        "Pick Your Poison" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::None",
            program: "crate::popular_w02_v1::poison_artifact",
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
        "Into the Flood Maw" => {
            "spell:bounce_opposing_creature_or_gift_tapped_fish_bounce_opposing_nonland"
        }
        "Cling to Dust" => "spell:exile_graveyard_card_creature_gain_3_else_draw;escape:3b_exile_5",
        "Drown in the Loch" => "spell:counter_spell_or_destroy_creature_mv_le_controller_graveyard",
        "Theorist's Sanctum" => "as_enters:behold_jace_or_tapped;activated:2u_tap_empower_jace_2",
        "Break the Ice" => "spell:destroy_snow_or_colorless_land;overload:4bb",
        "Flare of Malice" => concat!(
            "alt:sacrifice_black_nontoken_creature;",
            "spell:opponent_sacrifices_greatest_mv_creature_or_planeswalker"
        ),
        "Whispers of Emrakul" => "spell:random_discard_1_delirium_2",
        "Requiting Hex" => "optional:blight_1;spell:destroy_creature_mv_le_2_gain_2_if_paid",
        "Peek" => "spell:look_at_target_hand_draw_1",
        "Pick Your Poison" => {
            "spell:opponent_sacrifices_artifact_or_enchantment_or_flying_creature"
        }
        _ => "",
    }
}

pub(super) fn mode2_for(name: &str) -> &'static str {
    match name {
        "Pick Your Poison" => concat!(
            "Some(ModeDef { target_spec: TargetSpec::None, effect: ",
            "crate::popular_w02_v1::poison_enchantment })",
        ),
        "Drown in the Loch" => concat!(
            "Some(ModeDef { target_spec: TargetSpec::Creature, effect: ",
            "crate::popular_w02_v1::drown_destroy })",
        ),
        "Into the Flood Maw" => concat!(
            "Some(ModeDef { target_spec: TargetSpec::OpponentNonlandPermanent, ",
            "effect: crate::popular_w02_v1::flood_maw_gift })",
        ),
        _ => "None",
    }
}

pub(super) fn escape_for(name: &str) -> String {
    match name {
        "Cling to Dust" => concat!(
            "Some(EscapeDef { cost: &[CostComponent::Mana(Cost { pips: ",
            "&[Pip::Colored(ManaColor::B)], generic: 3, x_count: 0 }), ",
            "CostComponent::ExileOtherCardsFromOwnGraveyard(5)] })",
        )
        .into(),
        _ => "None".into(),
    }
}

pub(super) fn adventure_for(name: &str) -> String {
    match name {
        "Break the Ice" => concat!(
            "Some(AdventureDef { name: \"Break the Ice Overload\", cost: Cost { ",
            "pips: &[Pip::Colored(ManaColor::B), Pip::Colored(ManaColor::B)], ",
            "generic: 4, x_count: 0 }, types: &[CardType::Sorcery], target_spec: ",
            "TargetSpec::None, effect: ",
            "ability_effect_program_popular_w02_v1_break_the_ice_overload })",
        )
        .into(),
        _ => "None".into(),
    }
}

pub(super) fn adventure_effect_recipe_for(name: &str) -> Option<AbilityEffectRecipe> {
    (name == "Break the Ice").then_some(AbilityEffectRecipe::StandardProgram(
        "crate::popular_w02_v1::break_the_ice_overload",
    ))
}

pub(super) fn adventure_face_name_for(name: &str) -> Option<&'static str> {
    (name == "Break the Ice").then_some("Break the Ice Overload")
}

pub(super) fn alt_cost_for(name: &str) -> &'static str {
    match name {
        "Flare of Malice" => concat!(
            "Some(AltCostDef { components: &[CostComponent::SacrificeControlled { ",
            "count: 1, filter: PermanentFilter::NontokenBlackCreatureV1 }], ",
            "condition: AltCostCondition::Always })",
        ),
        _ => "None",
    }
}

pub(super) fn optional_additional_cost_for(name: &str) -> &'static str {
    if name == "Requiting Hex" {
        "Some(OptionalAdditionalCostDef::BlightOneV1)"
    } else {
        "None"
    }
}

pub(super) fn mode3_for(name: &str) -> &'static str {
    match name {
        "Pick Your Poison" => concat!(
            "Some(ModeDef { target_spec: TargetSpec::None, effect: ",
            "crate::popular_w02_v1::poison_flyer })",
        ),
        _ => "None",
    }
}
