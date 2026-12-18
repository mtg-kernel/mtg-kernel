//! T15: stable kind strings and M3 retry eligibility for typed V4 encoder
//! refusals.
//!
//! A refusal's kind is the Debug name of the typed [`FlatDecisionErrorV2`]
//! without any payload, with action-slice errors wrapped as `Action(...)`
//! (for example `Action(UnsupportedLegalAction)`). Classification is an
//! exhaustive match over the typed error, never a parse of diagnostic text,
//! so adding a variant to either enum fails to compile until it is given a
//! kind and an eligibility here.
//!
//! Exactly two kinds are retry-eligible in M3 (ruling on DECISIONS-1 T15):
//! [`FlatDecisionErrorV2::UnsupportedVisibleObservation`] and
//! [`FlatActionDecisionSliceErrorV1::UnsupportedLegalAction`]. Each is
//! returned only at its typed return site. Every other kind is fatal.

use crate::flat_policy_v2::FlatDecisionErrorV2;
use crate::rl_session::FlatActionDecisionSliceErrorV1;

/// Prefix of a normalized encoder-refusal stop kind
/// (`encoder_refusal:<kind>`).
pub const ENCODER_REFUSAL_STOP_PREFIX_V1: &str = "encoder_refusal:";

/// The retry-eligible kinds, sorted.
pub const RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1: [&str; 2] = [
    "Action(UnsupportedLegalAction)",
    "UnsupportedVisibleObservation",
];

/// Every kind string [`encoder_refusal_kind_v1`] can return, in enum order.
pub const ENCODER_REFUSAL_KINDS_V1: [&str; 38] = [
    "Action(NoCurrentDecision)",
    "Action(StaleEpisodeBinding)",
    "Action(StaleEnvironmentRevision)",
    "Action(DecisionMetadataMismatch)",
    "Action(CorruptCurrentBinding)",
    "Action(ActingPlayerMismatch)",
    "Action(UnsupportedActionSemantic)",
    "Action(InvalidTriggerOrder)",
    "Action(InvalidActionRange)",
    "Action(InvalidDecisionRelation)",
    "Action(InvalidActionReference)",
    "Action(HiddenActionReference)",
    "Action(CheckedIntegerRange)",
    "Action(DuplicateCanonicalObject)",
    "Action(UnsupportedLegalAction)",
    "Action(UnsupportedPhasing)",
    "Action(UnsupportedStagedEscape)",
    "Action(InsufficientActionCapacity)",
    "Action(InsufficientRefCapacity)",
    "Action(InsufficientObjectCapacity)",
    "ObservationContract",
    "UnsupportedVisibleObservation",
    "InvalidReference",
    "InconsistentReference",
    "ScorerBindingMismatch",
    "FutureTurnRelation",
    "CheckedIntegerRange",
    "InsufficientObjectCapacity",
    "InsufficientRelationCapacity",
    "InsufficientObjectSubtypeCapacity",
    "InsufficientAbilityUseCapacity",
    "InsufficientGoadCapacity",
    "InsufficientCompletedDungeonCapacity",
    "InsufficientEffectSubtypeCapacity",
    "InsufficientContextPathCapacity",
    "InsufficientActionCapacity",
    "InsufficientActionRefCapacity",
    "InsufficientActionObjectCapacity",
];

fn action_kind_v1(error: &FlatActionDecisionSliceErrorV1) -> &'static str {
    use FlatActionDecisionSliceErrorV1 as E;
    match error {
        E::NoCurrentDecision => "Action(NoCurrentDecision)",
        E::StaleEpisodeBinding => "Action(StaleEpisodeBinding)",
        E::StaleEnvironmentRevision => "Action(StaleEnvironmentRevision)",
        E::DecisionMetadataMismatch => "Action(DecisionMetadataMismatch)",
        E::CorruptCurrentBinding => "Action(CorruptCurrentBinding)",
        E::ActingPlayerMismatch => "Action(ActingPlayerMismatch)",
        E::UnsupportedActionSemantic => "Action(UnsupportedActionSemantic)",
        E::InvalidTriggerOrder => "Action(InvalidTriggerOrder)",
        E::InvalidActionRange => "Action(InvalidActionRange)",
        E::InvalidDecisionRelation => "Action(InvalidDecisionRelation)",
        E::InvalidActionReference => "Action(InvalidActionReference)",
        E::HiddenActionReference => "Action(HiddenActionReference)",
        E::CheckedIntegerRange => "Action(CheckedIntegerRange)",
        E::DuplicateCanonicalObject => "Action(DuplicateCanonicalObject)",
        E::UnsupportedLegalAction => "Action(UnsupportedLegalAction)",
        E::UnsupportedPhasing => "Action(UnsupportedPhasing)",
        E::UnsupportedStagedEscape => "Action(UnsupportedStagedEscape)",
        E::InsufficientActionCapacity { .. } => "Action(InsufficientActionCapacity)",
        E::InsufficientRefCapacity { .. } => "Action(InsufficientRefCapacity)",
        E::InsufficientObjectCapacity { .. } => "Action(InsufficientObjectCapacity)",
    }
}

