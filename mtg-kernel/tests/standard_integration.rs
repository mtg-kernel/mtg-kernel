//! Consolidated integration tests; CI runs each module in its own process.

mtg_kernel::fast_global_allocator!();

#[path = "common/issue_v1.rs"]
mod issue_v1;

#[path = "standard/standard_cast_forms_completion_v1.rs"]
mod standard_cast_forms_completion_v1;
#[path = "standard/standard_characteristics_completion_v1.rs"]
mod standard_characteristics_completion_v1;
#[path = "standard/standard_copy_hideaway_v1.rs"]
mod standard_copy_hideaway_v1;
#[path = "standard/standard_family_d_v1.rs"]
mod standard_family_d_v1;
#[path = "standard/standard_family_g_v1.rs"]
mod standard_family_g_v1;
#[path = "standard/standard_jodah_v1.rs"]
mod standard_jodah_v1;
#[path = "standard/standard_lands_spells_completion_v1.rs"]
mod standard_lands_spells_completion_v1;
#[path = "standard/standard_lands_v1.rs"]
mod standard_lands_v1;
#[path = "standard/standard_magezero_catalog_v1.rs"]
mod standard_magezero_catalog_v1;
#[path = "standard/standard_magezero_family_ef_v1.rs"]
mod standard_magezero_family_ef_v1;
#[path = "standard/standard_schooner_v1.rs"]
mod standard_schooner_v1;
#[path = "standard/standard_sessions_completion_v1.rs"]
mod standard_sessions_completion_v1;
