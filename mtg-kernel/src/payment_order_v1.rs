//! Opt-in per-seat automatic-payment source order and payment trace, for one
//! declared measurement (collab `LANES/payment-20261128/DECLARATION.md`,
//! sections 3 and 7).
//!
//! `least-flexible-v1` stably sorts a player's automatic-payment source list
//! (`mana::gather_sources_for_spell_restrictions_v1`) by its number of color
//! choices, ascending, keeping battlefield order among ties. The payment
//! trace records every plan `engine::pay_plan` commits: the taps with their
//! colors, the pool spent, the payer's untapped sources with their color
//! choices before and after, and the diagnostic state hashes immediately
//! before and after the payment.
//!
//! Both live in [`PaymentScratchV1`] on `GameState`, which is excluded from
//! serialization, hashing and equality (like `ObservationJournalV1`). With
//! the default value nothing changes: every row, snapshot and hash keeps its
//! bytes. A probe clone of a state carries a copy of the scratch, so
//! payments made inside a probe never reach the live trace.

use crate::card_def::CARD_DEFS;
use crate::ids::{ObjectId, PlayerId};
use crate::mana::{ManaColor, PaymentPlan};
use crate::state::GameState;
use serde::{Deserialize, Serialize};

/// One seat's automatic-payment source order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaymentOrderV1 {
    /// The engine's existing order: battlefield (entry) order.
    #[default]
    #[serde(rename = "battlefield-v1")]
    Battlefield,
    /// Stable sort by number of color choices, ascending.
    #[serde(rename = "least-flexible-v1")]
    LeastFlexible,
}

impl PaymentOrderV1 {
    pub fn label(self) -> &'static str {
        match self {
            Self::Battlefield => "battlefield-v1",
            Self::LeastFlexible => "least-flexible-v1",
        }
    }
}

/// A source as the planner listed it for the payer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TracedSourceV1 {
    pub object: u32,
    pub card: &'static str,
    pub choices: Vec<ManaColor>,
}

/// One committed automatic payment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PaymentTraceRecordV1 {
    pub payer: u8,
    /// `spell` while a spell is being cast, `activation` while an ability
    /// is being activated, otherwise `other`.
    pub kind: &'static str,
    /// The plan's taps in plan order: (source object, card, color produced).
    pub taps: Vec<(u32, &'static str, ManaColor)>,
    pub pool_used: [u8; 6],
    pub restricted_pool_used: usize,
    /// The payer's sources (`mana::gather_sources`) before the payment.
    pub pre_sources: Vec<TracedSourceV1>,
    /// Those of `pre_sources` still on the battlefield and untapped after.
    pub post_untapped: Vec<TracedSourceV1>,
    pub pre_state_hash: String,
    pub post_state_hash: String,
    /// The full diagnostic state serializations behind the two hashes, only
    /// when state capture is on (the first-difference replay, declaration
    /// section 7 check 2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pre_state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post_state: Option<String>,
}

/// Per-state scratch: the per-seat order and an optional trace buffer. Not
/// serialized, hashed or compared.
#[derive(Clone, Debug, Default)]
pub struct PaymentScratchV1 {
    pub(crate) order: [PaymentOrderV1; 2],
    pub(crate) trace: Option<Vec<PaymentTraceRecordV1>>,
    /// Also keep the full diagnostic serializations (replay only).
    pub(crate) capture_states: bool,
}

impl PartialEq for PaymentScratchV1 {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for PaymentScratchV1 {}

/// Whether `player`'s automatic payments use `least-flexible-v1`.
pub(crate) fn least_flexible(state: &GameState, player: PlayerId) -> bool {
    state.payment_scratch_v1.order[player.index()] == PaymentOrderV1::LeastFlexible
}

/// The declared sort, applied in place to a planner source list.
pub(crate) fn sort_least_flexible(sources: &mut [crate::mana::ManaSource]) {
    sources.sort_by_key(|source| source.choices.len());
}

fn traced(state: &GameState, id: ObjectId, choices: &[ManaColor]) -> TracedSourceV1 {
    TracedSourceV1 {
        object: id.0,
        card: CARD_DEFS[state.objects.get(id).card_def as usize].name,
        choices: choices.to_vec(),
    }
}

fn captured(state: &GameState) -> Option<String> {
    state.payment_scratch_v1.capture_states.then(|| {
        String::from_utf8(state.diagnostic_state_serialization_v1())
            .expect("the diagnostic serialization is JSON")
    })
}

/// What `before_payment` captured, consumed by `after_payment`.
pub(crate) struct PendingTraceV1 {
    kind: &'static str,
    pre_sources: Vec<TracedSourceV1>,
    pre_state_hash: String,
    pre_state: Option<String>,
}

/// Captures the pre-payment record when tracing is on (None otherwise).
pub(crate) fn before_payment(state: &GameState, player: PlayerId) -> Option<PendingTraceV1> {
    state.payment_scratch_v1.trace.as_ref()?;
    let kind = if state.engine.pending_cast.is_some() {
        "spell"
    } else if state.engine.pending_activation.is_some() {
        "activation"
    } else {
        "other"
    };
    // Battlefield order, whatever the payer's planner order, so equal states
    // give equal records in both arms.
    let battlefield = &state.players[player.index()].battlefield;
    let mut sources = crate::mana::gather_sources(player, state);
    sources.sort_by_key(|source| battlefield.iter().position(|&id| id == source.id));
    let pre_sources = sources
        .iter()
        .map(|source| traced(state, source.id, &source.choices))
        .collect();
    Some(PendingTraceV1 {
        kind,
        pre_sources,
        pre_state_hash: format!("{:016x}", state.diagnostic_state_hash()),
        pre_state: captured(state),
    })
}

/// Completes and stores the record begun by `before_payment`.
pub(crate) fn after_payment(
    state: &mut GameState,
    player: PlayerId,
    plan: &PaymentPlan,
    pending: Option<PendingTraceV1>,
) {
    let Some(pending) = pending else {
        return;
    };
    let battlefield = &state.players[player.index()].battlefield;
    let post_untapped = pending
        .pre_sources
        .iter()
        .filter(|source| {
            let id = ObjectId(source.object);
            battlefield.contains(&id) && !state.objects.get(id).tapped
        })
        .cloned()
        .collect();
    let record = PaymentTraceRecordV1 {
        payer: player.0,
        kind: pending.kind,
        taps: plan
            .taps
            .iter()
            .map(|&(id, color)| {
                (
                    id.0,
                    CARD_DEFS[state.objects.get(id).card_def as usize].name,
                    color,
                )
            })
            .collect(),
        pool_used: plan.pool_used,
        restricted_pool_used: plan.restricted_pool_used.len(),
        pre_sources: pending.pre_sources,
        post_untapped,
        pre_state_hash: pending.pre_state_hash,
        post_state_hash: format!("{:016x}", state.diagnostic_state_hash()),
        pre_state: pending.pre_state,
        post_state: captured(state),
    };
    if let Some(trace) = state.payment_scratch_v1.trace.as_mut() {
        trace.push(record);
    }
}
