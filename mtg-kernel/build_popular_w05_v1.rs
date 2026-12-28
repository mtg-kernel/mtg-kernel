//! December challenge lands. Keep the generated definition and its identity in sync.
use super::standard_lands::{self, StandardLandFields};
use super::{AbilityCostRecipe, AbilityEffectRecipe, ActivatedAbilityRecipe};
use AbilityCostRecipe::{ManaCost, Tap};

fn either_subtype(first: &str, second: &str) -> String {
    format!("Some(EntersTappedUnlessControllerDef::ControlsEitherSubtypeV1(Subtype::{first}, Subtype::{second}))")
}

pub(super) fn land_fields(name: &str, executable: bool) -> StandardLandFields {
    let mut fields = standard_lands::fields(name, executable);
    if !executable {
        return fields;
    }
    match name {
        "Shattered Sanctum"
        | "Shipwreck Marsh"
        | "Stormcarved Coast"
        | "Sundown Pass"
        | "Ni'Var Science Academy" => {
            fields.enters_tapped_unless_controller =
                "Some(EntersTappedUnlessControllerDef::ControlsAtLeastOtherLands(2))".into();
        }
        "Sunbillow Verge" => {
            fields.additional_mana_ability_conditions = "&[Some(ManaAbilityConditionDef::ControllerControlsPermanentWithEitherSubtype { first: Subtype::Mountain, second: Subtype::Plains })]".into();
        }
        "Cori Mountain Monastery" => {
            fields.enters_tapped_unless_controller = either_subtype("Plains", "Island")
        }
        "Mistrise Village" => {
            fields.enters_tapped_unless_controller = either_subtype("Mountain", "Forest")
        }
        "Dalkovan Encampment" => {
            fields.enters_tapped_unless_controller = either_subtype("Swamp", "Mountain")
        }
        "Great Hall of the Biblioplex" => {
            fields.animation = "Some(AnimationDef { until_end_of_turn: false, power: 2, toughness: 4, artifact: false, colors: &[], subtypes: &[Subtype::Wizard], keywords: Keywords::NONE })".into();
        }
        "Castle Locthwain" => {
            fields.enters_tapped_unless_controller = either_subtype("Swamp", "Swamp")
        }
        "Mutavault" => {
            fields.animation = "Some(AnimationDef { until_end_of_turn: true, power: 2, toughness: 2, artifact: false, colors: &[], subtypes: crate::popular_w05_v1::MUTAVAULT_TYPES, keywords: Keywords::NONE })".into();
        }
        "Restless Anchorage" => {
            fields.animation = "Some(AnimationDef { until_end_of_turn: true, power: 2, toughness: 3, artifact: false, colors: &[ManaColor::W, ManaColor::U], subtypes: &[Subtype::Bird], keywords: Keywords::FLYING })".into();
        }
        "Hidden Lair" => {
            fields.additional_mana_ability_conditions =
                "&[Some(ManaAbilityConditionDef::SourceEnteredThisTurnOrControlsBasicLandV1)]"
                    .into();
        }
        _ => {}
    }
    fields
}

pub(super) fn primary_mana_ability_colors(name: &str) -> Option<Vec<&'static str>> {
    match name {
        "Sunbillow Verge" => Some(vec!["W"]),
        "Great Hall of the Biblioplex" | "Hidden Lair" => Some(vec!["C"]),
        _ => None,
    }
}

pub(super) fn additional_mana_abilities(name: &str) -> Option<String> {
    let (colors, cost) = match name {
        "Sunbillow Verge" => ("&[ManaColor::R]", "TapSelf"),
        "Hidden Lair" => ("&[ManaColor::U, ManaColor::B]", "TapSelf"),
        "Great Hall of the Biblioplex" => (
            "&[ManaColor::W, ManaColor::U, ManaColor::B, ManaColor::R, ManaColor::G]",
            "TapSelfPayLife(1)",
        ),
        _ => return None,
    };
    Some(format!("&[AdditionalManaAbilityDef {{ colors: {colors}, mana_cost: Cost {{ pips: &[], generic: 0, x_count: 0 }}, ability: ManaAbilityDef {{ cost: ManaAbilityCostDef::{cost}, amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 0, max_activations_per_turn: None }} }}]"))
}

const fn ability(
    cost: &'static [AbilityCostRecipe],
    effect: AbilityEffectRecipe,
) -> ActivatedAbilityRecipe {
    ActivatedAbilityRecipe {
        cost,
        effect,
        activation_zone: "Battlefield",
        sorcery_speed_only: false,
        target_spec: "None",
        activation_target_filter: "TargetSpecOnly",
        max_activations_per_turn: None,
    }
}

const ANCHORAGE: [ActivatedAbilityRecipe; 1] = [ability(
    &[ManaCost("{1}{W}{U}")],
    AbilityEffectRecipe::AnimateSource,
)];
const CASTLE: [ActivatedAbilityRecipe; 1] = [ability(
    &[ManaCost("{1}{B}{B}"), Tap],
    AbilityEffectRecipe::StandardProgram("crate::popular_w05_v1::castle_locthwain"),
)];
const MUTAVAULT: [ActivatedAbilityRecipe; 1] = [ability(
    &[ManaCost("{1}")],
    AbilityEffectRecipe::AnimateSource,
)];
const GREAT_HALL: [ActivatedAbilityRecipe; 1] = [ability(
    &[ManaCost("{5}")],
    AbilityEffectRecipe::StandardProgram("crate::popular_w05_v1::great_hall"),
)];
const CORI: [ActivatedAbilityRecipe; 1] = [ability(
    &[ManaCost("{3}{R}"), Tap],
    AbilityEffectRecipe::StandardProgram("crate::popular_w05_v1::cori"),
)];
const MISTRISE: [ActivatedAbilityRecipe; 1] = [ability(
    &[ManaCost("{U}"), Tap],
    AbilityEffectRecipe::StandardProgram("crate::popular_w05_v1::mistrise"),
)];

pub(super) fn activated_ability_recipes_for(name: &str) -> &'static [ActivatedAbilityRecipe] {
    match name {
        "Cori Mountain Monastery" => &CORI,
        "Mistrise Village" => &MISTRISE,
        "Great Hall of the Biblioplex" => &GREAT_HALL,
        "Castle Locthwain" => &CASTLE,
        "Mutavault" => &MUTAVAULT,
        "Restless Anchorage" => &ANCHORAGE,
        _ => &[],
    }
}

pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "Great Hall of the Biblioplex" => "tap_pay_1_life:instant_or_sorcery_mana;animated:controller_cast_instant_or_sorcery:source_plus_1_plus_0_eot",
        "Darkbore Pathway" => "modal_land:choose_face_on_play:front_tap_b:back_tap_g",
        "Restless Anchorage" => "source_attacks:create_1_map_token",
        "Ni'Var Science Academy" => "etb_untapped:choose_target_creature_flying_eot_or_surveil_1",
        _ => "",
    }
}

pub(super) fn transform_face_for(name: &str) -> &'static str {
    match name {
        "Darkbore Pathway" => "Some(TransformFaceDef { name: \"Slitherbore Pathway\", types: &[CardType::Land], subtypes: &[], colors: &[], power: None, toughness: None, keywords: Keywords::NONE })",
        _ => "None",
    }
}

pub(super) fn transform_face_name_for(name: &str) -> Option<&'static str> {
    (name == "Darkbore Pathway").then_some("Slitherbore Pathway")
}