/// The stable kind string of a typed V4 encoder refusal.
pub fn encoder_refusal_kind_v1(error: &FlatDecisionErrorV2) -> &'static str {
    use FlatDecisionErrorV2 as E;
    match error {
        E::Action(action) => action_kind_v1(action),
        E::ObservationContract => "ObservationContract",
        E::UnsupportedVisibleObservation => "UnsupportedVisibleObservation",
        E::InvalidReference => "InvalidReference",
        E::InconsistentReference => "InconsistentReference",
        E::ScorerBindingMismatch => "ScorerBindingMismatch",
        E::FutureTurnRelation => "FutureTurnRelation",
        E::CheckedIntegerRange => "CheckedIntegerRange",
        E::InsufficientObjectCapacity { .. } => "InsufficientObjectCapacity",
        E::InsufficientRelationCapacity { .. } => "InsufficientRelationCapacity",
        E::InsufficientObjectSubtypeCapacity { .. } => "InsufficientObjectSubtypeCapacity",
        E::InsufficientAbilityUseCapacity { .. } => "InsufficientAbilityUseCapacity",
        E::InsufficientGoadCapacity { .. } => "InsufficientGoadCapacity",
        E::InsufficientCompletedDungeonCapacity { .. } => "InsufficientCompletedDungeonCapacity",
        E::InsufficientEffectSubtypeCapacity { .. } => "InsufficientEffectSubtypeCapacity",
        E::InsufficientContextPathCapacity { .. } => "InsufficientContextPathCapacity",
        E::InsufficientActionCapacity { .. } => "InsufficientActionCapacity",
        E::InsufficientActionRefCapacity { .. } => "InsufficientActionRefCapacity",
        E::InsufficientActionObjectCapacity { .. } => "InsufficientActionObjectCapacity",
    }
}

/// Whether M3 may void and retry an attempt that ended in `error`.
pub fn is_retry_eligible_encoder_refusal_v1(error: &FlatDecisionErrorV2) -> bool {
    use FlatActionDecisionSliceErrorV1 as A;
    use FlatDecisionErrorV2 as E;
    match error {
        E::UnsupportedVisibleObservation | E::Action(A::UnsupportedLegalAction) => true,
        E::Action(
            A::NoCurrentDecision
            | A::StaleEpisodeBinding
            | A::StaleEnvironmentRevision
            | A::DecisionMetadataMismatch
            | A::CorruptCurrentBinding
            | A::ActingPlayerMismatch
            | A::UnsupportedActionSemantic
            | A::InvalidTriggerOrder
            | A::InvalidActionRange
            | A::InvalidDecisionRelation
            | A::InvalidActionReference
            | A::HiddenActionReference
            | A::CheckedIntegerRange
            | A::DuplicateCanonicalObject
            | A::UnsupportedPhasing
            | A::UnsupportedStagedEscape
            | A::InsufficientActionCapacity { .. }
            | A::InsufficientRefCapacity { .. }
            | A::InsufficientObjectCapacity { .. },
        )
        | E::ObservationContract
        | E::InvalidReference
        | E::InconsistentReference
        | E::ScorerBindingMismatch
        | E::FutureTurnRelation
        | E::CheckedIntegerRange
        | E::InsufficientObjectCapacity { .. }
        | E::InsufficientRelationCapacity { .. }
        | E::InsufficientObjectSubtypeCapacity { .. }
        | E::InsufficientAbilityUseCapacity { .. }
        | E::InsufficientGoadCapacity { .. }
        | E::InsufficientCompletedDungeonCapacity { .. }
        | E::InsufficientEffectSubtypeCapacity { .. }
        | E::InsufficientContextPathCapacity { .. }
        | E::InsufficientActionCapacity { .. }
        | E::InsufficientActionRefCapacity { .. }
        | E::InsufficientActionObjectCapacity { .. } => false,
    }
}

