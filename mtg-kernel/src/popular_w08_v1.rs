//! Native programs for the December 2026 extension, W08.

use crate::card_def::{Keywords, Subtype};
use crate::copy_entry_v1::CreatureCopyRuleV1;

/// The limit includes colored mana and cost increases, and is zero on a
/// noncast entry. Both exceptions become part of the copiable values.
pub(crate) fn copy_entry_rule(name: &str) -> Option<CreatureCopyRuleV1> {
    match name {
        "Mockingbird" => Some(CreatureCopyRuleV1::ManaSpent {
            added_subtype: Subtype::Bird,
            added_keyword: Keywords::FLYING,
        }),
        _ => None,
    }
}
