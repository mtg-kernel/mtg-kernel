use super::{same_card_v1, scaled_v1, seat_index_v1};
use crate::flat_policy_v2::FlatDecisionErrorV2;
use crate::policy_observation_v6::ObservationV6;
use crate::rl::{CardStableRefV1, PlayerSeatV1};
use crate::state::Zone;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};

const HASH_DOMAIN: &[u8] = b"flat-v9-granted-abilities-v1";
pub(super) const COLUMNS: usize = 18;

/// The exact public incarnations are retained for verification. Model
/// features use actor-relative public positions and never the arena ids or
/// zone-change counters themselves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FlatV9GrantedAbilityV1 {
    /// None for the pending activation, otherwise the exposed stack index.
    pub(crate) stack_index: Option<u32>,
    pub(crate) host: CardStableRefV1,
    pub(crate) donor: CardStableRefV1,
    pub(crate) printed_ability_ordinal: u16,
}

pub(super) fn observe(
    observation: &ObservationV6,
) -> Result<Vec<FlatV9GrantedAbilityV1>, FlatDecisionErrorV2> {
    let surface = &observation.projection.surface;
    let mut grants = Vec::new();
    if let Some(pending) = &surface.engine_context.pending_activation {
        if let Some((donor, ordinal)) = &pending.granted_ability {
            grants.push(FlatV9GrantedAbilityV1 {
                stack_index: None,
                host: pending
                    .source
                    .clone()
                    .ok_or(FlatDecisionErrorV2::InconsistentReference)?,
                donor: donor.clone(),
                printed_ability_ordinal: *ordinal,
            });
        }
    }
    grants.extend(surface.stack.iter().filter_map(|item| {
        let (donor, ordinal) = item.granted_ability.as_ref()?;
        Some(FlatV9GrantedAbilityV1 {
            stack_index: Some(item.stack_index),
            host: item.source.clone(),
            donor: donor.clone(),
            printed_ability_ordinal: *ordinal,
        })
    }));
    Ok(grants)
}

pub(super) fn clear_inherited_fields(observation: &mut ObservationV6) {
    let surface = &mut observation.projection.surface;
    if let Some(pending) = &mut surface.engine_context.pending_activation {
        pending.granted_ability = None;
    }
    for item in &mut surface.stack {
        item.granted_ability = None;
    }
}

/// The public position is local to its zone list. A source that has since
/// moved has no live position and keeps its captured public card facts.
fn canonical_ref(
    observation: &ObservationV6,
    reference: &CardStableRefV1,
) -> (u16, bool, bool, Zone, Option<usize>) {
    let actor = observation.acting_player;
    let surface = &observation.projection.surface;
    let cards = match reference.zone {
        Zone::Battlefield => Some(&surface.battlefield[seat_index_v1(reference.controller)]),
        Zone::Graveyard => Some(&surface.graveyards[seat_index_v1(reference.owner)]),
        Zone::Exile => Some(&surface.exile),
        _ => None,
    };
    let position = cards.and_then(|cards| {
        cards.iter().position(|card| {
            same_card_v1(&card.stable, reference)
                && card.stable.card_db_id == reference.card_db_id
                && card.stable.zone == reference.zone
        })
    });
    (
        reference.card_db_id,
        reference.owner == actor,
        reference.controller == actor,
        reference.zone,
        position,
    )
}

pub(super) fn append_columns(
    observation: &ObservationV6,
    grants: &[FlatV9GrantedAbilityV1],
    state: &mut [f32],
) -> Result<(), FlatDecisionErrorV2> {
    if grants.is_empty() {
        return Ok(());
    }
    let pending = grants
        .first()
        .is_some_and(|grant| grant.stack_index.is_none());
    state[0] = f32::from(pending);
    state[1] = scaled_v1((grants.len() - usize::from(pending)) as i64, 128.0);
    let canonical: Vec<_> = grants
        .iter()
        .map(|grant| {
            (
                grant.stack_index,
                canonical_ref(observation, &grant.host),
                canonical_ref(observation, &grant.donor),
                grant.printed_ability_ordinal,
            )
        })
        .collect();
    let bytes =
        serde_json::to_vec(&canonical).map_err(|_| FlatDecisionErrorV2::ObservationContract)?;
    let mut hash = Sha512::new();
    hash.update(HASH_DOMAIN);
    hash.update(0_u32.to_le_bytes());
    hash.update(bytes);
    for (column, chunk) in state[2..].iter_mut().zip(hash.finalize().chunks_exact(4)) {
        let integer = u32::from_le_bytes(chunk.try_into().expect("four-byte chunk"));
        *column = (f64::from(integer) / f64::from(u32::MAX) * 2.0 - 1.0) as f32;
    }
    Ok(())
}
