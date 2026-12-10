//! Card recipes for the December field extension, lane 02.
use super::Special;
pub(super) fn special_for(name: &str) -> Option<Special> {
    match name {
        "Persist" => Some(Special::StandardProgram {
            target_spec: "TargetSpec::CreatureCardInOwnGraveyard",
            program: "crate::popular_w02_v1::persist",
        }),
        _ => None,
    }
}
pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "Persist" => "spell:return_own_nonlegendary_creature_with_minus_one_counter",
        _ => "",
    }
}
