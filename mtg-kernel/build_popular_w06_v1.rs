//! Spell programs for the December Standard sample.
use super::Special;

pub(super) fn special_for(name: &str) -> Option<Special> {
    let (target_spec, program) = match name {
        "Day of Judgment" => ("TargetSpec::None", "crate::popular_w06_v1::day_of_judgment"),
        "Lightning Helix" => (
            "TargetSpec::AnyTarget",
            "crate::popular_w06_v1::lightning_helix",
        ),
        "Inevitable Defeat" => (
            "TargetSpec::NonlandPermanent",
            "crate::popular_w06_v1::inevitable_defeat",
        ),
        _ => return None,
    };
    Some(Special::StandardProgram {
        target_spec,
        program,
    })
}

pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "Day of Judgment" => "spell:destroy_all_creatures",
        "Lightning Helix" => "spell:damage_3_any_target:gain_3",
        "Inevitable Defeat" => "spell:inevitable_defeat",
        _ => "",
    }
}
