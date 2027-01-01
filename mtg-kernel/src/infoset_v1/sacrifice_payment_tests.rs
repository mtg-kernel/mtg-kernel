use super::*;

/// The two cards in Minsc & Boo's record of a sacrifice.
#[derive(serde::Deserialize)]
pub(super) struct MinscRecord {
    pub(super) source: AbilitySourceContractV4,
    pub(super) creature: AbilitySourceContractV4,
}

pub(super) fn minsc_record(event: &CommittedEvent) -> Option<MinscRecord> {
    use crate::eternal_cards_v1::owned_draws_v1::JournalV1;
    let CommittedEvent::EternalOwnedDrawV1 { journal } = event else {
        return None;
    };
    let JournalV1::MinscSacrifice(record) = &**journal else {
        return None;
    };
    Some(serde_json::from_value(serde_json::to_value(record).unwrap()).unwrap())
}
