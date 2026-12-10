//! December challenge lands. Keep the generated definition and its identity in sync.
use super::standard_lands::{self, StandardLandFields};

pub(super) fn land_fields(name: &str, executable: bool) -> StandardLandFields {
    let mut fields = standard_lands::fields(name, executable);
    if !executable {
        return fields;
    }
    match name {
        "Shattered Sanctum" | "Shipwreck Marsh" | "Stormcarved Coast" | "Sundown Pass" => {
            fields.enters_tapped_unless_controller =
                "Some(EntersTappedUnlessControllerDef::ControlsAtLeastOtherLands(2))".into();
        }
        "Sunbillow Verge" => {
            fields.additional_mana_ability_conditions = "&[Some(ManaAbilityConditionDef::ControllerControlsPermanentWithEitherSubtype { first: Subtype::Mountain, second: Subtype::Plains })]".into();
        }
        _ => {}
    }
    fields
}

pub(super) fn primary_mana_ability_colors(name: &str) -> Option<Vec<&'static str>> {
    match name {
        "Sunbillow Verge" => Some(vec!["W"]),
        _ => None,
    }
}

pub(super) fn additional_mana_abilities(name: &str) -> Option<String> {
    let colors = match name {
        "Sunbillow Verge" => "&[ManaColor::R]",
        _ => return None,
    };
    Some(format!("&[AdditionalManaAbilityDef {{ colors: {colors}, mana_cost: Cost {{ pips: &[], generic: 0, x_count: 0 }}, ability: ManaAbilityDef {{ cost: ManaAbilityCostDef::TapSelf, amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 0, max_activations_per_turn: None }} }}]"))
}
