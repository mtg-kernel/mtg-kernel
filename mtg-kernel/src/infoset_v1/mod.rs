//! `x_kernel_infoset_v1`: the W1 search entrant's canonical information-set
//! state (collab LANES/lead/W1-ENTRANT-DESIGN.md v7, section 6).
//!
//! At a decision of seat V, [`export_v1`] turns the engine's true state into
//! a state that is a function of V's information only: tracked objects keep
//! their definitions under observer-derived `C:` handles, every unknown
//! hidden slot holds a fresh pristine object (`U:`) from a canonical refill,
//! history references outside the current span become per-event tombstones
//! (`H:`), incarnations follow the canonical epoch path and timestamps are
//! re-ranked. The result serializes to canonical bytes and imports back into
//! a flat-action session ([`crate::rl_session::FastActorSessionV1`]) that s4a
//! searches unmodified.
//!
//! Refusals (R1 to R8b) are viewer-derived: no payload, the policy answers.
//! Faults (I1 to I4) are engine invariants: the game halts as F1.
// The ported bridge (#462) calls the producer at every searched decision;
// until it lands only s4a-serve's import and the harnesses do.
#![allow(dead_code, unused_imports)]

pub(crate) mod export;
pub(crate) mod ledger;
pub(crate) mod order;
pub(crate) mod payload;
pub(crate) mod pins;
pub(crate) mod projection;
pub(crate) mod rewrite;

// Limited refuses all exports. Gate whole modules where possible. The mixed
// modules keep their shared fixtures and independent projection and receipt tests.
/// The export as it was before the repair, only to compare both.
#[cfg(all(test, feature = "eternal-fixtures"))]
#[allow(dead_code)]
mod export_before;
#[cfg(test)]
mod face_down;
#[cfg(all(
    test,
    any(
        not(feature = "limited-fdn-fixtures"),
        feature = "standard-magezero-fixtures"
    )
))]
mod fcast;
#[cfg(test)]
pub(crate) mod fixtures;
#[cfg(test)]
mod harness;
#[cfg(all(
    test,
    any(
        not(feature = "limited-fdn-fixtures"),
        feature = "standard-magezero-fixtures"
    )
))]
mod outside_game;
#[cfg(test)]
mod paidcost;
#[cfg(all(
    test,
    any(
        not(feature = "limited-fdn-fixtures"),
        feature = "standard-magezero-fixtures"
    )
))]
mod realize;
#[cfg(test)]
mod recovery;
#[cfg(all(
    test,
    any(
        not(feature = "limited-fdn-fixtures"),
        feature = "standard-magezero-fixtures"
    )
))]
mod reveal_v4;
#[cfg(all(
    test,
    any(
        not(feature = "limited-fdn-fixtures"),
        feature = "standard-magezero-fixtures"
    )
))]
mod samename;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transcript;

#[cfg(all(test, feature = "eternal-fixtures"))]
pub(crate) use tests::reanimated_glint_hawk_offer;

pub(crate) use export::export_reveal_v4_from_journal;
pub use export::{export_reveal_v4, export_v2, export_v3, ExportInputV1, InfosetV1};
pub(crate) use export::{export_v1, ExportOptionsV1, MutantV1};
pub use payload::PayloadV1;

use serde::Serialize;

/// Schema version written into every payload and receipt.
pub const INFOSET_SCHEMA_V1: &str = "x_kernel_infoset_v1";
/// Explicit opt-in exporter with event-time face-down visibility (#568).
pub const INFOSET_SCHEMA_V2: &str = "x_kernel_infoset_v2";
/// Explicit opt-in successor with bounded historical-refusal recovery (#579).
pub const INFOSET_SCHEMA_V3: &str = "x_kernel_infoset_v3";
/// Versioned fair-search export from validated visible reveal-name facts (#543).
pub const INFOSET_SCHEMA_REVEAL_V4: &str = "x_kernel_infoset_reveal_v4";

