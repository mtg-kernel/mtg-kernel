//! Printed abilities and card programs for the December 2026 extension, W08.

pub(super) fn keywords_for(name: &str) -> &'static [&'static str] {
    match name {
        "Mockingbird" => &["Keywords::FLYING"],
        _ => &[],
    }
}

pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "Mockingbird" => "flying;as_enters:may_copy_creature_mv_le_mana_spent:plus_bird_flying",
        _ => "",
    }
}