/// Whether `kind` is one of [`ENCODER_REFUSAL_KINDS_V1`].
pub fn is_encoder_refusal_kind_v1(kind: &str) -> bool {
    ENCODER_REFUSAL_KINDS_V1.contains(&kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn every_error_v1() -> Vec<FlatDecisionErrorV2> {
        use FlatActionDecisionSliceErrorV1 as A;
        use FlatDecisionErrorV2 as E;
        let c = (3, 2);
        let actions = [
            A::NoCurrentDecision,
            A::StaleEpisodeBinding,
            A::StaleEnvironmentRevision,
            A::DecisionMetadataMismatch,
            A::CorruptCurrentBinding,
            A::ActingPlayerMismatch,
            A::UnsupportedActionSemantic,
            A::InvalidTriggerOrder,
            A::InvalidActionRange,
            A::InvalidDecisionRelation,
            A::InvalidActionReference,
            A::HiddenActionReference,
            A::CheckedIntegerRange,
            A::DuplicateCanonicalObject,
            A::UnsupportedLegalAction,
            A::UnsupportedPhasing,
            A::UnsupportedStagedEscape,
            A::InsufficientActionCapacity {
                required: c.0,
                available: c.1,
            },
            A::InsufficientRefCapacity {
                required: c.0,
                available: c.1,
            },
            A::InsufficientObjectCapacity {
                required: c.0,
                available: c.1,
            },
        ];
        let mut errors: Vec<_> = actions.into_iter().map(E::Action).collect();
        let (required, available) = c;
        errors.extend([
            E::ObservationContract,
            E::UnsupportedVisibleObservation,
            E::InvalidReference,
            E::InconsistentReference,
            E::ScorerBindingMismatch,
            E::FutureTurnRelation,
            E::CheckedIntegerRange,
            E::InsufficientObjectCapacity {
                required,
                available,
            },
            E::InsufficientRelationCapacity {
                required,
                available,
            },
            E::InsufficientObjectSubtypeCapacity {
                required,
                available,
            },
            E::InsufficientAbilityUseCapacity {
                required,
                available,
            },
            E::InsufficientGoadCapacity {
                required,
                available,
            },
            E::InsufficientCompletedDungeonCapacity {
                required,
                available,
            },
            E::InsufficientEffectSubtypeCapacity {
                required,
                available,
            },
            E::InsufficientContextPathCapacity {
                required,
                available,
            },
            E::InsufficientActionCapacity {
                required,
                available,
            },
            E::InsufficientActionRefCapacity {
                required,
                available,
            },
            E::InsufficientActionObjectCapacity {
                required,
                available,
            },
        ]);
        errors
    }

    /// The Debug name without payload, by its own rule: cut at the first
    /// ` {` and close an `Action(` wrapper.
    fn debug_kind_v1(error: &FlatDecisionErrorV2) -> String {
        let debug = format!("{error:?}");
        match debug.split_once(" {") {
            Some((head, _)) if head.starts_with("Action(") => format!("{head})"),
            Some((head, _)) => head.to_owned(),
            None => debug,
        }
    }

    #[test]
    fn kind_table_is_exhaustive_debug_named_and_stable() {
        let errors = every_error_v1();
        let kinds: Vec<&str> = errors.iter().map(encoder_refusal_kind_v1).collect();
        for (error, kind) in errors.iter().zip(&kinds) {
            assert_eq!(*kind, debug_kind_v1(error), "{error:?}");
            assert!(is_encoder_refusal_kind_v1(kind), "{kind}");
        }
        assert_eq!(
            kinds, ENCODER_REFUSAL_KINDS_V1,
            "the table lists every kind in enum order"
        );
        let unique: std::collections::BTreeSet<_> = kinds.iter().collect();
        assert_eq!(unique.len(), kinds.len());
        assert!(!is_encoder_refusal_kind_v1(""));
        assert!(!is_encoder_refusal_kind_v1("unsupported_zone"));
    }

    #[test]
    fn exactly_the_two_ruled_kinds_are_retry_eligible() {
        let eligible: Vec<&str> = every_error_v1()
            .iter()
            .filter(|error| is_retry_eligible_encoder_refusal_v1(error))
            .map(encoder_refusal_kind_v1)
            .collect();
        let mut sorted = eligible.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1);
        assert_eq!(
            RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1,
            [
                "Action(UnsupportedLegalAction)",
                "UnsupportedVisibleObservation"
            ]
        );
    }
}

