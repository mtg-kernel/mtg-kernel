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
        _ => {}
    }
    fields
}