/// Refusal predicates (design 6.7). Soaks report counts per predicate
/// (ruling 43).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum RefusalCodeV1 {
    R1,
    R1b,
    R2,
    R3,
    /// Amendment 43.2: V's own pending library search (the pending effect's
    /// owner and chooser is V); ineligible for the entrant, not C5.
    R3b,
    R4,
    R5,
    R6,
    R7,
    R8,
    R8b,
    /// Harness-only synthetic refusal of mutant L7.
    L7,
}

impl RefusalCodeV1 {
    pub const ALL: [RefusalCodeV1; 11] = [
        Self::R1,
        Self::R1b,
        Self::R2,
        Self::R3,
        Self::R3b,
        Self::R4,
        Self::R5,
        Self::R6,
        Self::R7,
        Self::R8,
        Self::R8b,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::R1 => "R1",
            Self::R1b => "R1b",
            Self::R2 => "R2",
            Self::R3 => "R3",
            Self::R3b => "R3b",
            Self::R4 => "R4",
            Self::R5 => "R5",
            Self::R6 => "R6",
            Self::R7 => "R7",
            Self::R8 => "R8",
            Self::R8b => "R8b",
            Self::L7 => "L7",
        }
    }
}

/// Engine invariants (design 6.7 I1 to I4); a failure is fault F1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum FaultCodeV1 {
    I1,
    I2,
    I3,
    I4,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum ExportErrorV1 {
    /// No payload; the policy answers. Counted as a C5 fault.
    Refused { code: RefusalCodeV1, detail: String },
    /// Engine fault F1: the game halts, non-natural, for both seats.
    Fault { code: FaultCodeV1, detail: String },
}

impl ExportErrorV1 {
    pub(crate) fn refuse(code: RefusalCodeV1, detail: impl Into<String>) -> Self {
        Self::Refused {
            code,
            detail: detail.into(),
        }
    }
    pub(crate) fn fault(code: FaultCodeV1, detail: impl Into<String>) -> Self {
        Self::Fault {
            code,
            detail: detail.into(),
        }
    }
    /// The predicate's name, for per-predicate receipts.
    pub fn code_name(&self) -> &'static str {
        match self {
            Self::Refused { code, .. } => code.name(),
            Self::Fault { code, .. } => match code {
                FaultCodeV1::I1 => "I1",
                FaultCodeV1::I2 => "I2",
                FaultCodeV1::I3 => "I3",
                FaultCodeV1::I4 => "I4",
            },
        }
    }
}

/// An exported object's handle (design 6.2 step 7).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind")]
pub enum HandleV1 {
    /// A tracked object, numbered in the canonical order of 6.2.
    C { n: u32 },
    /// An unknown hidden slot of `owner`, numbered over hand and library
    /// together in step-3 order.
    U {
        owner: u8,
        i: u32,
        known_name: bool,
        pinned: bool,
    },
    /// A history tombstone: reference `j` of projected event `e`.
    H { e: u32, j: u32, named: bool },
}

impl HandleV1 {
    pub fn label(&self) -> String {
        match self {
            Self::C { n } => format!("C:{n}"),
            Self::U { owner, i, .. } => format!("U:{owner}:{i}"),
            Self::H { e, j, .. } => format!("H:{e}:{j}"),
        }
    }
}

/// Per-predicate refusal and fault counts, for soak and AC receipts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct RefusalTallyV1 {
    pub exported: u64,
    pub by_code: std::collections::BTreeMap<String, u64>,
    /// Refusals by `code:subclass`, the subclass the bridge sends on the wire
    /// (amendment 43.1 part 2); empty where no subclass was recorded.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub by_subclass: std::collections::BTreeMap<String, u64>,
}

impl RefusalTallyV1 {
    pub fn record(&mut self, result: &Result<(), ExportErrorV1>) {
        match result {
            Ok(()) => self.exported += 1,
            Err(e) => *self.by_code.entry(e.code_name().to_string()).or_default() += 1,
        }
    }

    /// As `record` for a refusal, also counting its wire subclass.
    pub fn record_refusal(&mut self, error: &ExportErrorV1, subclass: &str) {
        self.record(&Err(error.clone()));
        *self
            .by_subclass
            .entry(format!("{}:{subclass}", error.code_name()))
            .or_default() += 1;
    }
}