/// The D9 contract (D11.3, M3.6): the learned-pilot adapter emits
/// `terminal:encoder_refusal:<kind>` for every typed refusal, M3-fatal kinds
/// included, and the census normalizes it once to `encoder_refusal:<kind>`.
#[cfg(all(test, feature = "eternal-fixtures"))]
mod d9_contract_tests {
    use super::*;
    use crate::card_def::{card_id_by_name, KERNEL_CARDDB_HASH};
    use crate::cube_draft_v1::{GameCaps, GameEnd};
    use crate::cube_pilot_adapter_v1::{
        D9DecodingMode, D9GamePilot, D9PilotConfig, FastSessionCollector, FastSessionOutcome,
        FastSessionRefusal, FastSessionRequest, M3_SAMPLE_TEMP1_WIDE_V1,
    };
    use crate::cube_seat_v1::{canonical_deck, AttemptSpec, GamePilot};
    use crate::cube_training_driver_v1::PilotPin;

    struct FirstDecisionRefusal {
        pin: PilotPin,
        error: FlatDecisionErrorV2,
    }

    impl FastSessionCollector for FirstDecisionRefusal {
        fn pin(&self) -> &PilotPin {
            &self.pin
        }

        fn play_attempt(&self, request: &FastSessionRequest) -> FastSessionOutcome {
            FastSessionOutcome::EncoderRefusal(FastSessionRefusal {
                kind: encoder_refusal_kind_v1(&self.error).to_owned(),
                reason: format!("V4 actor-visible encoding: {:?}", self.error),
                decisions: 0,
                physical_decisions: Some(0),
                policy_steps: Some(0),
                last_action_source: None,
                first_player_seat: Some(request.seats[0]),
                last_acting_seat: None,
                pilot_sample: None,
            })
        }
    }

    #[test]
    fn d9_maps_every_typed_refusal_kind_once_including_a_first_decision_refusal() {
        let pin = PilotPin {
            checkpoint_sha256: "11".repeat(32),
            after_state_sha256: "22".repeat(32),
            card_database_sha256: format!("{KERNEL_CARDDB_HASH:016x}"),
            table_sha256: "33".repeat(32),
            training_math: "portable-math-v1+m3-v1".to_owned(),
            source_binary_sha256: "44".repeat(32),
            decoding: M3_SAMPLE_TEMP1_WIDE_V1.to_owned(),
        };
        let forest = card_id_by_name("Forest").unwrap();
        let deck = canonical_deck(&[forest; 40]);
        let spec = AttemptSpec {
            decks: [&deck, &deck],
            seats: [0, 1],
            episode: 0,
            env_seed: 1,
            action_seed: 2,
        };
        for (error, kind) in tests::every_error_v1()
            .into_iter()
            .zip(ENCODER_REFUSAL_KINDS_V1)
        {
            let config = D9PilotConfig::for_compiled_kernel(
                pin.clone(),
                D9DecodingMode::SampleTemp1Wide,
                0.0,
            );
            let pilot = D9GamePilot::new(
                config,
                FirstDecisionRefusal {
                    pin: pin.clone(),
                    error,
                },
            )
            .unwrap();
            let outcome = pilot.play(&spec, &GameCaps::default());
            assert_eq!(outcome.decisions, 0, "{kind}");
            assert_eq!(outcome.last_action_source, None, "{kind}");
            assert_eq!(outcome.last_acting_seat, None, "{kind}");
            assert!(
                matches!(&outcome.end, GameEnd::Terminal { classification, .. }
                    if classification == "encoder_refusal"),
                "{kind}: {:?}",
                outcome.end
            );
            let normalized = format!("{ENCODER_REFUSAL_STOP_PREFIX_V1}{kind}");
            assert_eq!(
                crate::cube_pod_runner_v1::stop_kind(&outcome.end),
                Some(format!("terminal:{normalized}")),
                "pod record stop kind for {kind}"
            );
            assert_eq!(
                crate::cube_b_census_v1::stop_kind(&outcome.end),
                Some(normalized),
                "census stop kind for {kind}"
            );
        }
    }
}
