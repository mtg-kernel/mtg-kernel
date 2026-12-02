//! Explicit V6/V3 expanded-deck rollouts, immutable trajectories and native
//! CPU collection and explicitly selected updates. This successor starts from an inference export with fresh Adam
//! or resumes its own checkpoint. It never reads or writes a legacy Store.

pub mod archive_distillation_v1;
pub mod b_width_prescreen_v1;
pub mod e_supported_teacher_v1;
pub mod ex1_collect_v1;
pub mod ex1_update_v1;
pub mod exploration_probe_v1;
pub mod fixed_tree_diagnostic_v1;
pub mod no_state_digest_v1;
#[cfg(any(test, feature = "experimental-burn-net8-packed-cuda-v1"))]
pub mod own_registration;
pub mod s_learner_v1;
pub mod search_targets_v1;
pub mod soft_q_teacher_v1;
pub mod w_learner_v1;
use e_supported_teacher_v1::ESupportedTeacherOptionsV1;
use search_targets_v1::SearchTargetsOptionsV1;
use soft_q_teacher_v1::{SoftQDiagnosticCaseV1, SoftQTeacherOptionsV1};

use crate::card_def::KERNEL_CARDDB_HASH;
use crate::durable_publication_v1::{capture_existing_publication_parent_v1, publish_new_bytes_v1};
use crate::fast_sampler::{
    WideCategoricalScratchV1, FAST_CATEGORICAL_MAX_ACTIONS, WIDE_CATEGORICAL_SAMPLER_VERSION_V1,
};
use crate::ids::PlayerId;
use crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2;
#[cfg(any(test, feature = "experimental-burn-net8-packed-cuda-v1"))]
use crate::native_flat_tensorizer_v3::NativeFlatDecisionTensorV3;
#[cfg(test)]
use crate::native_flat_tensorizer_v3::{FEATURES_SOURCE_SHA256_V3, FEATURE_DESCRIPTOR_SHA256_V3};
use crate::native_flat_tensorizer_v3::{FEATURE_CONTRACT_DIGEST_V3, FEATURE_ENCODING_DIGEST_V3};
#[cfg(any(test, feature = "experimental-burn-net8-packed-cuda-v1"))]
use crate::native_flat_tensorizer_v4::NativeFlatDecisionTensorV4;
use crate::native_flat_tensorizer_v4::{FEATURE_CONTRACT_DIGEST_V4, FEATURE_ENCODING_DIGEST_V4};
use crate::native_policy_train_step_v1::{HeadOnlyMaskV1, HEAD_ONLY_MASK_VERSION_V1};
use crate::native_policy_train_step_v1::{
    NativePolicyForwardInputV1, NativePolicyPhysicalDecisionV1, NativePolicySubstepV1,
    NativePolicyValueTrainSnapshotV1, NativePolicyValueTrainStateV1, TrainTensorsV1,
};
use crate::native_policy_value_net_v1::{
    NativeNamedParameterV1, NativeNamedTensorRefV1, NativePolicyValueModelConfigV1,
    NativePolicyValueNetV1,
};
use crate::native_training_phase_diagnostic_v1::{
    NativeTrainingPhaseProfileV1, NativeTrainingPhaseRecorderV1,
};
use crate::paired_bo1_harness_v1::paired_policy_seeds_v1;
use crate::rl::{
    terminal_tuple_is_valid_v1, PlayerSeatV1, TerminalClassificationV1, TerminalSafeCodeV2,
};
use crate::rl_session::pauper_london_v1::{
    PauperMulliganModeV1, PauperOpeningRecordV1, PauperOpeningV1,
};
use crate::rl_session::{
    explicit_deck_hash_v1, FastActorResponseV1, FastActorSessionV1, RlSessionTerminalV1,
    RL_SESSION_SCHEMA_VERSION,
};
use crate::sideboard::{DeckConfigurationV1, RegisteredDeckV1};
use crate::sideboard_play_policy_v1::registry_evolution_v1::{
    FrozenPlayPolicyRegistryEvolutionImportV1, REGISTRY_EVOLUTION_IMPORT_SCHEMA_V1,
    REGISTRY_EVOLUTION_LEARNER_REFUSAL_V1,
};
use crate::sideboard_play_policy_v1::{
    FreshLineageGenerationV1, FrozenPlayObservationTransferV3, FrozenPlayPolicyImportV1,
    FrozenPlayPolicyV1, PlayModelIdentityV1, PlayPolicyOriginV1,
};
use crate::state::SplitMix64;
use crate::training_math_v1::TrainingMathV1;
use crate::unclamped_softmax_sampler_v1::{
    UnclampedSoftmaxScratchV1, UNCLAMPED_SOFTMAX_SAMPLER_VERSION_V1,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const TRAJECTORY_SCHEMA: &str = "mtg-kernel-expanded-deck-trajectory/v1";
const POPULATION_TRAJECTORY_SCHEMA: &str = "mtg-kernel-expanded-deck-trajectory/v2";
const FRESH_TRAJECTORY_SCHEMA: &str = "mtg-kernel-expanded-deck-trajectory/v3";
const CHECKPOINT_SCHEMA: &str = "mtg-kernel-expanded-deck-checkpoint/v1";
const FRESH_CHECKPOINT_SCHEMA: &str = "mtg-kernel-expanded-deck-fresh-checkpoint/v1";
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_BATCH_BYTES: u64 = 512 * 1024 * 1024;

#[cfg(test)]
mod engine_ceiling_probe_v1;
mod phase1_parallel_collection;
pub mod pooled_collection_v1;
#[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
pub mod public_features;
#[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
pub mod stack_features;
pub(crate) use phase1_parallel_collection::validate_collection_workers_v1;
mod bootstrapped_advantage_v1;
pub(crate) use bootstrapped_advantage_v1::{
    gae_episode_advantages_v1, normalize_advantages_v1, AdvantageStatisticsV1,
    GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1,
};
mod ordered_update_preparation;
pub(crate) use ordered_update_preparation::validate_preparation_workers_v1;
pub(crate) use ordered_update_preparation::{
    preparation_groups_bound_v1, trajectory_batch_bytes_v1,
    validate_max_prepared_tensor_mebibytes_v1, validate_max_trajectory_batch_mebibytes_v1,
    DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES, DEFAULT_MAX_TRAJECTORY_BATCH_MEBIBYTES,
};

fn default_max_prepared_tensor_mebibytes() -> usize {
    DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES
}

fn is_default_max_prepared_tensor_mebibytes(value: &usize) -> bool {
    *value == DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES
}

fn default_max_trajectory_batch_mebibytes() -> usize {
    DEFAULT_MAX_TRAJECTORY_BATCH_MEBIBYTES
}

fn is_default_max_trajectory_batch_mebibytes(value: &usize) -> bool {
    *value == DEFAULT_MAX_TRAJECTORY_BATCH_MEBIBYTES
}
pub(crate) mod checkpoint_container_v1;
mod fresh_initialization_source;
mod fresh_registry_transfer_source;
mod line_b_root_selection_v1;
mod line_b_teacher_operator_v1;
mod line_b_teacher_packet_v1;
mod loaded_source_cache_v1;
pub(crate) mod london_keep_offset_v1;
pub(crate) mod priority_pass_offset_v1;
pub mod record_envelope_v1;
mod trajectory_parse_ahead_v1;
pub mod v8_inclusion_conversion_v1;
pub(crate) mod verified_bytes_cache_v1;
pub mod weights_snapshot_v1;
pub use checkpoint_container_v1::CheckpointRecordFormatV1;
use checkpoint_container_v1::{BorrowedParameterBitsV1, ParameterBitsRefV1};
pub use line_b_teacher_packet_v1::{LineBGameSeedsV1, LineBTeacherOptionsV1};
pub use record_envelope_v1::RecordEnvelopeV1;
pub(crate) use trajectory_parse_ahead_v1::{
    take_collection_fields_v1, CollectionTrajectoryFieldsV1,
};
pub use weights_snapshot_v1::{
    materialize_weights_snapshot_v1, s_container_document_v1, weights_snapshot_v1,
};
mod registry_transfer_source;
#[cfg(test)]
pub(crate) use fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1;
pub use fresh_initialization_source::ExpandedFreshInitializationSourceV1;
pub use registry_transfer_source::{
    ExpandedRegistryTransferScheduleV1, ExpandedRegistryTransferSourceV1,
};

/// Which registry-transfer family produced a `TransferTrainingContextV1`.
/// Both families reuse the exact same context type (imported and fresh
/// registry-transfer sources share resolved-schedule/scalar/cursor logic
/// verbatim); only this tag distinguishes which successor checkpoint schema
/// and origin family a resumed lineage belongs to. Discrimination for the
/// three-way checkpoint schema selection is on this actual transfer context
/// kind, not on a separately threaded flag.
enum TransferContextV1 {
    Imported(registry_transfer_source::TransferTrainingContextV1),
    Fresh(registry_transfer_source::TransferTrainingContextV1),
}

impl TransferContextV1 {
    fn is_fresh_v1(&self) -> bool {
        matches!(self, Self::Fresh(_))
    }
    fn inner(&self) -> &registry_transfer_source::TransferTrainingContextV1 {
        match self {
            Self::Imported(context) | Self::Fresh(context) => context,
        }
    }
    fn validate_scalars(&self, learning_rate: f32, value_coefficient: f32) -> Result<(), String> {
        self.inner()
            .validate_scalars(learning_rate, value_coefficient)
    }
    fn validate_batch(&self, episodes: &[ExpandedEpisodeV1]) -> Result<(), String> {
        self.inner().validate_batch(episodes)
    }
    fn after_update(
        &self,
        adam_step: u64,
    ) -> Result<registry_transfer_source::ExpandedRegistryContinuationV1, String> {
        self.inner().after_update(adam_step)
    }
}

/// Collection and exact behavior replay remain CPU-based. This selection
/// changes only the learner's recomputation/backward/Adam implementation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExpandedUpdateBackendV1 {
    #[default]
    Cpu,
    Cuda {
        device_ordinal: usize,
    },
}

impl ExpandedUpdateBackendV1 {
    pub(crate) fn is_cpu(&self) -> bool {
        matches!(self, Self::Cpu)
    }

    pub(crate) fn validate_v1(&self) -> Result<(), String> {
        if let Self::Cuda { device_ordinal } = self {
            ensure(
                *device_ordinal <= i32::MAX as usize,
                "CUDA ordinal exceeds driver index range",
            )?;
        }
        Ok(())
    }

    /// No device is opened here. Refuse an unavailable compiled backend before
    /// creating run artifacts or collecting episodes, without a CPU fallback.
    pub(crate) fn require_compiled_v1(&self) -> Result<(), String> {
        self.validate_v1()?;
        ensure(
            self.is_cpu() || cfg!(feature = "experimental-burn-net8-packed-cuda-v1"),
            "CUDA update backend was not compiled; explicit CUDA feature required",
        )
    }

    pub(crate) fn record_run_execution_v1(&self, document: &mut Value) {
        if let Self::Cuda { device_ordinal } = self {
            document["device"] = json!("cpu-collection-cuda-update");
            document["gpu_ordinal"] = json!(device_ordinal);
            document["update_backend"] = json!(self);
            document["collection_backend"] = json!("native-cpu-sequential");
        }
    }

    fn record_update_execution_v1(&self, document: &mut Value) {
        if let Self::Cuda { device_ordinal } = self {
            document["schema"] = json!("mtg-kernel-expanded-deck-update/v2");
            document["numerical_backend"] = json!("cuda-burn-dense-feature-transfer-v3");
            document["update_backend"] = json!(self);
            document["device"] = json!("cuda");
            document["gpu_ordinal"] = json!(device_ordinal);
            document["behavior_backend"] = json!("native-cpu-sequential");
            document["replay_backend"] = json!("native-cpu-sequential");
            document["reported_loss_source"] = json!("transported-cpu-outputs");
        }
    }

    pub(crate) fn validate_update_execution_v1(
        &self,
        document: &Value,
        backward: UpdateBackwardExecutionV1,
    ) -> Result<(), String> {
        self.validate_v1()?;
        let mut expected = json!({
            "schema":"mtg-kernel-expanded-deck-update/v1",
            "numerical_backend":"native-cpu-sequential"
        });
        self.record_update_execution_v1(&mut expected);
        if backward.is_fixed_tree_v1() {
            expected["numerical_backend"] = json!(crate::native_policy_train_step_v1::FIXED_TREE_BACKWARD_NUMERICAL_BACKEND_IDENTITY_V1);
        }
        for key in [
            "schema",
            "numerical_backend",
            "update_backend",
            "device",
            "gpu_ordinal",
            "behavior_backend",
            "replay_backend",
            "reported_loss_source",
        ] {
            ensure(
                document.get(key) == expected.get(key),
                &format!("completed update execution differs at {key}"),
            )?;
        }
        Ok(())
    }
}

/// Selects the training-signal identity for the ordinary trainer's update
/// (`execute_update_v1`, both `Update` and `UpdatePrepared`). Additive
/// default (`TerminalReinforceValueV3`), the same idiom as
/// `ExpandedUpdateBackendV1` above: every existing config, checkpoint and
/// golden keeps the exact `:1629-1995` v3 arithmetic and the
/// `"terminal_reinforce_value/v3"` receipt string byte-identical.
/// `GaeAdvantageValueV1` selects the new bootstrapped-advantage estimator
/// (`sideboarding-integration-20260912/phase1/TRAINING-SIGNAL-DESIGN-001.md`
/// section 2), loss identity `"gae_advantage_value/v1"`
/// (`GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1`). `entropy_coefficient` is
/// threaded through the schema and checkpoint now so a later change can
/// enable it without another schema migration (section 2), but its
/// arithmetic is not implemented by this change: `validate_v1` refuses any
/// value other than exactly `0.0`, the pre-registered constant for every
/// section 4 validation read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExpandedLossSelectionV1 {
    #[default]
    TerminalReinforceValueV3,
    GaeAdvantageValueV1 {
        gamma: f32,
        lambda: f32,
        entropy_coefficient: f32,
        /// How the London pregame rows' advantage is formed
        /// ([`PregameAdvantageV1`]); absent is the default GAE, so every
        /// existing config, manifest and receipt keeps its bytes.
        #[serde(default, skip_serializing_if = "PregameAdvantageV1::is_gae")]
        pregame_advantage: PregameAdvantageV1,
        /// Scale `s` (`0 < s < 1`) on the pregame ANNOUNCEMENT rows' part of
        /// the optimizer step, applied after Adam's normalisation
        /// (`native_policy_train_step_v1::pregame_announcement_step_v1`): the
        /// backward keeps their policy term in a second gradient buffer `a`
        /// beside the rest `r`, and Adam takes `m = EMA(r + s a)`,
        /// `v = EMA((r + a)^2)`. Nothing before the optimizer changes. Absent
        /// (the default, never written) leaves every byte of every existing
        /// config, manifest and receipt unchanged. Valid only with
        /// `pregame_advantage: terminal_v1`, on the plain CPU GAE update with
        /// the sequential backward.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pregame_announcement_step_scale: Option<f32>,
    },
    GaeUniformKlRecoveryV1 {
        gamma: f32,
        lambda: f32,
        initial_adam_step: u64,
        recovery: bool,
        diagnostics: bool,
    },
}

/// How an update forms the advantage and value target of the London pregame
/// rows (keep or mulligan announcements and put-back decisions: the learner's
/// physical decisions whose first tensor has state column 89 set).
///
/// `Gae` (the default, never written) is the update's ordinary bootstrapped
/// GAE for every row. `TerminalV1` keeps that for every in-game row, bit for
/// bit, and gives each pregame row the advantage `R - V` and the value target
/// `R`, where `R` is the game's terminal win/loss result for the learner seat
/// and `V` the row's own value estimate: no bootstrap through the later value
/// estimates. Nothing in it decays; it is the terminal result alone.
/// `ExpandedLossSelectionV1::GaeAdvantageValueV1` carries it, so the choice is
/// part of every command, run manifest and run identity that records the loss
/// selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PregameAdvantageV1 {
    #[default]
    Gae,
    TerminalV1,
}

impl PregameAdvantageV1 {
    pub(crate) fn is_gae(&self) -> bool {
        matches!(self, Self::Gae)
    }

    /// The receipt string of a non-default mode.
    pub(crate) fn name_v1(&self) -> &'static str {
        match self {
            Self::Gae => "gae",
            Self::TerminalV1 => "terminal_v1",
        }
    }
}

impl ExpandedLossSelectionV1 {
    /// The pregame advantage mode this selection names (`Gae` for every loss
    /// but the plain GAE one).
    pub(crate) fn pregame_advantage_v1(&self) -> PregameAdvantageV1 {
        match self {
            Self::GaeAdvantageValueV1 {
                pregame_advantage, ..
            } => *pregame_advantage,
            _ => PregameAdvantageV1::Gae,
        }
    }

    /// The pregame announcement step scale this selection names (`None` for
    /// every loss but the plain GAE one, and when absent).
    pub(crate) fn pregame_announcement_step_scale_v1(&self) -> Option<f32> {
        match self {
            Self::GaeAdvantageValueV1 {
                pregame_announcement_step_scale,
                ..
            } => *pregame_announcement_step_scale,
            _ => None,
        }
    }

    pub(crate) fn is_terminal_reinforce_value_v3(&self) -> bool {
        matches!(self, Self::TerminalReinforceValueV3)
    }

    /// Validates the selection's own scalars only; callers separately run
    /// whatever batch/model admission checks their backend requires.
    pub(crate) fn validate_v1(&self) -> Result<(), String> {
        match self {
            Self::TerminalReinforceValueV3 => Ok(()),
            Self::GaeUniformKlRecoveryV1 {
                gamma,
                lambda,
                initial_adam_step,
                ..
            } => ensure(
                gamma.to_bits() == 1.0_f32.to_bits()
                    && lambda.to_bits() == 0.9_f32.to_bits()
                    && *initial_adam_step == 32400,
                "recovery requires gamma1/lambda0.9/initialAdam32400",
            ),
            Self::GaeAdvantageValueV1 {
                gamma,
                lambda,
                entropy_coefficient,
                pregame_advantage,
                pregame_announcement_step_scale,
            } => {
                ensure(
                    gamma.is_finite() && (0.0..=1.0).contains(gamma),
                    "gae gamma must be finite in 0.0..=1.0",
                )?;
                ensure(
                    pregame_advantage.is_gae() || gamma.to_bits() == 1.0_f32.to_bits(),
                    "the terminal pregame advantage requires gamma exactly 1.0",
                )?;
                ensure(
                    lambda.is_finite() && (0.0..=1.0).contains(lambda),
                    "gae lambda must be finite in 0.0..=1.0",
                )?;
                if let Some(scale) = pregame_announcement_step_scale {
                    ensure(
                        *pregame_advantage == PregameAdvantageV1::TerminalV1,
                        "pregame_announcement_step_scale requires pregame_advantage terminal_v1",
                    )?;
                    // 1.0 is refused: the two-buffer sum is another
                    // arithmetic than the single buffer, and the key absent is
                    // the unscaled update. A value that rounds to f32 zero is
                    // refused by the lower bound.
                    ensure(
                        scale.is_finite() && *scale > 0.0 && *scale < 1.0,
                        "pregame_announcement_step_scale must be finite and in (0, 1) exclusive",
                    )?;
                }
                ensure(
                    *entropy_coefficient == 0.0,
                    "gae entropy_coefficient is schema-reserved for a future change \
                     (design section 2) and is not yet implemented; it must be exactly 0.0",
                )?;
                Ok(())
            }
        }
    }

    pub(crate) fn loss_identity_v1(&self) -> &'static str {
        match self {
            Self::TerminalReinforceValueV3 => "terminal_reinforce_value/v3",
            Self::GaeAdvantageValueV1 { .. } => GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1,
            Self::GaeUniformKlRecoveryV1 { .. } => "gae_uniform_kl_recovery/v1",
        }
    }
}

/// Selects the backward-pass numerical execution for the ordinary trainer's
/// update (`execute_update_v1`, both `Update` and `UpdatePrepared`) and for
/// the BO3 weighted update (`phase1_bo3_learning_v1::continuation::apply_prepared`).
/// `FixedPartition4` is a config-driven option for the fresh V4 lineage ONLY:
/// `execute_update_v1` rejects it outright for a V3-generation policy with a
/// clear error, so the V3 and imported paths are never reachable with
/// anything but `Sequential` and stay byte-identical. Production always uses
/// `native_policy_train_step_v1::FIXED_BACKWARD_PARTITION_COUNT_V1` (4)
/// workers when this is selected; see `fixed_partition_backward_worker_limit_v1`
/// for the `#[cfg(test)]`-only override that lets tests exercise 1..=4
/// workers through this same real entry point.
///
/// `FixedTreeV1` selects the opt-in `arithmetic_v2` learner for plain GAE
/// under `portable-math-v1`. The CPU reference and CUDA implementation
/// reduce leaves of 64 reverse-visited substeps in a pairwise tree.
/// A checkpoint binds this arithmetic identity on publication and resume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateBackwardExecutionV1 {
    #[default]
    Sequential,
    #[serde(rename = "fixed_partition_4")]
    FixedPartition4,
    #[serde(rename = "arithmetic_v2")]
    FixedTreeV1,
}

/// The update receipt's `backward_execution.identity` under
/// `UpdateBackwardExecutionV1::FixedTreeV1`.
pub const FIXED_TREE_BACKWARD_EXECUTION_IDENTITY_V1: &str = "arithmetic_v2";

impl UpdateBackwardExecutionV1 {
    pub(crate) fn is_sequential(&self) -> bool {
        matches!(self, Self::Sequential)
    }

    pub fn is_fixed_tree_v1(&self) -> bool {
        matches!(self, Self::FixedTreeV1)
    }

    /// Whether this backward routes the pregame announcement step scale's
    /// second gradient buffer (`pregame_announcement_step_v1`).
    pub(crate) fn routes_announcement_buffer_v1(&self) -> bool {
        matches!(self, Self::Sequential | Self::FixedTreeV1)
    }

    /// What an update's receipt records under `backward_execution`: nothing
    /// for the sequential and fixed-partition backwards, whose receipts keep
    /// their bytes, and the fixed tree's identity and constants for
    /// `FixedTreeV1`. `rows` is the batch's learner substeps.
    pub(crate) fn receipt_v1(&self, rows: usize) -> Option<Value> {
        self.is_fixed_tree_v1().then(|| {
            json!({
                "identity": FIXED_TREE_BACKWARD_EXECUTION_IDENTITY_V1,
                "numerical_backend": crate::native_policy_train_step_v1::FIXED_TREE_BACKWARD_NUMERICAL_BACKEND_IDENTITY_V1,
                "chunk_rows": crate::native_policy_train_step_v1::FIXED_TREE_CHUNK_ROWS_V1,
                "rows": rows,
                "chunks": crate::native_policy_train_step_v1::fixed_tree_chunk_count_v1(rows),
            })
        })
    }

    /// Whether a completed update's receipt records exactly this backward:
    /// no `backward_execution` member unless this is the fixed tree, and then
    /// its identity, numerical backend and chunk size.
    pub(crate) fn validate_receipt_v1(&self, document: &Value) -> Result<(), String> {
        let recorded = document.get("backward_execution");
        let matches = match (self.is_fixed_tree_v1(), recorded) {
            (false, None) => true,
            (true, Some(recorded)) => {
                recorded["identity"] == FIXED_TREE_BACKWARD_EXECUTION_IDENTITY_V1
                    && recorded["numerical_backend"]
                        == crate::native_policy_train_step_v1::FIXED_TREE_BACKWARD_NUMERICAL_BACKEND_IDENTITY_V1
                    && recorded["chunk_rows"]
                        == json!(crate::native_policy_train_step_v1::FIXED_TREE_CHUNK_ROWS_V1)
            }
            _ => false,
        };
        ensure(
            matches,
            "completed update backward execution differs from the run's",
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedFileV1 {
    pub path: PathBuf,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpandedModelSourceV1 {
    /// Ordinary FrozenPlayPolicyImportV1, or the explicitly versioned
    /// ExpandedRegistryTransferSourceV1. The outer legacy wire shape is fixed.
    pub play_import: PinnedFileV1,
    pub feature_transfer: FrozenPlayObservationTransferV3,
    /// None means an explicit fresh-optimizer warm start. A successor
    /// checkpoint resumes both model and Adam, with the same feature identity.
    pub checkpoint: Option<PinnedFileV1>,
    /// W5's native S learner (`s_learner_v1`): the play import is then only
    /// the FlatV4 shell S plays on, and `checkpoint` pins an S checkpoint
    /// record. Omitted when absent, so every existing source keeps its bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s_learner: Option<Box<s_learner_v1::SLearnerSourceV1>>,
    /// The wide net-8 learner (`w_learner_v1`, net-8w128): as `s_learner`,
    /// the play import is only the FlatV4 shell the wide net plays on, and
    /// `checkpoint` pins a wide checkpoint record. Omitted when absent, so
    /// every existing source keeps its bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w_learner: Option<Box<w_learner_v1::WLearnerSourceV1>>,
}

/// Inference identity after exact current-feature model/optimizer validation.
/// Adam state is checked for checkpoint integrity but is not used by inference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpandedInferenceIdentityV1 {
    pub schema: String,
    pub source_import: PlayPolicyOriginV1,
    pub checkpoint_sha256: Option<String>,
    pub model: PlayModelIdentityV1,
    pub state_sha256: String,
    pub adam_step: u64,
    pub feature_schema_version: String,
    pub feature_registry_version: String,
    pub features_source_sha256: String,
    pub feature_descriptor_sha256: String,
}

impl ExpandedInferenceIdentityV1 {
    pub fn has_supported_origin_schema_v1(&self) -> bool {
        self.schema == inference_schema_v1(&self.source_import)
    }
}

fn inference_schema_v1(origin: &PlayPolicyOriginV1) -> &'static str {
    if origin.is_fresh_v1() {
        "mtg-kernel-expanded-deck-inference/v2"
    } else {
        "mtg-kernel-expanded-deck-inference/v1"
    }
}

fn ordinary_checkpoint_schema_v1(origin: &PlayPolicyOriginV1) -> &'static str {
    if origin.is_fresh_v1() {
        FRESH_CHECKPOINT_SCHEMA
    } else {
        CHECKPOINT_SCHEMA
    }
}

/// Reuses the bounded, pinned continuation reader and its exact feature,
/// ancestry, parameter, optimizer and state checks. No artifacts are written,
/// no training runs, and predecessor feature identities are not migrated.
/// Refuses a checkpoint trained under the portable math: see
/// [`refuse_portable_math_v1`].
pub fn load_expanded_inference_v1(
    source: &ExpandedModelSourceV1,
) -> Result<(FrozenPlayPolicyV1, ExpandedInferenceIdentityV1), String> {
    let (policy, identity) = load_expanded_inference_any_math_v1(source)?;
    refuse_portable_math_v1(&policy)?;
    Ok((policy, identity))
}

/// A reader that does not bind a training math refuses a checkpoint trained
/// under the portable math (`training_math_v1`): it would run that
/// checkpoint's forwards, priors or statistics under other math. Training
/// commands bind the math instead ([`bind_training_math_v1`],
/// [`bind_opponent_math_v1`]). Native S passes: its forward reads no
/// training math (`s_transformer_v1` computes its transcendentals from IEEE
/// operations only), and an S record's math is that of the net-8 opponents
/// it trained against.
fn refuse_portable_math_v1(policy: &FrozenPlayPolicyV1) -> Result<(), String> {
    ensure(
        policy.s_model_v1().is_some() || policy.training_math_v1().is_platform_libm(),
        "this reader does not run checkpoints trained under portable-math-v1",
    )
}

/// [`load_expanded_inference_v1`] under `math`: a checkpoint must have been
/// trained under it, and a source without one plays under it. For readers
/// that run every forward of the model under that math.
pub(crate) fn load_expanded_inference_bound_v1(
    source: &ExpandedModelSourceV1,
    math: TrainingMathV1,
) -> Result<(FrozenPlayPolicyV1, ExpandedInferenceIdentityV1), String> {
    let (mut policy, identity) = load_expanded_inference_any_math_v1(source)?;
    bind_opponent_math_v1(source, &mut policy, math)?;
    Ok((policy, identity))
}

/// The loader behind both: the policy plays under its checkpoint's math.
fn load_expanded_inference_any_math_v1(
    source: &ExpandedModelSourceV1,
) -> Result<(FrozenPlayPolicyV1, ExpandedInferenceIdentityV1), String> {
    if source.s_learner.is_some() {
        return s_learner_v1::load_inference_v1(source);
    }
    if source.w_learner.is_some() {
        return w_learner_v1::load_inference_v1(source);
    }
    // Inference alone admits the explicit BO3 objective. Legacy initialization
    // and update dispatch keep rejecting its descriptor/checkpoint schemas.
    let bytes = read_pinned_bytes(&source.play_import)?;
    let probe: Value = serde_json::from_slice(&bytes).map_err(err)?;
    if probe.get("schema").and_then(Value::as_str) == Some(no_state_digest_v1::IMPORT_SCHEMA_V1) {
        return no_state_digest_v1::load_v1(source, &bytes);
    }
    if probe.get("schema").and_then(Value::as_str)
        == Some(crate::phase1_bo3_learning_v1::BO3_GAMEPLAY_SOURCE_SCHEMA_V1)
    {
        return crate::phase1_bo3_learning_v1::load_bo3_inference_v1(source);
    }
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    if probe.get("schema").and_then(Value::as_str)
        == Some(stack_features::terminal_tactics::learning::campaign::TEACHER_INFERENCE_SCHEMA)
    {
        return stack_features::terminal_tactics::learning::campaign::load_teacher_inference(
            source,
        );
    }
    if probe.get("schema").and_then(Value::as_str) == Some(REGISTRY_EVOLUTION_IMPORT_SCHEMA_V1) {
        // R14 archival imports are inference-only opponents: no successor
        // checkpoint, and learner initialization refuses the schema.
        ensure(
            source.checkpoint.is_none(),
            "registry evolution imports admit no successor checkpoint",
        )?;
        let descriptor: FrozenPlayPolicyRegistryEvolutionImportV1 =
            serde_json::from_slice(&bytes).map_err(err)?;
        let policy =
            FrozenPlayPolicyV1::load_registry_evolution_v3(&descriptor, &source.feature_transfer)?;
        let mut model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .map_err(err)?;
        model
            .replace_parameter_snapshot_v1(&policy.training_parameters_v3())
            .map_err(err)?;
        let state = NativePolicyValueTrainStateV1::new_v1(model).map_err(err)?;
        let receipt = inference_identity_v1(source, &policy, &state)?;
        return Ok((policy, receipt));
    }
    let (policy, state, _) = initialize_from_source_bytes_v1(source, &bytes, None)?;
    let receipt = inference_identity_v1(source, &policy, &state)?;
    Ok((policy, receipt))
}

/// Validate the update's input binding during the typed continuation read.
/// Ordinary checkpoints are decoded once; transfer loaders retain their full
/// validation and use a small metadata projection for this additional check.
pub(crate) fn load_expanded_update_inference_v1(
    source: &ExpandedModelSourceV1,
    trajectories: &[PinnedFileV1],
    learning_rate: f32,
    value_coefficient: f32,
) -> Result<ExpandedInferenceIdentityV1, String> {
    let inputs = CheckpointInputExpectationV1 {
        trajectories,
        learning_rate_bits: learning_rate.to_bits(),
        value_coefficient_bits: value_coefficient.to_bits(),
    };
    if source.s_learner.is_some() {
        return s_learner_v1::load_update_inference_v1(source, &inputs);
    }
    if source.w_learner.is_some() {
        return w_learner_v1::load_update_inference_v1(source, &inputs);
    }
    let bytes = read_pinned_bytes(&source.play_import)?;
    let (policy, state, _) = initialize_from_source_bytes_v1(source, &bytes, Some(&inputs))?;
    inference_identity_v1(source, &policy, &state)
}

struct CheckpointInputExpectationV1<'a> {
    trajectories: &'a [PinnedFileV1],
    learning_rate_bits: u32,
    value_coefficient_bits: u32,
}

impl CheckpointInputExpectationV1<'_> {
    fn validate_v1(
        &self,
        trajectories: &[PinnedFileV1],
        learning_rate_bits: u32,
        value_coefficient_bits: u32,
    ) -> Result<(), String> {
        ensure(
            trajectories.len() == self.trajectories.len()
                && trajectories
                    .iter()
                    .zip(self.trajectories)
                    .all(|(actual, expected)| {
                        actual.path.as_os_str() == expected.path.as_os_str()
                            && actual.sha256 == expected.sha256
                    })
                && learning_rate_bits == self.learning_rate_bits
                && value_coefficient_bits == self.value_coefficient_bits,
            "checkpoint inputs or optimizer settings differ",
        )
    }

    fn validate_transfer_v1(&self, source: &ExpandedModelSourceV1) -> Result<(), String> {
        #[derive(Deserialize)]
        struct Inputs {
            trajectories: Vec<PinnedFileV1>,
            learning_rate_bits: u32,
            value_coefficient_bits: u32,
        }
        let saved: Inputs = read_pinned(
            source
                .checkpoint
                .as_ref()
                .ok_or("update requires checkpoint")?,
        )?;
        self.validate_v1(
            &saved.trajectories,
            saved.learning_rate_bits,
            saved.value_coefficient_bits,
        )
    }
}

pub(crate) fn inference_identity_v1(
    source: &ExpandedModelSourceV1,
    policy: &FrozenPlayPolicyV1,
    state: &NativePolicyValueTrainStateV1,
) -> Result<ExpandedInferenceIdentityV1, String> {
    let state_sha256 = hex(&state.state_sha256_v1().map_err(err)?);
    Ok(inference_identity_with_state_sha256_v1(
        source,
        policy,
        state,
        state_sha256,
    ))
}

/// `inference_identity_v1` for a caller that has just hashed this same,
/// unmutated `state` (`state_sha256`). The state hash is that function's only
/// fallible step; every other field is a pure accessor.
fn inference_identity_with_state_sha256_v1(
    source: &ExpandedModelSourceV1,
    policy: &FrozenPlayPolicyV1,
    state: &NativePolicyValueTrainStateV1,
    state_sha256: String,
) -> ExpandedInferenceIdentityV1 {
    // Single accessor, not a hand-picked constant: a fresh-V4 policy must
    // stamp the V4 schema/registry/source/descriptor identity here, never
    // the V3 one, and this is the one place that decides which.
    let feature_identity = policy.feature_identity_v1();
    ExpandedInferenceIdentityV1 {
        schema: inference_schema_v1(policy.identity_v1()).into(),
        source_import: policy.identity_v1().clone(),
        checkpoint_sha256: source.checkpoint.as_ref().map(|pin| pin.sha256.clone()),
        model: policy.actual_model_identity_v1(),
        state_sha256,
        adam_step: state.adam_step_v1(),
        feature_schema_version: feature_identity.feature_schema_version.into(),
        feature_registry_version: feature_identity.feature_registry_version.into(),
        features_source_sha256: feature_identity.features_source_sha256.into(),
        feature_descriptor_sha256: feature_identity.feature_descriptor_sha256.into(),
    }
}

/// Narrow objective-transition seam. An existing game-terminal checkpoint
/// is mandatory; registry/BO3 sources and fresh Adam resets are not admitted.
pub(crate) fn load_ordinary_bo3_parent_v1(
    source: &ExpandedModelSourceV1,
) -> Result<
    (
        FrozenPlayPolicyV1,
        NativePolicyValueTrainStateV1,
        ExpandedInferenceIdentityV1,
        u32,
        u32,
    ),
    String,
> {
    let pin = source
        .checkpoint
        .as_ref()
        .ok_or("BO3 transition requires an existing ordinary checkpoint")?;
    validate_ordinary_source_descriptor_v1(source)?;
    let bytes = read_pinned_bytes(&source.play_import)?;
    let mut policy = load_ordinary_policy_v1(source, &bytes)?;
    let mut model =
        NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
            .map_err(err)?;
    model
        .replace_parameter_snapshot_v1(&policy.training_parameters_v3())
        .map_err(err)?;
    let record = read_checkpoint_record_v1(pin)?;
    let saved = parse_ordinary_checkpoint_borrowed_v1(&record, policy.identity_v1())?;
    ensure(
        saved.training_math.is_platform_libm() && saved.arithmetic.is_none(),
        "BO3 transition does not support portable training math",
    )?;
    for bits in [saved.learning_rate_bits, saved.value_coefficient_bits] {
        let value = f32::from_bits(bits);
        ensure(
            value.is_finite() && value > 0.0,
            "ordinary checkpoint scalar is not positive finite",
        )?;
    }
    let state = restore_checkpoint_state_v1(&saved, &mut policy, model)?;
    let identity = inference_identity_v1(source, &policy, &state)?;
    Ok((
        policy,
        state,
        identity,
        saved.learning_rate_bits,
        saved.value_coefficient_bits,
    ))
}

/// Physical-seat behavior provenance, independent of deck registration.
/// `source_import` remains ancestry; `identity.model` binds installed weights.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpandedSeatBehaviorV1 {
    pub source: ExpandedModelSourceV1,
    pub identity: ExpandedInferenceIdentityV1,
}

struct LoadedOpponentV1 {
    policy: FrozenPlayPolicyV1,
    behavior: ExpandedSeatBehaviorV1,
}

/// Private inference policies, keyed by the entire content-pinned descriptor.
/// Keep a small population working set without retaining optimizer snapshots.
/// Least-recently-used entries are evicted before any replacement is loaded.
const OPPONENT_CACHE_CAPACITY_V1: usize = 8;

#[derive(Default)]
struct OpponentCacheV1 {
    entries: Vec<LoadedOpponentV1>,
    verified_sources: Vec<ExpandedModelSourceV1>,
    /// The command's training math, which every loaded opponent plays
    /// under ([`bind_opponent_math_v1`]).
    training_math: TrainingMathV1,
}

impl OpponentCacheV1 {
    fn for_collection(verified_sources: Vec<ExpandedModelSourceV1>) -> Self {
        Self {
            entries: Vec::new(),
            verified_sources,
            training_math: TrainingMathV1::PlatformLibm,
        }
    }

    fn with_training_math_v1(mut self, math: TrainingMathV1) -> Self {
        self.training_math = math;
        self
    }

    fn contains(&self, source: &ExpandedModelSourceV1) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.behavior.source == *source)
    }

    fn insert(&mut self, entry: LoadedOpponentV1) {
        if let Some(index) = self
            .entries
            .iter()
            .position(|old| old.behavior.source == entry.behavior.source)
        {
            self.entries.remove(index);
        }
        if self.entries.len() == OPPONENT_CACHE_CAPACITY_V1 {
            self.entries.remove(0);
        }
        self.entries.push(entry);
    }

    fn load(&mut self, source: &ExpandedModelSourceV1) -> Result<&mut LoadedOpponentV1, String> {
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.behavior.source == *source)
        {
            // Moving an entry preserves its private scratch. Each episode
            // independently resets physical-seat sampling before any action.
            let entry = self.entries.remove(index);
            self.entries.push(entry);
        } else {
            if self.entries.len() == OPPONENT_CACHE_CAPACITY_V1 {
                self.entries.remove(0);
            }
            let mut opponent = if self.verified_sources.contains(source) {
                ordered_update_preparation::load_opponent_cached_v1(source, false)?.0
            } else {
                // Unrecognized import schemas retain their original complete
                // loader validation rather than trusting a process cache hit.
                let (policy, identity) = load_expanded_inference_any_math_v1(source)?;
                LoadedOpponentV1 {
                    policy,
                    behavior: ExpandedSeatBehaviorV1 {
                        source: source.clone(),
                        identity,
                    },
                }
            };
            bind_opponent_math_v1(source, &mut opponent.policy, self.training_math)?;
            self.insert(opponent);
        }
        self.entries
            .last_mut()
            .ok_or_else(|| "opponent cache is empty".into())
    }
}

/// Revalidate every external byte pin once at a collection boundary before
/// reusing a process-cached model. Schema-specific semantic validation remains
/// the cache miss loader's responsibility; changed bytes cannot hit that cache.
///
/// The import and checkpoint are read as shared bytes: with resident reads on
/// (`verified_bytes_cache_v1`) each read checks the file's metadata and
/// borrows the held verified bytes, without copying a 20 MB checkpoint.
fn verify_collection_opponent_sources_v1(
    episodes: &[ExpandedEpisodeV1],
) -> Result<Vec<ExpandedModelSourceV1>, String> {
    let mut verified = Vec::new();
    let mut checked = Vec::new();
    for source in episodes
        .iter()
        .filter_map(|episode| episode.opponent.as_ref())
    {
        if checked.contains(source) {
            continue;
        }
        checked.push(source.clone());
        // An S or wide source keeps its own full load (`s_learner_v1`,
        // `w_learner_v1`) every time.
        if source.s_learner.is_some() || source.w_learner.is_some() {
            continue;
        }
        let bytes = read_pinned_shared_v1(&source.play_import)?;
        let checkpoint_bytes = source
            .checkpoint
            .as_ref()
            .map(read_pinned_shared_v1)
            .transpose()?;
        let checkpoint_bytes = checkpoint_bytes.as_deref().map(Vec::as_slice);
        let probe: Value = serde_json::from_slice(&bytes).map_err(err)?;
        let schema = probe.get("schema").and_then(Value::as_str);
        // A converted source whose base trains verifies the conversion's
        // pins and the base's own, then is served like its base.
        let verified_pins = if schema == Some(no_state_digest_v1::IMPORT_SCHEMA_V1) {
            no_state_digest_v1::verify_source_pins_v1(source, &bytes, checkpoint_bytes)?
        } else {
            let mut pins_ok = verify_import_pins_v1(&bytes)?;
            // A checkpoint that names a further file (a phase-1
            // archive-distillation parent), or that the probe cannot read,
            // keeps its full load, which reads it and reports its own error.
            // The process cache holds only sources whose checkpoint the same
            // probe found clean, and this pin was just verified, so a held
            // source needs no probe.
            if let (true, Some(checkpoint)) = (pins_ok, checkpoint_bytes) {
                pins_ok = ordered_update_preparation::holds_source_v1(source)
                    || no_state_digest_v1::names_another_file_v1(checkpoint) == Ok(false);
            }
            pins_ok
        };
        if !verified_pins {
            continue;
        }
        verified.push(source.clone());
    }
    Ok(verified)
}

/// Files read in full, each with its bytes verified against its pin.
pub(super) type VerifiedFilesV1 = Vec<(PathBuf, Vec<u8>)>;

/// Every file a full opponent load of `source` reads, read again and
/// verified against its pin, for the process opponent cache: the import, its
/// own inputs and the checkpoint, or for a converted source over a trainable
/// base the conversion record, the base's files, the base checkpoint and the
/// artifact or continuation checkpoint. `None` for any other kind of source,
/// and for one whose base or source checkpoint names a further file (a
/// phase-1 archive-distillation parent): those load in full every time.
pub(super) fn opponent_cache_files_v1(
    source: &ExpandedModelSourceV1,
) -> Result<Option<VerifiedFilesV1>, String> {
    if source.s_learner.is_some() || source.w_learner.is_some() {
        return Ok(None);
    }
    let bytes = read_pinned_bytes(&source.play_import)?;
    let probe: Value = serde_json::from_slice(&bytes).map_err(err)?;
    let (pins, checkpoints) = if probe.get("schema").and_then(Value::as_str)
        == Some(no_state_digest_v1::IMPORT_SCHEMA_V1)
    {
        match no_state_digest_v1::source_pins_v1(source, &bytes)? {
            Some(pins) => pins,
            None => return Ok(None),
        }
    } else {
        let Some(mut pins) = import_pins_v1(&bytes)? else {
            return Ok(None);
        };
        let checkpoints: Vec<PinnedFileV1> = source.checkpoint.iter().cloned().collect();
        pins.extend(checkpoints.iter().cloned());
        (pins, checkpoints)
    };
    let mut files = vec![(source.play_import.path.clone(), bytes)];
    for pin in &pins {
        let read = read_pinned_bytes(pin)?;
        if checkpoints.contains(pin) && no_state_digest_v1::names_another_file_v1(&read)? {
            return Ok(None);
        }
        files.push((pin.path.clone(), read));
    }
    Ok(Some(files))
}

/// The pins of the files a full load of an import reads besides the import
/// itself: a fresh-initialization source's manifest and parameters, or an
/// ordinary import's metadata, source run, source registry and parameters
/// (the metadata, read and verified here, names two of them). `None` for any
/// other schema.
fn import_pins_v1(bytes: &[u8]) -> Result<Option<Vec<PinnedFileV1>>, String> {
    let probe: Value = serde_json::from_slice(bytes).map_err(err)?;
    let schema = probe.get("schema").and_then(Value::as_str);
    if schema == Some(fresh_initialization_source::SOURCE_SCHEMA) {
        let descriptor = fresh_initialization_source::parse_source_v1(bytes)?;
        return Ok(Some(vec![descriptor.initialization, descriptor.parameters]));
    }
    if schema.is_some() {
        return Ok(None);
    }
    let import: FrozenPlayPolicyImportV1 = serde_json::from_slice(bytes).map_err(err)?;
    let metadata_pin = PinnedFileV1 {
        path: import.export_directory.join("metadata.json"),
        sha256: import.expected_metadata_sha256,
    };
    let metadata: Value =
        serde_json::from_slice(&read_pinned_bytes(&metadata_pin)?).map_err(err)?;
    let source_run = PinnedFileV1 {
        path: import.source_run_path,
        sha256: metadata
            .pointer("/identity/loaded_run_sha256")
            .and_then(Value::as_str)
            .ok_or("source run pin missing")?
            .to_owned(),
    };
    let source_registry = PinnedFileV1 {
        path: import.source_registry_path,
        sha256: import.expected_source_registry_sha256,
    };
    let parameters = PinnedFileV1 {
        path: import.export_directory.join("parameters.f32le"),
        sha256: metadata
            .pointer("/parameter_section_sha256")
            .and_then(Value::as_str)
            .ok_or("parameter pin missing")?
            .to_owned(),
    };
    Ok(Some(vec![
        metadata_pin,
        source_run,
        source_registry,
        parameters,
    ]))
}

/// The external pins of a fresh-initialization source or an ordinary import,
/// read once; `false` for any other schema, whose loader keeps its own full
/// validation.
fn verify_import_pins_v1(bytes: &[u8]) -> Result<bool, String> {
    let Some(pins) = import_pins_v1(bytes)? else {
        return Ok(false);
    };
    for pin in &pins {
        read_pinned_bytes(pin)?;
    }
    Ok(true)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpandedDeckListV1 {
    pub label: String,
    pub mainboard: Vec<u16>,
    pub sideboard: Vec<u16>,
}

impl ExpandedDeckListV1 {
    fn validated(&self) -> Result<RegisteredDeckV1, String> {
        RegisteredDeckV1::new_executable_v1(
            &self.label,
            self.mainboard.clone(),
            self.sideboard.clone(),
        )
        .map_err(err)
    }
}

/// Opt-in opponent kinds of the public-feature collector beyond ordinary V4
/// and the D3 wrapper. Pinned kinds use the evaluator's `ModelSource` JSON
/// shape; Current is a training-only declaration (opponent kinds interface v1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExpandedOpponentKindV1 {
    /// Frozen update-start public policy with private actor and sampler state.
    /// This training-only tag is not an evaluator model source.
    Current {},
    /// A recent public-input training checkpoint.
    PublicCheckpoint {
        config: PinnedFileV1,
        checkpoint: PinnedFileV1,
    },
    /// Frozen V3 or a declared V3-transfer import, played through the
    /// evaluator's adapters and admitted only against its receipt.
    Legacy {
        source: ExpandedModelSourceV1,
        v3_forced_actions: bool,
        #[serde(default, skip_serializing_if = "is_false_v1")]
        v3_spell_target_reference_adapter: bool,
        admission: PinnedFileV1,
    },
}

fn is_false_v1(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpandedEpisodeV1 {
    pub id: String,
    pub seed: u64,
    pub starting_player: u8,
    pub learner_seat: u8,
    /// None retains common-model self-play. Some pins the other physical
    /// seat's independently loaded behavior, including an optional checkpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opponent: Option<ExpandedModelSourceV1>,
    /// Some pins the reviewed D3 search descriptor that plays the other
    /// physical seat around `opponent` (frozen g115). Only the public-feature
    /// collector admits it; `configurations` refuses it everywhere else.
    /// None keeps every prior serialized byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opponent_search: Option<PinnedFileV1>,
    /// Some declares an opt-in opponent kind (a recent public-input
    /// checkpoint or Legacy V3) in place of `opponent` and `opponent_search`.
    /// Only the public-feature collector admits it. None keeps every prior
    /// serialized byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opponent_kind: Option<ExpandedOpponentKindV1>,
    /// Configuration identity is metadata only, never opponent model input.
    pub registered: [ExpandedDeckListV1; 2],
    pub selected: [ExpandedDeckListV1; 2],
    pub postboard: bool,
    pub max_physical_decisions: u64,
    pub max_policy_steps: u64,
    /// Some fixes a game-level runtime rules profile, applied when the game
    /// is built and before any decision. None keeps every prior serialized
    /// byte and the default rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_rules: Option<EpisodeRuntimeRulesV1>,
    /// Some starts the episode from a fixed starting history instead of a
    /// fresh game (spy-reset-pilot-v1). None keeps every prior serialized
    /// byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset: Option<ExpandedResetStartV1>,
    /// Some selects an opt-in opening protocol (`"london-v1"`,
    /// docs/design/pauper_london_mulligans_v1.md): London mulligans before
    /// turn 1, owned by the session (`rl_session::pauper_london_v1`). None
    /// keeps every prior serialized byte and the keep-seven deal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opening: Option<PauperOpeningV1>,
    /// Per-physical-seat mulligan modes, present exactly when `opening` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mulligan_modes: Option<[PauperMulliganModeV1; 2]>,
    /// Some subtracts a logit offset (each number at most 1e6 and an f64
    /// holding exactly an f32 value) from the mulligan row of every London
    /// announcement, in collection, record validation and the update
    /// (`london_keep_offset_v1`): one positive number for every announcement,
    /// or seven numbers, one per number of mulligans the acting seat has
    /// already taken (0 to 6). Those rows are drawn from the unclamped softmax
    /// sampler. Only with `opening`. None keeps every prior serialized byte
    /// and every behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub london_keep_offset: Option<london_keep_offset_v1::LondonKeepOffsetV1>,
    /// Some gives each physical seat a priority-window rule
    /// (`priority_action_windows_v1`: `"harness-v2"`, `"action-windows-v1"`,
    /// `"action-windows-end-step-v1"`), set on the surface before the first
    /// decision. Refused with a reset start and with a search opponent. None
    /// keeps every prior serialized byte and today's surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority_windows: Option<[crate::priority_action_windows_v1::SeatPriorityWindowsV1; 2]>,
    /// Some adds a logit offset (finite, at least 0, at most 1e6 and an f64
    /// holding exactly an f32 value) to the Pass row of every new priority
    /// window, the windows an action-window seat is handed where HarnessV2
    /// would have passed, in collection, record validation and the update
    /// (`priority_pass_offset_v1`). Those rows are drawn from the unclamped
    /// softmax sampler and marked in their records. Only with
    /// `priority_windows` naming an action-window seat. None keeps every
    /// prior serialized byte and every behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority_pass_offset: Option<f64>,
}

/// Named game-level runtime rules profiles an episode may select.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EpisodeRuntimeRulesV1 {
    /// `engine::RuntimeRulesV1::RESOLUTION_BOUNDARY_V1` (refused for a game
    /// with a Delve card).
    #[serde(rename = "resolution-boundary-v1")]
    ResolutionBoundaryV1,
    /// `engine::RuntimeRulesV1::LOSS_TERMINAL_V1`: no decision after a
    /// player has lost (issue #433, docs/design/loss_terminal_rules_v1.md).
    #[serde(rename = "loss-terminal-v1")]
    LossTerminalV1,
    /// Both rules above, for a study already on `resolution-boundary-v1`
    /// (refused for a game with a Delve card).
    #[serde(rename = "resolution-boundary-loss-terminal-v1")]
    ResolutionBoundaryLossTerminalV1,
}

impl EpisodeRuntimeRulesV1 {
    pub fn rules(self) -> crate::engine::RuntimeRulesV1 {
        use crate::engine::RuntimeRulesV1;
        match self {
            Self::ResolutionBoundaryV1 => RuntimeRulesV1::RESOLUTION_BOUNDARY_V1,
            Self::LossTerminalV1 => RuntimeRulesV1::LOSS_TERMINAL_V1,
            Self::ResolutionBoundaryLossTerminalV1 => RuntimeRulesV1 {
                loss_ends_game: true,
                ..RuntimeRulesV1::RESOLUTION_BOUNDARY_V1
            },
        }
    }
}

/// A reset episode's starting history. The game is built from `game_seed`
/// (with the episode's decks, starting player and runtime rules) and the
/// recorded `prefix` actions are applied for both seats, one per policy step
/// from the opening, with no policy call, sampling draw or record. The cut
/// is the next decision: it must be the learner's, at the first substep of
/// physical decision `cut_physical_decision_id`, with the recorded actor-view
/// observation and menu hashes and the recorded full-state diagnostic hash
/// (private reconstruction check only: never a feature or search input).
/// Collection then starts there with fresh
/// policy streams from the episode's own `seed`; only suffix rows are
/// recorded, so prefix actions never reach any loss, advantage or
/// normalization term. The episode limits count suffix work from the cut.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpandedResetStartV1 {
    /// Provenance label of the guide and cut (metadata only).
    pub guide: String,
    pub game_seed: u64,
    pub prefix: Vec<u32>,
    pub cut_physical_decision_id: u64,
    pub cut_observation_sha256: String,
    pub cut_menu_sha256: String,
    /// `FastActorSessionV1::diagnostic_state_hash` at the cut, 16 hex digits.
    pub cut_state_hash: String,
}

impl ExpandedEpisodeV1 {
    /// The opt-in opening's own refusals (design section 3). The feature
    /// identity refusal needs the loaded policies and is checked by the
    /// collector (`require_opening_feature_identity_v1`).
    /// Each seat's priority-window rule; both `HarnessV2` when the field is
    /// absent. Refused with a reset start (its recorded prefix was played on
    /// today's surface) and with a search opponent (its simulations build
    /// their own sessions).
    pub(crate) fn priority_windows_v1(
        &self,
    ) -> Result<[crate::priority_action_windows_v1::SeatPriorityWindowsV1; 2], String> {
        let Some(windows) = self.priority_windows else {
            return Ok([crate::priority_action_windows_v1::SeatPriorityWindowsV1::HarnessV2; 2]);
        };
        ensure(
            self.reset.is_none(),
            "priority_windows is refused with a reset start",
        )?;
        ensure(
            self.opponent_search.is_none(),
            "priority_windows is refused with a search opponent",
        )?;
        Ok(windows)
    }

    /// The episode's priority pass offset as the f32 the trainer applies, or
    /// None. Refused without `priority_windows`, and when no seat is on an
    /// action-window rule (no window would ever be adjusted); the windows'
    /// own refusals (reset start, search opponent) apply too.
    pub(crate) fn priority_pass_offset_v1(&self) -> Result<Option<f32>, String> {
        let Some(offset) = self.priority_pass_offset else {
            return Ok(None);
        };
        ensure(
            self.priority_windows.is_some(),
            "priority_pass_offset requires priority_windows",
        )?;
        ensure(
            self.priority_windows_v1()?
                .iter()
                .any(|rule| !rule.is_harness_v2()),
            "priority_pass_offset requires a seat on an action-window rule",
        )?;
        priority_pass_offset_v1::pass_offset_f32_v1(offset).map(Some)
    }

    pub(crate) fn validate_opening_v1(&self) -> Result<(), String> {
        ensure(
            self.opening.is_some() == self.mulligan_modes.is_some(),
            "mulligan modes are present exactly when an opening is",
        )?;
        let Some(modes) = self.mulligan_modes else {
            return ensure(
                self.london_keep_offset.is_none(),
                "london_keep_offset requires a London opening",
            );
        };
        if let Some(offset) = self.london_keep_offset {
            offset.resolve_v1()?;
        }
        ensure(
            self.reset.is_none(),
            "an opening is refused with a reset start (recorded prefixes predate London)",
        )?;
        ensure(
            self.opponent_search.is_none(),
            "an opening is refused with a search opponent (no London search path in v1)",
        )?;
        ensure(
            !matches!(
                self.opponent_kind,
                Some(ExpandedOpponentKindV1::Legacy { .. })
            ),
            "an opening is refused with a Legacy opponent kind",
        )?;
        ensure(
            modes.get(self.learner_seat as usize) == Some(&PauperMulliganModeV1::Learned),
            "the learner seat's mulligans are learned; keep_seven is for declared frozen opponents",
        )
    }

    /// Policy steps and physical decisions the starting history already
    /// holds (zero for an ordinary episode).
    fn reset_offsets_v1(&self) -> (u64, u64) {
        self.reset.as_ref().map_or((0, 0), |r| {
            (r.prefix.len() as u64, r.cut_physical_decision_id)
        })
    }

    fn configurations(&self) -> Result<[DeckConfigurationV1; 2], String> {
        ensure(
            self.opponent_search.is_none(),
            "search opponent is admitted only by the public-feature collector",
        )?;
        ensure(
            self.opponent_kind.is_none(),
            "opt-in opponent kinds are admitted only by the public-feature collector",
        )?;
        self.configurations_checked_v1()
    }

    /// Validation for the public-feature collector only, which admits the D3
    /// search pin and the opt-in opponent kinds. Conflicting opponent fields
    /// fail closed before collection. The shared episode-session builder
    /// applies declared runtime rules; reset starts remain unsupported here.
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn configurations_for_public_collector_v1(&self) -> Result<[DeckConfigurationV1; 2], String> {
        ensure(
            self.reset.is_none(),
            "reset starts are admitted only by the expanded collector",
        )?;
        ensure(
            self.opening.is_none(),
            "an opening is admitted only by the expanded collector",
        )?;
        ensure(
            self.priority_pass_offset.is_none(),
            "priority_pass_offset is admitted only by the expanded collector",
        )?;
        self.configurations_checked_v1()
    }

    fn configurations_checked_v1(&self) -> Result<[DeckConfigurationV1; 2], String> {
        self.validate_opening_v1()?;
        self.priority_pass_offset_v1()?;
        ensure(
            self.opponent_search.is_none() || self.opponent.is_some(),
            "search opponent requires an explicit opponent model",
        )?;
        ensure(
            self.opponent_kind.is_none()
                || (self.opponent.is_none() && self.opponent_search.is_none()),
            "an opponent kind excludes opponent and opponent_search",
        )?;
        ensure(
            !self.id.is_empty() && self.id.len() <= 128,
            "invalid episode id",
        )?;
        ensure(
            self.starting_player < 2 && self.learner_seat < 2,
            "invalid player seat",
        )?;
        ensure(
            (1..=100_000).contains(&self.max_physical_decisions)
                && (1..=1_000_000).contains(&self.max_policy_steps),
            "invalid episode limits",
        )?;
        let mut configs = Vec::new();
        for seat in 0..2 {
            let registered = self.registered[seat].validated()?;
            let selected = self.selected[seat].validated()?;
            let initial = registered.registered_configuration();
            let configuration = selected.registered_configuration();
            ensure(
                initial.combined_card_counts_v1() == configuration.combined_card_counts_v1(),
                "postboard configuration changes the registered 75",
            )?;
            ensure(
                self.postboard || initial == configuration,
                "preboard game differs from registration",
            )?;
            configs.push(configuration.clone());
        }
        Ok([configs.remove(0), configs.remove(0)])
    }
}

/// Raw binary32 bits keep JSON round trips exact, including signed zero.
/// All fields are actor-visible tensors. No private bindings or GameState.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TensorBitsV1 {
    state: Vec<u32>,
    object_features: Vec<u32>,
    object_card_ids: Vec<i64>,
    object_groups: Vec<i64>,
    object_node_ids: Vec<i64>,
    edge_features: Vec<u32>,
    edge_source_indices: Vec<i64>,
    edge_target_indices: Vec<i64>,
    action_features: Vec<u32>,
    action_ref_features: Vec<u32>,
    action_ref_card_ids: Vec<i64>,
    action_ref_action_indices: Vec<i64>,
    action_ref_node_indices: Vec<i64>,
    /// FlatV8's pairing relation (`native_flat_tensorizer_v8.rs`), flattened
    /// `(blocker, attacker)` node pairs. Absent when empty, so every other
    /// row keeps its archived bytes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pairing_node_indices: Vec<i64>,
}

fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|x| x.to_bits()).collect()
}
fn floats(values: &[u32]) -> Vec<f32> {
    values.iter().map(|x| f32::from_bits(*x)).collect()
}
impl TensorBitsV1 {
    /// No tensor at all: an unscored V3 forced singleton records none.
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn empty() -> Self {
        Self {
            state: Vec::new(),
            object_features: Vec::new(),
            object_card_ids: Vec::new(),
            object_groups: Vec::new(),
            object_node_ids: Vec::new(),
            edge_features: Vec::new(),
            edge_source_indices: Vec::new(),
            edge_target_indices: Vec::new(),
            action_features: Vec::new(),
            action_ref_features: Vec::new(),
            action_ref_card_ids: Vec::new(),
            action_ref_action_indices: Vec::new(),
            action_ref_node_indices: Vec::new(),
            pairing_node_indices: Vec::new(),
        }
    }

    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn is_empty(&self) -> bool {
        self.state.is_empty()
            && self.object_features.is_empty()
            && self.object_card_ids.is_empty()
            && self.object_groups.is_empty()
            && self.object_node_ids.is_empty()
            && self.edge_features.is_empty()
            && self.edge_source_indices.is_empty()
            && self.edge_target_indices.is_empty()
            && self.action_features.is_empty()
            && self.action_ref_features.is_empty()
            && self.action_ref_card_ids.is_empty()
            && self.action_ref_action_indices.is_empty()
            && self.action_ref_node_indices.is_empty()
            && self.pairing_node_indices.is_empty()
    }

    /// Generic over the shared inner tensor, not `NativeFlatDecisionTensorV3`
    /// specifically: `NativeFlatDecisionTensorV3` and `NativeFlatDecisionTensorV4`
    /// are both byte-identical `{ common: NativeFlatDecisionTensorV2 }`
    /// wrappers, so a caller passes `&tensor.common` regardless of which
    /// generation produced `tensor`, and this type never needs a V4 sibling.
    fn from_tensor(t: &NativeFlatDecisionTensorV2) -> Self {
        Self {
            state: bits(&t.state),
            object_features: bits(&t.object_features),
            object_card_ids: t.object_card_ids.clone(),
            object_groups: t.object_groups.clone(),
            object_node_ids: t.object_node_ids.clone(),
            edge_features: bits(&t.edge_features),
            edge_source_indices: t.edge_source_indices.clone(),
            edge_target_indices: t.edge_target_indices.clone(),
            action_features: bits(&t.action_features),
            action_ref_features: bits(&t.action_ref_features),
            action_ref_card_ids: t.action_ref_card_ids.clone(),
            action_ref_action_indices: t.action_ref_action_indices.clone(),
            action_ref_node_indices: t.action_ref_node_indices.clone(),
            pairing_node_indices: Vec::new(),
        }
    }

    /// [`Self::from_tensor`] of a FlatV8 decision with its pairing relation.
    fn from_tensor_v8(t: &NativeFlatDecisionTensorV2, pairing: &[i64]) -> Self {
        Self {
            pairing_node_indices: pairing.to_vec(),
            ..Self::from_tensor(t)
        }
    }

    fn tensor(&self) -> NativeFlatDecisionTensorV2 {
        NativeFlatDecisionTensorV2 {
            state: floats(&self.state),
            object_features: floats(&self.object_features),
            object_card_ids: self.object_card_ids.clone(),
            object_groups: self.object_groups.clone(),
            object_node_ids: self.object_node_ids.clone(),
            edge_features: floats(&self.edge_features),
            edge_source_indices: self.edge_source_indices.clone(),
            edge_target_indices: self.edge_target_indices.clone(),
            action_features: floats(&self.action_features),
            action_ref_features: floats(&self.action_ref_features),
            action_ref_card_ids: self.action_ref_card_ids.clone(),
            action_ref_action_indices: self.action_ref_action_indices.clone(),
            action_ref_node_indices: self.action_ref_node_indices.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionRecordV1 {
    step: u64,
    physical_decision_id: u64,
    substep_index: u32,
    substep_count: u32,
    actor: u8,
    selected: u32,
    logits: Vec<u32>,
    value: u32,
    tensor: TensorBitsV1,
    /// Absent for the frozen narrow behavior, preserving archived JSON bytes.
    /// Wide menus require an explicit runtime receipt, not an ancestry edit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sampler_identity: Option<String>,
    /// The Pass row index of a new priority window adjusted by the episode's
    /// `priority_pass_offset` (`priority_pass_offset_v1`); absent on every
    /// other decision, preserving every prior byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pass_offset_action: Option<u32>,
}

fn decision_sampler_identity_v1(width: usize) -> Option<&'static str> {
    (width > FAST_CATEGORICAL_MAX_ACTIONS).then_some(WIDE_CATEGORICAL_SAMPLER_VERSION_V1)
}

/// Learner behavior sampler for collection (g115 line (b)). The legacy
/// default is omitted from every command, config and receipt, so existing
/// bytes and identities are unchanged. Opponents keep their production
/// samplers whatever this says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CollectionSamplerV1 {
    #[default]
    #[serde(rename = "legacy")]
    Legacy,
    #[serde(rename = "unclamped-softmax-f64-icdf-u53-v1")]
    UnclampedSoftmaxF64IcdfU53V1,
}

impl CollectionSamplerV1 {
    pub(crate) fn is_legacy(&self) -> bool {
        *self == Self::Legacy
    }

    pub(crate) fn identity_v1(&self) -> Option<&'static str> {
        match self {
            Self::Legacy => None,
            Self::UnclampedSoftmaxF64IcdfU53V1 => Some(UNCLAMPED_SOFTMAX_SAMPLER_VERSION_V1),
        }
    }

    /// Applies the mode to the learner policy only.
    pub(crate) fn apply_to_learner_v1(&self, policy: &mut FrozenPlayPolicyV1) {
        if *self == Self::UnclampedSoftmaxF64IcdfU53V1 {
            policy.enable_unclamped_collection_sampler_v1();
        }
    }

    /// Writes the mode into a receipt exactly when it is not legacy.
    pub(crate) fn record_v1(&self, document: &mut Value) {
        if let Some(identity) = self.identity_v1() {
            document["collection_sampler"] = json!(identity);
        }
    }
}

/// Optimizer mask for a line (b) update; one value today.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OptimizerMaskV1 {
    /// `line-b-head-only-mask-v1`: only the seven scorer and value-head
    /// tensors change; the 26 frozen tensors and their Adam moments are
    /// restored bit for bit after every step.
    #[serde(rename = "line-b-head-only-mask-v1")]
    LineBHeadOnlyV1,
}

/// G115 line (b) update options. Absent for every existing update,
/// command and run config, which keep their bytes and arithmetic.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineBUpdateOptionsV1 {
    pub optimizer_mask: OptimizerMaskV1,
    /// The treatment slot's teacher; `None` for the matched control.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teacher: Option<LineBTeacherOptionsV1>,
}

/// Frozen-tensor digest of `source` under the line (b) mask: every masked
/// update of a run must repeat its initial source's value.
pub(crate) fn line_b_frozen_sha256_v1(source: &ExpandedModelSourceV1) -> Result<String, String> {
    let (_, state) = initialize(source)?;
    let snapshot = state.snapshot_v1().map_err(err)?;
    let mask = HeadOnlyMaskV1::for_snapshot_v1(&snapshot).map_err(err)?;
    Ok(hex(&mask.frozen_sha256_v1(&snapshot)))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpandedTrajectoryV1 {
    schema: String,
    feature_contract_digest: String,
    feature_encoding_digest: String,
    card_db_hash: String,
    source_import: PlayPolicyOriginV1,
    behavior_state_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seat_behaviors: Option<[ExpandedSeatBehaviorV1; 2]>,
    episode: ExpandedEpisodeV1,
    configuration_sha256: [String; 2],
    decisions: Vec<DecisionRecordV1>,
    terminal: RlSessionTerminalV1,
    /// The learner policy's collection sampler (`CollectionSamplerV1`);
    /// absent for the legacy samplers, preserving archived bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    learner_sampler: Option<String>,
    /// The math every forward of the episode used (`training_math_v1`);
    /// absent for the platform's libm, preserving archived bytes.
    #[serde(default, skip_serializing_if = "TrainingMathV1::is_platform_libm")]
    training_math: TrainingMathV1,
    /// The no-state-digest input contract its learner ran under
    /// (`no_state_digest_v1`); absent for the original inputs, preserving
    /// archived bytes. `feature_contract_digest` is then the converted one.
    /// An explicit `null` is not absence and is refused, as the strict reader
    /// refused this unknown member before.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "no_state_digest_v1::deserialize_present_input_contract_v1"
    )]
    input_contract: Option<no_state_digest_v1::InputContractRecordV1>,
    /// The London opening record (`PauperOpeningRecordV1`) of an episode
    /// with `opening`; absent otherwise, preserving archived bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    opening_record: Option<PauperOpeningRecordV1>,
    /// W5 (`w5-xact-v1`): the learner rows whose played action the search
    /// drew from q, each with the learner's own draw (the sampler stream
    /// still advanced). Absent otherwise, preserving archived bytes. The
    /// update authenticates every entry against the collection's record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search_played: Option<Vec<SearchPlayedRowV1>>,
}

/// One learner row the search played (`w5-xact-v1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchPlayedRowV1 {
    step: u64,
    /// The learner sampler's own draw at the row.
    policy_selected: u32,
}

/// One checkpoint tensor's name, shape and values' `f32` bit patterns, owned:
/// what a checkpoint decodes to. A published checkpoint borrows its tensors
/// from the snapshot instead (`checkpoint_container_v1::ParameterBitsRefV1`),
/// with the same serialization.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ParameterBitsV1 {
    name: String,
    shape: Vec<usize>,
    values: Vec<u32>,
}

/// Views a `u32` bit slice as the `f32`s whose bits it holds, in place:
/// element for element what `floats` copies out.
pub(crate) fn slice_u32_as_f32_v1(values: &[u32]) -> &[f32] {
    const _: () = assert!(
        std::mem::size_of::<u32>() == std::mem::size_of::<f32>()
            && std::mem::align_of::<u32>() == std::mem::align_of::<f32>()
    );
    // SAFETY: `u32` and `f32` have the same size and alignment (asserted
    // above) and every bit pattern is a valid `f32`, so the values' memory
    // reads as as many `f32`s, each `f32::from_bits` of its `u32`. The borrow
    // is shared and ends with `values`'s.
    unsafe { std::slice::from_raw_parts(values.as_ptr().cast::<f32>(), values.len()) }
}

/// A decoded checkpoint tensor whose `u32` bit patterns and `f32` values can
/// be read in place, whether owned ([`ParameterBitsV1`]) or borrowed from a
/// container section ([`BorrowedParameterBitsV1`]).
pub(crate) trait CheckpointTensorV1: checkpoint_container_v1::TensorBitsV1 {
    fn values_u32_v1(&self) -> &[u32];
    fn values_f32_v1(&self) -> &[f32];
}

impl ParameterBitsV1 {
    fn from_native(p: &NativeNamedParameterV1) -> Self {
        Self {
            name: p.name.into(),
            shape: p.shape.clone(),
            values: bits(&p.values),
        }
    }

    /// The values as the `f32`s whose bits they hold, read in place: element
    /// for element what `floats` copies out.
    fn values_f32_v1(&self) -> &[f32] {
        slice_u32_as_f32_v1(&self.values)
    }
}

impl CheckpointTensorV1 for ParameterBitsV1 {
    fn values_u32_v1(&self) -> &[u32] {
        &self.values
    }

    fn values_f32_v1(&self) -> &[f32] {
        ParameterBitsV1::values_f32_v1(self)
    }
}

impl CheckpointTensorV1 for BorrowedParameterBitsV1<'_> {
    fn values_u32_v1(&self) -> &[u32] {
        &self.values
    }

    fn values_f32_v1(&self) -> &[f32] {
        slice_u32_as_f32_v1(&self.values)
    }
}

/// The checkpoint's three sections as a train state's tensors, borrowed:
/// each section must hold `model`'s tensors, in order, under their names and
/// shapes, refused as [`restore_parameters`] refuses them and in its order,
/// and each tensor reads its values from the checkpoint in place under the
/// model's name. Nothing else is checked here.
fn checkpoint_tensors_v1<'a, T: CheckpointTensorV1>(
    saved: &'a ExpandedCheckpointV1<T>,
    model: &NativePolicyValueNetV1,
) -> Result<TrainTensorsV1<'a>, String> {
    let mut template = Vec::new();
    model.visit_parameters_v1(|name, shape, values| {
        template.push((name, shape.to_vec(), values.len()));
    });
    let section = |tensors: &'a [T]| {
        ensure(
            tensors.len() == template.len(),
            "checkpoint parameter count differs",
        )?;
        tensors
            .iter()
            .zip(&template)
            .map(|(s, &(name, ref shape, length))| {
                ensure(
                    s.name_v1() == name
                        && s.shape_v1() == shape.as_slice()
                        && s.values_u32_v1().len() == length,
                    "checkpoint parameter layout differs",
                )?;
                Ok(NativeNamedTensorRefV1 {
                    name,
                    shape: shape.clone(),
                    values: s.values_f32_v1(),
                })
            })
            .collect::<Result<Vec<_>, String>>()
    };
    Ok(TrainTensorsV1 {
        adam_step: saved.adam_step,
        scorer_bias_anchor_bits: saved.scorer_bias_anchor_bits,
        parameters: section(&saved.parameters)?,
        first_moments: section(&saved.first_moments)?,
        second_moments: section(&saved.second_moments)?,
    })
}

fn restore_parameters<T: CheckpointTensorV1>(
    saved: &[T],
    template: &[NativeNamedParameterV1],
) -> Result<Vec<NativeNamedParameterV1>, String> {
    ensure(
        saved.len() == template.len(),
        "checkpoint parameter count differs",
    )?;
    saved
        .iter()
        .zip(template)
        .map(|(s, t)| {
            ensure(
                s.name_v1() == t.name
                    && s.shape_v1() == t.shape.as_slice()
                    && s.values_u32_v1().len() == t.values.len(),
                "checkpoint parameter layout differs",
            )?;
            Ok(NativeNamedParameterV1 {
                name: t.name,
                shape: t.shape.clone(),
                values: floats(s.values_u32_v1()),
            })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ArithmeticVersionV2 {
    #[serde(rename = "arithmetic_v2")]
    FixedTree,
}

fn present_arithmetic_v2<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<ArithmeticVersionV2>, D::Error> {
    ArithmeticVersionV2::deserialize(d).map(Some)
}

impl UpdateBackwardExecutionV1 {
    pub(crate) fn arithmetic_v2(self) -> Option<ArithmeticVersionV2> {
        self.is_fixed_tree_v1()
            .then_some(ArithmeticVersionV2::FixedTree)
    }

    pub(crate) fn validate_source_arithmetic(
        self,
        source: &ExpandedModelSourceV1,
    ) -> Result<(), String> {
        if let Some(pin) = &source.checkpoint {
            #[derive(Deserialize)]
            struct Identity {
                #[serde(default)]
                training_math: TrainingMathV1,
                #[serde(default, deserialize_with = "present_arithmetic_v2")]
                arithmetic: Option<ArithmeticVersionV2>,
            }
            let saved: Identity = read_checkpoint_metadata_v1(pin)?;
            ensure(
                saved.arithmetic == self.arithmetic_v2()
                    && (saved.arithmetic.is_none()
                        || saved.training_math == TrainingMathV1::PortableV1),
                "checkpoint learner arithmetic differs from the command's",
            )?;
        }
        Ok(())
    }
}

/// A checkpoint record. `T` is how it holds its tensors
/// (`checkpoint_container_v1::TensorBitsV1`): owned bits for every checkpoint
/// read back, and borrowed snapshot tensors for the one an update publishes.
/// Both serialize, and encode, to the same bytes.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExpandedCheckpointV1<T = ParameterBitsV1> {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_arithmetic_v2"
    )]
    arithmetic: Option<ArithmeticVersionV2>,
    schema: String,
    feature_contract_digest: String,
    feature_encoding_digest: String,
    card_db_hash: String,
    source_import: PlayPolicyOriginV1,
    state_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    e_supported: Option<Value>,
    /// SQ1's continuation identity and packet pin; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    soft_q: Option<Value>,
    /// TP1 Stage B's continuation identity and packet pin; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search_targets: Option<Value>,
    /// EX1's continuation identity and collection pin; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ex1: Option<Value>,
    adam_step: u64,
    scorer_bias_anchor_bits: u32,
    parameters: Vec<T>,
    first_moments: Vec<T>,
    second_moments: Vec<T>,
    trajectories: Vec<PinnedFileV1>,
    loss_identity: String,
    /// `Some` exactly when `loss_identity == "gae_advantage_value/v1"`,
    /// `None` otherwise: checked at load the same way `loss_identity ==
    /// "terminal_reinforce_value/v3"` is asserted today (design section 3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gamma_bits: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gae_lambda_bits: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    entropy_coefficient_bits: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exploration: Option<ExpandedLossSelectionV1>,
    learning_rate_bits: u32,
    value_coefficient_bits: u32,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "registry_transfer_source::deserialize_present_continuation"
    )]
    registry_transfer: Option<registry_transfer_source::ExpandedRegistryContinuationV1>,
    /// `Some` exactly when `loss_identity` is
    /// [`archive_distillation_v1::PHASE1_LOSS_IDENTITY_V1`]: the phase-1
    /// provenance, whose named parent checkpoint the loader reads and checks
    /// bit for bit before these parameters resume under any loss.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    archive_distillation: Option<archive_distillation_v1::ArchiveDistillationProvenanceV1>,
    /// The math these parameters and moments were trained with
    /// (`training_math_v1`); absent for the platform's libm, so every
    /// existing checkpoint keeps its bytes. Loaders restore it, and a
    /// training command refuses a checkpoint recorded under other math.
    #[serde(default, skip_serializing_if = "TrainingMathV1::is_platform_libm")]
    training_math: TrainingMathV1,
    /// The no-state-digest input contract these parameters trained under
    /// (`no_state_digest_v1`); absent for the original inputs, so every
    /// existing checkpoint keeps its bytes. Only the same conversion's
    /// converted source resumes it.
    /// An explicit `null` is not absence and is refused, as the strict reader
    /// refused this unknown member before.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "no_state_digest_v1::deserialize_present_input_contract_v1"
    )]
    input_contract: Option<no_state_digest_v1::InputContractRecordV1>,
}

/// Whole-pair V3-or-V4 admission: a stored trajectory/checkpoint's
/// `(feature_contract_digest, feature_encoding_digest)` pair must match
/// exactly one compiled generation's pair, never a mixed pair (a V3
/// contract digest with a V4 encoding digest, or vice versa) accepted by
/// independently checking each field against "V3 or V4".
fn identity_valid(contract: &str, encoding: &str, cards: &str) -> Result<(), String> {
    ensure(
        (contract == FEATURE_CONTRACT_DIGEST_V3 && encoding == FEATURE_ENCODING_DIGEST_V3)
            || (contract == FEATURE_CONTRACT_DIGEST_V4 && encoding == FEATURE_ENCODING_DIGEST_V4),
        "successor feature identity differs",
    )?;
    ensure(
        cards == format!("{KERNEL_CARDDB_HASH:016x}"),
        "successor card database differs",
    )
}

/// A checkpoint's `e_supported` member alone, so the continuation check above
/// does not build the whole parameter document a second time (the typed
/// checkpoint read that follows parses it in full). An explicit `null` stays
/// `Some(Value::Null)`, as `Value::get` returned it.
#[derive(Deserialize)]
struct CheckpointESupportedProbeV1 {
    #[serde(default, deserialize_with = "present_arithmetic_v2")]
    arithmetic: Option<ArithmeticVersionV2>,
    #[serde(default, deserialize_with = "present_value_v1")]
    e_supported: Option<Value>,
    #[serde(default, deserialize_with = "present_value_v1")]
    soft_q: Option<Value>,
    #[serde(default, deserialize_with = "present_value_v1")]
    search_targets: Option<Value>,
    #[serde(default, deserialize_with = "present_value_v1")]
    ex1: Option<Value>,
}

fn present_value_v1<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

/// Refuses a checkpoint trained under the portable math, as
/// [`load_expanded_inference_v1`] does.
fn initialize(
    source: &ExpandedModelSourceV1,
) -> Result<(FrozenPlayPolicyV1, NativePolicyValueTrainStateV1), String> {
    let (policy, state) = initialize_any_math_v1(source)?;
    refuse_portable_math_v1(&policy)?;
    Ok((policy, state))
}

/// [`initialize`] under the checkpoint's own math.
fn initialize_any_math_v1(
    source: &ExpandedModelSourceV1,
) -> Result<(FrozenPlayPolicyV1, NativePolicyValueTrainStateV1), String> {
    let (policy, state, _) = initialize_with_transfer_context(source)?;
    Ok((policy, state))
}

fn initialize_with_transfer_context(
    source: &ExpandedModelSourceV1,
) -> Result<
    (
        FrozenPlayPolicyV1,
        NativePolicyValueTrainStateV1,
        Option<TransferContextV1>,
    ),
    String,
> {
    let bytes = read_pinned_bytes(&source.play_import)?;
    initialize_from_source_bytes_v1(source, &bytes, None)
}

fn initialize_from_source_bytes_v1(
    source: &ExpandedModelSourceV1,
    bytes: &[u8],
    inputs: Option<&CheckpointInputExpectationV1<'_>>,
) -> Result<
    (
        FrozenPlayPolicyV1,
        NativePolicyValueTrainStateV1,
        Option<TransferContextV1>,
    ),
    String,
> {
    ensure(
        source.s_learner.is_none(),
        s_learner_v1::S_LEARNER_NET8_REFUSAL_V1,
    )?;
    ensure(
        source.w_learner.is_none(),
        w_learner_v1::W_LEARNER_NET8_REFUSAL_V1,
    )?;
    if flat_v8_requested_v1(source)? {
        // A FlatV8 source (the V8 inclusion contract). Its checkpoint is a V8
        // one: the first is made by the function-preserving V8 conversion
        // (`v8_inclusion_conversion_v1`), with its seeded pairing draws, and
        // every FlatV8 update saves one. The play import loads under its V4
        // identity and takes the V8 identity (`into_flat_v8_v1`), then the
        // V8 checkpoint restores every parameter and Adam moment.
        let pin = source
            .checkpoint
            .as_ref()
            .ok_or("a FlatV8 source requires its V8 checkpoint")?;
        // A cached load of these exact descriptor and checkpoint bytes, after
        // this branch's reads (`loaded_source_cache_v1`).
        if let Some((policy, state)) =
            loaded_source_cache_v1::lookup_flat_checkpoint_v1(source, bytes, inputs)?
        {
            return Ok((policy, state, None));
        }
        ensure(
            checkpoint_feature_contract_v1(pin)?
                == crate::native_flat_tensorizer_v8::FEATURE_CONTRACT_DIGEST_V8,
            "a FlatV8 source requires a checkpoint with the FlatV8 identity",
        )?;
        let import_only = ExpandedModelSourceV1 {
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V4.into(),
                expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V4.into(),
            },
            checkpoint: None,
            ..source.clone()
        };
        let (policy, _, context) = initialize_from_source_bytes_v1(&import_only, bytes, None)?;
        ensure(
            context.is_none(),
            "a FlatV8 checkpoint resumes only an ordinary source",
        )?;
        let mut policy = policy.into_flat_v8_v1()?;
        let model = policy.training_model_v3();
        let record = read_checkpoint_record_v1(pin)?;
        let saved = parse_ordinary_checkpoint_borrowed_v1(&record, policy.identity_v1())?;
        if let Some(inputs) = inputs {
            inputs.validate_v1(
                &saved.trajectories,
                saved.learning_rate_bits,
                saved.value_coefficient_bits,
            )?;
        }
        let state = restore_checkpoint_state_v1(&saved, &mut policy, model)?;
        loaded_source_cache_v1::remember_flat_checkpoint_v1(source, bytes, &policy, &state, &saved);
        return Ok((policy, state, None));
    }
    if flat_v7_transfer_requested_v1(source)? {
        // A FlatV7 source (Pauper London mulligans v1). The play import loads
        // under its V4 identity and takes the FlatV7 identity
        // (`into_flat_v7_transfer_v1`). A V4 checkpoint is the explicit
        // V4-to-V7 transfer: it restores under V4 first, with its parameters
        // and Adam state unchanged. A FlatV7 checkpoint, which every FlatV7
        // update saves, restores under the FlatV7 identity, so a FlatV7
        // lineage resumes without another transfer.
        let v4 = ExpandedModelSourceV1 {
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V4.into(),
                expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V4.into(),
            },
            ..source.clone()
        };
        // Only a load through the FlatV7 checkpoint below is cached, so a hit
        // makes that path's reads (`loaded_source_cache_v1`).
        if let Some((policy, state)) =
            loaded_source_cache_v1::lookup_flat_checkpoint_v1(source, bytes, inputs)?
        {
            return Ok((policy, state, None));
        }
        let v7_checkpoint = match &source.checkpoint {
            Some(pin)
                if checkpoint_feature_contract_v1(pin)?
                    == crate::native_flat_tensorizer_v7::FEATURE_CONTRACT_DIGEST_V7 =>
            {
                Some(pin)
            }
            _ => None,
        };
        let Some(pin) = v7_checkpoint else {
            ensure(
                inputs.is_none(),
                "a FlatV7 update's checkpoint has the FlatV7 identity",
            )?;
            let (policy, state, context) = initialize_from_source_bytes_v1(&v4, bytes, None)?;
            return Ok((policy.into_flat_v7_transfer_v1()?, state, context));
        };
        let import_only = ExpandedModelSourceV1 {
            checkpoint: None,
            ..v4
        };
        let (policy, _, context) = initialize_from_source_bytes_v1(&import_only, bytes, None)?;
        ensure(
            context.is_none(),
            "a FlatV7 checkpoint resumes only an ordinary source",
        )?;
        let mut policy = policy.into_flat_v7_transfer_v1()?;
        let model = policy.training_model_v3();
        let record = read_checkpoint_record_v1(pin)?;
        let saved = parse_ordinary_checkpoint_borrowed_v1(&record, policy.identity_v1())?;
        if let Some(inputs) = inputs {
            inputs.validate_v1(
                &saved.trajectories,
                saved.learning_rate_bits,
                saved.value_coefficient_bits,
            )?;
        }
        let state = restore_checkpoint_state_v1(&saved, &mut policy, model)?;
        loaded_source_cache_v1::remember_flat_checkpoint_v1(source, bytes, &policy, &state, &saved);
        return Ok((policy, state, None));
    }
    if let Some((policy, state)) = loaded_source_cache_v1::lookup_v1(source, bytes, inputs)? {
        return Ok((policy, state, None));
    }
    let probe: Value = serde_json::from_slice(bytes).map_err(err)?;
    if probe.get("schema").and_then(Value::as_str) == Some(registry_transfer_source::SOURCE_SCHEMA)
    {
        let (policy, state, context) = registry_transfer_source::initialize(source, bytes)?;
        if let Some(inputs) = inputs {
            inputs.validate_transfer_v1(source)?;
        }
        return Ok((policy, state, context.map(TransferContextV1::Imported)));
    }
    if probe.get("schema").and_then(Value::as_str)
        == Some(fresh_registry_transfer_source::SOURCE_SCHEMA)
    {
        let (policy, state, context) = fresh_registry_transfer_source::initialize(source, bytes)?;
        if let Some(inputs) = inputs {
            inputs.validate_transfer_v1(source)?;
        }
        return Ok((policy, state, context.map(TransferContextV1::Fresh)));
    }
    if probe.get("schema").and_then(Value::as_str) == Some(REGISTRY_EVOLUTION_IMPORT_SCHEMA_V1) {
        return Err(REGISTRY_EVOLUTION_LEARNER_REFUSAL_V1.into());
    }
    if probe.get("schema").and_then(Value::as_str) == Some(no_state_digest_v1::IMPORT_SCHEMA_V1) {
        // Cached under its own exact reverification (the lookup above);
        // returned directly, so its policy locals stay out of this frame.
        return no_state_digest_v1::initialize_training_v1(source, bytes, inputs);
    }
    let mut policy = load_ordinary_policy_v1(source, bytes)?;
    // The validated policy already owns the exact contract model. A private
    // clone retains every bit and derived transpose without rebuilding a
    // deterministic template and converting/installing all parameters again.
    let model = policy.training_model_v3();
    let checkpoint_record = source
        .checkpoint
        .as_ref()
        .map(read_checkpoint_record_v1)
        .transpose()?;
    let (state, saved) = if let Some(record) = checkpoint_record.as_deref() {
        let saved = parse_ordinary_checkpoint_borrowed_v1(record, policy.identity_v1())?;
        if let Some(inputs) = inputs {
            inputs.validate_v1(
                &saved.trajectories,
                saved.learning_rate_bits,
                saved.value_coefficient_bits,
            )?;
        }
        (
            restore_checkpoint_state_v1(&saved, &mut policy, model)?,
            Some(saved),
        )
    } else {
        ensure(inputs.is_none(), "update requires checkpoint")?;
        (
            NativePolicyValueTrainStateV1::new_v1(model).map_err(err)?,
            None,
        )
    };
    if probe.get("schema").and_then(Value::as_str)
        == Some(fresh_initialization_source::SOURCE_SCHEMA)
    {
        loaded_source_cache_v1::remember_v1(source, bytes, &policy, &state, saved.as_ref());
    }
    Ok((policy, state, None))
}

/// Syntax admission only. Actual checkpoint/parameter/Adam binding is checked
/// by the ordinary parent loader. No general inference dispatch is used here.
pub(crate) fn validate_ordinary_source_descriptor_v1(
    source: &ExpandedModelSourceV1,
) -> Result<(), String> {
    ensure(
        source.s_learner.is_none(),
        s_learner_v1::S_LEARNER_NET8_REFUSAL_V1,
    )?;
    ensure(
        source.w_learner.is_none(),
        w_learner_v1::W_LEARNER_NET8_REFUSAL_V1,
    )?;
    ensure(
        source.checkpoint.is_some(),
        "ordinary parent checkpoint is required",
    )?;
    let bytes = read_pinned_bytes(&source.play_import)?;
    let probe: Value = serde_json::from_slice(&bytes).map_err(err)?;
    if probe.get("schema").and_then(Value::as_str)
        == Some(fresh_initialization_source::SOURCE_SCHEMA)
    {
        fresh_initialization_source::parse_source_v1(&bytes)?;
    } else {
        // Decode original bytes. Malformed fresh descriptors cannot fall back
        // because schema/initialization fields are unknown to the old parser.
        let _: FrozenPlayPolicyImportV1 = serde_json::from_slice(&bytes).map_err(err)?;
    }
    Ok(())
}

/// Whether `source` declares the explicit V4-to-V7 transfer: both expected
/// feature digests are FlatV7's. A half-V7 declaration is refused.
fn flat_v7_transfer_requested_v1(source: &ExpandedModelSourceV1) -> Result<bool, String> {
    use crate::native_flat_tensorizer_v7::{
        FEATURE_CONTRACT_DIGEST_V7, FEATURE_ENCODING_DIGEST_V7,
    };
    let transfer = &source.feature_transfer;
    let contract = transfer.expected_feature_contract_digest == FEATURE_CONTRACT_DIGEST_V7;
    let encoding = transfer.expected_feature_encoding_digest == FEATURE_ENCODING_DIGEST_V7;
    ensure(
        contract == encoding,
        "FlatV7 transfer requires both V7 feature digests",
    )?;
    Ok(contract)
}

/// A pinned checkpoint's own `feature_contract_digest`. Every other check
/// of the checkpoint stays with its restore (`restore_checkpoint_fields_v1`).
fn checkpoint_feature_contract_v1(pin: &PinnedFileV1) -> Result<String, String> {
    #[derive(Deserialize)]
    struct IdentityProbeV1 {
        feature_contract_digest: String,
    }
    let probe: IdentityProbeV1 = read_checkpoint_metadata_v1(pin)?;
    Ok(probe.feature_contract_digest)
}

/// Whether `source` declares FlatV8 (the V8 inclusion contract): both
/// expected feature digests are FlatV8's. A half-V8 declaration is refused.
fn flat_v8_requested_v1(source: &ExpandedModelSourceV1) -> Result<bool, String> {
    use crate::native_flat_tensorizer_v8::{
        FEATURE_CONTRACT_DIGEST_V8, FEATURE_ENCODING_DIGEST_V8,
    };
    let transfer = &source.feature_transfer;
    let contract = transfer.expected_feature_contract_digest == FEATURE_CONTRACT_DIGEST_V8;
    let encoding = transfer.expected_feature_encoding_digest == FEATURE_ENCODING_DIGEST_V8;
    ensure(
        contract == encoding,
        "FlatV8 requires both V8 feature digests",
    )?;
    Ok(contract)
}

fn load_ordinary_policy_v1(
    source: &ExpandedModelSourceV1,
    bytes: &[u8],
) -> Result<FrozenPlayPolicyV1, String> {
    let probe: Value = serde_json::from_slice(bytes).map_err(err)?;
    if probe.get("schema").and_then(Value::as_str)
        == Some(fresh_initialization_source::SOURCE_SCHEMA)
    {
        let descriptor = fresh_initialization_source::parse_source_v1(bytes)?;
        return fresh_initialization_source::load_policy_v1(&descriptor, &source.feature_transfer);
    }
    let import: FrozenPlayPolicyImportV1 = serde_json::from_slice(bytes).map_err(err)?;
    FrozenPlayPolicyV1::load_feature_transfer_v3(&import, &source.feature_transfer)
}

fn parse_ordinary_checkpoint_borrowed_v1<'a>(
    record: &'a [u8],
    origin: &PlayPolicyOriginV1,
) -> Result<ExpandedCheckpointV1<BorrowedParameterBitsV1<'a>>, String> {
    let saved = checkpoint_container_v1::parse_record_borrowed_v1(record)?;
    if !origin.is_fresh_v1() {
        ensure(
            saved.registry_transfer.is_none() && !saved.source_import.is_fresh_v1(),
            "ordinary checkpoint does not admit registry-transfer metadata",
        )?;
    }
    ensure(
        saved.registry_transfer.is_none()
            && saved.schema == ordinary_checkpoint_schema_v1(origin)
            && saved.source_import.is_fresh_v1() == origin.is_fresh_v1(),
        "ordinary checkpoint schema/origin differs",
    )?;
    Ok(saved)
}

fn read_ordinary_checkpoint_v1(
    pin: &PinnedFileV1,
    origin: &PlayPolicyOriginV1,
) -> Result<ExpandedCheckpointV1, String> {
    let saved = if origin.is_fresh_v1() {
        read_checkpoint_v1(pin)?
    } else {
        read_legacy_checkpoint_v1(pin)?
    };
    ensure(
        saved.registry_transfer.is_none()
            && saved.schema == ordinary_checkpoint_schema_v1(origin)
            && saved.source_import.is_fresh_v1() == origin.is_fresh_v1(),
        "ordinary checkpoint schema/origin differs",
    )?;
    Ok(saved)
}

fn read_legacy_checkpoint_v1(pin: &PinnedFileV1) -> Result<ExpandedCheckpointV1, String> {
    let saved = read_checkpoint_v1(pin)?;
    // The ordinary checkpoint reader previously rejected this unknown field,
    // including an explicit null. Preserve that strict wire boundary.
    ensure(
        saved.registry_transfer.is_none() && !saved.source_import.is_fresh_v1(),
        "ordinary checkpoint does not admit registry-transfer metadata",
    )?;
    Ok(saved)
}

/// Load and re-export an explicitly fresh origin, without collecting a game
/// or taking an optimizer step. The state file is an inspection artifact,
/// not an ordinary checkpoint or a Store export.
pub fn inspect_fresh_initialization_json_v1(text: &str) -> Result<Value, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        schema: String,
        source: ExpandedModelSourceV1,
        output_directory: PathBuf,
    }
    ensure(
        text.len() <= 1024 * 1024,
        "inspection request exceeds 1 MiB",
    )?;
    crate::rl::parse_strict_json_value(text).map_err(err)?;
    let request: Request = serde_json::from_str(text).map_err(err)?;
    ensure(
        request.schema == "phase1-fresh-initialization-inspection-request/v1",
        "unknown inspection schema",
    )?;
    inspect_fresh_initialization_v1(&request.source, &request.output_directory)
}

pub fn inspect_fresh_initialization_v1(
    source: &ExpandedModelSourceV1,
    output_directory: &Path,
) -> Result<Value, String> {
    ensure(
        source.s_learner.is_none(),
        s_learner_v1::S_LEARNER_NET8_REFUSAL_V1,
    )?;
    ensure(
        source.w_learner.is_none(),
        w_learner_v1::W_LEARNER_NET8_REFUSAL_V1,
    )?;
    ensure(
        source.checkpoint.is_none(),
        "fresh inspection cannot restore a checkpoint",
    )?;
    let bytes = read_pinned_bytes(&source.play_import)?;
    let descriptor = fresh_initialization_source::parse_source_v1(&bytes)?;
    let policy =
        fresh_initialization_source::load_policy_v1(&descriptor, &source.feature_transfer)?;
    let mut model =
        NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
            .map_err(err)?;
    model
        .replace_parameter_snapshot_v1(&policy.training_parameters_v3())
        .map_err(err)?;
    let state = NativePolicyValueTrainStateV1::new_v1(model).map_err(err)?;
    let snapshot = state.snapshot_v1().map_err(err)?;
    ensure(
        snapshot.adam_step == 0
            && snapshot
                .first_moments
                .iter()
                .chain(&snapshot.second_moments)
                .all(|row| row.values.iter().all(|v| v.to_bits() == 0)),
        "fresh optimizer bootstrap differs",
    )?;
    let mut raw = Vec::new();
    for row in &snapshot.parameters {
        for value in &row.values {
            raw.extend_from_slice(&value.to_bits().to_le_bytes());
        }
    }
    ensure(
        sha(&raw) == policy.actual_model_identity_v1().weights_sha256,
        "re-exported parameter bytes differ from installed policy",
    )?;
    let result = json!({
        "schema":"mtg-kernel-fresh-initialization-inspection/v1",
        "source":source,
        "identity":inference_identity_v1(source, &policy, &state)?,
        "parameters":snapshot.parameters.iter().map(ParameterBitsV1::from_native).collect::<Vec<_>>(),
        "first_moments":snapshot.first_moments.iter().map(ParameterBitsV1::from_native).collect::<Vec<_>>(),
        "second_moments":snapshot.second_moments.iter().map(ParameterBitsV1::from_native).collect::<Vec<_>>(),
        "adam_step":snapshot.adam_step,
        "scorer_bias_anchor_bits":snapshot.scorer_bias_anchor_bits,
        "state_sha256":hex(&snapshot.state_sha256_v1().map_err(err)?),
        "training_started":false,
        "strength_claim":false,
    });
    ensure(
        output_directory.is_absolute() && !output_directory.exists(),
        "fresh absolute inspection directory required",
    )?;
    fs::create_dir_all(output_directory).map_err(err)?;
    let parent = capture_existing_publication_parent_v1(output_directory).map_err(err)?;
    publish_new_bytes_v1(&parent, ".parameters.stage", "parameters.f32le", &raw).map_err(err)?;
    let inspection = publish_json(output_directory, "inspection.json", &result)?;
    Ok(
        json!({"schema":"mtg-kernel-fresh-initialization-inspection-result/v1",
        "inspection":inspection,"parameter_sha256":sha(&raw),
        "adam_step":snapshot.adam_step,"state_sha256":hex(&snapshot.state_sha256_v1().map_err(err)?),
        "training_started":false}),
    )
}

fn restore_checkpoint_state_v1<T: CheckpointTensorV1>(
    saved: &ExpandedCheckpointV1<T>,
    policy: &mut FrozenPlayPolicyV1,
    model: NativePolicyValueNetV1,
) -> Result<NativePolicyValueTrainStateV1, String> {
    ensure(
        saved.schema == ordinary_checkpoint_schema_v1(policy.identity_v1())
            && saved.registry_transfer.is_none(),
        "not an expanded-deck checkpoint",
    )?;
    restore_checkpoint_fields_v1(saved, policy, model)
}

fn validate_exploration_checkpoint_v1<T>(saved: &ExpandedCheckpointV1<T>) -> Result<(), String> {
    let is_recovery = saved.loss_identity == "gae_uniform_kl_recovery/v1";
    ensure(
        is_recovery == saved.exploration.is_some(),
        "checkpoint exploration identity differs",
    )?;
    if let Some(selection) = saved.exploration {
        selection.validate_v1()?;
        let ExpandedLossSelectionV1::GaeUniformKlRecoveryV1 {
            gamma,
            lambda,
            initial_adam_step,
            ..
        } = selection
        else {
            return Err("checkpoint exploration selection differs".into());
        };
        ensure(
            saved.adam_step > initial_adam_step && saved.adam_step <= initial_adam_step + 64,
            "checkpoint exploration Adam ancestry differs",
        )?;
        ensure(
            saved.gamma_bits == Some(gamma.to_bits())
                && saved.gae_lambda_bits == Some(lambda.to_bits())
                && saved.entropy_coefficient_bits == Some(0.0_f32.to_bits())
                && saved.learning_rate_bits == 0.0001_f32.to_bits()
                && saved.value_coefficient_bits == 0.5_f32.to_bits(),
            "checkpoint exploration scalar metadata differs",
        )?;
    }
    Ok(())
}

fn restore_checkpoint_fields_v1<T: CheckpointTensorV1>(
    saved: &ExpandedCheckpointV1<T>,
    policy: &mut FrozenPlayPolicyV1,
    model: NativePolicyValueNetV1,
) -> Result<NativePolicyValueTrainStateV1, String> {
    check_checkpoint_fields_v1(saved, policy)?;
    // The checkpoint's tensors, borrowed in place of a restored snapshot:
    // the snapshot's refusals, then its validation and digest of the same
    // stream, before the state is built from them (milestone 3 of #596).
    let tensors = checkpoint_tensors_v1(saved, &model)?;
    let state_sha256 = tensors.state_sha256_v1().map_err(err)?;
    ensure(
        hex(&state_sha256) == saved.state_sha256,
        "checkpoint state hash differs",
    )?;
    // Validate the model's gauge anchor and full optimizer state before the
    // live policy or copied sideboard embeddings are replaced.
    let mut state = NativePolicyValueTrainStateV1::from_tensors_v1(model, &tensors).map_err(err)?;
    policy.replace_training_parameters_v3(&state.model_v1().parameter_snapshot_v1())?;
    // Inference and probes run a checkpoint under the math it trained with.
    state.set_training_math_v1(saved.training_math);
    state.record_verified_state_sha256_v1(state_sha256);
    policy.set_training_math_v1(saved.training_math);
    Ok(state)
}

/// What the restore checks before it reads the checkpoint's tensors: its
/// input contract, provenance, loss and the scalars that loss requires.
fn check_checkpoint_fields_v1<T: CheckpointTensorV1>(
    saved: &ExpandedCheckpointV1<T>,
    policy: &FrozenPlayPolicyV1,
) -> Result<(), String> {
    if saved.arithmetic.is_some() {
        ensure(
            saved.training_math == TrainingMathV1::PortableV1
                && saved.loss_identity == GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1
                && saved.e_supported.is_none()
                && saved.soft_q.is_none()
                && saved.search_targets.is_none()
                && saved.ex1.is_none()
                && saved.exploration.is_none()
                && saved.archive_distillation.is_none(),
            "arithmetic_v2 checkpoint requires portable plain GAE",
        )?;
    }
    // An ordinary source refuses a converted checkpoint, and a converted
    // source an unconverted one or another conversion's.
    no_state_digest_v1::resolve_contract_v1(
        &saved.feature_contract_digest,
        &saved.feature_encoding_digest,
        &saved.card_db_hash,
        saved.input_contract.as_ref(),
    )?
    .require_policy_contract_v1(policy)?;
    ensure(
        saved.source_import == *policy.identity_v1(),
        "checkpoint warm-start provenance differs",
    )?;
    ensure(
        saved.loss_identity == "terminal_reinforce_value/v3"
            || saved.loss_identity == GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1
            || saved.loss_identity == "gae_uniform_kl_recovery/v1"
            || saved.loss_identity == archive_distillation_v1::PHASE1_LOSS_IDENTITY_V1,
        "checkpoint loss differs",
    )?;
    // Distilled parameters never pass as ordinary ones: the phase-1 identity
    // and its provenance come together, and its named parent must hold this
    // checkpoint's exact optimizer state.
    archive_distillation_v1::validate_phase1_checkpoint_v1(saved)?;
    // `gamma_bits`/`gae_lambda_bits`/`entropy_coefficient_bits` are required
    // exactly when the checkpoint's own loss is the new identity, and
    // refused otherwise (design section 3), so a v3 checkpoint that somehow
    // carries them (or a gae checkpoint missing one) fails closed here
    // rather than silently resuming under a different loss than the one
    // that actually produced these parameters.
    let is_recovery = saved.loss_identity == "gae_uniform_kl_recovery/v1";
    validate_exploration_checkpoint_v1(saved)?;
    let is_gae = saved.loss_identity == GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1 || is_recovery;
    ensure(
        is_gae
            == (saved.gamma_bits.is_some()
                && saved.gae_lambda_bits.is_some()
                && saved.entropy_coefficient_bits.is_some()),
        "checkpoint gae scalar presence does not match its loss_identity",
    )
}

/// Binds a training command's math to its learner. A checkpoint must have
/// been trained under the same math; a source without one starts under it.
/// The portable math is not available to registry-transfer sources.
fn bind_training_math_v1(
    source: &ExpandedModelSourceV1,
    transfer: Option<&TransferContextV1>,
    math: TrainingMathV1,
    policy: &mut FrozenPlayPolicyV1,
    state: &mut NativePolicyValueTrainStateV1,
) -> Result<(), String> {
    ensure(
        math.is_platform_libm() || transfer.is_none(),
        "portable training math is not available to registry-transfer sources",
    )?;
    if source.checkpoint.is_some() {
        ensure(
            state.training_math_v1() == math,
            "checkpoint training math differs from the command's",
        )?;
    }
    state.set_training_math_v1(math);
    policy.set_training_math_v1(math);
    Ok(())
}

/// An opponent of a training command plays under the command's math: a
/// checkpoint must have been trained under it, and a source without one (an
/// import) plays under it.
fn bind_opponent_math_v1(
    source: &ExpandedModelSourceV1,
    policy: &mut FrozenPlayPolicyV1,
    math: TrainingMathV1,
) -> Result<(), String> {
    if source.checkpoint.is_some() || source.w_learner.is_some() {
        ensure(
            policy.training_math_v1() == math,
            "opponent checkpoint training math differs from the command's",
        )?;
    }
    policy.set_training_math_v1(math);
    Ok(())
}

/// The update paths the portable math covers: the CPU learner without the
/// recovery loss, line (b) or E supervision.
fn validate_update_training_math_v1(
    math: TrainingMathV1,
    update_backend: ExpandedUpdateBackendV1,
    loss_selection: &ExpandedLossSelectionV1,
    line_b: bool,
    e_supported: bool,
) -> Result<(), String> {
    if math.is_platform_libm() {
        return Ok(());
    }
    ensure(
        matches!(update_backend, ExpandedUpdateBackendV1::Cpu),
        "portable training math requires the CPU update backend",
    )?;
    ensure(
        !matches!(
            loss_selection,
            ExpandedLossSelectionV1::GaeUniformKlRecoveryV1 { .. }
        ),
        "portable training math is not available to the recovery loss",
    )?;
    ensure(
        !line_b && !e_supported,
        "portable training math is not available to line (b) or E updates",
    )
}

/// `collect_episode`'s error, split so a tolerant caller (see
/// `max_non_natural_episode_fraction`) can distinguish "this game did not
/// complete naturally" -- carries the full terminal record, enough to build
/// a `non-natural.json` ledger entry without re-deriving anything -- from
/// every other failure (encoding/validation defects, I/O, ...), which must
/// never be silently retried or ledgered. `Display`/`Into<String>` reproduce
/// the exact pre-existing message for the non-natural case
/// ("only naturally completed games may become training trajectories"), so
/// every caller that only ever saw a `String` before keeps the identical
/// text, and default-off behavior (`max_non_natural_episode_fraction ==
/// 0.0`) is byte-for-byte unchanged.
const NON_NATURAL_ERROR_TEXT_V1: &str =
    "only naturally completed games may become training trajectories";

#[derive(Debug)]
enum CollectEpisodeErrorV1 {
    NonNatural(Box<RlSessionTerminalV1>),
    Other(String),
}

impl std::fmt::Display for CollectEpisodeErrorV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CollectEpisodeErrorV1::NonNatural(_) => f.write_str(NON_NATURAL_ERROR_TEXT_V1),
            CollectEpisodeErrorV1::Other(message) => f.write_str(message),
        }
    }
}

impl From<String> for CollectEpisodeErrorV1 {
    fn from(message: String) -> Self {
        CollectEpisodeErrorV1::Other(message)
    }
}

impl From<CollectEpisodeErrorV1> for String {
    fn from(error: CollectEpisodeErrorV1) -> Self {
        error.to_string()
    }
}

/// The collection session for `episode`. Expanded and public collectors,
/// opponent-menu replay and line (b) root replay share this runtime profile.
fn episode_session_v1(
    episode: &ExpandedEpisodeV1,
    configs: &[DeckConfigurationV1; 2],
) -> Result<FastActorSessionV1, String> {
    let (steps, physical) = episode.reset_offsets_v1();
    let game_seed = episode.reset.as_ref().map_or(episode.seed, |r| r.game_seed);
    let windows = episode.priority_windows_v1()?;
    let mut session = if let Some(modes) = episode.mulligan_modes {
        // `opening` (London v1) with its refusals; never a reset start.
        episode.validate_opening_v1()?;
        FastActorSessionV1::reset_pauper_london_windows_v1(
            1,
            game_seed,
            episode.max_physical_decisions,
            episode.max_policy_steps,
            episode.selected.each_ref().map(|d| d.label.clone()),
            configs.each_ref().map(|d| d.mainboard().to_vec()),
            PlayerId(episode.starting_player),
            modes,
            windows,
        )
        .map_err(err)?
    } else {
        episode.validate_opening_v1()?;
        FastActorSessionV1::reset_with_explicit_decks_and_limits_flat_action_v3_environment_v2_with_starting_player_and_windows_v1(
        1, game_seed, physical + episode.max_physical_decisions, steps + episode.max_policy_steps,
        episode.selected.each_ref().map(|d| d.label.clone()), configs.each_ref().map(|d| d.mainboard().to_vec()), PlayerId(episode.starting_player), windows).map_err(err)?
    };
    if let Some(rules) = episode.runtime_rules {
        session.set_runtime_rules_v1(rules.rules())?;
    }
    Ok(session)
}

/// Applies a reset episode's recorded starting history and verifies the cut
/// (`ExpandedResetStartV1`). A no-op for an ordinary episode.
pub(crate) fn restore_reset_cut_v1(
    session: &mut FastActorSessionV1,
    episode: &ExpandedEpisodeV1,
) -> Result<(), String> {
    let Some(reset) = &episode.reset else {
        return Ok(());
    };
    for &action in &reset.prefix {
        let FastActorResponseV1::Decision(d) = session.current_response() else {
            return Err("reset prefix reaches a terminal before the cut".into());
        };
        session.step(d.episode_id, d.step, action).map_err(err)?;
    }
    let FastActorResponseV1::Decision(d) = session.current_response() else {
        return Err("reset cut is a terminal state".into());
    };
    ensure(
        d.step == reset.prefix.len() as u64
            && d.physical_decision_id == reset.cut_physical_decision_id
            && d.substep_index == 0
            && seat(d.acting_player) == episode.learner_seat,
        "reset cut is not the learner's recorded physical decision start",
    )?;
    let (observation, menu) = crate::regret_census_v1::decision_replay_key(session, d)?;
    ensure(
        observation == reset.cut_observation_sha256
            && menu == reset.cut_menu_sha256
            && format!("{:016x}", session.diagnostic_state_hash()) == reset.cut_state_hash,
        "reset cut observation, menu or state differs from the recorded starting history",
    )
}

/// Design section 6: an episode with `opening` runs only when every seat's
/// policy has the FlatV7 feature identity, whose contract encodes pregame
/// state and rows. V3 and V4 identities keep refusing London.
pub(crate) fn require_opening_feature_identity_v1(
    episode: &ExpandedEpisodeV1,
    seats: &[Option<&FrozenPlayPolicyV1>],
) -> Result<(), String> {
    if episode.opening.is_none() {
        return Ok(());
    }
    // FlatV8 is built on FlatV7 and keeps its pregame rows.
    for policy in seats.iter().flatten() {
        ensure(
            [
                crate::native_flat_tensorizer_v7::FEATURE_CONTRACT_DIGEST_V7,
                crate::native_flat_tensorizer_v8::FEATURE_CONTRACT_DIGEST_V8,
            ]
            .contains(&policy.feature_identity_v1().feature_contract_digest),
            "london-v1 requires the FlatV7 (or FlatV8) feature identity on every seat",
        )?;
    }
    Ok(())
}

fn collect_episode(
    policy: &mut FrozenPlayPolicyV1,
    learner: &ExpandedSeatBehaviorV1,
    opponent: Option<&mut LoadedOpponentV1>,
    episode: &ExpandedEpisodeV1,
) -> Result<ExpandedTrajectoryV1, CollectEpisodeErrorV1> {
    collect_episode_hooked_v1(policy, learner, opponent, episode, None)
}

/// `collect_episode` with EX1's collection hook (`ex1_collect_v1`), which
/// reads the live decision and never changes the trajectory; in W5 mode
/// (`w5-xact-v1`) the hook's played action at a searched root replaces the
/// learner's draw (the learner's sampling stream still advances).
fn collect_episode_hooked_v1(
    policy: &mut FrozenPlayPolicyV1,
    learner: &ExpandedSeatBehaviorV1,
    mut opponent: Option<&mut LoadedOpponentV1>,
    episode: &ExpandedEpisodeV1,
    mut hook: Option<&mut ex1_collect_v1::Ex1EpisodeHookV1>,
) -> Result<ExpandedTrajectoryV1, CollectEpisodeErrorV1> {
    let configs = episode.configurations()?;
    ensure(
        episode.opponent.is_some() == opponent.is_some(),
        "opponent dispatch source missing",
    )?;
    if let Some(other) = &opponent {
        // Strict whole-generation equality (never a flag): a trajectory
        // stamps one feature-contract identity from the learner alone
        // (below), so a learner/opponent generation mismatch would tensorize
        // some rows under a generation the trajectory never declares.
        ensure(
            policy.feature_identity_v1().generation
                == other.policy.feature_identity_v1().generation,
            "learner and opponent use different fresh-lineage feature generations",
        )?;
        // FlatV7 shares the V4 generation, so compare whole identities too.
        ensure(
            policy.feature_identity_v1() == other.policy.feature_identity_v1(),
            "learner and opponent use different feature identities",
        )?;
        // The trajectory records one math, the learner's.
        ensure(
            policy.training_math_v1() == other.policy.training_math_v1(),
            "learner and opponent use different training math",
        )?;
        // And one input contract, the learner's.
        ensure(
            policy.input_contract_v1() == other.policy.input_contract_v1(),
            "learner and opponent use different no-state-digest contracts",
        )?;
    }
    require_opening_feature_identity_v1(
        episode,
        &[Some(&*policy), opponent.as_ref().map(|other| &other.policy)],
    )?;
    let input_contract = no_state_digest_v1::policy_contract_record_v1(policy)?;
    let seat_behaviors = opponent.as_ref().map(|other| {
        std::array::from_fn(|actor| {
            if actor == episode.learner_seat as usize {
                learner.clone()
            } else {
                other.behavior.clone()
            }
        })
    });
    let config_hashes = configs.each_ref().map(|c| hex(&c.mainboard_sha256_v1()));
    // The priority pass offset (`priority_pass_offset_v1`): V4-generation
    // policies only (the V3 path has no offset sampler), and never under the
    // EX1 hook, whose W5 mode can replace a draw.
    let priority_pass_offset = episode.priority_pass_offset_v1()?;
    if priority_pass_offset.is_some() {
        ensure(
            hook.is_none(),
            "priority_pass_offset is refused with the EX1 collection hook",
        )?;
        ensure(
            policy.feature_identity_v1().generation == FreshLineageGenerationV1::V4,
            "priority_pass_offset requires a V4-generation policy",
        )?;
    }
    let mut session = episode_session_v1(episode, &configs)?;
    restore_reset_cut_v1(&mut session, episode)?;
    let seeds = paired_policy_seeds_v1(episode.seed);
    policy.reset_sampling_v1(seeds);
    if let Some(other) = opponent.as_mut() {
        // Both policies use physical-seat streams, never learner/opponent
        // roles. Only the acting policy consumes its actor's next sample.
        other.policy.reset_sampling_v1(seeds);
    }
    let mut decisions = Vec::new();
    let mut search_played = Vec::new();
    loop {
        match session.current_response() {
            FastActorResponseV1::Terminal(terminal) => {
                if terminal.terminal_classification != TerminalClassificationV1::Natural {
                    return Err(CollectEpisodeErrorV1::NonNatural(Box::new(terminal)));
                }
                // Read the digests actually stamped by this loaded policy's
                // generation, never a hardcoded V3 constant: a fresh-V4
                // policy must produce a V4-labeled trajectory.
                // A converted learner stamps its converted contract digest
                // beside the base encoding, with the contract member.
                let feature_identity = policy.feature_identity_v1();
                let result = ExpandedTrajectoryV1 {
                    schema: trajectory_schema_v1(policy.identity_v1(), seat_behaviors.as_ref())
                        .into(),
                    feature_contract_digest: no_state_digest_v1::effective_contract_digest_v1(
                        policy,
                    ),
                    feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
                    card_db_hash: format!("{KERNEL_CARDDB_HASH:016x}"),
                    source_import: policy.identity_v1().clone(),
                    behavior_state_sha256: learner.identity.state_sha256.clone(),
                    seat_behaviors,
                    episode: episode.clone(),
                    configuration_sha256: config_hashes,
                    decisions,
                    terminal,
                    learner_sampler: policy.collection_sampler_identity_v1().map(str::to_owned),
                    training_math: policy.training_math_v1(),
                    input_contract,
                    opening_record: session.pauper_opening_record_v1().cloned(),
                    search_played: (!search_played.is_empty()).then_some(search_played),
                };
                validate_trajectory(&result)?;
                return Ok(result);
            }
            FastActorResponseV1::Decision(d) => {
                ensure(
                    decisions.len() < episode.max_policy_steps as usize,
                    "policy step limit",
                )?;
                let acting = acting_policy_v1(
                    policy,
                    opponent.as_mut().map(|other| &mut other.policy),
                    episode.learner_seat,
                    seat(d.acting_player),
                )?;
                // Dispatch on the acting policy's own generation: a V4
                // fresh-lineage policy scores and tensorizes through the V4
                // successor, never through the V3 one. `TensorBitsV1` itself
                // is generation-agnostic (both wrappers share the same inner
                // `NativeFlatDecisionTensorV2`), so only this selection point
                // differs.
                let acting_sampler = acting.collection_sampler_identity_v1();
                let pending = match hook.as_deref_mut() {
                    Some(hook) if hook.hooks_v1(&d) => Some(hook.before_select_v1(&session, d)?),
                    _ => None,
                };
                // A new priority window's Pass row, marked in the record.
                let pass_offset_action = match priority_pass_offset {
                    Some(_) => session.priority_pass_window_v1()?,
                    None => None,
                };
                let (selected, scores, tensor_bits) = if acting.feature_identity_v1().generation
                    == FreshLineageGenerationV1::V4
                {
                    let (selected, scores, tensor) = acting.select_with_training_tensor_offset_v4(
                        &session,
                        episode
                            .london_keep_offset
                            .map(london_keep_offset_v1::LondonKeepOffsetV1::resolve_v1)
                            .transpose()?,
                        pass_offset_action.zip(priority_pass_offset),
                    )?;
                    // FlatV8 rows also record their pairing relation.
                    let bits = if acting.feature_identity_v1().feature_contract_digest
                        == crate::native_flat_tensorizer_v8::FEATURE_CONTRACT_DIGEST_V8
                    {
                        TensorBitsV1::from_tensor_v8(
                            &tensor.common,
                            acting.last_scored_pairing_v8()?,
                        )
                    } else {
                        TensorBitsV1::from_tensor(&tensor.common)
                    };
                    (selected, scores, bits)
                } else {
                    let (selected, scores, tensor) =
                        acting.select_with_training_tensor_v3(&session)?;
                    (selected, scores, TensorBitsV1::from_tensor(&tensor.common))
                };
                let logits = bits(&scores.logits);
                let played = match (hook.as_deref_mut(), pending) {
                    (Some(hook), Some(pending)) => {
                        hook.after_select_v1(pending, &session, d, &logits, selected)?
                    }
                    _ => None,
                };
                if played.is_some() {
                    search_played.push(SearchPlayedRowV1 {
                        step: d.step,
                        policy_selected: selected,
                    });
                }
                let selected = played.unwrap_or(selected);
                let record = DecisionRecordV1 {
                    step: d.step,
                    physical_decision_id: d.physical_decision_id,
                    substep_index: d.substep_index,
                    substep_count: d.substep_count,
                    actor: seat(d.acting_player),
                    selected,
                    logits,
                    value: scores.value.to_bits(),
                    tensor: tensor_bits,
                    sampler_identity: acting_sampler
                        .or_else(|| decision_sampler_identity_v1(scores.logits.len()))
                        .map(str::to_owned),
                    pass_offset_action,
                };
                session.step(d.episode_id, d.step, selected).map_err(err)?;
                decisions.push(record);
            }
        }
    }
}

/// The London keep offset shared by every trajectory of an update batch,
/// compared as seven f32 bit patterns (a scalar is seven equal entries); a
/// batch mixing values (or offset and no offset) is refused.
fn batch_london_keep_offset_v1(
    offsets: impl IntoIterator<Item = Option<london_keep_offset_v1::LondonKeepOffsetV1>>,
) -> Result<Option<london_keep_offset_v1::OffsetVectorV1>, String> {
    let mut values = offsets
        .into_iter()
        .map(|offset| offset.map(|offset| offset.resolve_v1()).transpose());
    let Some(first) = values.next() else {
        return Ok(None);
    };
    let first = first?;
    for value in values {
        ensure(
            value?.map(|offset| offset.bits()) == first.map(|offset| offset.bits()),
            "an update batch mixes London keep offsets",
        )?;
    }
    Ok(first)
}

/// Refuses `episodes` when any carries a priority pass offset: for a path
/// that would collect or learn from them without applying it (the S learner,
/// archive distillation), so it fails before any game is played.
pub(crate) fn refuse_priority_pass_offset_v1<'a>(
    episodes: impl IntoIterator<Item = &'a ExpandedEpisodeV1>,
    path: &str,
) -> Result<(), String> {
    ensure(
        episodes
            .into_iter()
            .all(|episode| episode.priority_pass_offset.is_none()),
        &format!("{path} refuses the priority pass offset"),
    )
}

/// The priority pass offset shared by every trajectory of an update batch
/// (`priority_pass_offset_v1`), compared as f32 bits; a batch mixing values
/// (or offset and no offset) is refused.
fn batch_priority_pass_offset_v1<'a>(
    episodes: impl IntoIterator<Item = &'a ExpandedEpisodeV1>,
) -> Result<Option<f32>, String> {
    let mut values = episodes
        .into_iter()
        .map(ExpandedEpisodeV1::priority_pass_offset_v1);
    let Some(first) = values.next() else {
        return Ok(None);
    };
    let first = first?;
    for value in values {
        ensure(
            value?.map(f32::to_bits) == first.map(f32::to_bits),
            "an update batch mixes priority pass offsets",
        )?;
    }
    Ok(first)
}

/// One non-natural collection attempt, preserved for audit even though it is
/// never learned from. Written verbatim (schedule order, one entry per
/// failed attempt) to a `non-natural.json` ledger alongside the collection
/// receipt whenever `max_non_natural_episode_fraction > 0.0`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NonNaturalLedgerEntryV1 {
    /// Position of this episode within its collection batch (0-based).
    /// Batch membership, order and count are unaffected by a retry: this is
    /// always the slot's original schedule index.
    slot: usize,
    /// 1-based: 1 is the original attempt, 2 and 3 are retries.
    attempt: u32,
    episode_id: String,
    /// The seed actually used for this attempt: the episode's original seed
    /// on attempt 1, otherwise `derived_retry_seed_v1(episode_id,
    /// original_seed, attempt - 1)`.
    seed: u64,
    decks: [String; 2],
    starting_player: u8,
    terminal_classification: TerminalClassificationV1,
    terminal_reason: String,
    error_text: String,
    /// `RlSessionTerminalV1::policy_step_count` at the terminal.
    step: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NonNaturalLedgerV1 {
    schema: String,
    entries: Vec<NonNaturalLedgerEntryV1>,
}

const NON_NATURAL_LEDGER_SCHEMA_V1: &str = "mtg-kernel-non-natural-collection-ledger/v1";

fn is_zero_non_natural_fraction_v1(value: &f32) -> bool {
    *value == 0.0
}

/// `0.0` (the default) means today's fatal-on-first-non-Natural-terminal
/// behavior; `1.0` would tolerate every slot in an iteration failing, which
/// defeats the point of collecting anything, so the admitted range is the
/// half-open `[0.0, 1.0)`.
pub(crate) fn validate_max_non_natural_episode_fraction_v1(value: f32) -> Result<(), String> {
    ensure(
        value.is_finite() && (0.0..1.0).contains(&value),
        "max_non_natural_episode_fraction must be in [0.0, 1.0)",
    )
}

/// Total attempts (the original collection plus up to two retries) a single
/// slot gets before a non-Natural terminal becomes fatal even with
/// `max_non_natural_episode_fraction > 0.0`. Fixed, not config-driven, per
/// the plan: "a small fixed retry limit (3)".
const NON_NATURAL_RETRY_LIMIT: u32 = 3;

/// Deterministic retry seed for a non-natural collection slot: keyed by the
/// episode's own id (so two slots that happen to share a seed never derive
/// colliding retry seeds) and the 1-based retry index (1 for the first
/// retry, 2 for the second). SHA-256 over a fixed, domain-separated byte
/// string; the first 8 digest bytes, read back big-endian. This is the
/// single source of truth: any retried seed recorded in a `non-natural.json`
/// ledger (or carried on a trajectory's own `episode.seed`) can be
/// recomputed from the original episode id, its original seed, and the
/// retry index alone -- nothing else is fed in.
pub(crate) fn derived_retry_seed_v1(episode_id: &str, original_seed: u64, retry_index: u32) -> u64 {
    let mut buffer = Vec::with_capacity(episode_id.len() + 24);
    buffer.extend_from_slice(b"mtg-kernel-non-natural-retry-seed/v1\0");
    buffer.extend_from_slice(episode_id.as_bytes());
    buffer.push(0);
    buffer.extend_from_slice(&original_seed.to_be_bytes());
    buffer.extend_from_slice(&retry_index.to_be_bytes());
    let digest = Sha256::digest(&buffer);
    u64::from_be_bytes(
        digest[..8]
            .try_into()
            .expect("sha256 digest is at least 8 bytes"),
    )
}

/// The seed a schedule audit must expect on each slot's published trajectory
/// once the tolerant-collection ledger pinned at `pin` is taken into account:
/// `None` for a slot with no ledgered failure (its trajectory carries the
/// scheduled seed unchanged) and `Some(seed)` for a slot whose `k` ledgered
/// attempts all failed, where `seed` is `derived_retry_seed_v1(id, scheduled
/// seed, k)`, the seed the `k + 1`th, successful attempt used. The ledger is
/// re-verified against the schedule first, so a trajectory can never be
/// admitted on the strength of a ledger that does not itself re-derive:
/// pinned bytes, schema, every slot inside the schedule, the schedule's own
/// episode id, decks and starting player on every entry, contiguous 1-based
/// attempts per slot (entries may arrive in completion order, so they are
/// sorted by slot and attempt first), each attempt's own seed re-derived
/// from the schedule, and fewer failed attempts than the retry limit (a slot
/// that exhausted its budget never published a trajectory, so such a ledger
/// cannot describe a complete collection).
pub(crate) fn ledgered_retry_seed_overrides_v1(
    pin: &PinnedFileV1,
    episodes: &[ExpandedEpisodeV1],
) -> Result<Vec<Option<u64>>, String> {
    let bytes = read_pinned_bytes(pin)?;
    let ledger: NonNaturalLedgerV1 = serde_json::from_slice(&bytes).map_err(err)?;
    ensure(
        ledger.schema == NON_NATURAL_LEDGER_SCHEMA_V1,
        "non-natural ledger schema differs",
    )?;
    let mut entries: Vec<&NonNaturalLedgerEntryV1> = ledger.entries.iter().collect();
    entries.sort_by_key(|entry| (entry.slot, entry.attempt));
    let mut failed_attempts = vec![0u32; episodes.len()];
    for entry in entries {
        let episode = episodes
            .get(entry.slot)
            .ok_or_else(|| "non-natural ledger slot is outside the schedule".to_string())?;
        let failed = &mut failed_attempts[entry.slot];
        ensure(
            entry.attempt == *failed + 1,
            "non-natural ledger attempts are not contiguous from the first attempt",
        )?;
        ensure(
            entry.episode_id == episode.id
                && entry.decks
                    == [
                        episode.selected[0].label.clone(),
                        episode.selected[1].label.clone(),
                    ]
                && entry.starting_player == episode.starting_player,
            "non-natural ledger entry does not match the scheduled episode",
        )?;
        let expected_seed = if entry.attempt == 1 {
            episode.seed
        } else {
            derived_retry_seed_v1(&episode.id, episode.seed, entry.attempt - 1)
        };
        ensure(
            entry.seed == expected_seed,
            "non-natural ledger seed does not re-derive from the schedule",
        )?;
        *failed += 1;
        ensure(
            *failed < NON_NATURAL_RETRY_LIMIT,
            "non-natural ledger records a slot that exhausted its retry budget",
        )?;
    }
    Ok(failed_attempts
        .iter()
        .zip(episodes)
        .map(|(failed, episode)| {
            (*failed > 0).then(|| derived_retry_seed_v1(&episode.id, episode.seed, *failed))
        })
        .collect())
}

// Test-only injection: lets a test force specific *seeds* to be treated as
// non-Natural without depending on any specific card interaction (Part 1's
// `campaign_001_block1_cuda_iteration_30_slot_3_ninjutsu_chain_completes_naturally`
// covers a real engine-defect non-Natural terminal end to end; these tests
// exercise the generic retry/ledger bookkeeping in isolation, fast and
// always-run). The real game still plays out in full and must complete
// naturally on its own merits -- only a flagged seed's *real, own* terminal
// is then reported as non-Natural, so the ledger records genuine terminal
// data, never a fabricated one.
//
// A process-wide `static`, not a `thread_local!`: `collect_parallel_v1`
// checks this from its own spawned worker threads, which a thread-local set
// on the *test's* thread would never reach. Additive (`set_...` inserts,
// `clear_...` removes only the caller's own seeds, never the whole set), so
// concurrently running tests -- `cargo test` runs `#[test]` fns on their own
// threads by default -- cannot clobber each other as long as each test uses
// its own distinct seed literals, which every test below does.
#[cfg(test)]
static FORCE_NON_NATURAL_SEEDS_FOR_TEST_V1: std::sync::Mutex<std::collections::BTreeSet<u64>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

#[cfg(test)]
pub(crate) fn set_force_non_natural_seeds_for_test_v1(seeds: impl IntoIterator<Item = u64>) {
    FORCE_NON_NATURAL_SEEDS_FOR_TEST_V1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .extend(seeds);
}

#[cfg(test)]
pub(crate) fn clear_force_non_natural_seeds_for_test_v1(seeds: impl IntoIterator<Item = u64>) {
    let mut set = FORCE_NON_NATURAL_SEEDS_FOR_TEST_V1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for seed in seeds {
        set.remove(&seed);
    }
}

#[cfg(test)]
fn seed_is_forced_non_natural_for_test_v1(seed: u64) -> bool {
    FORCE_NON_NATURAL_SEEDS_FOR_TEST_V1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&seed)
}
#[cfg(not(test))]
fn seed_is_forced_non_natural_for_test_v1(_seed: u64) -> bool {
    false
}

/// Wraps `collect_episode` with the config-driven tolerant-collection policy
/// (`max_non_natural_episode_fraction`, default `0.0` = off). At `0.0` this
/// is exactly `collect_episode`'s first attempt: no retry, no ledger entry,
/// the identical error -- every existing config's behavior is unchanged bit
/// for bit. Above `0.0`, a non-Natural terminal is never turned into a
/// trajectory (the plan's law: no learning from an incomplete game);
/// instead the attempt is appended to the returned ledger and the slot is
/// retried with `derived_retry_seed_v1` (every other episode field -- decks,
/// starting player, seat, opponent, limits -- is unchanged), up to
/// `NON_NATURAL_RETRY_LIMIT` total attempts. A non-non-natural error (a
/// genuine defect, not a legitimate non-natural outcome) is never retried or
/// ledgered, at any fraction setting: it is fatal immediately, exactly as
/// today. Batch membership, order and count are unaffected: this always
/// returns exactly one trajectory (plus whatever ledger entries the failed
/// attempts produced) for the slot, or -- once the retry budget is
/// exhausted -- the plan's existing fatal error, with the ledger entries
/// gathered so far returned alongside it so a caller can still preserve them
/// before aborting.
/// A slot's trajectory, its failed attempts' ledger entries and, with EX1,
/// the hook's record of every attempt.
type TolerantCollectionV1 = (
    ExpandedTrajectoryV1,
    Vec<NonNaturalLedgerEntryV1>,
    Option<Value>,
);

fn collect_episode_tolerant_v1(
    policy: &mut FrozenPlayPolicyV1,
    learner: &ExpandedSeatBehaviorV1,
    mut opponent: Option<&mut LoadedOpponentV1>,
    episode: &ExpandedEpisodeV1,
    slot: usize,
    max_non_natural_episode_fraction: f32,
    ex1: Option<&ex1_collect_v1::Ex1CollectOptionsV1>,
) -> Result<TolerantCollectionV1, (String, Vec<NonNaturalLedgerEntryV1>)> {
    let mut ledger = Vec::new();
    let mut attempt_episode = episode.clone();
    // EX1: one record per attempt; a non-natural attempt's searches are kept
    // and counted, its rows are never taught.
    let mut ex1_attempts = Vec::new();
    for attempt in 1..=NON_NATURAL_RETRY_LIMIT {
        let mut hook = ex1
            .map(|options| {
                ex1_collect_v1::Ex1EpisodeHookV1::new(options, policy, &attempt_episode, slot)
            })
            .transpose()
            .map_err(|error| (error, std::mem::take(&mut ledger)))?;
        let reborrowed_opponent = opponent.as_deref_mut();
        let outcome = collect_episode_hooked_v1(
            policy,
            learner,
            reborrowed_opponent,
            &attempt_episode,
            hook.as_mut(),
        );
        let outcome = match outcome {
            Ok(trajectory) if seed_is_forced_non_natural_for_test_v1(attempt_episode.seed) => Err(
                CollectEpisodeErrorV1::NonNatural(Box::new(trajectory.terminal.clone())),
            ),
            other => other,
        };
        if let Some(hook) = hook {
            ex1_attempts.push(hook.finish_v1(&attempt_episode, outcome.is_ok()));
        }
        match outcome {
            Ok(trajectory) => {
                let record = ex1.map(|_| {
                    json!({"schema":ex1_collect_v1::EX1_COLLECT_SCHEMA_V1,"slot":slot,
                        "attempts":ex1_attempts})
                });
                return Ok((trajectory, ledger, record));
            }
            Err(CollectEpisodeErrorV1::NonNatural(terminal))
                if max_non_natural_episode_fraction > 0.0 =>
            {
                ledger.push(NonNaturalLedgerEntryV1 {
                    slot,
                    attempt,
                    episode_id: attempt_episode.id.clone(),
                    seed: attempt_episode.seed,
                    decks: [
                        attempt_episode.selected[0].label.clone(),
                        attempt_episode.selected[1].label.clone(),
                    ],
                    starting_player: attempt_episode.starting_player,
                    terminal_classification: terminal.terminal_classification,
                    terminal_reason: terminal.terminal_reason,
                    error_text: NON_NATURAL_ERROR_TEXT_V1.to_string(),
                    step: terminal.policy_step_count,
                });
                if attempt == NON_NATURAL_RETRY_LIMIT {
                    return Err((NON_NATURAL_ERROR_TEXT_V1.to_string(), ledger));
                }
                attempt_episode.seed = derived_retry_seed_v1(&episode.id, episode.seed, attempt);
            }
            Err(error) => return Err((error.to_string(), ledger)),
        }
    }
    unreachable!("the loop above always returns by the NON_NATURAL_RETRY_LIMIT'th attempt")
}

fn acting_policy_v1<'a>(
    learner: &'a mut FrozenPlayPolicyV1,
    opponent: Option<&'a mut FrozenPlayPolicyV1>,
    learner_seat: u8,
    actor: u8,
) -> Result<&'a mut FrozenPlayPolicyV1, String> {
    ensure(learner_seat < 2 && actor < 2, "invalid behavior seat")?;
    if actor == learner_seat {
        Ok(learner)
    } else {
        Ok(opponent.unwrap_or(learner))
    }
}

fn validate_behavior_shape_v1(t: &ExpandedTrajectoryV1) -> Result<(), String> {
    ensure(
        t.schema == trajectory_schema_v1(&t.source_import, t.seat_behaviors.as_ref()),
        "trajectory schema/origin differs",
    )?;
    match (&t.episode.opponent, &t.seat_behaviors) {
        (None, None) => Ok(()),
        (Some(opponent), Some(behaviors)) => {
            ensure(
                behaviors
                    .iter()
                    .all(|b| b.identity.has_supported_origin_schema_v1()),
                "behavior inference schema/origin differs",
            )?;
            ensure(t.episode.learner_seat < 2, "invalid learner seat")?;
            let learner_seat = t.episode.learner_seat as usize;
            ensure(
                behaviors[1 - learner_seat].source == *opponent,
                "opponent source differs from episode",
            )?;
            ensure(
                behaviors[learner_seat].identity.state_sha256 == t.behavior_state_sha256
                    && behaviors[learner_seat].identity.source_import == t.source_import,
                "learner behavior identity differs from trajectory",
            )
        }
        _ => {
            Err("opponent source and per-seat behavior identities must be present together".into())
        }
    }
}

fn trajectory_schema_v1(
    origin: &PlayPolicyOriginV1,
    behaviors: Option<&[ExpandedSeatBehaviorV1; 2]>,
) -> &'static str {
    if origin.is_fresh_v1()
        || behaviors.is_some_and(|rows| rows.iter().any(|b| b.identity.source_import.is_fresh_v1()))
    {
        FRESH_TRAJECTORY_SCHEMA
    } else if behaviors.is_some() {
        POPULATION_TRAJECTORY_SCHEMA
    } else {
        TRAJECTORY_SCHEMA
    }
}

fn validate_actual_behaviors_v1(
    t: &ExpandedTrajectoryV1,
    learner: &ExpandedSeatBehaviorV1,
    opponent: Option<&ExpandedSeatBehaviorV1>,
) -> Result<(), String> {
    validate_behavior_shape_v1(t)?;
    ensure(
        t.behavior_state_sha256 == learner.identity.state_sha256,
        "stale trajectory: behavior optimizer/model state differs",
    )?;
    ensure(
        t.source_import == learner.identity.source_import,
        "trajectory source import differs",
    )?;
    match (&t.seat_behaviors, opponent) {
        (None, None) => Ok(()),
        (Some(recorded), Some(other)) => {
            let learner_seat = t.episode.learner_seat as usize;
            ensure(
                recorded[learner_seat] == *learner,
                "actual learner behavior identity differs",
            )?;
            ensure(
                recorded[1 - learner_seat] == *other,
                "actual opponent behavior identity differs",
            )
        }
        _ => Err("actual opponent source missing or unexpected".into()),
    }
}

fn validate_trajectory(t: &ExpandedTrajectoryV1) -> Result<(), String> {
    validate_behavior_shape_v1(t)?;
    validate_opening_record_v1(&t.episode, t.opening_record.as_ref())?;
    // FlatV7 and FlatV8 resolve to the V4 generation (`resolve_contract_v1`)
    // and have no no-state-digest conversion, so their updates, replays and
    // checkpoints are admitted here like V4's.
    let contract = trajectory_contract_v1(t)?;
    if contract.input_contract_digest_v1().is_some() {
        no_state_digest_v1::check_trajectory_rows_v1(&t.decisions)?;
    }
    // W5: a row the search played replays the learner's own draw; the
    // update authenticates the played action against q.
    let replayed;
    let decisions = match &t.search_played {
        None => &t.decisions,
        Some(rows) => {
            ensure(
                !rows.is_empty() && rows.windows(2).all(|w| w[0].step < w[1].step),
                "search-played rows empty or not in step order",
            )?;
            let mut copy = t.decisions.clone();
            let (step_offset, _) = t.episode.reset_offsets_v1();
            for row in rows {
                let index = row
                    .step
                    .checked_sub(step_offset)
                    .and_then(|i| usize::try_from(i).ok())
                    .filter(|&i| i < copy.len())
                    .ok_or("search-played row outside the trajectory")?;
                let decision = &mut copy[index];
                ensure(
                    decision.step == row.step && decision.actor == t.episode.learner_seat,
                    "search-played row is not a learner decision",
                )?;
                decision.selected = row.policy_selected;
            }
            replayed = copy;
            &replayed
        }
    };
    validate_episode_records_with_learner_sampler_v1(
        &t.episode,
        &t.configuration_sha256,
        decisions,
        &t.terminal,
        t.learner_sampler.as_deref(),
    )?;
    if t.episode.priority_pass_offset.is_some() {
        validate_pass_offset_marks_v1(&t.episode, &t.decisions, &t.terminal)?;
    }
    Ok(())
}

/// The priority pass offset's row marks (`priority_pass_offset_v1`): replays
/// the episode through a fresh session with its recorded actions and requires
/// every decision's `pass_offset_action` to be exactly the Pass row the
/// session reports for a new priority window, and absent everywhere else, so
/// a record can neither claim a row that was not a new window nor omit one
/// that was. The replay must end, after the last row, at exactly the recorded
/// terminal (so a replay that stops at a cap or a halt cannot stand for a
/// recorded natural ending). Only for an
/// episode carrying the field (an episode without it has no marks, which
/// record validation checks row by row).
fn validate_pass_offset_marks_v1(
    episode: &ExpandedEpisodeV1,
    decisions: &[DecisionRecordV1],
    terminal: &RlSessionTerminalV1,
) -> Result<(), String> {
    ensure(
        episode.priority_pass_offset_v1()?.is_some(),
        "pass offset marks need priority_pass_offset",
    )?;
    let mut session = episode_session_v1(episode, &episode.configurations()?)?;
    restore_reset_cut_v1(&mut session, episode)?;
    for row in decisions {
        let FastActorResponseV1::Decision(d) = session.current_response() else {
            return Err("pass offset replay reaches a terminal before the last decision".into());
        };
        ensure(
            d.step == row.step && seat(d.acting_player) == row.actor,
            "pass offset replay decision differs from the record",
        )?;
        ensure(
            session.priority_pass_window_v1()? == row.pass_offset_action,
            "pass offset mark differs from the replayed new priority window",
        )?;
        session
            .step(d.episode_id, d.step, row.selected)
            .map_err(err)?;
    }
    match session.current_response() {
        FastActorResponseV1::Terminal(replayed) => ensure(
            replayed == *terminal,
            "pass offset replay ends at another terminal than the recorded one",
        ),
        FastActorResponseV1::Decision(_) => {
            Err("pass offset replay continues past the last decision".into())
        }
    }
}

/// An episode with `opening` records its opening exactly once, with the
/// episode's modes; every other episode records none.
fn validate_opening_record_v1(
    episode: &ExpandedEpisodeV1,
    record: Option<&PauperOpeningRecordV1>,
) -> Result<(), String> {
    match (episode.opening, episode.mulligan_modes, record) {
        (None, None, None) => Ok(()),
        (Some(opening), Some(modes), Some(record)) => ensure(
            record.opening == opening
                && record.seats.iter().zip(modes).all(|(seat, mode)| {
                    seat.mode == mode
                        && seat.mulligans_taken <= 7
                        && u16::from(seat.kept_hand_size) + u16::from(seat.mulligans_taken) == 7
                        && seat.forced_zero_card_keep == (seat.mulligans_taken == 7)
                        && (mode == PauperMulliganModeV1::Learned
                            || (seat.mulligans_taken == 0 && seat.exposed_pregame_decisions == 0))
                }),
            "opening record differs from the episode's opening",
        ),
        _ => Err("opening record differs from the episode's opening".into()),
    }
}

/// Legacy-sampler record validation, unchanged for every existing caller.
#[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
fn validate_episode_records_v1(
    episode: &ExpandedEpisodeV1,
    configuration_sha256: &[String; 2],
    decisions: &[DecisionRecordV1],
    terminal: &RlSessionTerminalV1,
) -> Result<(), String> {
    validate_episode_records_with_learner_sampler_v1(
        episode,
        configuration_sha256,
        decisions,
        terminal,
        None,
    )
}

/// Rows the learner policy sampled carry `learner_sampler` (every width);
/// opponent rows keep the legacy width rule. Each row is replayed with the
/// sampler its identity names, from one draw of the acting seat's stream.
fn validate_episode_records_with_learner_sampler_v1(
    episode: &ExpandedEpisodeV1,
    configuration_sha256: &[String; 2],
    decisions: &[DecisionRecordV1],
    terminal: &RlSessionTerminalV1,
    learner_sampler: Option<&str>,
) -> Result<(), String> {
    validate_episode_records_with_search_v1(
        episode.configurations()?,
        episode,
        configuration_sha256,
        decisions,
        terminal,
        learner_sampler,
        None,
    )
}

/// How the validator replays a row after its seat's kind check passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SeatRowDrawV1 {
    /// Chosen without the seat stream (the D3 wrapper): no draw.
    #[cfg(any(test, feature = "experimental-burn-net8-packed-cuda-v1"))]
    None,
    /// Sampled from the stored logits: one draw, as for any ordinary row.
    Logits,
    /// V3 forced singleton, unscored: one draw over a single logit, action 0.
    Singleton,
}

/// A seat row check, called in order for each row of the hooked seat.
type SeatRowCheckV1<'a> = &'a mut dyn FnMut(&DecisionRecordV1) -> Result<SeatRowDrawV1, String>;

/// `search` names the physical seat and its record check. The hook chooses
/// no draw (D3), a legacy logits draw, or one unscored singleton draw.
/// Unhooked learner rows use the recorded learner sampler; other rows use
/// the legacy width rule. A hooked learner cannot also name a learner sampler.
fn validate_episode_records_with_search_v1(
    configs: [DeckConfigurationV1; 2],
    episode: &ExpandedEpisodeV1,
    configuration_sha256: &[String; 2],
    decisions: &[DecisionRecordV1],
    terminal: &RlSessionTerminalV1,
    learner_sampler: Option<&str>,
    mut search: Option<(u8, SeatRowCheckV1<'_>)>,
) -> Result<(), String> {
    ensure(
        learner_sampler.is_none_or(|identity| identity == UNCLAMPED_SOFTMAX_SAMPLER_VERSION_V1),
        "unsupported learner collection sampler",
    )?;
    ensure(
        search.as_ref().is_none_or(|(seat, _)| {
            *seat < 2 && !(learner_sampler.is_some() && *seat == episode.learner_seat)
        }),
        "hooked seat conflicts with learner collection sampler or is invalid",
    )?;
    ensure(
        *configuration_sha256 == configs.each_ref().map(|c| hex(&c.mainboard_sha256_v1())),
        "selected deck hash differs",
    )?;
    ensure(
        terminal.terminal_classification == TerminalClassificationV1::Natural,
        "incomplete or halted trajectory",
    )?;
    ensure(
        terminal.terminal_code == TerminalSafeCodeV2::NaturalGameOver
            && terminal_tuple_is_valid_v1(
                terminal.terminal_outcome,
                terminal.terminal_classification,
                terminal.winner,
                terminal.terminal_reward,
            ),
        "terminal outcome, code and reward disagree",
    )?;
    ensure(
        terminal.schema_version == RL_SESSION_SCHEMA_VERSION && terminal.episode_id == 1,
        "terminal schema or episode binding differs",
    )?;
    ensure(
        terminal.deck_ids == episode.selected.each_ref().map(|d| d.label.clone())
            && terminal.deck_hashes
                == configs
                    .each_ref()
                    .map(|c| explicit_deck_hash_v1(c.mainboard())),
        "terminal deck binding differs",
    )?;
    // A reset episode records only its suffix: steps and physical decisions
    // continue from the starting history's counts.
    let (step_offset, physical_offset) = episode.reset_offsets_v1();
    ensure(
        terminal.policy_step_count == step_offset + decisions.len() as u64 && !decisions.is_empty(),
        "trajectory step count differs",
    )?;
    let expected_rewards = match terminal.winner {
        Some(PlayerSeatV1::P0) => [1, -1],
        Some(PlayerSeatV1::P1) => [-1, 1],
        None => [0, 0],
    };
    ensure(
        terminal.terminal_reward == expected_rewards,
        "terminal rewards contradict winner",
    )?;
    // The priority pass offset (`priority_pass_offset_v1`): a marked row was
    // drawn from its offset logits with the unclamped sampler. Whether each
    // mark names a new window is checked by `validate_pass_offset_marks_v1`.
    let pass_offset = episode.priority_pass_offset_v1()?;
    let mut physical = physical_offset;
    let mut index = 0usize;
    let mut rng = paired_policy_seeds_v1(episode.seed).map(SplitMix64::seed);
    let mut sampler = WideCategoricalScratchV1::default();
    let mut unclamped = UnclampedSoftmaxScratchV1::default();
    while index < decisions.len() {
        let first = &decisions[index];
        ensure(
            first.physical_decision_id == physical
                && first.substep_index == 0
                && first.substep_count > 0
                && first.actor < 2,
            "invalid physical decision start",
        )?;
        let end = index
            .checked_add(first.substep_count as usize)
            .ok_or("group length overflow")?;
        ensure(end <= decisions.len(), "truncated physical decision")?;
        for (substep, row) in decisions[index..end].iter().enumerate() {
            ensure(
                row.step == step_offset + (index + substep) as u64
                    && row.physical_decision_id == physical
                    && row.substep_count == first.substep_count
                    && row.substep_index == substep as u32
                    && row.actor == first.actor,
                "physical decision grouping or step sequence differs",
            )?;
            ensure(
                pass_offset.is_some() || row.pass_offset_action.is_none(),
                "a decision marks a pass offset row without priority_pass_offset",
            )?;
            let captured = |row: &DecisionRecordV1| {
                ensure(
                    !row.logits.is_empty()
                        && (row.selected as usize) < row.logits.len()
                        && f32::from_bits(row.value).is_finite()
                        && row.logits.iter().all(|v| f32::from_bits(*v).is_finite()),
                    "invalid captured outputs",
                )
            };
            let mut use_unclamped = false;
            let draw = match search.as_mut().filter(|(seat, _)| *seat == row.actor) {
                Some((_, check)) => {
                    let draw = check(row)?;
                    if draw != SeatRowDrawV1::Singleton {
                        captured(row)?;
                    }
                    draw
                }
                None => {
                    captured(row)?;
                    let learner_policy_row =
                        episode.opponent.is_none() || row.actor == episode.learner_seat;
                    let expected_identity = learner_sampler
                        .filter(|_| learner_policy_row)
                        .or_else(|| decision_sampler_identity_v1(row.logits.len()));
                    ensure(
                        row.sampler_identity.as_deref() == expected_identity,
                        "stored decision sampler identity differs from action width",
                    )?;
                    use_unclamped = expected_identity == Some(UNCLAMPED_SOFTMAX_SAMPLER_VERSION_V1);
                    SeatRowDrawV1::Logits
                }
            };
            let logits = match draw {
                #[cfg(any(test, feature = "experimental-burn-net8-packed-cuda-v1"))]
                SeatRowDrawV1::None => continue,
                SeatRowDrawV1::Logits => {
                    let raw = floats(&row.logits);
                    // The London keep offset (`london_keep_offset_v1`): the
                    // draw was made from the offset logits; the stored
                    // logits stay raw.
                    // An adjusted row was drawn from the unclamped sampler.
                    let kept = match episode
                        .london_keep_offset
                        .map(london_keep_offset_v1::LondonKeepOffsetV1::resolve_v1)
                        .transpose()?
                    {
                        Some(offset) => {
                            let tensor = row.tensor.tensor();
                            match london_keep_offset_v1::offset_logits_v1(
                                &raw,
                                &tensor.state,
                                &tensor.action_features,
                                &offset,
                            )? {
                                Some(adjusted) => {
                                    use_unclamped = true;
                                    adjusted
                                }
                                None => raw,
                            }
                        }
                        None => raw,
                    };
                    // Then the priority pass offset, as collection applies
                    // them (`priority_pass_offset_v1`).
                    match (row.pass_offset_action, pass_offset) {
                        (Some(pass_row), Some(offset)) => {
                            use_unclamped = true;
                            priority_pass_offset_v1::pass_offset_logits_v1(&kept, pass_row, offset)?
                        }
                        _ => kept,
                    }
                }
                SeatRowDrawV1::Singleton => {
                    ensure(
                        row.pass_offset_action.is_none(),
                        "an unscored singleton row marks a pass offset row",
                    )?;
                    vec![0.0]
                }
            };
            let bits = rng[row.actor as usize].next_u64();
            let selected = if use_unclamped {
                unclamped.sample(&logits, bits).map_err(err)?
            } else {
                sampler.sample(&logits, bits).map_err(err)?
            };
            ensure(
                selected == row.selected as usize,
                "stored action differs from recorded behavior sampler",
            )?;
        }
        physical += 1;
        index = end;
    }
    ensure(
        physical == terminal.physical_decision_count,
        "terminal physical count differs",
    )
}

/// `(terminal_return, episode_ordinal, rows)`. `episode_ordinal` is this
/// update's own 0-based episode index (position in the caller's `episodes`
/// slice, not a global or cross-update identity): the episode-boundary
/// marker both preparation paths compute and, before this change, discarded
/// (`TRAINING-SIGNAL-DESIGN-001.md` section 2). Groups sharing one episode
/// are always contiguous and in time order in the flat lists both paths
/// return, so a change in `episode_ordinal` between adjacent groups (or the
/// end of the list) is exactly an episode boundary; nothing downstream may
/// rely on its absolute value.
type LearnerTensorGroupV1<'a> = (
    i8,
    usize,
    Vec<(&'a DecisionRecordV1, NativeFlatDecisionTensorV2)>,
);

/// The trajectory's own recorded whole-pair generation, never a caller flag.
/// `validate_trajectory` (called by every caller of this) already proved the
/// identity resolves (`trajectory_contract_v1`), so a converted V4 identity
/// dispatches as V4; anything that does not resolve here is the V3 pair.
fn trajectory_generation_v1(t: &ExpandedTrajectoryV1) -> FreshLineageGenerationV1 {
    trajectory_contract_v1(t).map_or(FreshLineageGenerationV1::V3, |contract| contract.generation)
}

/// The trajectory's validated identity and input contract
/// (`no_state_digest_v1::resolve_contract_v1`).
fn trajectory_contract_v1(
    t: &ExpandedTrajectoryV1,
) -> Result<no_state_digest_v1::ResolvedContractV1, String> {
    no_state_digest_v1::resolve_contract_v1(
        &t.feature_contract_digest,
        &t.feature_encoding_digest,
        &t.card_db_hash,
        t.input_contract.as_ref(),
    )
}

/// A `NativeEncodedDecisionViewV1` over the shared common tensor, stamped
/// with exactly the compiled V3 or V4 schema for `generation`. Avoids
/// needing a `NativeFlatDecisionTensorV3`/`V4` wrapper (and the temporary
/// lifetime that would force) just to pick a schema: the wrapper and the
/// generic tensor share the identical field layout, so this reads directly
/// off the generic tensor's own fields.
pub(crate) fn encoded_decision_view_generic_v1(
    t: &NativeFlatDecisionTensorV2,
    generation: FreshLineageGenerationV1,
) -> crate::native_policy_value_net_v1::NativeEncodedDecisionViewV1<'_> {
    let schema = match generation {
        FreshLineageGenerationV1::V3 => crate::native_flat_tensorizer_v3::schema_v3(),
        FreshLineageGenerationV1::V4 => crate::native_flat_tensorizer_v4::schema_v4(),
    };
    crate::native_policy_value_net_v1::NativeEncodedDecisionViewV1::from_slices_unvalidated(
        schema,
        &t.state,
        &t.object_features,
        &t.object_card_ids,
        &t.object_groups,
        &t.object_node_ids,
        &t.edge_features,
        &t.edge_source_indices,
        &t.edge_target_indices,
        &t.action_features,
        &t.action_ref_features,
        &t.action_ref_card_ids,
        &t.action_ref_action_indices,
        &t.action_ref_node_indices,
    )
}

/// Validate every stored actor-visible forward before returning learner-only
/// physical decisions. Opponent tensors never enter the optimizer input.
/// Dispatches the replay/verification score call on the trajectory's own
/// recorded generation (`trajectory_generation_v1`), never a caller flag.
fn replay_learner_groups_v1<'a>(
    episode_ordinal: usize,
    t: &'a ExpandedTrajectoryV1,
    learner: &FrozenPlayPolicyV1,
    opponent: Option<&FrozenPlayPolicyV1>,
) -> Result<Vec<LearnerTensorGroupV1<'a>>, String> {
    validate_trajectory(t)?;
    ensure(
        t.episode.opponent.is_some() == opponent.is_some(),
        "opponent replay source missing",
    )?;
    let contract = trajectory_contract_v1(t)?;
    contract.require_policy_contract_v1(learner)?;
    if let Some(opponent) = opponent {
        ensure(
            opponent.input_contract_v1() == learner.input_contract_v1(),
            "learner and opponent use different no-state-digest contracts",
        )?;
    }
    let generation = contract.generation;
    let mut groups = Vec::new();
    let mut index = 0;
    while index < t.decisions.len() {
        let first = &t.decisions[index];
        let count = first.substep_count as usize;
        let mut group = Vec::new();
        for row in &t.decisions[index..index + count] {
            let common = row.tensor.tensor();
            let acting = if row.actor == t.episode.learner_seat {
                learner
            } else {
                opponent.unwrap_or(learner)
            };
            let output = acting.score_replay_tensor_v1(
                generation,
                common.clone(),
                &row.tensor.pairing_node_indices,
            )?;
            ensure(
                bits(&output.logits) == row.logits && output.value.to_bits() == row.value,
                "stored tensor does not reproduce rollout outputs",
            )?;
            if row.actor == t.episode.learner_seat {
                group.push((row, common));
            }
        }
        if !group.is_empty() {
            groups.push((
                t.terminal.terminal_reward[first.actor as usize] as i8,
                episode_ordinal,
                group,
            ));
        }
        index += count;
    }
    Ok(groups)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExpandedTrainingCommandV1 {
    ScoreSavedStates {
        source: ExpandedModelSourceV1,
        probes: Vec<exploration_probe_v1::SavedStateProbeV1>,
        membership_sha256: String,
        output_directory: PathBuf,
    },
    Collect {
        source: ExpandedModelSourceV1,
        episodes: Vec<ExpandedEpisodeV1>,
        /// Config-driven; default `0.0` (fatal on the first non-Natural
        /// terminal) keeps every existing config byte-identical on the wire
        /// and its collection behavior unchanged. See
        /// `collect_episode_tolerant_v1`.
        #[serde(default, skip_serializing_if = "is_zero_non_natural_fraction_v1")]
        max_non_natural_episode_fraction: f32,
        /// Learner collection sampler; omitted when legacy.
        #[serde(default, skip_serializing_if = "CollectionSamplerV1::is_legacy")]
        collection_sampler: CollectionSamplerV1,
        /// The run's training math (`training_math_v1`); omitted for the
        /// platform's libm, so every existing command keeps its bytes.
        #[serde(default, skip_serializing_if = "TrainingMathV1::is_platform_libm")]
        training_math: TrainingMathV1,
        /// EX1's collection hook; omitted when absent, so every existing
        /// command keeps its bytes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ex1: Option<ex1_collect_v1::Ex1CollectOptionsV1>,
        output_directory: PathBuf,
    },
    /// Explicit execution-only successor. The legacy Collect command and its
    /// serialized shape remain unchanged. Trajectories join in schedule order.
    CollectParallel {
        source: ExpandedModelSourceV1,
        episodes: Vec<ExpandedEpisodeV1>,
        workers: usize,
        #[serde(default, skip_serializing_if = "is_zero_non_natural_fraction_v1")]
        max_non_natural_episode_fraction: f32,
        /// Learner collection sampler; omitted when legacy.
        #[serde(default, skip_serializing_if = "CollectionSamplerV1::is_legacy")]
        collection_sampler: CollectionSamplerV1,
        /// The run's training math (`training_math_v1`); omitted for the
        /// platform's libm, so every existing command keeps its bytes.
        #[serde(default, skip_serializing_if = "TrainingMathV1::is_platform_libm")]
        training_math: TrainingMathV1,
        /// EX1's collection hook; omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ex1: Option<ex1_collect_v1::Ex1CollectOptionsV1>,
        /// The record envelope of the published trajectories
        /// (`record_envelope_v1`); omitted for the default (none), so every
        /// existing command keeps its bytes and publishes plain JSON.
        #[serde(default, skip_serializing_if = "RecordEnvelopeV1::is_none")]
        record_envelope: RecordEnvelopeV1,
        /// A pooled collection's shard (`pooled_collection_v1`): the slice's
        /// schedule position. Files and ledger slots then carry schedule
        /// indices and the non-natural cap is left to the merge. Omitted for
        /// a whole collection, so every existing command keeps its bytes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shard: Option<pooled_collection_v1::CollectionShardV1>,
        output_directory: PathBuf,
    },
    Update {
        source: ExpandedModelSourceV1,
        trajectories: Vec<PinnedFileV1>,
        learning_rate: f32,
        value_coefficient: f32,
        #[serde(default, skip_serializing_if = "ExpandedUpdateBackendV1::is_cpu")]
        update_backend: ExpandedUpdateBackendV1,
        /// Config-driven; default `Sequential` keeps every existing config and
        /// the V3 lineage byte-identical. See `UpdateBackwardExecutionV1`.
        #[serde(
            default,
            skip_serializing_if = "UpdateBackwardExecutionV1::is_sequential"
        )]
        update_backward_execution: UpdateBackwardExecutionV1,
        /// Config-driven; default `TerminalReinforceValueV3` keeps every
        /// existing config, checkpoint and golden byte-identical. See
        /// `ExpandedLossSelectionV1`.
        #[serde(
            default,
            skip_serializing_if = "ExpandedLossSelectionV1::is_terminal_reinforce_value_v3"
        )]
        loss_selection: ExpandedLossSelectionV1,
        /// G115 line (b) options (head-only optimizer mask); omitted when
        /// absent, so every existing command keeps its bytes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_b: Option<LineBUpdateOptionsV1>,
        /// The run's training math (`training_math_v1`); omitted for the
        /// platform's libm, so every existing command keeps its bytes.
        #[serde(default, skip_serializing_if = "TrainingMathV1::is_platform_libm")]
        training_math: TrainingMathV1,
        /// The checkpoint record format (`checkpoint_container_v1`); omitted
        /// for the default (`auto`: the container where the writer's scope
        /// gate admits the checkpoint, v1 JSON otherwise), so every command
        /// written before the default switch keeps its bytes.
        #[serde(default, skip_serializing_if = "CheckpointRecordFormatV1::is_auto")]
        record_format: CheckpointRecordFormatV1,
        output_directory: PathBuf,
    },
    /// Explicit execution-only preparation. The old Update wire shape and
    /// sequential reference remain unchanged; backward and Adam are identical.
    UpdatePrepared {
        source: ExpandedModelSourceV1,
        trajectories: Vec<PinnedFileV1>,
        learning_rate: f32,
        value_coefficient: f32,
        #[serde(default, skip_serializing_if = "ExpandedUpdateBackendV1::is_cpu")]
        update_backend: ExpandedUpdateBackendV1,
        #[serde(
            default,
            skip_serializing_if = "UpdateBackwardExecutionV1::is_sequential"
        )]
        update_backward_execution: UpdateBackwardExecutionV1,
        #[serde(
            default,
            skip_serializing_if = "ExpandedLossSelectionV1::is_terminal_reinforce_value_v3"
        )]
        loss_selection: ExpandedLossSelectionV1,
        preparation_workers: usize,
        /// Decoded tensor payload bound for this prepared update in MiB;
        /// absent means the historical 256 (byte-identical wire for every
        /// existing command). See `ordered_update_preparation`.
        #[serde(
            default = "default_max_prepared_tensor_mebibytes",
            skip_serializing_if = "is_default_max_prepared_tensor_mebibytes"
        )]
        max_prepared_tensor_mebibytes: usize,
        /// Trajectory batch bound for this prepared update in MiB (record
        /// bytes, decompressed for sealed files); absent means the historical
        /// 512 (byte-identical wire for every existing command). See
        /// `ordered_update_preparation`.
        #[serde(
            default = "default_max_trajectory_batch_mebibytes",
            skip_serializing_if = "is_default_max_trajectory_batch_mebibytes"
        )]
        max_trajectory_batch_mebibytes: usize,
        /// G115 line (b) options (head-only optimizer mask); omitted when
        /// absent, so every existing command keeps its bytes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_b: Option<LineBUpdateOptionsV1>,
        /// The run's training math (`training_math_v1`); omitted for the
        /// platform's libm, so every existing command keeps its bytes.
        #[serde(default, skip_serializing_if = "TrainingMathV1::is_platform_libm")]
        training_math: TrainingMathV1,
        /// The checkpoint record format (`checkpoint_container_v1`); omitted
        /// for the default (`auto`: the container where the writer's scope
        /// gate admits the checkpoint, v1 JSON otherwise), so every command
        /// written before the default switch keeps its bytes.
        #[serde(default, skip_serializing_if = "CheckpointRecordFormatV1::is_auto")]
        record_format: CheckpointRecordFormatV1,
        /// The record envelope of the published checkpoint
        /// (`record_envelope_v1`); omitted for the default (none), so every
        /// existing command keeps its bytes and publishes the plain record.
        #[serde(default, skip_serializing_if = "RecordEnvelopeV1::is_none")]
        record_envelope: RecordEnvelopeV1,
        output_directory: PathBuf,
    },
    /// Separate E policy supervision, full Adam and unchanged sampler.
    ESupportedUpdate {
        source: ExpandedModelSourceV1,
        trajectories: Vec<PinnedFileV1>,
        learning_rate: f32,
        value_coefficient: f32,
        loss_selection: ExpandedLossSelectionV1,
        teacher: ESupportedTeacherOptionsV1,
        output_directory: PathBuf,
    },
    /// SQ1 soft rollout-Q supervision (collab LANES/soft-q-teaching-20261018):
    /// ordinary CPU GAE with full Adam and the unchanged sampler.
    SoftQUpdate {
        source: ExpandedModelSourceV1,
        trajectories: Vec<PinnedFileV1>,
        learning_rate: f32,
        value_coefficient: f32,
        loss_selection: ExpandedLossSelectionV1,
        teacher: SoftQTeacherOptionsV1,
        output_directory: PathBuf,
    },
    /// TP1 Stage B searched-game targets (collab
    /// LANES/teacher-price-20261019, STAGE-B.md): ordinary CPU GAE with full
    /// Adam plus off-batch forward-KL rows from one packet.
    SearchTargetsUpdate {
        source: ExpandedModelSourceV1,
        trajectories: Vec<PinnedFileV1>,
        learning_rate: f32,
        value_coefficient: f32,
        loss_selection: ExpandedLossSelectionV1,
        targets: SearchTargetsOptionsV1,
        output_directory: PathBuf,
    },
    /// EX1 (collab LANES/spy-primary-direction-20261028): ordinary CPU GAE
    /// with full Adam plus forward-KL rows from the collection hook's
    /// records of this update's own episodes (`ex1_update_v1`).
    Ex1Update {
        source: ExpandedModelSourceV1,
        trajectories: Vec<PinnedFileV1>,
        learning_rate: f32,
        value_coefficient: f32,
        loss_selection: ExpandedLossSelectionV1,
        ex1: ex1_update_v1::Ex1UpdateOptionsV1,
        output_directory: PathBuf,
    },
    /// SQ1's target diagnostic (design section 6.1): construction and
    /// independent assessment censuses at each case's root.
    SoftQDiagnostic {
        parent: ExpandedModelSourceV1,
        prior_deck_indices: Vec<usize>,
        teacher_workers: usize,
        cases: Vec<SoftQDiagnosticCaseV1>,
        output_directory: PathBuf,
    },
    /// Fixed-probe readout of E targets for one source (no update or search).
    ESupportedProbeScore {
        source: ExpandedModelSourceV1,
        probes: Vec<e_supported_teacher_v1::ESupportedProbeV1>,
        output_directory: PathBuf,
    },
    /// Teacher diagnostic at fixed probes: the bound E choice against the
    /// parent's sampled raw choice under identical frozen plain continuation
    /// on fresh lawful worlds (no search, reset, update or checkpoint).
    ESupportedTeacherDiagnostic {
        teacher: ExpandedModelSourceV1,
        prior_deck_indices: Vec<usize>,
        worlds_per_probe: u64,
        max_transitions: u64,
        probes: Vec<e_supported_teacher_v1::ETeacherDiagnosticProbeV1>,
        output_directory: PathBuf,
    },
    /// Line (b) end-of-run head distance between a treatment and its matched
    /// control (proposal 12:51); reads both sources, writes nothing.
    LineBHeadDistance {
        treatment: ExpandedModelSourceV1,
        control: ExpandedModelSourceV1,
    },
    /// Spy archive distillation: replays one lineage's archived E search
    /// games and banks the parent's training input at every supported tree
    /// choice (collab LANES/spy-archive-distillation-20261013).
    ArchiveDistillationBank {
        parent: ExpandedModelSourceV1,
        lineage: String,
        games: PinnedFileV1,
        /// The raw archive files `games` was built from.
        sources: Vec<PinnedFileV1>,
        output_directory: PathBuf,
    },
    /// Spy archive distillation phase 1: auxiliary-only steps from the
    /// parent, writing checkpoints under their own loss identity.
    ArchiveDistillationPhase1 {
        parent: ExpandedModelSourceV1,
        lineage: String,
        arm: archive_distillation_v1::ArchiveDistillationArmV1,
        games: PinnedFileV1,
        bank: PinnedFileV1,
        anchor: archive_distillation_v1::ArchiveDistillationAnchorV1,
        /// A G3 reproduction rerun's stop step; omitted for a full run.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_after_steps: Option<u64>,
        /// Checks every input and the anchor pre-flight, then stops.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        dry_run: bool,
        /// One cell of the U collapse diagnostic; omitted for the screen's
        /// frozen recipe.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        options: Option<archive_distillation_v1::ArchiveDistillationOptionsV1>,
        /// Prospective scorer-only updates; omission preserves full-network steps.
        #[serde(
            default,
            skip_serializing_if = "crate::native_policy_train_step_v1::ArchiveDistillationUpdateScopeV1::is_full_network_v1"
        )]
        update_scope: crate::native_policy_train_step_v1::ArchiveDistillationUpdateScopeV1,
        output_directory: PathBuf,
    },
    /// Spy archive distillation fit check: forward-only readouts of each
    /// candidate on the banks, the held-out anchor and the offer set.
    ArchiveDistillationProbe {
        parent: ExpandedModelSourceV1,
        lineage: String,
        candidates: Vec<archive_distillation_v1::ArchiveDistillationCandidateV1>,
        banks: Vec<archive_distillation_v1::ArchiveDistillationProbeBankV1>,
        anchor: archive_distillation_v1::ArchiveDistillationAnchorV1,
        offers: Vec<PinnedFileV1>,
        /// SD1's search-evidence keep-set files (training and held-out
        /// games), both keyed to the training bank. Some adds each
        /// candidate's evidence fit and its held-out anchor readings over
        /// all decks, the non-Spy decks and each deck; omission keeps every
        /// prior output byte.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        evidence: Option<archive_distillation_v1::ArchiveDistillationProbeEvidenceV1>,
        /// With `evidence`, also writes each candidate's raw logit bits and
        /// deployed probabilities at every evidence row (TV1's D1 scoring,
        /// collab LANES/target-validity-20261017). Off keeps every prior
        /// output byte.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        evidence_logits: bool,
        output_directory: PathBuf,
    },
    /// Spy line retention trace (collab LANES/spy-line-retention-20261015):
    /// one completed run's update-by-update GAE credit, checked against its
    /// update records, and the Spy learner's line menus. Trains nothing.
    LineRetentionTrace {
        /// The run's `run.json` manifest.
        run: PinnedFileV1,
        /// The same run's `completion.json`.
        completion: PinnedFileV1,
        output_directory: PathBuf,
    },
}

pub fn execute_v1(command: ExpandedTrainingCommandV1) -> Result<Value, String> {
    match command {
        ExpandedTrainingCommandV1::ESupportedUpdate {
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            loss_selection,
            teacher,
            output_directory,
        } => execute_update_v1(
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            ExpandedUpdateBackendV1::Cpu,
            UpdateBackwardExecutionV1::Sequential,
            loss_selection,
            output_directory,
            None,
            DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES,
            MAX_BATCH_BYTES,
            None,
            Some(teacher),
            None,
            TrainingMathV1::PlatformLibm,
            CheckpointRecordFormatV1::V1,
            RecordEnvelopeV1::None,
        ),
        ExpandedTrainingCommandV1::SoftQUpdate {
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            loss_selection,
            teacher,
            output_directory,
        } => execute_update_v1(
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            ExpandedUpdateBackendV1::Cpu,
            UpdateBackwardExecutionV1::Sequential,
            loss_selection,
            output_directory,
            None,
            DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES,
            MAX_BATCH_BYTES,
            None,
            None,
            Some(teacher),
            TrainingMathV1::PlatformLibm,
            CheckpointRecordFormatV1::V1,
            RecordEnvelopeV1::None,
        ),
        ExpandedTrainingCommandV1::SearchTargetsUpdate {
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            loss_selection,
            targets,
            output_directory,
        } => execute_update_inner_v1(
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            ExpandedUpdateBackendV1::Cpu,
            UpdateBackwardExecutionV1::Sequential,
            loss_selection,
            output_directory,
            None,
            DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES,
            MAX_BATCH_BYTES,
            None,
            None,
            None,
            Some(targets),
            None,
            TrainingMathV1::PlatformLibm,
            CheckpointRecordFormatV1::V1,
            RecordEnvelopeV1::None,
            None,
        ),
        ExpandedTrainingCommandV1::Ex1Update {
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            loss_selection,
            ex1,
            output_directory,
        } => execute_update_inner_v1(
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            ExpandedUpdateBackendV1::Cpu,
            UpdateBackwardExecutionV1::Sequential,
            loss_selection,
            output_directory,
            None,
            DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES,
            MAX_BATCH_BYTES,
            None,
            None,
            None,
            None,
            Some(ex1),
            TrainingMathV1::PlatformLibm,
            CheckpointRecordFormatV1::V1,
            RecordEnvelopeV1::None,
            None,
        ),
        ExpandedTrainingCommandV1::SoftQDiagnostic {
            parent,
            prior_deck_indices,
            teacher_workers,
            cases,
            output_directory,
        } => soft_q_teacher_v1::diagnostic(
            &parent,
            &prior_deck_indices,
            teacher_workers,
            &cases,
            &output_directory,
        ),

        ExpandedTrainingCommandV1::ScoreSavedStates {
            source,
            probes,
            membership_sha256,
            output_directory,
        } => exploration_probe_v1::score_v1(source, probes, membership_sha256, output_directory),
        ExpandedTrainingCommandV1::ESupportedProbeScore {
            source,
            probes,
            output_directory,
        } => e_supported_teacher_v1::probe_score(&source, &probes, &output_directory),
        ExpandedTrainingCommandV1::ESupportedTeacherDiagnostic {
            teacher,
            prior_deck_indices,
            worlds_per_probe,
            max_transitions,
            probes,
            output_directory,
        } => e_supported_teacher_v1::teacher_diagnostic(
            &teacher,
            &prior_deck_indices,
            worlds_per_probe,
            max_transitions,
            &probes,
            &output_directory,
        ),
        ExpandedTrainingCommandV1::LineBHeadDistance { treatment, control } => {
            line_b_teacher_packet_v1::line_b_head_distance_v1(&treatment, &control)
        }
        ExpandedTrainingCommandV1::ArchiveDistillationBank {
            parent,
            lineage,
            games,
            sources,
            output_directory,
        } => archive_distillation_v1::bank_v1(parent, lineage, games, sources, output_directory),
        ExpandedTrainingCommandV1::ArchiveDistillationPhase1 {
            parent,
            lineage,
            arm,
            games,
            bank,
            anchor,
            stop_after_steps,
            dry_run,
            options,
            update_scope,
            output_directory,
        } => archive_distillation_v1::phase1_v1(
            parent,
            lineage,
            arm,
            games,
            bank,
            anchor,
            stop_after_steps,
            dry_run,
            options,
            update_scope,
            output_directory,
        ),
        ExpandedTrainingCommandV1::ArchiveDistillationProbe {
            parent,
            lineage,
            candidates,
            banks,
            anchor,
            offers,
            evidence,
            evidence_logits,
            output_directory,
        } => archive_distillation_v1::probe_v1(
            parent,
            lineage,
            candidates,
            banks,
            anchor,
            offers,
            evidence,
            evidence_logits,
            output_directory,
        ),
        ExpandedTrainingCommandV1::LineRetentionTrace {
            run,
            completion,
            output_directory,
        } => archive_distillation_v1::retention_trace_v1(run, completion, output_directory),
        ExpandedTrainingCommandV1::CollectParallel {
            source,
            episodes,
            workers,
            max_non_natural_episode_fraction,
            collection_sampler,
            training_math,
            ex1,
            record_envelope,
            shard,
            output_directory,
        } => phase1_parallel_collection::collect_parallel_v1(
            source,
            episodes,
            workers,
            max_non_natural_episode_fraction,
            collection_sampler,
            training_math,
            ex1,
            record_envelope,
            shard,
            output_directory,
        ),
        ExpandedTrainingCommandV1::Collect {
            source,
            episodes,
            max_non_natural_episode_fraction,
            collection_sampler,
            training_math,
            ex1,
            output_directory,
        } => {
            // Serial collection plays on this thread: its policy forwards use
            // the exact GPU service too when the run installed one (same
            // bits), as the parallel collector threads do.
            #[cfg(feature = "gpu-exact-v1")]
            let _gpu = crate::gpu_exact_v1::service::enter_collector_v1();
            let collection_started = std::time::Instant::now();
            ensure(
                !episodes.is_empty() && episodes.len() <= 1024,
                "invalid collection size",
            )?;
            validate_max_non_natural_episode_fraction_v1(max_non_natural_episode_fraction)?;
            let mut ids = BTreeSet::new();
            for episode in &episodes {
                episode.configurations()?;
                ensure(ids.insert(&episode.id), "duplicate episode id")?;
            }
            let (mut policy, learner, state_hash) = if source.s_learner.is_some() {
                ensure(
                    episodes
                        .iter()
                        .all(|episode| episode.london_keep_offset.is_none()),
                    "an S learner collection refuses the London keep offset",
                )?;
                refuse_priority_pass_offset_v1(&episodes, "an S learner collection")?;
                s_learner_v1::collection_learner_v1(&source, training_math, collection_sampler)?
            } else if source.w_learner.is_some() {
                ensure(
                    ex1.is_none(),
                    "a wide learner refuses EX1 and W5 search collection",
                )?;
                w_learner_v1::collection_learner_v1(&source, training_math, collection_sampler)?
            } else {
                let (mut policy, mut state, transfer) = initialize_with_transfer_context(&source)?;
                if let Some(context) = &transfer {
                    context.validate_batch(&episodes)?;
                }
                bind_training_math_v1(
                    &source,
                    transfer.as_ref(),
                    training_math,
                    &mut policy,
                    &mut state,
                )?;
                collection_sampler.apply_to_learner_v1(&mut policy);
                let state_hash = hex(&state.state_sha256_v1().map_err(err)?);
                let learner = ExpandedSeatBehaviorV1 {
                    source: source.clone(),
                    identity: inference_identity_with_state_sha256_v1(
                        &source,
                        &policy,
                        &state,
                        state_hash.clone(),
                    ),
                };
                (policy, learner, state_hash)
            };
            let input_contract = no_state_digest_v1::policy_contract_record_v1(&policy)?;
            let verified_sources = verify_collection_opponent_sources_v1(&episodes)?;
            let mut opponent_cache = OpponentCacheV1::for_collection(verified_sources)
                .with_training_math_v1(training_math);
            let initialization_seconds = collection_started.elapsed().as_secs_f64();
            fs::create_dir(&output_directory).map_err(err)?;
            let mut outputs = Vec::new();
            let mut ex1_outputs = Vec::new();
            let mut ledger = Vec::new();
            // IIFE: the loop body needs `?` for ordinary per-episode errors,
            // but a non-Natural terminal (see `collect_episode_tolerant_v1`)
            // must still let the ledger gathered so far reach disk before the
            // command as a whole fails, so the loop's outcome is captured
            // here rather than propagated directly out of the match arm.
            let collection_result: Result<(), String> = (|| {
                for (index, episode) in episodes.iter().enumerate() {
                    eprintln!(
                        "collect episode {}/{} {}",
                        index + 1,
                        episodes.len(),
                        episode.id
                    );
                    let opponent = episode
                        .opponent
                        .as_ref()
                        .map(|s| opponent_cache.load(s))
                        .transpose()?;
                    let (trajectory, entries, ex1_record) = collect_episode_tolerant_v1(
                        &mut policy,
                        &learner,
                        opponent,
                        episode,
                        index,
                        max_non_natural_episode_fraction,
                        ex1.as_ref(),
                    )
                    .map_err(|(collection_error, entries)| {
                        ledger.extend(entries);
                        collection_error
                    })?;
                    ledger.extend(entries);
                    let name = format!("episode-{index:04}.json");
                    outputs.push(publish_json(&output_directory, &name, &trajectory)?);
                    if let Some(record) = ex1_record {
                        let name = format!("ex1-{index:04}.json");
                        ex1_outputs.push(publish_json(&output_directory, &name, &record)?);
                    }
                }
                Ok(())
            })();
            let failed_slots: BTreeSet<usize> = ledger.iter().map(|entry| entry.slot).collect();
            let failed_fraction = failed_slots.len() as f32 / episodes.len() as f32;
            let non_natural_ledger_pin = if max_non_natural_episode_fraction > 0.0 {
                let document = NonNaturalLedgerV1 {
                    schema: NON_NATURAL_LEDGER_SCHEMA_V1.into(),
                    entries: ledger,
                };
                Some(publish_json(
                    &output_directory,
                    "non-natural.json",
                    &document,
                )?)
            } else {
                None
            };
            collection_result?;
            if max_non_natural_episode_fraction > 0.0 {
                ensure(
                    failed_fraction <= max_non_natural_episode_fraction,
                    &format!(
                        "non-natural episode fraction {failed_fraction} exceeds the configured \
                         maximum {max_non_natural_episode_fraction}"
                    ),
                )?;
            }
            let mut result = json!({"schema":"mtg-kernel-expanded-deck-collection/v1", "complete":true, "source": source, "behavior_state_sha256": state_hash, "trajectories": outputs,
                "collection_elapsed_seconds":collection_started.elapsed().as_secs_f64(),
                "collection_initialization_seconds":initialization_seconds});
            collection_sampler.record_v1(&mut result);
            training_math.record_v1(&mut result);
            if let Some(record) = &input_contract {
                result["input_contract"] = json!(record);
            }
            if let Some(pin) = non_natural_ledger_pin {
                result["non_natural_ledger"] = json!(pin);
            }
            if let Some(options) = &ex1 {
                result["ex1"] = json!({"options":options,"episodes":ex1_outputs});
            }
            publish_json(&output_directory, "collection.json", &result)?;
            Ok(result)
        }
        ExpandedTrainingCommandV1::Update {
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            update_backend,
            update_backward_execution,
            loss_selection,
            line_b,
            training_math,
            record_format,
            output_directory,
        } => execute_update_v1(
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            update_backend,
            update_backward_execution,
            loss_selection,
            output_directory,
            None,
            DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES,
            MAX_BATCH_BYTES,
            line_b,
            None,
            None,
            training_math,
            record_format,
            RecordEnvelopeV1::None,
        ),
        ExpandedTrainingCommandV1::UpdatePrepared {
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            update_backend,
            update_backward_execution,
            loss_selection,
            preparation_workers,
            max_prepared_tensor_mebibytes,
            max_trajectory_batch_mebibytes,
            line_b,
            training_math,
            record_format,
            record_envelope,
            output_directory,
        } => {
            validate_preparation_workers_v1(preparation_workers)?;
            validate_max_prepared_tensor_mebibytes_v1(max_prepared_tensor_mebibytes)?;
            validate_max_trajectory_batch_mebibytes_v1(max_trajectory_batch_mebibytes)?;
            // As on the run config: one preparation worker keeps the default.
            ensure(
                preparation_workers > 1
                    || max_trajectory_batch_mebibytes == DEFAULT_MAX_TRAJECTORY_BATCH_MEBIBYTES,
                "max_trajectory_batch_mebibytes applies to prepared updates only (preparation_workers > 1)",
            )?;
            execute_update_v1(
                source,
                trajectories,
                learning_rate,
                value_coefficient,
                update_backend,
                update_backward_execution,
                loss_selection,
                output_directory,
                Some(preparation_workers),
                max_prepared_tensor_mebibytes,
                trajectory_batch_bytes_v1(max_trajectory_batch_mebibytes),
                line_b,
                None,
                None,
                training_math,
                record_format,
                record_envelope,
            )
        }
    }
}

// Per-thread-only test override for `fixed_partition_backward_worker_limit_v1`
// below; see its doc comment.
#[cfg(test)]
thread_local! {
    static BACKWARD_WORKER_LIMIT_OVERRIDE_FOR_TEST_V1: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_fixed_partition_backward_worker_limit_override_for_test_v1(
    worker_limit: Option<usize>,
) {
    BACKWARD_WORKER_LIMIT_OVERRIDE_FOR_TEST_V1.with(|cell| cell.set(worker_limit));
}

/// Worker limit `execute_update_v1` uses for `UpdateBackwardExecutionV1::
/// FixedPartition4`. Production always resolves to
/// `FIXED_BACKWARD_PARTITION_COUNT_V1` (4, "up to 4" workers on the 4 frozen
/// logical partitions). Tests may override this on their own thread only, to
/// drive the real two-iteration ordinary-trainer fixture at worker limits
/// 1..=4 through this exact production entry point and prove topology
/// invariance on real data, not just the synthetic-fixture unit test in
/// `native_policy_train_step_v1`.
fn fixed_partition_backward_worker_limit_v1() -> usize {
    #[cfg(test)]
    {
        if let Some(worker_limit) =
            BACKWARD_WORKER_LIMIT_OVERRIDE_FOR_TEST_V1.with(std::cell::Cell::get)
        {
            return worker_limit;
        }
    }
    crate::native_policy_train_step_v1::FIXED_BACKWARD_PARTITION_COUNT_V1
}

/// The error of a learner step the fixed-tree backward reached although
/// `execute_update_inner_v1`'s guard admits it to the plain CPU GAE step only.
const FIXED_TREE_NOT_THIS_STEP_V1: &str =
    "update_backward_execution arithmetic_v2 reached a learner step that does not run it";

/// Pre-registered constant (the lead's decision; not tuned): the epsilon
/// guard in `normalize_advantages_v1`'s `std + epsilon` denominator.
const GAE_ADVANTAGE_NORMALIZATION_EPSILON_V1: f32 = 1.0e-6;

/// Precomputed, per-update GAE inputs for the train-step dispatch: one
/// `value_target`/`advantage` pair per group, in the same order as
/// `groups`. `advantages` is already normalized (design section 2).
struct GaeTargetsV1 {
    value_targets: Vec<f32>,
    advantages: Vec<f32>,
    statistics: AdvantageStatisticsV1,
    /// Present exactly under `PregameAdvantageV1::TerminalV1`.
    pregame: Option<PregameAdvantageReceiptV1>,
}

/// What the terminal pregame advantage changed, for the update receipt (a key
/// `pregame_advantage`, written only when the mode is on): the mode, how many
/// learner decisions were pregame rows, and the mean raw (before
/// normalization) advantage of those rows under the terminal result and under
/// the default GAE. A mean over no pregame rows is null.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
struct PregameAdvantageReceiptV1 {
    mode: &'static str,
    pregame_groups: usize,
    raw_terminal_mean: Option<f32>,
    raw_default_mean: Option<f32>,
}

/// Computes this update's GAE value targets and normalized advantages from
/// `groups`/`episode_ordinals`, entirely on CPU, before either backend's
/// train step runs (design section 2). The per-decision value each episode
/// bootstraps from is `expected_value_bits` on that group's first substep:
/// the same bits both preparation paths already independently proved
/// reproduce the current-parameter forward pass exactly
/// (`ordered_update_preparation.rs`'s and `replay_learner_groups_v1`'s own
/// "stored tensor does not reproduce rollout outputs" check), so this needs
/// no new forward pass and is identical input for the CPU and CUDA GAE
/// paths: `train_step_gae_*` (CPU) and `train_step_cuda_gae_*` (CUDA) both
/// receive these same numbers rather than each independently deriving them
/// from their own backend's forward output.
fn compute_gae_targets_v1(
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    episode_ordinals: &[usize],
    gamma: f32,
    lambda: f32,
) -> Result<GaeTargetsV1, String> {
    ensure(
        groups.len() == episode_ordinals.len(),
        "gae group and episode-ordinal counts differ",
    )?;
    ensure(
        !groups.is_empty(),
        "gae update requires at least one physical decision",
    )?;
    let mut values = Vec::with_capacity(groups.len());
    for (index, group) in groups.iter().enumerate() {
        let first = group
            .substeps
            .first()
            .ok_or_else(|| format!("gae group {index} has no substeps"))?;
        values.push(f32::from_bits(first.expected_value_bits));
    }
    let terminal_returns: Vec<i8> = groups.iter().map(|group| group.terminal_return).collect();
    compute_gae_targets_of_values_v1(&values, &terminal_returns, episode_ordinals, gamma, lambda)
}

/// [`compute_gae_targets_v1`]'s arithmetic on each group's first-substep
/// value and terminal return, for a learner whose groups are not net-8's
/// (`s_learner_v1`).
fn compute_gae_targets_of_values_v1(
    values: &[f32],
    terminal_returns: &[i8],
    episode_ordinals: &[usize],
    gamma: f32,
    lambda: f32,
) -> Result<GaeTargetsV1, String> {
    let advantage_and_target =
        gae_pairs_of_values_v1(values, terminal_returns, episode_ordinals, gamma, lambda)?;
    let raw_advantages: Vec<f32> = advantage_and_target
        .iter()
        .map(|(advantage, _)| *advantage)
        .collect();
    let value_targets: Vec<f32> = advantage_and_target
        .iter()
        .map(|(_, value_target)| *value_target)
        .collect();
    let (advantages, statistics) =
        normalize_advantages_v1(&raw_advantages, GAE_ADVANTAGE_NORMALIZATION_EPSILON_V1)?;
    Ok(GaeTargetsV1 {
        value_targets,
        advantages,
        statistics,
        pregame: None,
    })
}

/// Every group's raw `(advantage, value_target)` under the ordinary GAE, one
/// episode at a time (the part of [`compute_gae_targets_of_values_v1`] before
/// the whole-update normalization).
fn gae_pairs_of_values_v1(
    values: &[f32],
    terminal_returns: &[i8],
    episode_ordinals: &[usize],
    gamma: f32,
    lambda: f32,
) -> Result<Vec<(f32, f32)>, String> {
    ensure(
        values.len() == episode_ordinals.len() && terminal_returns.len() == values.len(),
        "gae group and episode-ordinal counts differ",
    )?;
    ensure(
        !values.is_empty(),
        "gae update requires at least one physical decision",
    )?;
    let mut advantage_and_target = vec![(0.0f32, 0.0f32); values.len()];
    let mut start = 0usize;
    while start < values.len() {
        let mut end = start + 1;
        while end < values.len() && episode_ordinals[end] == episode_ordinals[start] {
            end += 1;
        }
        for offset in start..end {
            ensure(
                terminal_returns[offset] == terminal_returns[start],
                "gae episode's physical decisions must share one terminal_return",
            )?;
        }
        let terminal_return = f32::from(terminal_returns[start]);
        let decisions: Vec<(f32, bool)> = (start..end)
            .map(|offset| (values[offset], offset == end - 1))
            .collect();
        let episode_results =
            gae_episode_advantages_v1(&decisions, terminal_return, gamma, lambda)?;
        advantage_and_target[start..end].copy_from_slice(&episode_results);
        start = end;
    }
    Ok(advantage_and_target)
}

/// [`compute_gae_targets_v1`] under a pregame advantage mode. `Gae` is that
/// function. `TerminalV1` ([`terminal_pregame_targets_of_values_v1`]) marks
/// each group a pregame row from its first substep's tensor: state column 89
/// (the London pregame stage) set, which holds for announcements and
/// put-back decisions alike.
fn compute_gae_targets_with_pregame_v1(
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    episode_ordinals: &[usize],
    gamma: f32,
    lambda: f32,
    pregame_advantage: PregameAdvantageV1,
) -> Result<GaeTargetsV1, String> {
    if pregame_advantage.is_gae() {
        return compute_gae_targets_v1(groups, episode_ordinals, gamma, lambda);
    }
    ensure(
        groups.len() == episode_ordinals.len(),
        "gae group and episode-ordinal counts differ",
    )?;
    let mut values = Vec::with_capacity(groups.len());
    let mut pregame = Vec::with_capacity(groups.len());
    for (index, group) in groups.iter().enumerate() {
        let first = group
            .substeps
            .first()
            .ok_or_else(|| format!("gae group {index} has no substeps"))?;
        values.push(f32::from_bits(first.expected_value_bits));
        let NativePolicyForwardInputV1::Encoded(encoded) = &first.forward else {
            return Err("the terminal pregame advantage requires encoded decision input".into());
        };
        pregame.push(
            encoded
                .state
                .get(london_keep_offset_v1::PREGAME_STATE_COLUMN_V1)
                .copied()
                == Some(1.0),
        );
    }
    let terminal_returns: Vec<i8> = groups.iter().map(|group| group.terminal_return).collect();
    terminal_pregame_targets_of_values_v1(
        &values,
        &terminal_returns,
        &pregame,
        episode_ordinals,
        gamma,
        lambda,
    )
}

/// The terminal pregame advantage (`PregameAdvantageV1::TerminalV1`) on each
/// group's first-substep value, terminal return and pregame mark.
///
/// Every row first gets the ordinary GAE advantage and value target. Each
/// pregame row is then overwritten with `(R - V, R)`: `R` its game's terminal
/// result for the learner seat, `V` its own value estimate, nothing
/// bootstrapped through any later value. The recursion runs backward from the
/// end of an episode and the pregame rows open it, so no in-game row reads
/// them: in-game raw advantages and targets stay as the default mode computed
/// them (a pregame row after an in-game row of its episode is refused, since
/// that would break this). Mean and std come from the default series (all rows
/// before the overwrite) and are applied to every row, so in-game rows
/// normalize bit for bit as in the default mode; the statistics in the receipt
/// describe the final series. Requires gamma exactly 1.0.
fn terminal_pregame_targets_of_values_v1(
    values: &[f32],
    terminal_returns: &[i8],
    pregame: &[bool],
    episode_ordinals: &[usize],
    gamma: f32,
    lambda: f32,
) -> Result<GaeTargetsV1, String> {
    ensure(
        gamma.to_bits() == 1.0_f32.to_bits(),
        "the terminal pregame advantage requires gamma exactly 1.0",
    )?;
    ensure(
        pregame.len() == values.len(),
        "gae group and pregame-mark counts differ",
    )?;
    let default_pairs =
        gae_pairs_of_values_v1(values, terminal_returns, episode_ordinals, gamma, lambda)?;
    for index in 1..values.len() {
        ensure(
            !(pregame[index]
                && !pregame[index - 1]
                && episode_ordinals[index] == episode_ordinals[index - 1]),
            "a pregame decision follows an in-game decision of its episode",
        )?;
    }
    let mut pairs = default_pairs.clone();
    let mut pregame_groups = 0usize;
    let mut terminal_sum = 0.0f32;
    let mut default_sum = 0.0f32;
    for index in 0..values.len() {
        if pregame[index] {
            let result = f32::from(terminal_returns[index]);
            pairs[index] = (result - values[index], result);
            pregame_groups += 1;
            terminal_sum += pairs[index].0;
            default_sum += default_pairs[index].0;
        }
    }
    let default_raw: Vec<f32> = default_pairs
        .iter()
        .map(|(advantage, _)| *advantage)
        .collect();
    let final_raw: Vec<f32> = pairs.iter().map(|(advantage, _)| *advantage).collect();
    let value_targets: Vec<f32> = pairs.iter().map(|(_, target)| *target).collect();
    let (advantages, statistics) = bootstrapped_advantage_v1::normalize_advantages_against_v1(
        &final_raw,
        &default_raw,
        GAE_ADVANTAGE_NORMALIZATION_EPSILON_V1,
    )?;
    let mean = |sum: f32| (pregame_groups > 0).then(|| sum / pregame_groups as f32);
    Ok(GaeTargetsV1 {
        value_targets,
        advantages,
        statistics,
        pregame: Some(PregameAdvantageReceiptV1 {
            mode: PregameAdvantageV1::TerminalV1.name_v1(),
            pregame_groups,
            raw_terminal_mean: mean(terminal_sum),
            raw_default_mean: mean(default_sum),
        }),
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "keeps the existing explicit input contract"
)]
fn execute_update_v1(
    source: ExpandedModelSourceV1,
    trajectories: Vec<PinnedFileV1>,
    learning_rate: f32,
    value_coefficient: f32,
    update_backend: ExpandedUpdateBackendV1,
    backward_execution: UpdateBackwardExecutionV1,
    loss_selection: ExpandedLossSelectionV1,
    output_directory: PathBuf,
    preparation_workers: Option<usize>,
    max_prepared_tensor_mebibytes: usize,
    max_batch_bytes: u64,
    line_b: Option<LineBUpdateOptionsV1>,
    e_supported: Option<ESupportedTeacherOptionsV1>,
    soft_q: Option<SoftQTeacherOptionsV1>,
    training_math: TrainingMathV1,
    record_format: CheckpointRecordFormatV1,
    record_envelope: RecordEnvelopeV1,
) -> Result<Value, String> {
    execute_update_inner_v1(
        source,
        trajectories,
        learning_rate,
        value_coefficient,
        update_backend,
        backward_execution,
        loss_selection,
        output_directory,
        preparation_workers,
        max_prepared_tensor_mebibytes,
        max_batch_bytes,
        line_b,
        e_supported,
        soft_q,
        None,
        None,
        training_math,
        record_format,
        record_envelope,
        None,
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "the versioned update contract plus TP1 Stage B's search targets"
)]
fn execute_update_inner_v1(
    source: ExpandedModelSourceV1,
    trajectories: Vec<PinnedFileV1>,
    learning_rate: f32,
    value_coefficient: f32,
    update_backend: ExpandedUpdateBackendV1,
    backward_execution: UpdateBackwardExecutionV1,
    loss_selection: ExpandedLossSelectionV1,
    output_directory: PathBuf,
    preparation_workers: Option<usize>,
    max_prepared_tensor_mebibytes: usize,
    max_batch_bytes: u64,
    line_b: Option<LineBUpdateOptionsV1>,
    e_supported: Option<ESupportedTeacherOptionsV1>,
    soft_q: Option<SoftQTeacherOptionsV1>,
    search_targets: Option<SearchTargetsOptionsV1>,
    ex1: Option<ex1_update_v1::Ex1UpdateOptionsV1>,
    training_math: TrainingMathV1,
    record_format: CheckpointRecordFormatV1,
    record_envelope: RecordEnvelopeV1,
    // The fixed-tree diagnostic (`fixed_tree_diagnostic_v1`): `None` for
    // every update. With it nothing is trained or published; the learner
    // step is measured on copies of the loaded state instead.
    diagnostic: Option<&fixed_tree_diagnostic_v1::FixedTreeDiagnosticOptionsV1>,
) -> Result<Value, String> {
    let update_started = std::time::Instant::now();
    if diagnostic.is_some() {
        ensure(
            backward_execution.is_sequential(),
            "diagnostic requires an archived sequential update",
        )?;
    }
    update_backend.require_compiled_v1()?;
    loss_selection.validate_v1()?;
    // Diagnose an incompatible v2 command before validating its shared
    // portable-math settings or opening any input.
    if backward_execution.is_fixed_tree_v1() {
        ensure(
            training_math == TrainingMathV1::PortableV1,
            "arithmetic_v2 requires portable-math-v1",
        )?;
        ensure(
            matches!(update_backend, ExpandedUpdateBackendV1::Cpu)
                && matches!(
                    loss_selection,
                    ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                )
                && line_b.is_none()
                && e_supported.is_none()
                && soft_q.is_none()
                && search_targets.is_none()
                && ex1.is_none()
                && source.s_learner.is_none(),
            "update_backward_execution arithmetic_v2 requires the plain CPU GAE update of a \
             net-8 learner, without line (b), E, SQ1, search targets or EX1",
        )?;
    }
    validate_update_training_math_v1(
        training_math,
        update_backend,
        &loss_selection,
        line_b.is_some(),
        e_supported.is_some() || soft_q.is_some() || search_targets.is_some() || ex1.is_some(),
    )?;
    if let Some(options) = &ex1 {
        options.validate_v1()?;
        ensure(
            line_b.is_none()
                && e_supported.is_none()
                && soft_q.is_none()
                && search_targets.is_none()
                && matches!(
                    loss_selection,
                    ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                )
                && matches!(update_backend, ExpandedUpdateBackendV1::Cpu)
                && backward_execution.is_sequential(),
            "ex1 requires ordinary sequential CPU GAE with full Adam",
        )?;
    }
    if let Some(options) = &search_targets {
        options.validate_v1()?;
        ensure(
            line_b.is_none()
                && e_supported.is_none()
                && soft_q.is_none()
                && matches!(
                    loss_selection,
                    ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                )
                && matches!(update_backend, ExpandedUpdateBackendV1::Cpu)
                && backward_execution.is_sequential(),
            "search targets require ordinary sequential CPU GAE with full Adam",
        )?;
    }
    if let Some(options) = &soft_q {
        options.validate_v1()?;
        ensure(
            line_b.is_none()
                && e_supported.is_none()
                && matches!(
                    loss_selection,
                    ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                )
                && matches!(update_backend, ExpandedUpdateBackendV1::Cpu)
                && backward_execution.is_sequential(),
            "SQ1 requires ordinary sequential CPU GAE with full Adam",
        )?;
    }
    ensure(
        !trajectories.is_empty() && trajectories.len() <= 1024,
        "invalid update size",
    )?;
    ensure(
        learning_rate.is_finite()
            && learning_rate > 0.0
            && value_coefficient.is_finite()
            && value_coefficient > 0.0,
        "invalid optimizer configuration",
    )?;
    // The diagnostic reads a completed update's command, whose output
    // exists, and neither reads nor writes that directory.
    ensure(
        diagnostic.is_some() || !output_directory.exists(),
        "output directory already exists",
    )?;
    if source.w_learner.is_some() {
        ensure(
            diagnostic.is_none(),
            "the read-only archived diagnostic requires net-8",
        )?;
        // The wide update writes its own record and container; an envelope
        // seals the container, as it seals net-8's checkpoint.
        return w_learner_v1::execute_w_update_v1(w_learner_v1::WUpdateInputsV1 {
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            update_backend,
            backward_execution,
            loss_selection,
            output_directory,
            preparation_workers,
            max_prepared_tensor_mebibytes,
            max_batch_bytes,
            unsupported: w_learner_v1::WUnsupportedOptionsV1 {
                line_b: line_b.is_some(),
                e_supported: e_supported.is_some(),
                soft_q: soft_q.is_some(),
                search_targets: search_targets.is_some(),
                ex1: ex1.is_some(),
            },
            training_math,
            record_format,
            record_envelope,
            started: update_started,
        });
    }
    if source.s_learner.is_some() {
        ensure(
            diagnostic.is_none(),
            "the fixed-tree diagnostic covers the net-8 learner only",
        )?;
        // The S update writes its own records; it takes no envelope.
        ensure(
            record_envelope.is_none(),
            "a record envelope is not available with an S learner update",
        )?;
        return s_learner_v1::execute_s_update_v1(s_learner_v1::SUpdateInputsV1 {
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            update_backend,
            backward_execution,
            loss_selection,
            output_directory,
            preparation_workers,
            max_prepared_tensor_mebibytes,
            max_batch_bytes,
            unsupported: s_learner_v1::SUnsupportedOptionsV1 {
                line_b: line_b.is_some(),
                e_supported: e_supported.is_some(),
                soft_q: soft_q.is_some(),
                search_targets: search_targets.is_some(),
            },
            ex1,
            training_math,
            record_format,
            started: update_started,
        });
    }
    if let Some(pin) = &source.checkpoint {
        let saved: CheckpointESupportedProbeV1 = read_checkpoint_metadata_v1(pin)?;
        ensure(
            saved.arithmetic == backward_execution.arithmetic_v2(),
            "checkpoint learner arithmetic differs from the command's",
        )?;
        if let Some(identity) = &saved.e_supported {
            ensure(
                e_supported
                    .as_ref()
                    .map(e_supported_teacher_v1::continuation_identity)
                    .as_ref()
                    == identity.get("continuation"),
                "E continuation must preserve method, teacher, runtime and treatment identity",
            )?;
            let packet: PinnedFileV1 =
                serde_json::from_value(identity["packet"].clone()).map_err(err)?;
            read_pinned_bytes(&packet)?;
        }
        ex1_update_v1::check_continuation_v1(saved.ex1.as_ref(), ex1.as_ref())?;
        if let Some(identity) = &saved.search_targets {
            search_targets_v1::check_continuation_v1(identity, search_targets.as_ref())?;
            let packet: PinnedFileV1 =
                serde_json::from_value(identity["packet"].clone()).map_err(err)?;
            search_targets_v1::revalidate_packet_v1(&packet)?;
        }
        if let Some(identity) = &saved.soft_q {
            ensure(
                soft_q
                    .as_ref()
                    .map(soft_q_teacher_v1::continuation_identity)
                    .as_ref()
                    == identity.get("continuation"),
                "SQ1 continuation must preserve method, arm, prior and runtime identity",
            )?;
            let packet: PinnedFileV1 =
                serde_json::from_value(identity["packet"].clone()).map_err(err)?;
            read_pinned_bytes(&packet)?;
        }
    }
    let (mut policy, mut state, transfer) = initialize_with_transfer_context(&source)?;
    bind_training_math_v1(
        &source,
        transfer.as_ref(),
        training_math,
        &mut policy,
        &mut state,
    )?;
    if let ExpandedLossSelectionV1::GaeUniformKlRecoveryV1 {
        initial_adam_step, ..
    } = loss_selection
    {
        if state.adam_step_v1() != initial_adam_step {
            let pin = source
                .checkpoint
                .as_ref()
                .ok_or("recovery continuation requires checkpoint")?;
            let record = read_checkpoint_record_v1(pin)?;
            let saved = checkpoint_container_v1::parse_record_borrowed_v1(&record)?;
            ensure(
                saved.exploration == Some(loss_selection),
                "recovery continuation selection differs",
            )?;
        }
    }
    // The no-state-digest contract admits only the audited ordinary CPU
    // update: the terminal or GAE loss without any auxiliary term or teacher.
    let input_contract = no_state_digest_v1::policy_contract_record_v1(&policy)?;
    if input_contract.is_some() {
        ensure(
            matches!(update_backend, ExpandedUpdateBackendV1::Cpu)
                && matches!(
                    loss_selection,
                    ExpandedLossSelectionV1::TerminalReinforceValueV3
                        | ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                )
                && line_b.is_none()
                && e_supported.is_none()
                && soft_q.is_none()
                && search_targets.is_none()
                && ex1.is_none(),
            "the no-state-digest contract admits only the ordinary CPU update",
        )?;
    }
    // FlatV7 and FlatV8 train through the V4 generation's ordinary CPU update
    // (the RT1 recipe's): the terminal or GAE loss, sequential or
    // fixed-partition backward, without an auxiliary term, teacher or the
    // CUDA backend. None of those has been checked against London pregame
    // rows, and the Burn CUDA trainer has no V8 inclusion net (its manifest
    // is net-8's), so FlatV8 is refused there explicitly.
    if [
        crate::native_flat_tensorizer_v7::FEATURE_CONTRACT_DIGEST_V7,
        crate::native_flat_tensorizer_v8::FEATURE_CONTRACT_DIGEST_V8,
    ]
    .contains(&policy.feature_identity_v1().feature_contract_digest)
    {
        ensure(
            matches!(update_backend, ExpandedUpdateBackendV1::Cpu)
                && matches!(
                    loss_selection,
                    ExpandedLossSelectionV1::TerminalReinforceValueV3
                        | ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                )
                && line_b.is_none()
                && e_supported.is_none()
                && soft_q.is_none()
                && search_targets.is_none()
                && ex1.is_none(),
            "FlatV7 and FlatV8 admit only the ordinary CPU update",
        )?;
    }
    if let Some(context) = &transfer {
        context.validate_scalars(learning_rate, value_coefficient)?;
        // Risk (design section 6, "Registry-transfer scalar pinning"): the
        // simplest mitigation, taken here. `TransferTrainingContextV1`
        // pins `learning_rate_bits`/`value_coefficient_bits` across a
        // resumed registry-transfer lineage but not a loss identity; rather
        // than extend that pinning, the new loss stays unavailable to every
        // registry-transfer source (imported or fresh) for now.
        ensure(
            loss_selection.is_terminal_reinforce_value_v3(),
            "gae_advantage_value/v1 is not available to registry-transfer sources",
        )?;
    }
    let before = hex(&state.state_sha256_v1().map_err(err)?);
    let learner = ExpandedSeatBehaviorV1 {
        source: source.clone(),
        identity: inference_identity_with_state_sha256_v1(&source, &policy, &state, before.clone()),
    };
    let mut ids = BTreeSet::new();
    let mut hashes = BTreeSet::new();
    let mut total_bytes = 0u64;
    for pin in &trajectories {
        ensure(hashes.insert(&pin.sha256), "duplicate trajectory bytes")?;
        total_bytes = total_bytes
            .checked_add(fs::metadata(&pin.path).map_err(err)?.len())
            .ok_or("batch size overflow")?;
        if total_bytes > max_batch_bytes {
            return Err(record_envelope_v1::batch_bound_error_v1(max_batch_bytes));
        }
    }
    let episodes = read_trajectory_batch_bounded_v1(
        &trajectories,
        preparation_workers.unwrap_or(1),
        max_batch_bytes,
    )?;
    // The London keep offset (`london_keep_offset_v1`): one value per update,
    // carried by every trajectory of the batch (its episodes are one
    // iteration of a schedule), and only on the plain CPU GAE update.
    let london_keep_offset = batch_london_keep_offset_v1(
        episodes
            .iter()
            .map(|trajectory| trajectory.episode.london_keep_offset),
    )?;
    if london_keep_offset.is_some() {
        ensure(
            matches!(update_backend, ExpandedUpdateBackendV1::Cpu)
                && matches!(
                    loss_selection,
                    ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                )
                && line_b.is_none()
                && e_supported.is_none()
                && soft_q.is_none()
                && search_targets.is_none()
                && ex1.is_none(),
            "london_keep_offset trains only on the plain CPU GAE update",
        )?;
    }
    state.set_london_keep_offset_v1(london_keep_offset);
    // The priority pass offset (`priority_pass_offset_v1`): one value per
    // update, on the plain CPU GAE update only. Its per-substep marks are
    // installed once the learner groups exist, below.
    let priority_pass_offset =
        batch_priority_pass_offset_v1(episodes.iter().map(|trajectory| &trajectory.episode))?;
    if priority_pass_offset.is_some() {
        ensure(
            matches!(update_backend, ExpandedUpdateBackendV1::Cpu)
                && matches!(
                    loss_selection,
                    ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                )
                && line_b.is_none()
                && e_supported.is_none()
                && soft_q.is_none()
                && search_targets.is_none()
                && ex1.is_none(),
            "priority_pass_offset trains only on the plain CPU GAE update",
        )?;
    }
    // The terminal pregame advantage (`PregameAdvantageV1`): the plain CPU GAE
    // update only, on London episodes only.
    if !loss_selection.pregame_advantage_v1().is_gae() {
        ensure(
            matches!(update_backend, ExpandedUpdateBackendV1::Cpu)
                && line_b.is_none()
                && e_supported.is_none()
                && soft_q.is_none()
                && search_targets.is_none()
                && ex1.is_none(),
            "the terminal pregame advantage trains only on the plain CPU GAE update",
        )?;
        ensure(
            episodes
                .iter()
                .all(|trajectory| trajectory.episode.opening.is_some()),
            "the terminal pregame advantage requires a London opening on every episode",
        )?;
    }
    // The pregame announcement step scale
    // (`pregame_announcement_step_v1`): the terminal pregame advantage's
    // update (so the guard above holds) with the sequential backward, the only
    // one that routes the second gradient buffer. Set for this update's step
    // only; None is every existing update.
    let pregame_announcement_step_scale = loss_selection.pregame_announcement_step_scale_v1();
    if pregame_announcement_step_scale.is_some() {
        ensure(
            !loss_selection.pregame_advantage_v1().is_gae(),
            "pregame_announcement_step_scale requires pregame_advantage terminal_v1",
        )?;
        ensure(
            backward_execution.routes_announcement_buffer_v1(),
            "pregame_announcement_step_scale requires the sequential backward",
        )?;
    }
    state.set_pregame_announcement_step_scale_v1(pregame_announcement_step_scale);
    // Rows the search played are authenticated and masked only by a W5
    // update; every other update refuses them.
    ensure(
        ex1.as_ref().is_some_and(|options| options.w5.is_some())
            || episodes.iter().all(|t| t.search_played.is_none()),
        "search-played rows need a w5 update",
    )?;
    for episode in &episodes {
        validate_trajectory(episode)?;
        ensure(
            ids.insert(episode.episode.id.clone()),
            "duplicate episode id",
        )?;
        ensure(
            episode.behavior_state_sha256 == before,
            "stale trajectory: behavior optimizer/model state differs",
        )?;
        ensure(
            episode.source_import == *policy.identity_v1(),
            "trajectory source import differs",
        )?;
        ensure(
            episode.training_math == training_math,
            "trajectory training math differs from the command's",
        )?;
        ensure(
            episode.input_contract == input_contract,
            "trajectory no-state-digest contract differs from the learner's",
        )?;
    }
    if let Some(context) = &transfer {
        let batch: Vec<_> = episodes
            .iter()
            .map(|trajectory| trajectory.episode.clone())
            .collect();
        context.validate_batch(&batch)?;
    }
    // One line (b) seed entry per trajectory in batch order (CODEX #572),
    // refused before any replay or teacher work.
    if let Some(teacher) = line_b.as_ref().and_then(|options| options.teacher.as_ref()) {
        teacher.validate_v1(episodes.len())?;
    }
    let input_read_seconds = update_started.elapsed().as_secs_f64();
    let replay_started = std::time::Instant::now();
    // Recompute all actor-visible rows, including opponent decisions,
    // before constructing learner groups. No private state is decoded.
    let (tensor_groups, preparation_telemetry) = if let Some(workers) = preparation_workers {
        // Every CPU learner step below derives each learner row's outputs
        // again with its tape forward and refuses a bit that differs from
        // the stored row, so those rows may replay through the row cache.
        // The CUDA steps compare within a tolerance and keep the reference.
        let row_cache = if update_backend.is_cpu() {
            ordered_update_preparation::ReplayRowCacheV1::LearnerRows
        } else {
            ordered_update_preparation::ReplayRowCacheV1::Off
        };
        let prepared = ordered_update_preparation::prepare_with_row_cache_v1(
            &episodes,
            &policy,
            &learner,
            workers,
            max_prepared_tensor_mebibytes,
            ordered_update_preparation::preparation_groups_bound_v1(max_batch_bytes),
            training_math,
            row_cache,
        )?;
        (prepared.groups, Some(prepared.telemetry))
    } else {
        let mut tensor_groups = Vec::new();
        let mut opponent_cache = OpponentCacheV1::default().with_training_math_v1(training_math);
        for (episode_ordinal, episode) in episodes.iter().enumerate() {
            let opponent = episode
                .episode
                .opponent
                .as_ref()
                .map(|s| opponent_cache.load(s))
                .transpose()?;
            validate_actual_behaviors_v1(
                episode,
                &learner,
                opponent.as_ref().map(|o| &o.behavior),
            )?;
            tensor_groups.extend(replay_learner_groups_v1(
                episode_ordinal,
                episode,
                &policy,
                opponent.as_ref().map(|o| &o.policy),
            )?);
        }
        drop(opponent_cache);
        (tensor_groups, None)
    };
    ensure(!tensor_groups.is_empty(), "no learner decisions")?;
    // One dispatch for the whole update: every trajectory in this batch was
    // already required (above) to share the live policy's own source_import
    // ancestry, which for a fresh origin carries the feature-contract digest
    // pair itself, so they also share its generation transitively. Read from
    // the loaded policy through the same accessor every other stamping site
    // uses, never a hardcoded V3 constant on a fresh-V4 policy.
    let generation = policy.feature_identity_v1().generation;
    // FlatV8 rows train under their own schema and pairing relation; the
    // V8 inclusion net's V4-generation input config is FlatV8's.
    let flat_v8 = policy.feature_identity_v1().feature_contract_digest
        == crate::native_flat_tensorizer_v8::FEATURE_CONTRACT_DIGEST_V8;
    // Config-driven fixed-partition backward is a fresh-V4-lineage-only
    // option (`UpdateBackwardExecutionV1`). Any other combination is
    // rejected here, before any learner tensor is built, so a V3-generation
    // or CUDA-backend update can never reach anything but `Sequential`: the
    // V3 and imported paths stay byte-identical by construction, not by
    // convention. (The fixed tree has its own guard at the top: the plain CPU
    // GAE update, of either generation.)
    if matches!(
        backward_execution,
        UpdateBackwardExecutionV1::FixedPartition4
    ) {
        ensure(
            matches!(update_backend, ExpandedUpdateBackendV1::Cpu),
            "fixed-partition backward requires the CPU update backend",
        )?;
        ensure(
            generation == FreshLineageGenerationV1::V4,
            "fixed-partition backward is available only to the V4 fresh lineage; \
             V3 and imported paths must use sequential",
        )?;
    }
    let substeps: Vec<Vec<NativePolicySubstepV1<'_>>> = tensor_groups
        .iter()
        .map(|(_, _, group)| {
            group
                .iter()
                .map(|(row, t)| NativePolicySubstepV1 {
                    forward: NativePolicyForwardInputV1::Encoded(Box::new(if flat_v8 {
                        crate::native_flat_tensorizer_v8::encoded_decision_view_v8(
                            t,
                            &row.tensor.pairing_node_indices,
                        )
                    } else {
                        encoded_decision_view_generic_v1(t, generation)
                    })),
                    selected_action_index: row.selected as usize,
                    expected_raw_action_logit_bits: &row.logits,
                    expected_value_bits: row.value,
                })
                .collect()
        })
        .collect();
    let groups: Vec<_> = substeps
        .iter()
        .zip(&tensor_groups)
        .map(
            |(substeps, (terminal_return, _, _))| NativePolicyPhysicalDecisionV1 {
                substeps,
                terminal_return: *terminal_return,
                baseline_bits: 0,
            },
        )
        .collect();
    // The priority pass offset's marks, one per learner substep in the
    // groups' order (`priority_pass_offset_v1`); validated against a replay
    // of each trajectory by `validate_trajectory` above.
    state.set_priority_pass_offset_v1(priority_pass_offset.map(|offset| {
        priority_pass_offset_v1::PassOffsetMarksV1 {
            offset,
            rows: tensor_groups
                .iter()
                .flat_map(|(_, _, group)| group.iter().map(|(row, _)| row.pass_offset_action))
                .collect(),
        }
    }));
    // Episode-boundary marker for the new GAE loss path only (section 2):
    // one entry per group, in the same order as `groups`, never read by the
    // unmodified v3 dispatch below. See `LearnerTensorGroupV1`'s doc comment
    // for why a change between adjacent entries (or the list's end) is
    // exactly an episode boundary.
    let episode_ordinals: Vec<usize> = tensor_groups
        .iter()
        .map(|(_, episode_ordinal, _)| *episode_ordinal)
        .collect();
    eprintln!(
        "native {:?} update: {} episodes, {} learner physical decisions",
        update_backend,
        episodes.len(),
        groups.len()
    );
    // Computed, and used, only when the new loss identity is selected. The
    // v3 dispatch arm below never reads this, so its arithmetic and JSON
    // stay byte-identical (design section 2/6).
    let gae_targets = match &loss_selection {
        ExpandedLossSelectionV1::TerminalReinforceValueV3 => None,
        ExpandedLossSelectionV1::GaeAdvantageValueV1 {
            gamma,
            lambda,
            pregame_advantage,
            ..
        } => Some(compute_gae_targets_with_pregame_v1(
            &groups,
            &episode_ordinals,
            *gamma,
            *lambda,
            *pregame_advantage,
        )?),
        ExpandedLossSelectionV1::GaeUniformKlRecoveryV1 { gamma, lambda, .. } => Some(
            compute_gae_targets_v1(&groups, &episode_ordinals, *gamma, *lambda)?,
        ),
    };
    let behavior_replay_seconds = replay_started.elapsed().as_secs_f64();
    // Line (b) teach step (treatment slots): the start-of-update student,
    // after collection and before the update; the packet is published with
    // the receipt. A batch without a selected root trains ordinarily.
    let teacher_started = std::time::Instant::now();
    let line_b_teacher = match line_b.as_ref().and_then(|options| options.teacher.as_ref()) {
        None => None,
        Some(teacher) => {
            ensure(
                gae_targets.is_some(),
                "the line (b) teacher requires gae_advantage_value/v1",
            )?;
            let packet =
                line_b_teacher_packet_v1::line_b_teach_v1(&episodes, &policy, &before, teacher)?;
            let input =
                line_b_teacher_packet_v1::line_b_auxiliary_input_v1(&packet, &tensor_groups)?;
            Some((packet, input))
        }
    };
    let e_teacher = e_supported
        .as_ref()
        .map(|options| {
            ensure(
                line_b.is_none()
                    && matches!(
                        loss_selection,
                        ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                    )
                    && matches!(update_backend, ExpandedUpdateBackendV1::Cpu),
                "E requires ordinary CPU GAE with full Adam",
            )?;
            e_supported_teacher_v1::teach(&episodes, &policy, &before, &tensor_groups, options)
        })
        .transpose()?;
    let mut e_auxiliary = None;
    let sq_teacher = soft_q
        .as_ref()
        .map(|options| {
            soft_q_teacher_v1::teach(&episodes, &policy, &before, &tensor_groups, options)
        })
        .transpose()?;
    let mut sq_auxiliary = None;
    let st_teacher = search_targets
        .as_ref()
        .map(|options| search_targets_v1::teach(&source, &state, options))
        .transpose()?;
    let mut st_auxiliary = None;
    let ex1_teacher = ex1
        .as_ref()
        .map(|options| {
            ex1_update_v1::ex1_teach_v1(options, &trajectories, &episodes, &state, generation)
        })
        .transpose()?;
    let mut ex1_auxiliary = None;
    let teacher_seconds = teacher_started.elapsed().as_secs_f64();
    // Each trajectory's learner list, for the receipt's census by list
    // (review change 10).
    let line_b_lists: Vec<String> = episodes
        .iter()
        .map(|trajectory| {
            let episode = &trajectory.episode;
            episode.selected[usize::from(episode.learner_seat)]
                .label
                .clone()
        })
        .collect();
    // Refuse an unbound census before optimizer work or publication.
    let line_b_census = line_b_teacher
        .as_ref()
        .map(|(packet, _)| {
            line_b_teacher_packet_v1::line_b_census_by_list_v1(packet, &line_b_lists)
        })
        .transpose()?;
    // Line (b) head-only mask: validate the topology and keep the pre-step
    // snapshot, whatever backend runs the step below.
    let masked_before = match &line_b {
        Some(LineBUpdateOptionsV1 {
            optimizer_mask: OptimizerMaskV1::LineBHeadOnlyV1,
            ..
        }) => {
            let before = state.snapshot_v1().map_err(err)?;
            let mask = HeadOnlyMaskV1::for_snapshot_v1(&before).map_err(err)?;
            Some((mask, before))
        }
        None => None,
    };
    // Line (b) permuted-target control (receipt only, CODEX 11:23 item 6):
    // the same update on a CPU shadow of the start-of-update state with the
    // permuted targets, restored by the mask; the receipt records its term
    // and the real targets' rescore after it. Nothing of it is published.
    let line_b_permuted = match (&line_b_teacher, &masked_before, &gae_targets) {
        (Some((_, Some(input))), Some((mask, snapshot_before)), Some(gae))
            if line_b
                .as_ref()
                .and_then(|options| options.teacher.as_ref())
                .is_some_and(|teacher| teacher.permuted_control) =>
        {
            let (permuted, kinds) =
                crate::native_policy_train_step_v1::line_b_permuted_input_v1(input);
            let mut shadow = state.clone();
            let (_, auxiliary) = shadow
                .train_step_gae_feature_transfer_line_b_v1(
                    generation,
                    &groups,
                    &gae.value_targets,
                    &gae.advantages,
                    value_coefficient,
                    learning_rate,
                    None,
                    &permuted,
                )
                .map_err(err)?;
            let mut after = shadow.snapshot_v1().map_err(err)?;
            mask.restore_frozen_v1(snapshot_before, &mut after)
                .map_err(err)?;
            let shadow =
                NativePolicyValueTrainStateV1::from_snapshot_v1(shadow.model_v1().clone(), &after)
                    .map_err(err)?;
            let rescore = line_b_teacher_packet_v1::line_b_rescore_v1(
                input,
                &groups,
                shadow.model_v1(),
                generation,
            )?;
            Some(json!({"backend": "cpu", "kinds": kinds,
                "divergences_before": auxiliary.divergences_before,
                "auxiliary_loss": auxiliary.auxiliary_loss,
                "auxiliary_head_l2": auxiliary.auxiliary_head_l2,
                "after_state_sha256": hex(&after.state_sha256_v1().map_err(err)?),
                "rescore_after": rescore.iter().map(|value| value.map(|(_, after)| after))
                    .collect::<Vec<_>>()}))
        }
        _ => None,
    };
    // The fixed-tree diagnostic: this update's learner step measured both
    // ways on copies of the state, in place of training and publication.
    if let Some(options) = diagnostic {
        ensure(
            matches!(update_backend, ExpandedUpdateBackendV1::Cpu)
                && matches!(
                    loss_selection,
                    ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                )
                && line_b.is_none()
                && e_supported.is_none()
                && soft_q.is_none()
                && search_targets.is_none()
                && ex1.is_none(),
            "the fixed-tree diagnostic covers the plain CPU GAE update only",
        )?;
        let gae = gae_targets
            .as_ref()
            .ok_or("the fixed-tree diagnostic found no GAE targets")?;
        return fixed_tree_diagnostic_v1::measure_v1(
            options,
            &state,
            generation,
            &groups,
            &gae.value_targets,
            &gae.advantages,
            value_coefficient,
            learning_rate,
            fixed_tree_diagnostic_v1::PreparedBatchV1 {
                episodes: episodes.len(),
                before_state_sha256: before,
                preparation_workers,
                input_read_seconds,
                behavior_replay_seconds,
            },
        );
    }
    // E4 M1: the resident update's lease, held until this update returns.
    #[cfg(feature = "gpu-exact-v1")]
    let _resident_lease = if backward_execution.is_fixed_tree_v1() {
        begin_resident_update_v1(&source, state.adam_step_v1(), &before)?
    } else {
        None
    };
    let learner_started = std::time::Instant::now();
    // In-memory diagnostics are opt-in and never enter model/checkpoint bits.
    let profile_gae = std::env::var_os("MTG_KERNEL_PROFILE_GAE_V1").is_some();
    let mut gae_phase_profile = NativeTrainingPhaseProfileV1::default();
    let mut gae_phase_recorder = if profile_gae {
        NativeTrainingPhaseRecorderV1::enabled_v1(&mut gae_phase_profile)
    } else {
        NativeTrainingPhaseRecorderV1::disabled_v1()
    };
    let mut line_b_auxiliary = None;
    let mut exploration_report = None;
    #[cfg_attr(
        not(feature = "experimental-burn-net8-packed-cuda-v1"),
        allow(unused_mut)
    )]
    let mut line_b_envelope: Option<Value> = None;
    let update = match &loss_selection {
        ExpandedLossSelectionV1::GaeUniformKlRecoveryV1 {
            initial_adam_step,
            recovery,
            diagnostics,
            ..
        } => {
            ensure(
                matches!(update_backend, ExpandedUpdateBackendV1::Cpu)
                    && matches!(backward_execution, UpdateBackwardExecutionV1::Sequential)
                    && line_b.is_none(),
                "recovery requires CPU sequential without line_b",
            )?;
            ensure(
                learning_rate.to_bits() == 0.0001_f32.to_bits()
                    && value_coefficient.to_bits() == 0.5_f32.to_bits(),
                "recovery requires learning rate1e-4/value coefficient0.5",
            )?;
            let update_index = state
                .adam_step_v1()
                .checked_add(1)
                .and_then(|x| x.checked_sub(*initial_adam_step))
                .ok_or("recovery Adam update index overflow")?;
            let beta = crate::native_policy_train_step_v1::exploration_v1::recovery_beta_v1(
                update_index,
                *recovery,
            )?;
            let gae = gae_targets.as_ref().expect("recovery GAE targets");
            let (result, report) = state
                .train_step_gae_recovery_v1(
                    generation,
                    &groups,
                    &gae.value_targets,
                    &gae.advantages,
                    value_coefficient,
                    learning_rate,
                    beta,
                    update_index,
                    *diagnostics,
                )
                .map_err(err)?;
            exploration_report = Some(report);
            result
        }
        ExpandedLossSelectionV1::TerminalReinforceValueV3 => match (update_backend, generation) {
            (ExpandedUpdateBackendV1::Cpu, FreshLineageGenerationV1::V3) => state
                .train_step_feature_transfer_v3(&groups, value_coefficient, learning_rate)
                .map_err(err)?,
            (ExpandedUpdateBackendV1::Cpu, FreshLineageGenerationV1::V4) => {
                match backward_execution {
                    UpdateBackwardExecutionV1::Sequential => state
                        .train_step_feature_transfer_v4(&groups, value_coefficient, learning_rate)
                        .map_err(err)?,
                    UpdateBackwardExecutionV1::FixedPartition4 => state
                        .train_step_feature_transfer_v4_fixed_partition_v1(
                            &groups,
                            value_coefficient,
                            learning_rate,
                            fixed_partition_backward_worker_limit_v1(),
                        )
                        .map_err(err)?,
                    // Refused at the top: the fixed tree is the GAE loss's.
                    UpdateBackwardExecutionV1::FixedTreeV1 => {
                        return Err(FIXED_TREE_NOT_THIS_STEP_V1.into())
                    }
                }
            }
            (ExpandedUpdateBackendV1::Cuda { device_ordinal }, FreshLineageGenerationV1::V3) => {
                #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
                {
                    state
                        .train_step_cuda_feature_transfer_v3(
                            &groups,
                            value_coefficient,
                            learning_rate,
                            device_ordinal,
                        )
                        .map_err(err)?
                }
                #[cfg(not(feature = "experimental-burn-net8-packed-cuda-v1"))]
                {
                    let _ = device_ordinal;
                    return Err("CUDA update backend was not compiled".into());
                }
            }
            (ExpandedUpdateBackendV1::Cuda { device_ordinal }, FreshLineageGenerationV1::V4) => {
                // `backward_execution` is already proven `Sequential` here: the
                // guard above rejects any non-CPU backend paired with
                // `fixed_partition_4` before this match ever runs, matching
                // `NativeTrainingNumericalBackendV1::CudaBurnDense`'s
                // `accepts_backward_worker_limit_v1` rule (worker_limit == 1
                // only). Nothing below needs to check it again.
                #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
                {
                    state
                        .train_step_cuda_feature_transfer_v4(
                            &groups,
                            value_coefficient,
                            learning_rate,
                            device_ordinal,
                        )
                        .map_err(err)?
                }
                #[cfg(not(feature = "experimental-burn-net8-packed-cuda-v1"))]
                {
                    let _ = device_ordinal;
                    return Err("CUDA update backend was not compiled".into());
                }
            }
        },
        ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. } => {
            let gae = gae_targets
                .as_ref()
                .expect("computed above whenever loss_selection is gae_advantage_value/v1");
            match (update_backend, generation) {
                (ExpandedUpdateBackendV1::Cpu, _) if ex1_teacher.is_some() => {
                    // Every EX1 update takes the external auxiliary path with
                    // step telemetry; with no rows it is the inactive path,
                    // bit-identical to ordinary.
                    let (receipt, rows) = ex1_teacher.as_ref().expect("guarded");
                    let options = ex1.as_ref().expect("teacher implies options");
                    // W5: each played root's (slot, step) as its (group,
                    // substep) in this batch.
                    let policy_mask = ex1_update_v1::w5_policy_mask_v1(receipt, &tensor_groups)?;
                    let masked_rows = policy_mask.len();
                    let input = ex1_update_v1::ex1_auxiliary_input_v1(
                        rows,
                        options,
                        generation,
                        policy_mask,
                    );
                    let (result, auxiliary) = state
                        .train_step_gae_external_auxiliary_v1(
                            generation,
                            &groups,
                            &gae.value_targets,
                            &gae.advantages,
                            value_coefficient,
                            learning_rate,
                            None,
                            &input,
                        )
                        .map_err(err)?;
                    let model = state.model_v1();
                    let combined = model.parameter_snapshot_v1();
                    let movement = ex1_update_v1::ex1_movement_v1(
                        rows,
                        model,
                        generation,
                        &combined,
                        auxiliary.ordinary_only_parameters.as_deref(),
                    )?;
                    ex1_auxiliary = Some(json!({"rows":rows.len(),
                        "denominator":crate::ex1_v1::EX1_DENOMINATOR_V1,
                        "coefficient":options.coefficient,
                        "kl_before":auxiliary.divergences_before,
                        "auxiliary_loss":auxiliary.auxiliary_loss,
                        "total_loss":f64::from(result.loss) + auxiliary.auxiliary_loss,
                        "gradient_components":auxiliary.gradient_components,
                        "auxiliary_head_l2":auxiliary.auxiliary_head_l2,
                        "ordinary_head_l2":auxiliary.ordinary_head_l2,
                        "auxiliary_bias_residual":auxiliary.auxiliary_bias_residual,
                        "cap":auxiliary.cap,"adam_steps":auxiliary.adam_steps,
                        "movement":movement,"thresholds":ex1_update_v1::ex1_thresholds_v1()}));
                    if options.w5.is_some() {
                        let exposure = ex1_auxiliary.as_mut().expect("just set");
                        exposure["pg_masked_rows"] = json!(masked_rows);
                        exposure["step_telemetry"] = json!(input.step_telemetry);
                    }
                    result
                }
                (ExpandedUpdateBackendV1::Cpu, _)
                    if st_teacher.as_ref().is_some_and(|(_, rows)| {
                        !rows.is_empty()
                            || search_targets
                                .as_ref()
                                .is_some_and(search_targets_v1::stage_b2_v1)
                    }) =>
                {
                    let (_, rows) = st_teacher.as_ref().expect("guarded");
                    let options = search_targets.as_ref().expect("teacher implies options");
                    let input = search_targets_v1::auxiliary_input_v1(rows, options, generation);
                    let (result, auxiliary) = state
                        .train_step_gae_external_auxiliary_v1(
                            generation,
                            &groups,
                            &gae.value_targets,
                            &gae.advantages,
                            value_coefficient,
                            learning_rate,
                            None,
                            &input,
                        )
                        .map_err(err)?;
                    st_auxiliary = Some(json!({"rows":rows.len(),
                        "denominator":options.denominator,"coefficient":options.coefficient,
                        "kl_before":auxiliary.divergences_before,
                        "auxiliary_loss":auxiliary.auxiliary_loss,
                        "total_loss":f64::from(result.loss) + auxiliary.auxiliary_loss,
                        "gradient_components":auxiliary.gradient_components,
                        "auxiliary_head_l2":auxiliary.auxiliary_head_l2,
                        "ordinary_head_l2":auxiliary.ordinary_head_l2,
                        "auxiliary_bias_residual":auxiliary.auxiliary_bias_residual}));
                    if let Some(exposure) = st_auxiliary.as_mut() {
                        if let Some(cap) = auxiliary.cap {
                            exposure["cap"] = cap;
                        }
                        if let Some(steps) = auxiliary.adam_steps {
                            exposure["adam_steps"] = steps;
                        }
                    }
                    result
                }
                (ExpandedUpdateBackendV1::Cpu, _) if sq_teacher.is_some() => {
                    let (_, input) = sq_teacher.as_ref().expect("guarded");
                    let (result, auxiliary) = state
                        .train_step_gae_soft_targets_v1(
                            generation,
                            &groups,
                            &gae.value_targets,
                            &gae.advantages,
                            value_coefficient,
                            learning_rate,
                            None,
                            input,
                        )
                        .map_err(err)?;
                    sq_auxiliary = auxiliary;
                    result
                }
                (ExpandedUpdateBackendV1::Cpu, _) if e_teacher.is_some() => {
                    let (_, input) = e_teacher.as_ref().expect("guarded");
                    let (result, auxiliary) = state
                        .train_step_gae_e_supported_v1(
                            generation,
                            &groups,
                            &gae.value_targets,
                            &gae.advantages,
                            value_coefficient,
                            learning_rate,
                            None,
                            input,
                        )
                        .map_err(err)?;
                    e_auxiliary = auxiliary;
                    result
                }

                (ExpandedUpdateBackendV1::Cpu, _)
                    if matches!(line_b_teacher, Some((_, Some(_)))) =>
                {
                    let Some((_, Some(input))) = &line_b_teacher else {
                        unreachable!("guarded by the arm")
                    };
                    let (result, auxiliary) = state
                        .train_step_gae_feature_transfer_line_b_v1(
                            generation,
                            &groups,
                            &gae.value_targets,
                            &gae.advantages,
                            value_coefficient,
                            learning_rate,
                            match backward_execution {
                                UpdateBackwardExecutionV1::Sequential => None,
                                UpdateBackwardExecutionV1::FixedPartition4 => {
                                    Some(fixed_partition_backward_worker_limit_v1())
                                }
                                // Refused at the top: no line (b) under it.
                                UpdateBackwardExecutionV1::FixedTreeV1 => {
                                    return Err(FIXED_TREE_NOT_THIS_STEP_V1.into())
                                }
                            },
                            input,
                        )
                        .map_err(err)?;
                    line_b_auxiliary = Some(auxiliary);
                    result
                }
                // Opt-in: the plain update with the gradient reduced in fixed
                // chunks and a fixed tree, on the preparation workers.
                (ExpandedUpdateBackendV1::Cpu, _) if backward_execution.is_fixed_tree_v1() => state
                    .train_step_gae_feature_transfer_arithmetic_v2_v1(
                        generation,
                        &groups,
                        &gae.value_targets,
                        &gae.advantages,
                        value_coefficient,
                        learning_rate,
                        preparation_workers.unwrap_or(1),
                        &mut gae_phase_recorder,
                    )
                    .map_err(err)?,
                (ExpandedUpdateBackendV1::Cpu, _) => state
                    .train_step_gae_feature_transfer_profiled_v1(
                        generation,
                        &groups,
                        &gae.value_targets,
                        &gae.advantages,
                        value_coefficient,
                        learning_rate,
                        match backward_execution {
                            UpdateBackwardExecutionV1::Sequential => None,
                            UpdateBackwardExecutionV1::FixedPartition4 => {
                                Some(fixed_partition_backward_worker_limit_v1())
                            }
                            // The arm above takes every fixed-tree update.
                            UpdateBackwardExecutionV1::FixedTreeV1 => {
                                return Err(FIXED_TREE_NOT_THIS_STEP_V1.into())
                            }
                        },
                        preparation_workers.unwrap_or(1),
                        &mut gae_phase_recorder,
                    )
                    .map_err(err)?,
                (ExpandedUpdateBackendV1::Cuda { device_ordinal }, _)
                    if matches!(line_b_teacher, Some((_, Some(_)))) =>
                {
                    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
                    {
                        let Some((_, Some(input))) = &line_b_teacher else {
                            unreachable!("guarded by the arm")
                        };
                        let (result, cuda) = state
                            .train_step_cuda_gae_feature_transfer_line_b_v1(
                                generation,
                                &groups,
                                &gae.value_targets,
                                &gae.advantages,
                                value_coefficient,
                                learning_rate,
                                device_ordinal,
                                input,
                            )
                            .map_err(err)?;
                        let max_discrepancy = cuda
                            .envelope
                            .iter()
                            .map(|root| root.max_abs_log_probability_discrepancy)
                            .fold(0.0_f64, f64::max);
                        let within_bound = cuda
                            .envelope
                            .iter()
                            .all(|root| root.max_abs_log_probability_discrepancy <= root.bound);
                        let max_host_refold = cuda
                            .envelope
                            .iter()
                            .map(|root| root.host_refold_abs_discrepancy)
                            .fold(0.0_f64, f64::max);
                        // The declared envelope (review change 9) beside the
                        // gate-implied per-root bound; a root beyond the
                        // declared constant already failed the update.
                        line_b_envelope = Some(json!({"roots": cuda.envelope,
                            "max_abs_log_probability_discrepancy": max_discrepancy,
                            "within_bound": within_bound,
                            "declared_envelope":
                                crate::line_b_teacher_target_v1::LINE_B_CUDA_ENVELOPE_V1,
                            "within_declared_envelope": max_discrepancy
                                <= crate::line_b_teacher_target_v1::LINE_B_CUDA_ENVELOPE_V1,
                            "max_host_refold_abs_discrepancy": max_host_refold}));
                        line_b_auxiliary = Some(cuda.auxiliary);
                        result
                    }
                    #[cfg(not(feature = "experimental-burn-net8-packed-cuda-v1"))]
                    {
                        let _ = device_ordinal;
                        return Err("CUDA update backend was not compiled".into());
                    }
                }
                (
                    ExpandedUpdateBackendV1::Cuda { device_ordinal },
                    FreshLineageGenerationV1::V3,
                ) => {
                    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
                    {
                        state
                            .train_step_cuda_gae_feature_transfer_v3(
                                &groups,
                                &gae.value_targets,
                                &gae.advantages,
                                value_coefficient,
                                learning_rate,
                                device_ordinal,
                            )
                            .map_err(err)?
                    }
                    #[cfg(not(feature = "experimental-burn-net8-packed-cuda-v1"))]
                    {
                        let _ = device_ordinal;
                        return Err("CUDA update backend was not compiled".into());
                    }
                }
                (
                    ExpandedUpdateBackendV1::Cuda { device_ordinal },
                    FreshLineageGenerationV1::V4,
                ) => {
                    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
                    {
                        state
                            .train_step_cuda_gae_feature_transfer_v4(
                                &groups,
                                &gae.value_targets,
                                &gae.advantages,
                                value_coefficient,
                                learning_rate,
                                device_ordinal,
                            )
                            .map_err(err)?
                    }
                    #[cfg(not(feature = "experimental-burn-net8-packed-cuda-v1"))]
                    {
                        let _ = device_ordinal;
                        return Err("CUDA update backend was not compiled".into());
                    }
                }
            }
        }
    };
    let learner_elapsed = learner_started.elapsed();
    gae_phase_recorder
        .finish_update_v1(u64::try_from(learner_elapsed.as_nanos()).unwrap_or(u64::MAX));
    let learner_update_seconds = learner_elapsed.as_secs_f64();
    // Restore every frozen tensor and its moments before any publication;
    // from_snapshot_v1 revalidates the manifest and the canonical gauge.
    let frozen_tensor_sha256 = match masked_before {
        Some((mask, before)) => {
            let mut after = state.snapshot_v1().map_err(err)?;
            mask.restore_frozen_v1(&before, &mut after).map_err(err)?;
            state =
                NativePolicyValueTrainStateV1::from_snapshot_v1(state.model_v1().clone(), &after)
                    .map_err(err)?;
            let frozen = hex(&mask.frozen_sha256_v1(&after));
            ensure(
                frozen == hex(&mask.frozen_sha256_v1(&before)),
                "head-only mask left a frozen tensor changed",
            )?;
            Some(frozen)
        }
        None => None,
    };
    // Line (b) rescore (proposal 12:51): the same roots before and after this
    // update with the frozen targets, from the published parameters.
    let line_b_rescore = match &line_b_teacher {
        Some((_, Some(input))) => Some(line_b_teacher_packet_v1::line_b_rescore_v1(
            input,
            &groups,
            state.model_v1(),
            generation,
        )?),
        _ => None,
    };
    // SQ1 movement (design section 6.2): each taught root rescored by the
    // updated model, as deployed masses before and after the step.
    let sq_movement = match &sq_teacher {
        Some((_, input)) => {
            let model = state.model_v1();
            let mut rows = Vec::with_capacity(input.rows.len());
            for row in &input.rows {
                let (saved, tensor) = &tensor_groups[row.group_index].2[row.substep_index];
                let view = encoded_decision_view_generic_v1(tensor, generation);
                let after = match generation {
                    FreshLineageGenerationV1::V3 => model.forward_feature_transfer_v3(view),
                    FreshLineageGenerationV1::V4 => model.forward_feature_transfer_v4(view),
                }
                .map_err(err)?
                .logits;
                let before: Vec<f32> = saved.logits.iter().map(|&b| f32::from_bits(b)).collect();
                let mut scratch = WideCategoricalScratchV1::default();
                let mass = |logits: &[f32], scratch: &mut WideCategoricalScratchV1| {
                    scratch.apportion(logits).map(|m| {
                        m.iter()
                            .map(|&x| x as f64 / (u64::MAX as f64 + 1.0))
                            .collect::<Vec<f64>>()
                    })
                };
                let b = mass(&before, &mut scratch).map_err(err)?;
                let a = mass(&after, &mut scratch).map_err(err)?;
                let top = row
                    .target
                    .probabilities
                    .iter()
                    .enumerate()
                    .fold(0, |best, (i, &v)| {
                        if v > row.target.probabilities[best] {
                            i
                        } else {
                            best
                        }
                    });
                rows.push(
                    json!({"group_index":row.group_index,"substep_index":row.substep_index,
                    "deployed_tv":0.5 * b.iter().zip(&a).map(|(x, y)| (x - y).abs()).sum::<f64>(),
                    "target_top":top,"deployed_top_before":b[top],"deployed_top_after":a[top]}),
                );
            }
            Some(rows)
        }
        None => None,
    };
    // The offset lived for this update's step only.
    state.set_london_keep_offset_v1(None);
    state.set_priority_pass_offset_v1(None);
    // So did the pregame announcement step scale; its step left a record.
    state.set_pregame_announcement_step_scale_v1(None);
    let pregame_announcement_step = state.take_pregame_announcement_step_record_v1();
    ensure(
        pregame_announcement_step.is_some() == pregame_announcement_step_scale.is_some(),
        "the pregame announcement step scale did not reach the plain GAE step",
    )?;
    let checkpoint_started = std::time::Instant::now();
    // The checkpoint records the live state's tensors where the state holds
    // them, after the snapshot's validation, under the state's own digest.
    let tensors = state.tensors_v1().map_err(err)?;
    let after = hex(&state.state_sha256_v1().map_err(err)?);
    fs::create_dir(&output_directory).map_err(err)?;
    let e_packet_pin = e_teacher
        .as_ref()
        .map(|(packet, _)| publish_json(&output_directory, "e-supported-teacher.json", packet))
        .transpose()?;
    let sq_packet_pin = sq_teacher
        .as_ref()
        .map(|(packet, _)| publish_json(&output_directory, "soft-q-teacher.json", packet))
        .transpose()?;
    let st_census_pin = st_teacher
        .as_ref()
        .map(|(census, _)| publish_json(&output_directory, "search-targets.json", census))
        .transpose()?;
    let ex1_pin = match (&ex1_teacher, &ex1_auxiliary) {
        (Some((receipt, _)), Some(exposure)) => {
            let mut document = receipt.clone();
            document["schema"] = json!("ex1-update/v1");
            document["gradient_exposure"] = exposure.clone();
            Some(publish_json(
                &output_directory,
                "ex1-update.json",
                &document,
            )?)
        }
        (None, None) => None,
        _ => return Err("ex1 update lacks its auxiliary step".into()),
    };
    let checkpoint = ExpandedCheckpointV1 {
        arithmetic: backward_execution.arithmetic_v2(),
        schema: match &transfer {
            Some(context) if context.is_fresh_v1() => {
                fresh_registry_transfer_source::CHECKPOINT_SCHEMA_TRANSFER
            }
            Some(_) => registry_transfer_source::CHECKPOINT_SCHEMA_TRANSFER,
            None => ordinary_checkpoint_schema_v1(policy.identity_v1()),
        }
        .into(),
        // Read from the loaded policy's own generation, never a hardcoded
        // V3 constant on a fresh-V4 policy (the single-accessor mitigation).
        // The update arithmetic above now dispatches on this same
        // `generation` value, so this label matches what actually ran.
        // Under the no-state-digest contract, the converted digest beside the
        // base encoding, with the contract member.
        feature_contract_digest: no_state_digest_v1::effective_contract_digest_v1(&policy),
        feature_encoding_digest: policy.feature_identity_v1().feature_encoding_digest.into(),
        card_db_hash: format!("{KERNEL_CARDDB_HASH:016x}"),
        source_import: policy.identity_v1().clone(),
        state_sha256: after.clone(),
        e_supported:e_supported.as_ref().map(|options|json!({
            "continuation":e_supported_teacher_v1::continuation_identity(options),"packet":e_packet_pin})),
        soft_q:soft_q.as_ref().map(|options|json!({
            "continuation":soft_q_teacher_v1::continuation_identity(options),"packet":sq_packet_pin})),
        search_targets:search_targets.as_ref().map(|options|json!({
            "continuation":search_targets_v1::continuation_identity(options),
            "packet":options.packet,"census":st_census_pin})),
        ex1: ex1.as_ref().map(|options| {
            let mut saved = json!({
                "continuation":ex1_update_v1::continuation_identity(options),
                "collection":options.collection,"receipt":ex1_pin});
            if options.w5.is_some() {
                saved["w5_next_update"] = json!(options.update + 1);
            }
            saved
        }),
        adam_step: tensors.adam_step,
        scorer_bias_anchor_bits: tensors.scorer_bias_anchor_bits,
        // Borrowed from the state: both formats write each value's bits
        // straight from it, the bytes an owned copy (`ParameterBitsV1`) would
        // write.
        parameters: tensors
            .parameters
            .iter()
            .map(ParameterBitsRefV1::from)
            .collect(),
        first_moments: tensors
            .first_moments
            .iter()
            .map(ParameterBitsRefV1::from)
            .collect(),
        second_moments: tensors
            .second_moments
            .iter()
            .map(ParameterBitsRefV1::from)
            .collect(),
        trajectories: trajectories.clone(),
        loss_identity: loss_selection.loss_identity_v1().into(),
        gamma_bits: match &loss_selection {
            ExpandedLossSelectionV1::TerminalReinforceValueV3 => None,
            ExpandedLossSelectionV1::GaeAdvantageValueV1 { gamma, .. }
            | ExpandedLossSelectionV1::GaeUniformKlRecoveryV1 { gamma, .. } => {
                Some(gamma.to_bits())
            }
        },
        gae_lambda_bits: match &loss_selection {
            ExpandedLossSelectionV1::TerminalReinforceValueV3 => None,
            ExpandedLossSelectionV1::GaeAdvantageValueV1 { lambda, .. }
            | ExpandedLossSelectionV1::GaeUniformKlRecoveryV1 { lambda, .. } => {
                Some(lambda.to_bits())
            }
        },
        entropy_coefficient_bits: match &loss_selection {
            ExpandedLossSelectionV1::GaeUniformKlRecoveryV1 { .. } => Some(0.0_f32.to_bits()),
            ExpandedLossSelectionV1::TerminalReinforceValueV3 => None,
            ExpandedLossSelectionV1::GaeAdvantageValueV1 {
                entropy_coefficient,
                ..
            } => Some(entropy_coefficient.to_bits()),
        },
        exploration: if matches!(
            loss_selection,
            ExpandedLossSelectionV1::GaeUniformKlRecoveryV1 { .. }
        ) {
            Some(loss_selection)
        } else {
            None
        },
        learning_rate_bits: learning_rate.to_bits(),
        value_coefficient_bits: value_coefficient.to_bits(),
        registry_transfer: transfer
            .as_ref()
            .map(|context| context.after_update(tensors.adam_step))
            .transpose()?,
        archive_distillation: None,
        training_math,
        input_contract: input_contract.clone(),
    };
    // The default (`Auto`) resolves here, on the checkpoint itself, so the
    // choice cannot disagree with the scope gate; an explicit v2 outside the
    // gate is refused by name.
    let record_format = record_format.resolve_v1(&checkpoint)?;
    // An envelope (`record_envelope_v1`) seals exactly these record bytes;
    // the default publishes them as they are.
    let record = match record_format {
        CheckpointRecordFormatV1::V1 | CheckpointRecordFormatV1::Auto => {
            serialize_json_v1("checkpoint.json", &checkpoint)?
        }
        CheckpointRecordFormatV1::V2 => checkpoint_container_v1::encode_v1(&checkpoint)?,
    };
    // A container's metadata view is its JSON document (`metadata_view_v1`,
    // sealed or not): kept for the next update's metadata probe of this pin.
    let metadata_document = match record_format {
        CheckpointRecordFormatV1::V2 => {
            Some(checkpoint_container_v1::document_v1(&record)?.to_vec())
        }
        CheckpointRecordFormatV1::V1 | CheckpointRecordFormatV1::Auto => None,
    };
    let checkpoint_pin = publish_json_shared_v1(
        &output_directory,
        "checkpoint.json",
        &Arc::new(record_envelope.seal_owned_v1(record)?),
    )?;
    // Readback exercises the real same-format continuation loader.
    let resumed_source = ExpandedModelSourceV1 {
        checkpoint: Some(checkpoint_pin.clone()),
        ..source.clone()
    };
    if backward_execution.is_fixed_tree_v1() {
        backward_execution.validate_source_arithmetic(&resumed_source)?;
    }
    let (_, restored) = initialize_any_math_v1(&resumed_source)?;
    ensure(
        hex(&restored.state_sha256_v1().map_err(err)?) == after
            && restored.training_math_v1() == training_math,
        "published checkpoint round trip differs",
    )?;
    if let Some(document) = metadata_document {
        checkpoint_metadata_memo_v1::remember_v1(&checkpoint_pin.sha256, &document);
    }
    if record_format == CheckpointRecordFormatV1::V2 {
        // Design section 3: the restored state equals the published one item
        // for item (Adam step, anchor, every tensor's name, shape and bits),
        // beyond the state digest. Compared in place, without copies.
        let back = restored.tensors_v1().map_err(err)?;
        let same = checkpoint_container_v1::same_tensors_v1;
        ensure(
            back.adam_step == checkpoint.adam_step
                && back.scorer_bias_anchor_bits == checkpoint.scorer_bias_anchor_bits
                && same(&back.parameters, &checkpoint.parameters)
                && same(&back.first_moments, &checkpoint.first_moments)
                && same(&back.second_moments, &checkpoint.second_moments),
            "published checkpoint container round trip differs",
        )?;
    }
    let mut result = json!({"schema":"mtg-kernel-expanded-deck-update/v1", "complete":true, "source":source, "trajectories":trajectories, "checkpoint":checkpoint_pin, "before_state_sha256":before, "after_state_sha256":after, "adam_step":update.adam_step, "physical_decisions":groups.len(), "policy_substeps":update.selected_outputs.len(), "loss":update.loss, "policy_sum":update.policy_sum, "value_sum":update.value_sum, "checkpoint_readback":true, "numerical_backend":"native-cpu-sequential", "loss_identity":loss_selection.loss_identity_v1(), "claim":"engineering update only; no playing-strength or production-throughput claim"});
    if let Some(mut exploration) = exploration_report {
        let gauge = &update.scorer_bias_gauge;
        exploration["scorer_bias_gauge"] = json!({
            "substep_count":gauge.substep_count,"total_action_count":gauge.total_action_count,
            "raw_gradient_residual":gauge.raw_gradient_residual,"high_precision_residual":gauge.high_precision_residual,
            "per_substep_bound_sum":gauge.per_substep_bound_sum,"cross_substep_bound":gauge.cross_substep_bound,
            "derived_absolute_bound":gauge.derived_absolute_bound,
            "parameter_before_bits":gauge.parameter_before_bits,"parameter_after_bits":gauge.parameter_after_bits,
            "within_bound":f64::from(gauge.raw_gradient_residual).abs()<=gauge.derived_absolute_bound
                && gauge.high_precision_residual.abs()<=gauge.derived_absolute_bound,
            "anchor_preserved":gauge.parameter_before_bits==gauge.parameter_after_bits
        });
        result["exploration"] = exploration;
    }
    update_backend.record_update_execution_v1(&mut result);
    // Present only under the fixed tree, so every other receipt gains no key.
    if let Some(record) = backward_execution.receipt_v1(update.selected_outputs.len()) {
        result["numerical_backend"] = record["numerical_backend"].clone();
        result["backward_execution"] = record;
    }
    training_math.record_v1(&mut result);
    if let Some(record) = &input_contract {
        result["input_contract"] = json!(record);
    }
    if let Some(frozen) = frozen_tensor_sha256 {
        // The update's scorer-bias gauge (the step refuses a residual beyond
        // its derived bound, so a published update is within it).
        let gauge = &update.scorer_bias_gauge;
        result["line_b"] = json!({"optimizer_mask": HEAD_ONLY_MASK_VERSION_V1,
            "frozen_tensor_sha256": frozen,
            "scorer_bias_gauge": {"substep_count": gauge.substep_count,
                "raw_gradient_residual": gauge.raw_gradient_residual,
                "high_precision_residual": gauge.high_precision_residual,
                "per_substep_bound_sum": gauge.per_substep_bound_sum,
                "cross_substep_bound": gauge.cross_substep_bound,
                "derived_absolute_bound": gauge.derived_absolute_bound,
                "within_bound": f64::from(gauge.raw_gradient_residual).abs()
                    <= gauge.derived_absolute_bound
                    && gauge.high_precision_residual.abs() <= gauge.derived_absolute_bound,
                "anchor_preserved": gauge.parameter_after_bits == gauge.parameter_before_bits}});
    }
    if let Some((packet, _)) = &line_b_teacher {
        let packet_pin = publish_json(&output_directory, "line-b-teacher-packet.json", packet)?;
        result["line_b"]["teacher"] = line_b_teacher_packet_v1::line_b_teacher_receipt_v1(
            packet,
            &packet_pin,
            line_b_auxiliary.as_ref(),
            line_b_rescore.as_deref(),
            teacher_seconds,
        );
        result["line_b"]["teacher"]["census_by_list"] = line_b_census.unwrap();
        if let Some(envelope) = line_b_envelope {
            result["line_b"]["teacher"]["cuda_envelope"] = envelope;
        }
        if let Some(permuted) = line_b_permuted {
            result["line_b"]["teacher"]["permuted_control"] = permuted;
        }
    }
    // Advantage statistics (design section 3), gated on the new loss
    // identity only: a v3 update's `gae_targets` is always `None`, so v3
    // receipts gain zero new keys.
    if let Some(gae) = &gae_targets {
        result["advantage_statistics"] = json!(gae.statistics);
        // Present only under the terminal pregame advantage, so a default
        // receipt gains no key.
        if let Some(pregame) = &gae.pregame {
            result["pregame_advantage"] = json!(pregame);
        }
    }
    // Present only under the pregame announcement step scale, so every other
    // receipt gains no key.
    if let Some(record) = pregame_announcement_step {
        result["pregame_announcement_step"] = json!({
            "scale": record.scale,
            "routed_groups": record.routed_groups,
            "announcement_gradient_l2": record.announcement_gradient_l2,
            "rest_gradient_l2": record.rest_gradient_l2,
        });
    }
    if let Some(telemetry) = preparation_telemetry {
        result["update_preparation"] = serde_json::to_value(telemetry).map_err(err)?;
    }
    result["input_read_seconds"] = json!(input_read_seconds);
    result["behavior_replay_seconds"] = json!(behavior_replay_seconds);
    result["learner_update_seconds"] = json!(learner_update_seconds);
    if profile_gae && !gae_phase_profile.records_v1().is_empty() {
        result["gae_phase_profile"] = json!({
            "update_elapsed_ns": gae_phase_profile.update_elapsed_ns_v1(),
            "records": gae_phase_profile.records_v1().iter().map(|record| json!({
                "phase": record.phase.label_v1(),
                "elapsed_ns": record.elapsed_ns,
            })).collect::<Vec<_>>(),
        });
    }
    result["checkpoint_io_seconds"] = json!(checkpoint_started.elapsed().as_secs_f64());
    result["update_elapsed_seconds"] = json!(update_started.elapsed().as_secs_f64());
    // Timings include checkpoint readback, but not this final receipt's
    // publication. They never enter checkpoint parameters or state hashes.
    if let Some((packet, _)) = &e_teacher {
        let pin = e_packet_pin
            .as_ref()
            .expect("E packet published before checkpoint");
        result["e_supported"] = json!({"method":crate::regret_census_v1::stage4a::e_supported::METHOD,
            "packet":pin,"scheduled":packet["scheduled"],"valid":packet["valid"],
            "gradient_exposure":e_auxiliary,"teacher_seconds":teacher_seconds});
    }
    if let Some((packet, _)) = &sq_teacher {
        let pin = sq_packet_pin
            .as_ref()
            .expect("SQ1 packet published before checkpoint");
        result["soft_q"] = json!({"method":soft_q_teacher_v1::SOFT_Q_METHOD_V1,
            "packet":pin,"scheduled":packet["scheduled"],"available":packet["available"],
            "gradient_exposure":sq_auxiliary,"movement":sq_movement,"teacher_seconds":teacher_seconds});
    }
    if let Some((census, _)) = &st_teacher {
        let options = search_targets.as_ref().expect("teacher implies options");
        result["search_targets"] = json!({"method":search_targets_v1::SEARCH_TARGETS_METHOD_V1,
            "packet":options.packet,"census":st_census_pin,"rows":census["rows"],
            "denominator":options.denominator,"coefficient_bits":options.coefficient.to_bits(),
            "gradient_exposure":st_auxiliary,"teacher_seconds":teacher_seconds});
    }
    if let (Some((receipt, _)), Some(options)) = (&ex1_teacher, &ex1) {
        let exposure = ex1_auxiliary.as_ref().expect("an ex1 step");
        result["ex1"] = json!({"method":ex1_update_v1::EX1_METHOD_V1,"receipt":ex1_pin,
            "collection":options.collection,"rows":receipt["rows"],
            "rows_dropped":receipt["rows_dropped"],"searches":receipt["searches"],
            "searches_failed":receipt["searches_failed"],"cap":exposure["cap"],
            "adam_steps":exposure["adam_steps"],"teacher_seconds":teacher_seconds});
    }
    #[cfg(test)]
    if take_crash_point_for_test_v1() {
        return Err("crash point: the checkpoint is published, update.json is not".into());
    }
    #[cfg(feature = "gpu-exact-v1")]
    resident_commit_point_v1("before-marker")?;
    publish_json(&output_directory, "update.json", &result)?;
    #[cfg(feature = "gpu-exact-v1")]
    if backward_execution.is_fixed_tree_v1() {
        resident_commit_point_v1("before-promotion")?;
        promote_resident_v1(&restored.tensors_v1().map_err(err)?, &after);
        resident_commit_point_v1("after-marker")?;
    }
    Ok(result)
}

// ------------------------------------------------ resident GPU update (E4 M1)

/// Names the host's predecessor to the resident batched device before an
/// arithmetic-v2 update (`--gpu-batched-v2-resident`), and returns the
/// update's lease (None without the resident device): the caller holds it
/// until the update returns, and a second concurrent update is refused.
/// Execution only: no checkpoint, committed record or run identity changes.
#[cfg(feature = "gpu-exact-v1")]
pub(crate) fn begin_resident_update_v1(
    source: &ExpandedModelSourceV1,
    adam_step: u64,
    state_sha256: &str,
) -> Result<Option<crate::gpu_exact_v1::batched_v2::ResidentLeaseV1>, String> {
    use crate::gpu_exact_v1::batched_v2;
    if !batched_v2::resident_installed() {
        return Ok(None);
    }
    let wide = source
        .w_learner
        .as_ref()
        .map_or("", |w| w.initial.sha256.as_str());
    let lineage = batched_v2::lineage_sha256_v1(&[
        &source.play_import.sha256,
        &source.feature_transfer.expected_feature_contract_digest,
        &source.feature_transfer.expected_feature_encoding_digest,
        wide,
    ]);
    batched_v2::begin_update_v1(batched_v2::ExpectedPredecessorV2 {
        lineage_sha256: lineage,
        adam_step,
        state_sha256: state_sha256.to_owned(),
    })
    .map(Some)
}

/// A commit point of a resident update, where the fault cases
/// `fail-POINT` (the update returns an error) and `exit-POINT` (the process
/// ends at once) apply. Points: `before-marker` (checkpoint durable and read
/// back, `update.json` not yet published), `before-promotion` (`update.json`
/// durable, the device not yet promoted) and `after-marker` (promoted).
#[cfg(feature = "gpu-exact-v1")]
pub(crate) fn resident_commit_point_v1(point: &str) -> Result<(), String> {
    use crate::gpu_exact_v1::batched_v2;
    if !batched_v2::resident_installed() {
        return Ok(());
    }
    if batched_v2::fault_v1(&format!("exit-{point}")) {
        batched_v2::resident_event_v1("process-exit", serde_json::json!({"point": point}));
        std::process::exit(86);
    }
    if batched_v2::fault_v1(&format!("fail-{point}")) {
        return Err(format!("fault case: the update stopped {point}"));
    }
    Ok(())
}

/// Promotes the resident device's candidate to the committed state, after
/// the durable marker. A failed promotion invalidates the device (the next
/// update reloads from this checkpoint); the committed update stands.
#[cfg(feature = "gpu-exact-v1")]
pub(crate) fn promote_resident_v1(
    tensors: &crate::native_policy_train_step_v1::TrainTensorsV1<'_>,
    state_sha256: &str,
) {
    use crate::gpu_exact_v1::batched_v2;
    if !batched_v2::resident_installed() {
        return;
    }
    fn section<'a>(
        tensors: &[crate::native_policy_value_net_v1::NativeNamedTensorRefV1<'a>],
    ) -> Vec<&'a [f32]> {
        tensors.iter().map(|t| t.values).collect()
    }
    let parameters = section(&tensors.parameters);
    let first = section(&tensors.first_moments);
    let second = section(&tensors.second_moments);
    if let Err(error) = batched_v2::promote_v1(state_sha256, [&parameters, &first, &second]) {
        batched_v2::resident_event_v1("promotion-failed", serde_json::json!({"error": error}));
    }
}

#[cfg(test)]
thread_local! {
    /// Bookkeeping design 2.3's crash point, for tests: the next update on
    /// this thread stops after its checkpoint's publication and readback and
    /// before `update.json`.
    static CRASH_POINT_FOR_TEST_V1: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn arm_crash_point_for_test_v1() {
    CRASH_POINT_FOR_TEST_V1.with(|flag| flag.set(true));
}

#[cfg(test)]
fn take_crash_point_for_test_v1() -> bool {
    CRASH_POINT_FOR_TEST_V1.with(|flag| flag.replace(false))
}

fn seat(p: PlayerSeatV1) -> u8 {
    match p {
        PlayerSeatV1::P0 => 0,
        PlayerSeatV1::P1 => 1,
    }
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn ensure(ok: bool, message: &str) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(message.into())
    }
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn sha(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

#[cfg(test)]
fn read_trajectory_batch_v1(
    pins: &[PinnedFileV1],
    workers: usize,
) -> Result<Vec<ExpandedTrajectoryV1>, String> {
    read_trajectory_batch_bounded_v1(pins, workers, MAX_BATCH_BYTES)
}

/// Reads and parses a trajectory batch within the update's batch bound in bytes
/// (`max_trajectory_batch_mebibytes`; [`MAX_BATCH_BYTES`] by default).
fn read_trajectory_batch_bounded_v1(
    pins: &[PinnedFileV1],
    workers: usize,
    max_batch_bytes: u64,
) -> Result<Vec<ExpandedTrajectoryV1>, String> {
    let decoded =
        ordered_update_preparation::read_trajectories_bounded_v1(pins, workers, max_batch_bytes)?;
    let mut total = 0u64;
    let mut episodes = Vec::with_capacity(decoded.len());
    for (bytes, episode) in decoded {
        total = total.checked_add(bytes).ok_or("batch size overflow")?;
        if total > max_batch_bytes {
            return Err(record_envelope_v1::batch_bound_error_v1(max_batch_bytes));
        }
        episodes.push(episode);
    }
    Ok(episodes)
}

/// A pinned JSON document. A checkpoint container is read through its
/// exported v1 JSON (design 4.1, the JSON-compatibility interface), so every
/// typed reader of a checkpoint accepts either format with unchanged
/// semantics; hot paths use [`read_checkpoint_v1`] instead.
fn read_pinned<T: for<'de> Deserialize<'de>>(pin: &PinnedFileV1) -> Result<T, String> {
    let bytes = read_pinned_shared_v1(pin)?;
    serde_json::from_slice(&checkpoint_container_v1::json_document_v1(&bytes)?).map_err(err)
}

/// A pinned checkpoint's opened record bytes: shared directly from the
/// verified-bytes cache when unsealed, or the decompressed record when sealed
/// (`record_envelope_v1`).
fn read_checkpoint_record_v1(pin: &PinnedFileV1) -> Result<Arc<Vec<u8>>, String> {
    let shared = read_pinned_shared_v1(pin)?;
    match record_envelope_v1::open_v1(&shared, MAX_FILE_BYTES)? {
        std::borrow::Cow::Borrowed(_) => Ok(shared),
        std::borrow::Cow::Owned(record) => Ok(Arc::new(record)),
    }
}

/// A pinned checkpoint, from either format, decoded directly (design 4.1,
/// the direct-decode interface).
fn read_checkpoint_v1(pin: &PinnedFileV1) -> Result<ExpandedCheckpointV1, String> {
    checkpoint_container_v1::parse_checkpoint_v1(&read_pinned_shared_v1(pin)?)
}

/// Metadata fields of a pinned checkpoint, parsed from a v1 document or a
/// container's small JSON document, never from its tensor sections.
fn read_checkpoint_metadata_v1<T: for<'de> Deserialize<'de>>(
    pin: &PinnedFileV1,
) -> Result<T, String> {
    // The pinned file's check runs every time; only its view, a pure function
    // of the checked bytes, may come from the memo.
    let bytes = read_pinned_shared_v1(pin)?;
    if let Some(document) = checkpoint_metadata_memo_v1::lookup_v1(&pin.sha256) {
        return serde_json::from_slice(&document).map_err(err);
    }
    let view = checkpoint_container_v1::metadata_view_v1(&bytes)?;
    checkpoint_metadata_memo_v1::remember_v1(&pin.sha256, &view);
    serde_json::from_slice(&view).map_err(err)
}

/// Metadata views (`checkpoint_container_v1::metadata_view_v1`) of checkpoint
/// files this process checked, by their pinned SHA-256: a view is a pure
/// function of the file's bytes, so a probe of the same pin (after the same
/// file check) parses the remembered view instead of opening the envelope and
/// container again. Only views up to 1 MiB are kept: a container's JSON
/// document, not a production v1 JSON checkpoint (about 20 MB, whose view is
/// the whole file). Invocation-local, never persisted.
mod checkpoint_metadata_memo_v1 {
    use std::collections::VecDeque;
    use std::sync::Arc;

    /// The newest checkpoints a run probes: its current one and the one before.
    const ENTRIES_V1: usize = 4;
    /// A view larger than this is a v1 JSON checkpoint's whole file.
    const MAX_VIEW_BYTES_V1: usize = 1 << 20;

    type EntriesV1 = VecDeque<(String, Arc<Vec<u8>>)>;

    #[cfg(not(test))]
    fn with_entries_v1<R>(f: impl FnOnce(&mut EntriesV1) -> R) -> R {
        use std::sync::{Mutex, PoisonError};
        static ENTRIES: Mutex<EntriesV1> = Mutex::new(VecDeque::new());
        f(&mut ENTRIES.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Unit tests run in parallel threads: each keeps its own entries.
    #[cfg(test)]
    fn with_entries_v1<R>(f: impl FnOnce(&mut EntriesV1) -> R) -> R {
        thread_local! {
            static ENTRIES: std::cell::RefCell<EntriesV1> = const {
                std::cell::RefCell::new(VecDeque::new())
            };
        }
        ENTRIES.with(|entries| f(&mut entries.borrow_mut()))
    }

    pub(super) fn lookup_v1(sha256: &str) -> Option<Arc<Vec<u8>>> {
        with_entries_v1(|entries| {
            let index = entries.iter().position(|(key, _)| key == sha256)?;
            let entry = entries.remove(index)?;
            let view = Arc::clone(&entry.1);
            entries.push_back(entry);
            Some(view)
        })
    }

    pub(super) fn remember_v1(sha256: &str, view: &[u8]) {
        if view.len() > MAX_VIEW_BYTES_V1 {
            return;
        }
        let view = view.to_vec();
        with_entries_v1(|entries| {
            entries.retain(|(key, _)| key != sha256);
            while entries.len() >= ENTRIES_V1 {
                entries.pop_front();
            }
            entries.push_back((sha256.to_owned(), Arc::new(view)));
        });
    }

    #[cfg(test)]
    pub(super) fn clear_for_test_v1() {
        with_entries_v1(VecDeque::clear);
    }
}

fn read_pinned_bytes(pin: &PinnedFileV1) -> Result<Vec<u8>, String> {
    read_pinned_bytes_in_v1(verified_bytes_cache_v1::global_v1(), pin)
}

/// `read_pinned_bytes` returning shared bytes: with resident reads on and the
/// pin's bytes held, the held allocation itself (no copy); otherwise exactly
/// `read_pinned_bytes`'s bytes.
fn read_pinned_shared_v1(pin: &PinnedFileV1) -> Result<Arc<Vec<u8>>, String> {
    read_pinned_shared_in_v1(verified_bytes_cache_v1::global_v1(), pin)
}

/// `read_pinned_shared_v1` against the verified-bytes cache `cache`.
fn read_pinned_shared_in_v1(
    cache: &verified_bytes_cache_v1::VerifiedBytesCacheV1,
    pin: &PinnedFileV1,
) -> Result<Arc<Vec<u8>>, String> {
    if cache.resident_v1() {
        let metadata = fs::metadata(&pin.path).map_err(err)?;
        ensure(
            metadata.is_file() && metadata.len() <= MAX_FILE_BYTES,
            "input is not a bounded regular file",
        )?;
        if let Some(held) = cache.resident_bytes_v1(&pin.path, &pin.sha256, metadata.len()) {
            return Ok(held);
        }
    }
    read_pinned_bytes_in_v1(cache, pin).map(Arc::new)
}

/// `read_pinned_bytes` for a caller that only needs the check: with resident
/// reads on and the pin's bytes held, the metadata checks run and the held
/// bytes are not copied; otherwise exactly `read_pinned_bytes`.
fn check_pinned_v1(pin: &PinnedFileV1) -> Result<(), String> {
    check_pinned_in_v1(verified_bytes_cache_v1::global_v1(), pin)
}

/// `check_pinned_v1` against the verified-bytes cache `cache`.
fn check_pinned_in_v1(
    cache: &verified_bytes_cache_v1::VerifiedBytesCacheV1,
    pin: &PinnedFileV1,
) -> Result<(), String> {
    if cache.resident_v1() {
        let metadata = fs::metadata(&pin.path).map_err(err)?;
        ensure(
            metadata.is_file() && metadata.len() <= MAX_FILE_BYTES,
            "input is not a bounded regular file",
        )?;
        if cache
            .resident_bytes_v1(&pin.path, &pin.sha256, metadata.len())
            .is_some()
        {
            return Ok(());
        }
    }
    read_pinned_bytes_in_v1(cache, pin).map(drop)
}

/// `read_pinned_bytes` against the verified-bytes cache `cache`.
fn read_pinned_bytes_in_v1(
    cache: &verified_bytes_cache_v1::VerifiedBytesCacheV1,
    pin: &PinnedFileV1,
) -> Result<Vec<u8>, String> {
    let metadata = fs::metadata(&pin.path).map_err(err)?;
    ensure(
        metadata.is_file() && metadata.len() <= MAX_FILE_BYTES,
        "input is not a bounded regular file",
    )?;
    // Resident reads: bytes this process verified against this pin, of the
    // file's exact length (`verified_bytes_cache_v1`).
    if let Some(held) = cache.resident_bytes_v1(&pin.path, &pin.sha256, metadata.len()) {
        return Ok(held.as_ref().clone());
    }
    let bytes = fs::read(&pin.path).map_err(err)?;
    // Bytes equal to bytes this process already verified against this pin
    // have its digest (`verified_bytes_cache_v1`); anything else is hashed as
    // before.
    ensure(
        bytes.len() as u64 <= MAX_FILE_BYTES
            && cache.digest_matches_v1(&pin.path, &pin.sha256, &bytes, sha),
        "input file SHA differs",
    )?;
    Ok(bytes)
}

fn publish_json<T: Serialize>(
    directory: &Path,
    name: &str,
    value: &T,
) -> Result<PinnedFileV1, String> {
    let bytes = serialize_json_v1(name, value)?;
    publish_json_bytes_v1(directory, name, &bytes)
}

/// Distinct document names whose serialized length is remembered.
const SERIALIZED_LENGTH_NAMES_V1: usize = 4096;

/// `serde_json::to_vec(value)`, which is `to_writer` into a 128-byte buffer,
/// with the buffer presized from the last serialization of the same document
/// name in this process, so a 20 MB checkpoint is not regrown from 128 bytes
/// at every update. The bytes and any error are `to_vec`'s.
fn serialize_json_v1<T: Serialize>(name: &str, value: &T) -> Result<Vec<u8>, String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock, PoisonError};
    static LENGTHS: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    let lengths = LENGTHS.get_or_init(Default::default);
    let previous = lengths
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(name)
        .copied()
        .unwrap_or(0);
    // A little headroom: float text makes a document's length vary slightly.
    let capacity = previous
        .saturating_add(previous / 16)
        .clamp(128, MAX_FILE_BYTES as usize);
    let mut bytes = Vec::with_capacity(capacity);
    serde_json::to_writer(&mut bytes, value).map_err(err)?;
    let mut lengths = lengths.lock().unwrap_or_else(PoisonError::into_inner);
    if lengths.len() < SERIALIZED_LENGTH_NAMES_V1 || lengths.contains_key(name) {
        lengths.insert(name.to_owned(), bytes.len());
    }
    Ok(bytes)
}

/// Converts the v1 JSON checkpoint of `source` (its `checkpoint` pin) into a
/// checkpoint container at `output` (design section 5): admits only a
/// canonical v1 checkpoint; restores it through the continuation loader,
/// which checks its dimensions and recomputes its state digest; publishes the
/// container; loads the published container through the same loader; and
/// refuses unless the two restored states are equal item for item, with the
/// same digest and math, and the container exports exactly the v1 bytes.
/// `output` must not exist; its directory must.
pub fn convert_checkpoint_v1_to_v2(
    source: &ExpandedModelSourceV1,
    output: &Path,
) -> Result<Value, String> {
    let v1 = source
        .checkpoint
        .as_ref()
        .ok_or("conversion requires a source with a checkpoint")?;
    // A sealed v1 checkpoint (`record_envelope_v1`) converts from its record.
    let sealed = read_pinned_bytes(v1)?;
    let bytes = record_envelope_v1::open_v1(&sealed, MAX_FILE_BYTES)?;
    let container = checkpoint_container_v1::convert_v1_bytes(&bytes)?;
    let (_, before) = initialize_any_math_v1(source)?;
    let written = publish_checkpoint_file_v1(output, &container)?;
    let converted = ExpandedModelSourceV1 {
        checkpoint: Some(written.clone()),
        ..source.clone()
    };
    let (_, after) = initialize_any_math_v1(&converted)?;
    let before_snapshot = before.snapshot_v1().map_err(err)?;
    let after_snapshot = after.snapshot_v1().map_err(err)?;
    let same = checkpoint_container_v1::same_tensors_v1;
    let state_sha256 = hex(&before_snapshot.state_sha256_v1().map_err(err)?);
    ensure(
        before_snapshot.adam_step == after_snapshot.adam_step
            && before_snapshot.scorer_bias_anchor_bits == after_snapshot.scorer_bias_anchor_bits
            && same(&before_snapshot.parameters, &after_snapshot.parameters)
            && same(
                &before_snapshot.first_moments,
                &after_snapshot.first_moments,
            )
            && same(
                &before_snapshot.second_moments,
                &after_snapshot.second_moments,
            )
            && hex(&after_snapshot.state_sha256_v1().map_err(err)?) == state_sha256
            && before.training_math_v1() == after.training_math_v1(),
        "converted checkpoint restores a different state",
    )?;
    Ok(
        json!({"schema":"mtg-kernel-checkpoint-container-conversion/v1",
        "direction":"v1-to-v2","source":source,"input":v1,"output":written,
        "state_sha256":state_sha256,"git_commit":env!("MTG_KERNEL_BUILD_GIT_HEAD")}),
    )
}

/// Exports a pinned checkpoint container as its v1 JSON checkpoint at
/// `output`: the bytes `publish_json` writes for the same checkpoint. A
/// sealed container (`record_envelope_v1`) is opened first.
pub fn export_checkpoint_v2_to_v1(v2: &PinnedFileV1, output: &Path) -> Result<Value, String> {
    let sealed = read_pinned_bytes(v2)?;
    let bytes = record_envelope_v1::open_v1(&sealed, MAX_FILE_BYTES)?;
    ensure(
        checkpoint_container_v1::is_container_v1(&bytes),
        "the input is not a checkpoint container",
    )?;
    let saved = checkpoint_container_v1::decode_borrowed_v1(&bytes)?;
    let v1 = serde_json::to_vec(&saved).map_err(err)?;
    let written = publish_checkpoint_file_v1(output, &v1)?;
    Ok(
        json!({"schema":"mtg-kernel-checkpoint-container-conversion/v1",
        "direction":"v2-to-v1","input":v2,"output":written,
        "state_sha256":saved.state_sha256,"git_commit":env!("MTG_KERNEL_BUILD_GIT_HEAD")}),
    )
}

fn publish_checkpoint_file_v1(output: &Path, bytes: &[u8]) -> Result<PinnedFileV1, String> {
    ensure(
        output.is_absolute() && !output.exists(),
        "a fresh absolute output path is required",
    )?;
    let directory = output.parent().ok_or("output has no directory")?;
    let name = output
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("output has no file name")?;
    publish_json_bytes_v1(directory, name, bytes)
}

/// `publish_json` for a document already serialized to `bytes`.
fn publish_json_bytes_v1(
    directory: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<PinnedFileV1, String> {
    publish_json_bytes_in_v1(verified_bytes_cache_v1::global_v1(), directory, name, bytes)
}

/// `publish_json_bytes_v1` recording into the verified-bytes cache `cache`.
fn publish_json_bytes_in_v1(
    cache: &verified_bytes_cache_v1::VerifiedBytesCacheV1,
    directory: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<PinnedFileV1, String> {
    let pin = publish_json_unrecorded_v1(cache, directory, name, bytes)?;
    // The receipt's digest was computed from `bytes`, and the publication
    // recaptured the file byte for byte: this process's later reads of the
    // pin compare instead of hashing (`verified_bytes_cache_v1`).
    cache.record_verified_v1(&pin.path, &pin.sha256, bytes);
    Ok(pin)
}

/// `publish_json_bytes_v1` for bytes the caller shares: the verified-bytes
/// cache holds the same allocation instead of a copy. Same publication.
fn publish_json_shared_v1(
    directory: &Path,
    name: &str,
    bytes: &Arc<Vec<u8>>,
) -> Result<PinnedFileV1, String> {
    publish_json_shared_in_v1(verified_bytes_cache_v1::global_v1(), directory, name, bytes)
}

/// `publish_json_shared_v1` recording into the verified-bytes cache `cache`.
fn publish_json_shared_in_v1(
    cache: &verified_bytes_cache_v1::VerifiedBytesCacheV1,
    directory: &Path,
    name: &str,
    bytes: &Arc<Vec<u8>>,
) -> Result<PinnedFileV1, String> {
    let pin = publish_json_unrecorded_v1(cache, directory, name, bytes)?;
    cache.record_verified_shared_v1(&pin.path, &pin.sha256, Arc::clone(bytes));
    Ok(pin)
}

/// The publication both `publish_json_*` share; the caller records the bytes.
fn publish_json_unrecorded_v1(
    cache: &verified_bytes_cache_v1::VerifiedBytesCacheV1,
    directory: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<PinnedFileV1, String> {
    ensure(
        bytes.len() as u64 <= MAX_FILE_BYTES,
        "output exceeds file size limit",
    )?;
    let parent = capture_existing_publication_parent_v1(directory).map_err(err)?;
    // Resident reads also skip the two non-bracketing readbacks
    // (`publish_new_bytes_bracketed_v1`).
    let stage = format!(".{name}.stage");
    let receipt = if cache.resident_v1() {
        crate::durable_publication_v1::publish_new_bytes_bracketed_v1(&parent, stage, name, bytes)
    } else {
        publish_new_bytes_v1(&parent, stage, name, bytes)
    }
    .map_err(err)?;
    Ok(PinnedFileV1 {
        path: directory.join(name),
        sha256: hex(&receipt.sha256()),
    })
}

#[cfg(test)]
mod cuda_probe_tests;

#[cfg(test)]
mod registry_evolution_dispatch_tests;

#[cfg(test)]
mod warm_cuda_timing_tests;

#[cfg(test)]
mod trajectory_batch_bound_tests;

#[cfg(test)]
mod fixed_tree_update_tests;

#[cfg(test)]
pub(crate) mod tests {
    // Current rules/catalog baseline observed in PR112 CI run 36807239038.
    // CPU libm last bits differ between MSVC and Linux GNU; equality remains exact.
    #[cfg(target_os = "windows")]
    const ORDINARY_SEQUENTIAL_STATE_SHA256_V1: &str =
        "4d816715da28f1d82f4e9f433fb3d486800cf7aeb999ba5dd00cb77d1174bee9";
    #[cfg(not(target_os = "windows"))]
    const ORDINARY_SEQUENTIAL_STATE_SHA256_V1: &str =
        "351b3b0d9a50cf291534a2def8de6dc8ab8242c36c298432ffa59bed123cb4c9";
    #[cfg(target_os = "windows")]
    const ORDINARY_FIXED_PARTITION_STATE_SHA256_V1: &str =
        "d5f00127988d2bb59f2e0bad69b845e4599e1e6642001b1be2d598360b48c604";
    #[cfg(not(target_os = "windows"))]
    const ORDINARY_FIXED_PARTITION_STATE_SHA256_V1: &str =
        "df15d8b098ba7983ffbab9ae8129650b9920499ece78dee07c7c4936847f149e";
    #[cfg(target_os = "windows")]
    const ORDINARY_GAE_STATE_SHA256_V1: &str =
        "e33f47b78f60f1a5e39363f2d9803063f39f544feff29d9ab94f03dcad3ad531";
    #[cfg(not(target_os = "windows"))]
    const ORDINARY_GAE_STATE_SHA256_V1: &str =
        "037ef43b1b0bd4eb247790378957fa37591cc5e9b19b1bb99ac2c394cd59f1a5";
    // B5: under `portable-math-v1` one pin holds on every system.
    const ORDINARY_PORTABLE_SEQUENTIAL_STATE_SHA256_V1: &str =
        "63fc3abd63968d59383a32ff676dfcc6ffd1be550fff642334212ddfd627353d";
    const ORDINARY_PORTABLE_FIXED_PARTITION_STATE_SHA256_V1: &str =
        "5818f7010d9ef4b0ef4de101a1dbbf33ca13980761920640970bc24301327ec5";
    const ORDINARY_PORTABLE_GAE_STATE_SHA256_V1: &str =
        "152c79c7134000ef1b8a44129e1e7afc13448606c1327cd2e86d9d97fdacde62";
    use super::*;
    use crate::sideboard::checked_in_pauper_registered_deck_by_id_v1;

    #[test]
    fn trajectory_input_workers_preserve_order_and_reject_mutated_or_unknown_bytes() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let (trajectory, _, _) = replay_fixture(&mut policy, None, 0, &[0, 1]);
        let root =
            std::env::temp_dir().join(format!("trajectory-input-workers-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let pins: Vec<_> = (0..5)
            .map(|index| {
                let mut episode = trajectory.clone();
                episode.episode.id = format!("episode-{index}");
                publish_json(&root, &format!("{index}.json"), &episode).unwrap()
            })
            .collect();
        let serial = read_trajectory_batch_v1(&pins, 1).unwrap();
        let canonical = serde_json::to_vec(&serial).unwrap();
        for workers in [2, 4, 8] {
            let parallel = read_trajectory_batch_v1(&pins, workers).unwrap();
            assert_eq!(serde_json::to_vec(&parallel).unwrap(), canonical);
        }
        fs::write(&pins[1].path, b"{}").unwrap();
        assert!(read_trajectory_batch_v1(&pins, 4)
            .unwrap_err()
            .contains("input file SHA differs"));
        let mut unknown = serde_json::to_value(&trajectory).unwrap();
        unknown["unrecognized"] = json!(true);
        let unknown_pin = publish_json(&root, "unknown.json", &unknown).unwrap();
        assert!(read_trajectory_batch_v1(&[unknown_pin], 4)
            .unwrap_err()
            .contains("unknown field"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn checkpoint_e_supported_probe_reads_the_member_as_value_get_did() {
        for document in [
            json!({"schema": "x", "parameters": [1, 2, {"e_supported": 3}]}),
            json!({"e_supported": null, "parameters": [[0.5, -1e-7]]}),
            json!({"e_supported": {"continuation": {"a": 1}, "packet": {"path": "p"}}}),
            json!({"e_supported": [1, "two"], "trajectories": []}),
        ] {
            let bytes = serde_json::to_vec(&document).unwrap();
            let probe: CheckpointESupportedProbeV1 = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(probe.e_supported.as_ref(), document.get("e_supported"));
        }
    }

    #[test]
    fn checkpoint_input_binding_checks_order_and_exact_scalar_bits() {
        let (_, _, mut saved) = checkpoint_fixture_v1();
        saved.trajectories = (0..2)
            .map(|index| PinnedFileV1 {
                path: format!("batch/trajectory-{index}.json").into(),
                sha256: format!("{index:064x}"),
            })
            .collect();
        let inputs = CheckpointInputExpectationV1 {
            trajectories: &saved.trajectories,
            learning_rate_bits: saved.learning_rate_bits,
            value_coefficient_bits: saved.value_coefficient_bits,
        };
        assert!(inputs
            .validate_v1(
                &saved.trajectories,
                saved.learning_rate_bits,
                saved.value_coefficient_bits
            )
            .is_ok());
        let mut reordered = saved.trajectories.clone();
        let mut differently_spelled = saved.trajectories.clone();
        differently_spelled[0].path = "batch/./trajectory-0.json".into();
        assert_eq!(differently_spelled[0].path, saved.trajectories[0].path);
        assert!(inputs
            .validate_v1(
                &differently_spelled,
                saved.learning_rate_bits,
                saved.value_coefficient_bits
            )
            .is_err());
        reordered.reverse();
        assert!(inputs
            .validate_v1(
                &reordered,
                saved.learning_rate_bits,
                saved.value_coefficient_bits
            )
            .is_err());
        assert!(inputs
            .validate_v1(
                &saved.trajectories,
                saved.learning_rate_bits ^ 1,
                saved.value_coefficient_bits
            )
            .is_err());
        assert!(inputs
            .validate_v1(
                &saved.trajectories,
                saved.learning_rate_bits,
                saved.value_coefficient_bits ^ 1
            )
            .is_err());
    }

    #[test]
    fn opponent_cache_retains_alternating_pins_and_evicts_lru() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let (_, behavior, _) = replay_fixture(&mut policy, None, 0, &[0, 1]);
        let entry = |index: usize| {
            let mut behavior = behavior.clone();
            behavior.source.play_import.path = format!("cache-fixture-{index}.json").into();
            LoadedOpponentV1 {
                policy: policy.fork_for_collection_v3().unwrap(),
                behavior,
            }
        };
        let mut cache = OpponentCacheV1::default();
        for index in 0..OPPONENT_CACHE_CAPACITY_V1 {
            cache.insert(entry(index));
        }
        let first = cache.entries[0].behavior.source.clone();
        let second = cache.entries[1].behavior.source.clone();
        // No file exists for these fixture pins: a cache miss would fail.
        assert_eq!(cache.load(&first).unwrap().behavior.source, first);
        assert_eq!(cache.load(&second).unwrap().behavior.source, second);
        assert_eq!(cache.load(&first).unwrap().behavior.source, first);
        let evicted = cache.entries[0].behavior.source.clone();
        cache.insert(entry(OPPONENT_CACHE_CAPACITY_V1));
        assert_eq!(cache.entries.len(), OPPONENT_CACHE_CAPACITY_V1);
        assert!(!cache.contains(&evicted));
        assert!(cache.contains(&first));
        assert!(cache.contains(&second));
        let mut changed = first.clone();
        changed.play_import.sha256 = "b".repeat(64);
        assert!(!cache.contains(&changed));
        assert!(cache.load(&changed).is_err());
        changed = first.clone();
        changed.checkpoint = Some(PinnedFileV1 {
            path: "changed-checkpoint.json".into(),
            sha256: "c".repeat(64),
        });
        assert!(!cache.contains(&changed));
        assert!(cache.load(&changed).is_err());
    }

    #[test]
    fn collection_cache_boundary_rejects_same_path_mutation_of_all_pins() {
        let root = std::env::temp_dir().join(format!(
            "collection-cache-pins-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        fs::create_dir(&root).unwrap();
        let write_pin = |name: &str, bytes: &[u8]| {
            let path = root.join(name);
            fs::write(&path, bytes).unwrap();
            PinnedFileV1 {
                path,
                sha256: sha(bytes),
            }
        };
        let initialization = write_pin("initialization.json", b"initialization fixture");
        let parameters = write_pin("parameters.f32le", b"parameter fixture");
        let checkpoint = write_pin("checkpoint.json", br#"{"fixture": "checkpoint"}"#);
        let descriptor = json!({
            "schema": fresh_initialization_source::SOURCE_SCHEMA,
            "initialization": initialization,
            "parameters": parameters,
        });
        let import = write_pin("source.json", &serde_json::to_vec(&descriptor).unwrap());
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let (mut trajectory, mut behavior, _) = replay_fixture(&mut policy, None, 0, &[0, 1]);
        behavior.source.play_import = import.clone();
        behavior.source.checkpoint = Some(checkpoint.clone());
        trajectory.episode.opponent = Some(behavior.source.clone());
        let episodes = [trajectory.episode];
        let verified = verify_collection_opponent_sources_v1(&episodes).unwrap();
        let mut cache = OpponentCacheV1::for_collection(verified);
        cache.insert(LoadedOpponentV1 {
            policy,
            behavior: behavior.clone(),
        });
        assert!(cache.contains(&behavior.source));
        for pin in [import, initialization, parameters, checkpoint] {
            let original = fs::read(&pin.path).unwrap();
            fs::write(&pin.path, b"changed at the same path").unwrap();
            // The cached policy still exists. A new collection must reject
            // changed pinned bytes before that cached entry can be used.
            assert!(cache.contains(&behavior.source));
            assert!(verify_collection_opponent_sources_v1(&episodes)
                .unwrap_err()
                .contains("input file SHA differs"));
            fs::write(&pin.path, original).unwrap();
        }
        assert_eq!(
            verify_collection_opponent_sources_v1(&episodes).unwrap(),
            vec![behavior.source]
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn cloned_training_model_matches_snapshot_installation() {
        for policy in [
            FrozenPlayPolicyV1::training_fixture_v3(),
            distinct_opponent(),
        ] {
            let installed = test_state(&policy);
            assert_eq!(
                policy.training_model_v3().config_v1(),
                installed.model_v1().config_v1()
            );
            let parameter_bits_json = |model: &NativePolicyValueNetV1| {
                serde_json::to_value(
                    model
                        .parameter_snapshot_v1()
                        .iter()
                        .map(ParameterBitsV1::from_native)
                        .collect::<Vec<_>>(),
                )
                .unwrap()
            };
            assert_eq!(
                parameter_bits_json(&policy.training_model_v3()),
                parameter_bits_json(installed.model_v1())
            );
            let cloned = NativePolicyValueTrainStateV1::new_v1(policy.training_model_v3()).unwrap();
            assert_eq!(
                installed.state_sha256_v1().unwrap(),
                cloned.state_sha256_v1().unwrap()
            );
            let mut updated = cloned.model_v1().parameter_snapshot_v1();
            updated
                .iter_mut()
                .find(|p| p.name == "value_head.2.bias")
                .unwrap()
                .values[0] += 1.0;
            let mut private_model = policy.training_model_v3();
            private_model
                .replace_parameter_snapshot_v1(&updated)
                .unwrap();
            assert_eq!(
                installed.state_sha256_v1().unwrap(),
                test_state(&policy).state_sha256_v1().unwrap()
            );
        }
    }

    #[test]
    fn checkpoint_restore_does_not_need_imported_template_values() {
        let (policy, imported_model, saved) = checkpoint_fixture_v1();
        let mut imported_policy = policy.fork_for_collection_v3().unwrap();
        let imported_state =
            restore_checkpoint_state_v1(&saved, &mut imported_policy, imported_model).unwrap();
        let mut default_policy = policy.fork_for_collection_v3().unwrap();
        let default_model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let default_state =
            restore_checkpoint_state_v1(&saved, &mut default_policy, default_model).unwrap();
        assert_eq!(
            imported_state.state_sha256_v1().unwrap(),
            default_state.state_sha256_v1().unwrap(),
        );
        assert_eq!(
            serde_json::to_value(
                imported_policy
                    .training_parameters_v3()
                    .iter()
                    .map(ParameterBitsV1::from_native)
                    .collect::<Vec<_>>()
            )
            .unwrap(),
            serde_json::to_value(
                default_policy
                    .training_parameters_v3()
                    .iter()
                    .map(ParameterBitsV1::from_native)
                    .collect::<Vec<_>>()
            )
            .unwrap(),
        );
    }

    /// The restore as it was before milestone 3 of #596: the same field
    /// checks, then the checkpoint's tensors copied into a snapshot under the
    /// template's names, its digest checked, the state built from the
    /// snapshot and the policy given the snapshot's parameters.
    fn restore_with_snapshot_copy_v1(
        saved: &ExpandedCheckpointV1,
        policy: &mut FrozenPlayPolicyV1,
        model: NativePolicyValueNetV1,
    ) -> Result<NativePolicyValueTrainStateV1, String> {
        check_checkpoint_fields_v1(saved, policy)?;
        let snapshot = snapshot_copy_v1(saved, &model)?;
        ensure(
            hex(&snapshot.state_sha256_v1().map_err(err)?) == saved.state_sha256,
            "checkpoint state hash differs",
        )?;
        let mut state =
            NativePolicyValueTrainStateV1::from_snapshot_v1(model, &snapshot).map_err(err)?;
        policy.replace_training_parameters_v3(&snapshot.parameters)?;
        state.set_training_math_v1(saved.training_math);
        policy.set_training_math_v1(saved.training_math);
        Ok(state)
    }

    /// The snapshot the restore copied the checkpoint's tensors into.
    fn snapshot_copy_v1(
        saved: &ExpandedCheckpointV1,
        model: &NativePolicyValueNetV1,
    ) -> Result<NativePolicyValueTrainSnapshotV1, String> {
        let template = model.parameter_snapshot_v1();
        Ok(NativePolicyValueTrainSnapshotV1 {
            adam_step: saved.adam_step,
            scorer_bias_anchor_bits: saved.scorer_bias_anchor_bits,
            parameters: restore_parameters(&saved.parameters, &template)?,
            first_moments: restore_parameters(&saved.first_moments, &template)?,
            second_moments: restore_parameters(&saved.second_moments, &template)?,
        })
    }

    /// Restores `saved` both ways, from forks of `policy` and clones of
    /// `model`, and asserts the same outcome: states with the same digest and
    /// every field the same, or the same refusal, and policies with the same
    /// parameter bits and math either way. Returns whether it was restored.
    fn same_restore_v1(
        policy: &FrozenPlayPolicyV1,
        model: &NativePolicyValueNetV1,
        saved: &ExpandedCheckpointV1,
        what: &str,
    ) -> bool {
        let mut restored_policy = policy.fork_for_collection_v3().unwrap();
        let mut reference_policy = policy.fork_for_collection_v3().unwrap();
        let restored = restore_checkpoint_fields_v1(saved, &mut restored_policy, model.clone());
        let reference = restore_with_snapshot_copy_v1(saved, &mut reference_policy, model.clone());
        let policy_bits = |policy: &FrozenPlayPolicyV1| {
            policy
                .training_parameters_v3()
                .iter()
                .map(ParameterBitsV1::from_native)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            policy_bits(&restored_policy),
            policy_bits(&reference_policy),
            "{what}"
        );
        assert_eq!(
            restored_policy.training_math_v1(),
            reference_policy.training_math_v1(),
            "{what}"
        );
        match (restored, reference) {
            (Ok(restored), Ok(reference)) => {
                assert_eq!(
                    restored.state_sha256_v1().unwrap(),
                    reference.state_sha256_v1().unwrap(),
                    "{what}"
                );
                assert_eq!(format!("{restored:?}"), format!("{reference:?}"), "{what}");
                true
            }
            (restored, reference) => {
                assert_eq!(restored.err(), reference.err(), "{what}");
                false
            }
        }
    }

    /// `saved` with `change` made to a copy of it.
    fn changed_v1(
        saved: &ExpandedCheckpointV1,
        change: impl FnOnce(&mut ExpandedCheckpointV1),
    ) -> ExpandedCheckpointV1 {
        let mut changed = saved.clone();
        change(&mut changed);
        changed
    }

    /// A named change to one section's tensors.
    type TensorChangeV1 = (&'static str, fn(&mut Vec<ParameterBitsV1>));

    /// A named change to a checkpoint.
    type CheckpointChangeV1 = (&'static str, fn(&mut ExpandedCheckpointV1));

    /// The checkpoint's parameters (0), first moments (1) or second moments.
    fn section_v1(saved: &mut ExpandedCheckpointV1, index: usize) -> &mut Vec<ParameterBitsV1> {
        match index {
            0 => &mut saved.parameters,
            1 => &mut saved.first_moments,
            _ => &mut saved.second_moments,
        }
    }

    #[test]
    fn a_restore_from_borrowed_tensors_restores_and_refuses_as_the_snapshot_copy_did() {
        let (policy, imported_model, saved) = checkpoint_fixture_v1();
        let default_model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        for model in [&imported_model, &default_model] {
            assert!(same_restore_v1(
                &policy,
                model,
                &saved,
                "the checkpoint itself"
            ));
        }
        // With the digest the snapshot copy has, so that a change gets past
        // the hash check.
        let rehashed = |mut saved: ExpandedCheckpointV1| {
            let snapshot = snapshot_copy_v1(&saved, &imported_model).unwrap();
            saved.state_sha256 = hex(&snapshot.state_sha256_v1().unwrap());
            saved
        };
        let tensor_changes: [TensorChangeV1; 11] = [
            ("a tensor fewer", |tensors| {
                tensors.pop();
            }),
            ("a tensor more", |tensors| tensors.push(tensors[0].clone())),
            ("two tensors swapped", |tensors| tensors.swap(1, 2)),
            ("a tensor renamed", |tensors| {
                tensors[1].name = "wrong.weight".into()
            }),
            ("a tensor reshaped", |tensors| tensors[1].shape[0] += 1),
            ("a value fewer", |tensors| {
                tensors[1].values.pop();
            }),
            ("a NaN", |tensors| tensors[1].values[0] = f32::NAN.to_bits()),
            ("an infinity", |tensors| {
                tensors[1].values[0] = f32::INFINITY.to_bits()
            }),
            ("a padding-row -0.0", |tensors| {
                tensors[0].values[0] = (-0.0f32).to_bits()
            }),
            ("a negative value", |tensors| {
                tensors[1].values[0] = (-f32::EPSILON).to_bits()
            }),
            ("one value bit flipped", |tensors| tensors[1].values[0] ^= 1),
        ];
        let mut cases = Vec::new();
        for (index, name) in ["parameters", "first moments", "second moments"]
            .into_iter()
            .enumerate()
        {
            for (what, change) in tensor_changes {
                cases.push((
                    format!("{name}: {what}"),
                    changed_v1(&saved, |saved| change(section_v1(saved, index))),
                ));
            }
            cases.push((
                format!("{name}: one value changed and the digest to match"),
                rehashed(changed_v1(&saved, |saved| {
                    section_v1(saved, index)[1].values[0] = 0.25f32.to_bits();
                })),
            ));
        }
        let changes: [CheckpointChangeV1; 7] = [
            ("the anchor bits changed", |saved| {
                saved.scorer_bias_anchor_bits ^= 1
            }),
            ("an Adam step past i32", |saved| {
                saved.adam_step = i32::MAX as u64 + 1
            }),
            ("an Adam step past i32 and a NaN", |saved| {
                saved.adam_step = i32::MAX as u64 + 1;
                saved.parameters[1].values[0] = f32::NAN.to_bits();
            }),
            ("another digest", |saved| {
                saved.state_sha256 = "00".repeat(32)
            }),
            ("a parameter reshaped and a first moment fewer", |saved| {
                saved.parameters[1].shape[0] += 1;
                saved.first_moments.pop();
            }),
            (
                "a first moment reshaped and a second moment fewer",
                |saved| {
                    saved.first_moments[1].shape[0] += 1;
                    saved.second_moments.pop();
                },
            ),
            ("a NaN parameter and a negative second moment", |saved| {
                saved.parameters[1].values[0] = f32::NAN.to_bits();
                saved.second_moments[1].values[0] = (-f32::EPSILON).to_bits();
            }),
        ];
        for (what, change) in changes {
            cases.push((what.to_owned(), changed_v1(&saved, change)));
        }
        // The parameters' anchor moved, with the anchor bits and the digest
        // to match: only the template's anchor refuses it.
        cases.push((
            "the anchor moved off the template's".to_owned(),
            rehashed(changed_v1(&saved, |saved| {
                let anchor = saved
                    .parameters
                    .iter_mut()
                    .find(|tensor| tensor.name == "scorer.2.bias")
                    .unwrap();
                anchor.values[0] = (f32::from_bits(anchor.values[0]) + 0.25).to_bits();
                saved.scorer_bias_anchor_bits = anchor.values[0];
            })),
        ));
        let accepted: Vec<&str> = cases
            .iter()
            .filter(|(what, changed)| same_restore_v1(&policy, &imported_model, changed, what))
            .map(|(what, _)| what.as_str())
            .collect();
        assert_eq!(
            accepted,
            [
                "parameters: one value changed and the digest to match",
                "first moments: one value changed and the digest to match",
                "second moments: one value changed and the digest to match",
            ]
        );
    }

    #[test]
    fn wide_trajectory_sampler_receipt_is_required_only_for_wide_decisions() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let (mut trajectory, _, _) = replay_fixture(&mut policy, None, 0, &[0, 1, 0, 1, 1, 0]);
        let narrow_bytes = serde_json::to_vec(&trajectory).unwrap();
        for row in &trajectory.decisions {
            assert!(row.sampler_identity.is_none());
            assert!(serde_json::to_value(row)
                .unwrap()
                .get("sampler_identity")
                .is_none());
        }
        let roundtrip: ExpandedTrajectoryV1 = serde_json::from_slice(&narrow_bytes).unwrap();
        assert_eq!(serde_json::to_vec(&roundtrip).unwrap(), narrow_bytes);
        validate_trajectory(&roundtrip).unwrap();

        // Exercise the stored sampling envelope independently of tensor/model
        // replay. These synthetic logits are not claimed as real forwards.
        let mut rng = paired_policy_seeds_v1(trajectory.episode.seed).map(SplitMix64::seed);
        for (row, width) in trajectory
            .decisions
            .iter_mut()
            .zip([64, 120, 257, 5_040, 3, 65])
        {
            row.logits = vec![0.0f32.to_bits(); width];
            row.sampler_identity = decision_sampler_identity_v1(width).map(str::to_owned);
            let draw = u128::from(crate::fast_sampler::splitmix64_first(
                rng[row.actor as usize].next_u64(),
            ));
            let total = 1u128 << 64;
            let quotient = total / width as u128;
            let residual = total % width as u128;
            let prefix = (quotient + 1) * residual;
            row.selected = if draw < prefix {
                draw / (quotient + 1)
            } else {
                residual + (draw - prefix) / quotient
            } as u32;
        }
        validate_trajectory(&trajectory).unwrap();
        let wide_bytes = serde_json::to_vec(&trajectory).unwrap();
        let roundtrip: ExpandedTrajectoryV1 = serde_json::from_slice(&wide_bytes).unwrap();
        validate_trajectory(&roundtrip).unwrap();
        for receipt in [None, Some("wrong-sampler".into())] {
            let mut changed = trajectory.clone();
            changed.decisions[1].sampler_identity = receipt;
            assert!(validate_trajectory(&changed)
                .unwrap_err()
                .contains("sampler identity"));
        }
        let mut changed = trajectory.clone();
        changed.decisions[0].sampler_identity = Some(WIDE_CATEGORICAL_SAMPLER_VERSION_V1.into());
        assert!(validate_trajectory(&changed)
            .unwrap_err()
            .contains("sampler identity"));
        let mut changed = trajectory;
        changed.decisions[2].selected = (changed.decisions[2].selected + 1) % 257;
        assert!(validate_trajectory(&changed)
            .unwrap_err()
            .contains("recorded behavior sampler"));
    }

    #[test]
    fn update_receipt_requires_declared_backend_device_and_loss_provenance() {
        let cpu = ExpandedUpdateBackendV1::Cpu;
        let cuda = ExpandedUpdateBackendV1::Cuda { device_ordinal: 1 };
        let base = json!({"schema":"mtg-kernel-expanded-deck-update/v1",
            "numerical_backend":"native-cpu-sequential"});
        let mut legacy = base.clone();
        cpu.record_update_execution_v1(&mut legacy);
        assert_eq!(legacy, base);
        cpu.validate_update_execution_v1(&legacy, UpdateBackwardExecutionV1::Sequential)
            .unwrap();
        assert!(cuda
            .validate_update_execution_v1(&legacy, UpdateBackwardExecutionV1::Sequential)
            .is_err());
        let mut device = base.clone();
        cuda.record_update_execution_v1(&mut device);
        cuda.validate_update_execution_v1(&device, UpdateBackwardExecutionV1::Sequential)
            .unwrap();
        assert!(cpu
            .validate_update_execution_v1(&device, UpdateBackwardExecutionV1::Sequential)
            .is_err());
        assert_eq!(device["reported_loss_source"], "transported-cpu-outputs");
        for key in [
            "schema",
            "numerical_backend",
            "update_backend",
            "device",
            "gpu_ordinal",
            "behavior_backend",
            "replay_backend",
            "reported_loss_source",
        ] {
            let mut missing = device.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(
                cuda.validate_update_execution_v1(&missing, UpdateBackwardExecutionV1::Sequential)
                    .is_err(),
                "{key}"
            );
            let mut wrong = device.clone();
            wrong[key] = json!("incorrect");
            assert!(
                cuda.validate_update_execution_v1(&wrong, UpdateBackwardExecutionV1::Sequential)
                    .is_err(),
                "{key}"
            );
        }
        let other = ExpandedUpdateBackendV1::Cuda { device_ordinal: 2 };
        assert!(other
            .validate_update_execution_v1(&device, UpdateBackwardExecutionV1::Sequential)
            .is_err());
        let mut misleading_cpu = legacy;
        misleading_cpu["gpu_ordinal"] = json!(1);
        assert!(cpu
            .validate_update_execution_v1(&misleading_cpu, UpdateBackwardExecutionV1::Sequential)
            .is_err());
    }

    #[test]
    fn update_backend_parser_requires_device_and_preserves_legacy_command_shape() {
        for invalid in [
            json!({"kind":"cuda"}),
            json!({"kind":"cuda", "device_ordinal":-1}),
            json!({"kind":"unavailable"}),
            json!({"kind":"cuda", "device_ordinal":1, "fallback":"cpu"}),
        ] {
            assert!(serde_json::from_value::<ExpandedUpdateBackendV1>(invalid).is_err());
        }
        let source = json!({"play_import":{"path":"test-import.json", "sha256":"a".repeat(64)},
            "feature_transfer":{"expected_feature_contract_digest":FEATURE_CONTRACT_DIGEST_V3,
                "expected_feature_encoding_digest":FEATURE_ENCODING_DIGEST_V3}, "checkpoint":null});
        let command = json!({"mode":"update", "source":source, "trajectories":[],
            "learning_rate":0.00001_f32, "value_coefficient":0.5_f32,
            "output_directory":std::env::temp_dir().join("unused-update-output")});
        let decoded: ExpandedTrainingCommandV1 = serde_json::from_value(command.clone()).unwrap();
        assert_eq!(serde_json::to_value(&decoded).unwrap(), command);
        let mut explicit = command;
        explicit["update_backend"] = json!({"kind":"cuda", "device_ordinal":1});
        let decoded: ExpandedTrainingCommandV1 = serde_json::from_value(explicit.clone()).unwrap();
        assert_eq!(serde_json::to_value(&decoded).unwrap(), explicit);
    }

    fn test_state(policy: &FrozenPlayPolicyV1) -> NativePolicyValueTrainStateV1 {
        let mut model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        model
            .replace_parameter_snapshot_v1(&policy.training_parameters_v3())
            .unwrap();
        NativePolicyValueTrainStateV1::new_v1(model).unwrap()
    }

    fn test_behavior(policy: &FrozenPlayPolicyV1, checkpoint: bool) -> ExpandedSeatBehaviorV1 {
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: "test-import.json".into(),
                sha256: "a".repeat(64),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V3.into(),
                expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V3.into(),
            },
            checkpoint: checkpoint.then(|| PinnedFileV1 {
                path: "test-opponent.json".into(),
                sha256: "b".repeat(64),
            }),
            s_learner: None,
            w_learner: None,
        };
        ExpandedSeatBehaviorV1 {
            identity: inference_identity_v1(&source, policy, &test_state(policy)).unwrap(),
            source,
        }
    }

    fn distinct_opponent() -> FrozenPlayPolicyV1 {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let mut parameters = policy.training_parameters_v3();
        for value in &mut parameters
            .iter_mut()
            .find(|p| p.name == "scorer.2.weight")
            .unwrap()
            .values
        {
            *value = -*value * 2.0;
        }
        parameters
            .iter_mut()
            .find(|p| p.name == "value_head.2.bias")
            .unwrap()
            .values[0] += 0.25;
        policy.replace_training_parameters_v3(&parameters).unwrap();
        policy
    }

    fn actor_session(actor: u8) -> FastActorSessionV1 {
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::{put, ready_state};
        use crate::state::Zone;
        let mut state = ready_state();
        state.active_player = PlayerId(actor);
        state.priority_player = PlayerId(actor);
        put(&mut state, PlayerId(actor), "Lightning Bolt", Zone::Hand);
        state.players[actor as usize].mana_pool[ManaColor::R.pool_index()] = 1;
        for player in [PlayerId::P0, PlayerId::P1] {
            put(&mut state, player, "Forest", Zone::Library);
        }
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        let FastActorResponseV1::Decision(d) = session.current_response() else {
            panic!("live fixture")
        };
        assert_eq!(seat(d.acting_player), actor);
        assert!(d.legal_action_count > 1);
        session
    }

    fn test_episode(
        learner_seat: u8,
        opponent: Option<ExpandedModelSourceV1>,
    ) -> ExpandedEpisodeV1 {
        ExpandedEpisodeV1 {
            id: "population-test".into(),
            seed: 918_337,
            starting_player: 0,
            learner_seat,
            opponent,
            opponent_kind: None,
            opponent_search: None,
            registered: [list("Affinity"), list("Terror")],
            selected: [list("Affinity"), list("Terror")],
            postboard: false,
            max_physical_decisions: 100,
            max_policy_steps: 1000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        }
    }

    /// Real actor-visible decision tensors sampled in a test-only grouping
    /// container. The synthetic terminal supplies reward/shape metadata only;
    /// this fixture is not a completed game or playing-strength measurement.
    pub(super) fn replay_fixture(
        learner: &mut FrozenPlayPolicyV1,
        mut opponent: Option<&mut FrozenPlayPolicyV1>,
        learner_seat: u8,
        actors: &[u8],
    ) -> (
        ExpandedTrajectoryV1,
        ExpandedSeatBehaviorV1,
        Option<ExpandedSeatBehaviorV1>,
    ) {
        let learner_behavior = test_behavior(learner, false);
        let opponent_behavior = opponent.as_ref().map(|p| test_behavior(p, true));
        let episode = test_episode(
            learner_seat,
            opponent_behavior.as_ref().map(|b| b.source.clone()),
        );
        let seeds = paired_policy_seeds_v1(episode.seed);
        learner.reset_sampling_v1(seeds);
        if let Some(other) = opponent.as_mut() {
            other.reset_sampling_v1(seeds);
        }
        let sessions = [actor_session(0), actor_session(1)];
        let mut decisions = Vec::new();
        for (index, &actor) in actors.iter().enumerate() {
            let acting =
                acting_policy_v1(learner, opponent.as_deref_mut(), learner_seat, actor).unwrap();
            let (selected, scores, tensor) = acting
                .select_with_training_tensor_v3(&sessions[actor as usize])
                .unwrap();
            decisions.push(DecisionRecordV1 {
                step: index as u64,
                physical_decision_id: index as u64,
                substep_index: 0,
                substep_count: 1,
                actor,
                selected,
                logits: bits(&scores.logits),
                value: scores.value.to_bits(),
                tensor: TensorBitsV1::from_tensor(&tensor.common),
                sampler_identity: decision_sampler_identity_v1(scores.logits.len())
                    .map(str::to_owned),
                pass_offset_action: None,
            });
        }
        let configs = episode.configurations().unwrap();
        let seat_behaviors = opponent_behavior.as_ref().map(|other| {
            std::array::from_fn(|actor| {
                if actor == learner_seat as usize {
                    learner_behavior.clone()
                } else {
                    other.clone()
                }
            })
        });
        let trajectory = ExpandedTrajectoryV1 {
            schema: trajectory_schema_v1(learner.identity_v1(), seat_behaviors.as_ref()).into(),
            feature_contract_digest: FEATURE_CONTRACT_DIGEST_V3.into(),
            feature_encoding_digest: FEATURE_ENCODING_DIGEST_V3.into(),
            card_db_hash: format!("{KERNEL_CARDDB_HASH:016x}"),
            source_import: learner.identity_v1().clone(),
            behavior_state_sha256: learner_behavior.identity.state_sha256.clone(),
            seat_behaviors,
            learner_sampler: None,
            training_math: TrainingMathV1::PlatformLibm,
            input_contract: None,
            opening_record: None,
            search_played: None,
            configuration_sha256: configs.each_ref().map(|c| hex(&c.mainboard_sha256_v1())),
            terminal: RlSessionTerminalV1 {
                schema_version: RL_SESSION_SCHEMA_VERSION,
                deck_ids: episode.selected.each_ref().map(|d| d.label.clone()),
                deck_hashes: configs
                    .each_ref()
                    .map(|c| explicit_deck_hash_v1(c.mainboard())),
                episode_id: 1,
                terminal_outcome: crate::rl::TerminalOutcomeV1::P0Win,
                terminal_classification: TerminalClassificationV1::Natural,
                terminal_code: TerminalSafeCodeV2::NaturalGameOver,
                winner: Some(PlayerSeatV1::P0),
                terminal_reward: [1, -1],
                terminal_reason: "synthetic unit-test grouping fixture".into(),
                policy_step_count: decisions.len() as u64,
                physical_decision_count: decisions.len() as u64,
            },
            episode,
            decisions,
        };
        (trajectory, learner_behavior, opponent_behavior)
    }

    #[test]
    fn population_routes_distinct_parameters_and_physical_seat_rng_for_both_learner_seats() {
        for learner_seat in [0, 1] {
            let mut learner = FrozenPlayPolicyV1::training_fixture_v3();
            let mut opponent = distinct_opponent();
            assert_eq!(learner.identity_v1(), opponent.identity_v1());
            assert_ne!(
                learner.actual_model_identity_v1(),
                opponent.actual_model_identity_v1()
            );
            let actors: Vec<u8> = [0, 1, 1, 0, 1, 0, 0, 1].repeat(4);
            let (trajectory, learner_behavior, opponent_behavior) =
                replay_fixture(&mut learner, Some(&mut opponent), learner_seat, &actors);
            validate_actual_behaviors_v1(
                &trajectory,
                &learner_behavior,
                opponent_behavior.as_ref(),
            )
            .unwrap();
            validate_trajectory(&trajectory).unwrap();
            let mut rng = paired_policy_seeds_v1(trajectory.episode.seed).map(SplitMix64::seed);
            let mut sampler = WideCategoricalScratchV1::default();
            for row in &trajectory.decisions {
                let tensor = NativeFlatDecisionTensorV3 {
                    common: row.tensor.tensor(),
                };
                let expected = if row.actor == learner_seat {
                    &learner
                } else {
                    &opponent
                }
                .score_training_tensor_v3(&tensor)
                .unwrap();
                let wrong = if row.actor == learner_seat {
                    &opponent
                } else {
                    &learner
                }
                .score_training_tensor_v3(&tensor)
                .unwrap();
                assert_eq!(row.logits, bits(&expected.logits));
                assert_eq!(row.value, expected.value.to_bits());
                assert_ne!(row.logits, bits(&wrong.logits));
                assert_ne!(row.value, wrong.value.to_bits());
                assert_eq!(
                    row.selected as usize,
                    sampler
                        .sample(&expected.logits, rng[row.actor as usize].next_u64())
                        .unwrap()
                );
            }
        }
    }

    #[test]
    fn population_replay_checks_opponent_identity_outputs_and_tensors_before_learner_filter() {
        for learner_seat in [0, 1] {
            let mut learner = FrozenPlayPolicyV1::training_fixture_v3();
            let mut opponent = distinct_opponent();
            let (trajectory, learner_behavior, opponent_behavior) =
                replay_fixture(&mut learner, Some(&mut opponent), learner_seat, &[0, 1]);
            let groups =
                replay_learner_groups_v1(0, &trajectory, &learner, Some(&opponent)).unwrap();
            assert_eq!(groups.len(), 1);
            assert_eq!(groups[0].0, if learner_seat == 0 { 1 } else { -1 });
            assert_eq!(groups[0].1, 0);
            assert!(groups[0].2.iter().all(|(row, _)| row.actor == learner_seat));
            assert!(replay_learner_groups_v1(0, &trajectory, &learner, Some(&learner)).is_err());
            let mut changed = trajectory.clone();
            let other = (1 - learner_seat) as usize;
            changed.seat_behaviors.as_mut().unwrap()[other]
                .identity
                .model
                .weights_sha256 = "0".repeat(64);
            assert_eq!(
                validate_actual_behaviors_v1(
                    &changed,
                    &learner_behavior,
                    opponent_behavior.as_ref()
                )
                .unwrap_err(),
                "actual opponent behavior identity differs"
            );
            changed = trajectory.clone();
            changed.seat_behaviors.as_mut().unwrap()[other]
                .source
                .checkpoint
                .as_mut()
                .unwrap()
                .sha256 = "0".repeat(64);
            assert!(validate_actual_behaviors_v1(
                &changed,
                &learner_behavior,
                opponent_behavior.as_ref()
            )
            .is_err());
            changed = trajectory.clone();
            changed.decisions[other].tensor.state[0] = f32::NAN.to_bits();
            assert!(replay_learner_groups_v1(0, &changed, &learner, Some(&opponent)).is_err());
            changed = trajectory.clone();
            changed.decisions[other].value ^= 1;
            assert!(replay_learner_groups_v1(0, &changed, &learner, Some(&opponent)).is_err());
            changed = trajectory.clone();
            let row = &mut changed.decisions[other];
            row.selected = (row.selected + 1) % row.logits.len() as u32;
            assert!(validate_trajectory(&changed).is_err());
        }
    }

    #[test]
    fn population_gradient_ignores_opponent_rows_and_updated_learner_rejects_stale_data() {
        for learner_seat in [0, 1] {
            let mut learner = FrozenPlayPolicyV1::training_fixture_v3();
            let mut opponent = distinct_opponent();
            let (short, _, _) =
                replay_fixture(&mut learner, Some(&mut opponent), learner_seat, &[0, 1]);
            let actors = if learner_seat == 0 {
                vec![0, 1, 1]
            } else {
                vec![0, 0, 1]
            };
            let (long, learner_behavior, opponent_behavior) =
                replay_fixture(&mut learner, Some(&mut opponent), learner_seat, &actors);
            let opponent_before = opponent.actual_model_identity_v1();
            let mut updated_hashes = Vec::new();
            for trajectory in [&short, &long] {
                let captured =
                    replay_learner_groups_v1(0, trajectory, &learner, Some(&opponent)).unwrap();
                assert_eq!(captured.len(), 1);
                let steps: Vec<_> = captured[0]
                    .2
                    .iter()
                    .map(|(row, tensor)| NativePolicySubstepV1 {
                        forward: NativePolicyForwardInputV1::Encoded(Box::new(
                            encoded_decision_view_generic_v1(tensor, FreshLineageGenerationV1::V3),
                        )),
                        selected_action_index: row.selected as usize,
                        expected_raw_action_logit_bits: &row.logits,
                        expected_value_bits: row.value,
                    })
                    .collect();
                let groups = [NativePolicyPhysicalDecisionV1 {
                    substeps: &steps,
                    terminal_return: captured[0].0,
                    baseline_bits: 0,
                }];
                let mut state = test_state(&learner);
                state
                    .train_step_feature_transfer_v3(&groups, 0.5, 0.001)
                    .unwrap();
                let after = hex(&state.state_sha256_v1().unwrap());
                assert_ne!(after, learner_behavior.identity.state_sha256);
                let mut updated = learner_behavior.clone();
                updated.identity.state_sha256 = after.clone();
                assert_eq!(
                    validate_actual_behaviors_v1(trajectory, &updated, opponent_behavior.as_ref())
                        .unwrap_err(),
                    "stale trajectory: behavior optimizer/model state differs"
                );
                updated_hashes.push(after);
            }
            assert_eq!(updated_hashes[0], updated_hashes[1]);
            assert_eq!(opponent.actual_model_identity_v1(), opponent_before);
        }
    }

    #[test]
    fn legacy_self_play_defaults_omit_new_fields_and_keep_both_seat_streams() {
        let mut learner = FrozenPlayPolicyV1::training_fixture_v3();
        let (trajectory, behavior, _) = replay_fixture(&mut learner, None, 1, &[0, 1, 1, 0]);
        let value = serde_json::to_value(&trajectory).unwrap();
        assert!(value.get("seat_behaviors").is_none());
        assert!(value["episode"].get("opponent").is_none());
        assert_eq!(value["schema"], TRAJECTORY_SCHEMA);
        let decoded: ExpandedTrajectoryV1 = serde_json::from_value(value.clone()).unwrap();
        assert!(decoded.episode.opponent.is_none());
        assert!(decoded.seat_behaviors.is_none());
        assert_eq!(serde_json::to_value(&decoded).unwrap(), value);
        validate_actual_behaviors_v1(&decoded, &behavior, None).unwrap();
        assert_eq!(
            replay_learner_groups_v1(0, &decoded, &learner, None)
                .unwrap()
                .len(),
            2
        );
        let mut changed = decoded.clone();
        changed.schema = POPULATION_TRAJECTORY_SCHEMA.into();
        assert!(validate_trajectory(&changed).is_err());
        changed = decoded;
        changed.episode.opponent = Some(behavior.source);
        assert!(validate_trajectory(&changed).is_err());
    }

    pub(crate) fn checkpoint_fixture_v1() -> (
        FrozenPlayPolicyV1,
        NativePolicyValueNetV1,
        ExpandedCheckpointV1,
    ) {
        let policy = FrozenPlayPolicyV1::training_fixture_v3();
        let mut model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        model
            .replace_parameter_snapshot_v1(&policy.training_parameters_v3())
            .unwrap();
        let state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        let mut snapshot = state.snapshot_v1().unwrap();
        snapshot
            .parameters
            .iter_mut()
            .find(|p| p.name == "card_embedding.weight")
            .unwrap()
            .values[16] = 0.4375;
        let saved = ExpandedCheckpointV1 {
            arithmetic: None,
            schema: CHECKPOINT_SCHEMA.into(),
            feature_contract_digest: FEATURE_CONTRACT_DIGEST_V3.into(),
            feature_encoding_digest: FEATURE_ENCODING_DIGEST_V3.into(),
            card_db_hash: format!("{KERNEL_CARDDB_HASH:016x}"),
            source_import: policy.identity_v1().clone(),
            state_sha256: hex(&snapshot.state_sha256_v1().unwrap()),
            e_supported: None,
            soft_q: None,
            search_targets: None,
            ex1: None,
            adam_step: snapshot.adam_step,
            scorer_bias_anchor_bits: snapshot.scorer_bias_anchor_bits,
            parameters: snapshot
                .parameters
                .iter()
                .map(ParameterBitsV1::from_native)
                .collect(),
            first_moments: snapshot
                .first_moments
                .iter()
                .map(ParameterBitsV1::from_native)
                .collect(),
            second_moments: snapshot
                .second_moments
                .iter()
                .map(ParameterBitsV1::from_native)
                .collect(),
            trajectories: Vec::new(),
            loss_identity: "terminal_reinforce_value/v3".into(),
            gamma_bits: None,
            gae_lambda_bits: None,
            entropy_coefficient_bits: None,
            exploration: None,
            learning_rate_bits: 0.001_f32.to_bits(),
            value_coefficient_bits: 0.5_f32.to_bits(),
            registry_transfer: None,
            archive_distillation: None,
            training_math: TrainingMathV1::PlatformLibm,
            input_contract: None,
        };
        (policy, model, saved)
    }

    #[test]
    fn exploration_checkpoint_wire_and_scalar_consistency() {
        let selection: ExpandedLossSelectionV1 = serde_json::from_str(r#"{"kind":"gae_uniform_kl_recovery_v1","gamma":1,"lambda":0.9,"initial_adam_step":32400,"recovery":true,"diagnostics":true}"#).unwrap();
        selection.validate_v1().unwrap();
        assert_eq!(
            serde_json::to_value(selection).unwrap()["kind"],
            "gae_uniform_kl_recovery_v1"
        );
        let (_, _, mut saved) = checkpoint_fixture_v1();
        saved.loss_identity = "gae_uniform_kl_recovery/v1".into();
        saved.exploration = Some(selection);
        saved.adam_step = 32401;
        saved.gamma_bits = Some(1.0_f32.to_bits());
        saved.gae_lambda_bits = Some(0.9_f32.to_bits());
        saved.entropy_coefficient_bits = Some(0);
        saved.learning_rate_bits = 0.0001_f32.to_bits();
        saved.value_coefficient_bits = 0.5_f32.to_bits();
        validate_exploration_checkpoint_v1(&saved).unwrap();
        saved.gae_lambda_bits = Some(0.8_f32.to_bits());
        assert!(validate_exploration_checkpoint_v1(&saved)
            .unwrap_err()
            .contains("scalar metadata"));
        saved.gae_lambda_bits = Some(0.9_f32.to_bits());
        saved.adam_step = 32465;
        assert!(validate_exploration_checkpoint_v1(&saved)
            .unwrap_err()
            .contains("Adam ancestry"));
        saved.adam_step = 32464;
        saved.exploration = None;
        assert!(validate_exploration_checkpoint_v1(&saved)
            .unwrap_err()
            .contains("identity"));
    }

    #[test]
    fn inference_restore_preserves_exact_successor_parameters_embeddings_and_ancestry() {
        let (mut policy, model, saved) = checkpoint_fixture_v1();
        let ancestry = policy.identity_v1().clone();
        let original = policy.actual_model_identity_v1();
        let restored = restore_checkpoint_state_v1(&saved, &mut policy, model).unwrap();
        let actual = policy.actual_model_identity_v1();
        assert_eq!(
            hex(&restored.state_sha256_v1().unwrap()),
            saved.state_sha256
        );
        assert_eq!(
            actual.model_parameter_sha256,
            restored.model_v1().parameter_manifest_sha256_v1()
        );
        assert_ne!(
            actual.model_parameter_sha256,
            original.model_parameter_sha256
        );
        assert_ne!(
            actual.embedding_table_sha256,
            original.embedding_table_sha256
        );
        assert_eq!(policy.identity_v1(), &ancestry);
        assert_eq!(
            bits(policy.embedding_rows_v1()),
            saved
                .parameters
                .iter()
                .find(|p| p.name == "card_embedding.weight")
                .unwrap()
                .values
        );
        let parameters = policy.training_parameters_v3();
        assert_eq!(parameters.len(), saved.parameters.len());
        for (actual, expected) in parameters.iter().zip(&saved.parameters) {
            assert_eq!(actual.name, expected.name);
            assert_eq!(actual.shape, expected.shape);
            assert_eq!(bits(&actual.values), expected.values);
        }
    }

    #[test]
    fn inference_restore_rejects_stale_features_malformed_state_and_ancestry() {
        let (mut policy, model, saved) = checkpoint_fixture_v1();
        let original = policy.actual_model_identity_v1();
        let ancestry = policy.identity_v1().clone();
        type InvalidCheckpointCase = (&'static str, fn(&mut ExpandedCheckpointV1));
        let cases: [InvalidCheckpointCase; 8] = [
            ("revision2", |s| {
                s.feature_contract_digest =
                    "527db1125fa760076c2e751bb70be74cab21aa4dcb7d558a0b804a597ef8adfd".into();
                s.feature_encoding_digest =
                    "3ccfd79fe8c4c3916043e931fcb251aed2c3cd8c9c13f31c1112c2af3b855feb".into();
            }),
            ("card database", |s| s.card_db_hash = "0".repeat(16)),
            ("ancestry", |s| {
                let PlayPolicyOriginV1::Imported(origin) = &mut s.source_import else {
                    panic!("fixture must retain imported origin")
                };
                origin.weights_sha256 = "0".repeat(64)
            }),
            ("loss", |s| s.loss_identity = "another-loss".into()),
            ("state digest", |s| s.state_sha256 = "0".repeat(64)),
            ("parameter layout", |s| s.parameters[0].shape[0] += 1),
            ("parameter nonfinite", |s| {
                s.parameters[0].values[16] = f32::NAN.to_bits()
            }),
            ("optimizer nonfinite", |s| {
                s.first_moments[0].values[16] = f32::NAN.to_bits()
            }),
        ];
        for (name, mutate) in cases {
            let mut changed = saved.clone();
            mutate(&mut changed);
            assert!(
                restore_checkpoint_state_v1(&changed, &mut policy, model.clone()).is_err(),
                "{name}"
            );
            assert_eq!(policy.actual_model_identity_v1(), original, "{name}");
            assert_eq!(policy.identity_v1(), &ancestry, "{name}");
        }
    }

    #[test]
    fn inference_entrypoint_uses_existing_pinned_reader_before_import_decode() {
        let path = std::env::temp_dir().join(format!(
            "expanded-inference-pin-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bytes = b"{\"not_an_import\":true}";
        fs::write(&path, bytes).unwrap();
        let mut source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: path.clone(),
                sha256: "0".repeat(64),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V3.into(),
                expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V3.into(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let error = match load_expanded_inference_v1(&source) {
            Ok(_) => panic!("mismatched source pin accepted"),
            Err(error) => error,
        };
        assert_eq!(error, "input file SHA differs");
        source.play_import.sha256 = sha(bytes);
        assert!(load_expanded_inference_v1(&source).is_err());
        fs::remove_file(path).unwrap();
    }

    fn list(id: &str) -> ExpandedDeckListV1 {
        let d = checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
        let c = d.registered_configuration();
        ExpandedDeckListV1 {
            label: id.into(),
            mainboard: c.mainboard().to_vec(),
            sideboard: c.sideboard().to_vec(),
        }
    }
    #[test]
    fn explicit_configuration_conserves_75_and_accepts_uncatalogued_label() {
        let mut deck = list("Affinity");
        deck.label = "candidate-brew".into();
        let mut e = ExpandedEpisodeV1 {
            id: "test".into(),
            seed: 1,
            starting_player: 0,
            learner_seat: 0,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: [deck.clone(), list("Terror")],
            selected: [deck, list("Terror")],
            postboard: false,
            max_physical_decisions: 100,
            max_policy_steps: 1000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        assert!(e.configurations().is_ok());
        let selected = &mut e.selected[0];
        std::mem::swap(&mut selected.sideboard[0], &mut selected.mainboard[0]);
        assert!(e.configurations().is_err());
        e.postboard = true;
        assert!(e.configurations().is_ok());
        e.selected[0].mainboard.pop();
        assert!(e.configurations().is_err());
    }
    #[test]
    fn frozen_feature_identity_cannot_be_relabelled_as_successor() {
        assert!(identity_valid(
            crate::native_policy_value_net_v1::FEATURE_CONTRACT_DIGEST_V1,
            FEATURE_ENCODING_DIGEST_V3,
            &format!("{KERNEL_CARDDB_HASH:016x}")
        )
        .is_err());
    }
    #[test]
    fn persisted_tensor_preserves_every_bit() {
        // `TensorBitsV1` is generic over the shared inner tensor: exercise it
        // directly against `NativeFlatDecisionTensorV2`, since both the V3
        // and V4 wrappers just forward `.common` to it unchanged.
        let t = NativeFlatDecisionTensorV2 {
            state: vec![0.0, -0.0, 1.2345678, f32::MIN_POSITIVE],
            object_card_ids: vec![65536],
            ..Default::default()
        };
        let bytes = serde_json::to_vec(&TensorBitsV1::from_tensor(&t)).unwrap();
        let saved: TensorBitsV1 = serde_json::from_slice(&bytes).unwrap();
        let restored = saved.tensor();
        assert_eq!(bits(&t.state), bits(&restored.state));
        assert_eq!(t.object_card_ids, restored.object_card_ids);
    }

    #[test]
    fn identity_valid_admits_pure_v3_and_pure_v4_but_rejects_any_mixed_pair() {
        let cards = format!("{KERNEL_CARDDB_HASH:016x}");
        assert!(identity_valid(
            FEATURE_CONTRACT_DIGEST_V3,
            FEATURE_ENCODING_DIGEST_V3,
            &cards
        )
        .is_ok());
        assert!(identity_valid(
            FEATURE_CONTRACT_DIGEST_V4,
            FEATURE_ENCODING_DIGEST_V4,
            &cards
        )
        .is_ok());
        // A mixed pair (a V3 contract digest with a V4 encoding digest, or
        // vice versa) must fail: this is a whole-pair check, not two
        // independent membership checks.
        assert!(identity_valid(
            FEATURE_CONTRACT_DIGEST_V3,
            FEATURE_ENCODING_DIGEST_V4,
            &cards
        )
        .is_err());
        assert!(identity_valid(
            FEATURE_CONTRACT_DIGEST_V4,
            FEATURE_ENCODING_DIGEST_V3,
            &cards
        )
        .is_err());
        assert!(identity_valid(
            FEATURE_CONTRACT_DIGEST_V4,
            FEATURE_ENCODING_DIGEST_V4,
            "0".repeat(16).as_str()
        )
        .is_err());
    }

    /// Real complete game, deliberately opt-in (native engine compute),
    /// mirroring `phase1_parallel_real_episodes_match_serial`'s convention.
    /// Proves the actual "Collect" command path (not a synthetic replay
    /// fixture) for a fresh-V4 policy: the produced trajectory carries the
    /// V4 constants, `validate_trajectory` accepts it, and the same digest
    /// pair, checked by an unmodified pure-V3 equality, is rejected -- no
    /// cross-generation leak.
    #[test]
    #[ignore = "root-owned native qualification: one real complete game"]
    fn collect_episode_v4_real_game_stamps_v4_digests_and_is_rejected_by_a_pure_v3_check() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v4();
        let learner = test_behavior(&policy, false);
        let registered =
            crate::sideboard::checked_in_pauper_registered_deck_by_id_v1("Burn").unwrap();
        let deck = ExpandedDeckListV1 {
            label: "Burn".into(),
            mainboard: registered.registered_configuration().mainboard().to_vec(),
            sideboard: registered.registered_configuration().sideboard().to_vec(),
        };
        let episode = ExpandedEpisodeV1 {
            id: "fresh-v4-collect-fixture".into(),
            seed: 2_026_091_601,
            starting_player: 0,
            learner_seat: 0,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: [deck.clone(), deck.clone()],
            selected: [deck.clone(), deck.clone()],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, None, &episode).unwrap();
        assert_eq!(
            trajectory.feature_contract_digest,
            FEATURE_CONTRACT_DIGEST_V4
        );
        assert_eq!(
            trajectory.feature_encoding_digest,
            FEATURE_ENCODING_DIGEST_V4
        );
        validate_trajectory(&trajectory).unwrap();
        assert!(
            !(trajectory.feature_contract_digest == FEATURE_CONTRACT_DIGEST_V3
                && trajectory.feature_encoding_digest == FEATURE_ENCODING_DIGEST_V3),
            "a V4 trajectory must never satisfy an unmodified pure-V3 identity check"
        );
    }

    /// Root-cause regression for CAMPAIGN-001-BLOCK1-CUDA-001.md gate item 4:
    /// campaign-001 lineage a's block-1 CUDA dry block stopped at iteration 30
    /// (0-based), collector 2, episode index 3
    /// (`breadth-4ae2334fa6fad9fd9ff1beb0-b0-i30-s3`), Wildfire (learner, seat 0,
    /// the real iteration-29 checkpoint) versus Faeries (opponent, fixed policy
    /// fresh-b, no checkpoint), starting player 1, seed
    /// 15634452618269313559. Every path, hash, seed and deck list below is
    /// copied verbatim from the real collection command receipt at
    /// `Q/campaign-001/a/block1-cuda/run/iterations/000030/attempt-000000/
    /// collect-command.json`. Reads the real evidence tree (Q =
    /// `E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-preparation-001/
    /// phase1-training-qualification-001`), never writes to it.
    ///
    /// Before the fix below, this game halted at turn 15 with
    /// `engine_halted:InvalidEffectContinuation:source:74`: Ninja of the Deep
    /// Hours (object 74, Faeries) attacked normally this turn, was returned to
    /// hand as the cost of a *different* ninjutsu creature's ninjutsu ability
    /// (`CostComponent::ReturnControlledUnblockedAttackerToOwnersHand`, which
    /// committed the zone change but never removed the object from
    /// `state.engine.combat.attackers`), and then had its own ninjutsu ability
    /// resolve later in the same Declare Blockers step
    /// (`put_ninjutsu_source_onto_battlefield_attacking`). That function's
    /// own-duplicate guard (`combat.attackers.contains(&source)`) found the
    /// stale id left over from the object's earlier, no-longer-live attack and
    /// rejected a legal ninjutsu chain as "ninjutsu source already appears in
    /// combat", which `EffectOp::PutSourceOntoBattlefieldTappedAndAttacking`
    /// (`effect.rs`) turned into an engine halt, which `collect_episode`
    /// correctly refuses to turn into a training trajectory. Fixed by pruning
    /// the returned attacker from `combat.attackers` at the moment its cost is
    /// paid (see the `ReturnControlledUnblockedAttackerToOwnersHand` arm a few
    /// hundred lines above `commit_cost_component`), per 506.4: a permanent
    /// that leaves the battlefield leaves combat. Real native-engine compute
    /// against a real trained checkpoint, deliberately opt-in like its
    /// siblings above.
    #[test]
    #[ignore = "root-owned native qualification: reproduces campaign-001 block1-cuda iteration 30 slot 3 against the real evidence tree"]
    fn campaign_001_block1_cuda_iteration_30_slot_3_ninjutsu_chain_completes_naturally() {
        const Q: &str = "E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-preparation-001/phase1-training-qualification-001";
        let feature_transfer = FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest:
                "c4af415a3b0cf1e9c9960dbe2bc2d134c63e9f08206a9a364e113121fea5538b".into(),
            expected_feature_encoding_digest:
                "271c0e5a0fdce75663c897e89a9d7280ab1a3bbb6679bd10ecb5f524991952de".into(),
        };
        let learner_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/a-descriptor-windows.json").into(),
                sha256: "7b39fa26ef0ca72d7e3d660f32a266ef82692739b4d44f1870630fbd463d28f7".into(),
            },
            feature_transfer: feature_transfer.clone(),
            checkpoint: Some(PinnedFileV1 {
                path: format!(
                    "{Q}/campaign-001/a/block1-cuda/run/iterations/000029/attempt-000000/update/checkpoint.json"
                )
                .into(),
                sha256: "e66cbb478196b24a1c47123a0bda3bae505307c8e505a13bfec4f5037c4c9e9a".into(),
            }),
            s_learner: None,
            w_learner: None,
        };
        let opponent_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/b-descriptor-windows.json").into(),
                sha256: "6c2fcb3730e23df685836527f69ef3c2092c0bd121d7aedfc26e54072c60e808".into(),
            },
            feature_transfer,
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let (mut policy, learner_identity) = load_expanded_inference_v1(&learner_source).unwrap();
        let learner = ExpandedSeatBehaviorV1 {
            source: learner_source,
            identity: learner_identity,
        };
        let (opponent_policy, opponent_identity) =
            load_expanded_inference_v1(&opponent_source).unwrap();
        let mut opponent = LoadedOpponentV1 {
            policy: opponent_policy,
            behavior: ExpandedSeatBehaviorV1 {
                source: opponent_source,
                identity: opponent_identity,
            },
        };
        let wildfire = ExpandedDeckListV1 {
            label: "Wildfire/c19a76864de9".into(),
            mainboard: vec![
                6, 11, 11, 11, 11, 15, 15, 15, 15, 23, 23, 23, 23, 29, 35, 35, 35, 35, 39, 39, 58,
                58, 58, 62, 62, 62, 65, 65, 65, 69, 76, 76, 79, 79, 79, 79, 81, 89, 96, 96, 96, 96,
                104, 104, 104, 104, 114, 114, 114, 121, 121, 123, 123, 123, 123, 125, 131, 131,
                131, 131,
            ],
            sideboard: vec![
                9, 9, 24, 24, 24, 31, 90, 90, 90, 122, 122, 128, 128, 128, 128,
            ],
        };
        let faeries = ExpandedDeckListV1 {
            label: "Faeries/a8c6f236b1b4".into(),
            mainboard: vec![
                17, 17, 17, 17, 22, 22, 32, 32, 32, 32, 33, 33, 33, 33, 38, 38, 52, 52, 55, 55, 55,
                55, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 75, 75,
                75, 75, 80, 80, 80, 80, 82, 82, 82, 82, 99, 106, 106, 106, 110, 110, 110, 110,
            ],
            sideboard: vec![0, 0, 0, 4, 4, 4, 7, 7, 7, 7, 22, 57, 57, 113, 113],
        };
        let episode = ExpandedEpisodeV1 {
            id: "breadth-4ae2334fa6fad9fd9ff1beb0-b0-i30-s3".into(),
            seed: 15_634_452_618_269_313_559,
            starting_player: 1,
            learner_seat: 0,
            opponent: Some(opponent.behavior.source.clone()),
            opponent_kind: None,
            opponent_search: None,
            registered: [wildfire.clone(), faeries.clone()],
            selected: [wildfire, faeries],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 200_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, Some(&mut opponent), &episode)
            .unwrap_or_else(|error| {
                panic!(
                    "the ninjutsu-chain fix regressed: this exact seed/deck/checkpoint \
                     combination (CAMPAIGN-001-BLOCK1-CUDA-001.md gate item 4) should complete \
                     naturally again, got: {error}"
                )
            });
        assert_eq!(
            trajectory.terminal.terminal_classification,
            TerminalClassificationV1::Natural
        );
        validate_trajectory(&trajectory).unwrap();
    }

    /// Root-cause regression for campaign-001 lineage a's block-1 CUDA-2
    /// dry block, which stopped at iteration 95 (0-based), collector 2,
    /// episode index 2 (`breadth-3da0216e51fb249275cc26ab-b0-i95-s2`),
    /// Faeries (learner, seat 0) versus Elves (opponent), both the real
    /// iteration-94 checkpoint (self-play mirror), starting player 0, seed
    /// 14378628175672525038. Every path, hash, seed and deck list below is
    /// copied verbatim from the real collection command receipt at
    /// `Q/campaign-001/a/block1-cuda-2/run/iterations/000095/attempt-000000/
    /// collect-command.json`, episode index 2. Reads the real evidence tree
    /// (Q = `E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-preparation-001/
    /// phase1-training-qualification-001`), never writes to it.
    ///
    /// Before the fix below, this game halted at turn 8 with
    /// `engine_halted:InvalidEffectContinuation:source:18`: Ninja of the
    /// Deep Hours (object 18, Faeries, learner-controlled) legally
    /// activated its ninjutsu ability during the post-blockers Declare
    /// Blockers window (returning a different unblocked attacker to hand,
    /// paying {1}{U}), which correctly staged, chose its cost target, and
    /// paid, then was pushed onto the stack like any other activated
    /// ability in this kernel. By the time that stack item actually
    /// resolved -- the opponent had pushed a stack item of their own in
    /// response, and ordinary priority passing continued around it --
    /// `state.priority_player` had cycled to the opponent, an entirely
    /// ordinary consequence of the pass sequence (`resolve_top_of_stack`
    /// runs before `reset_priority`, so the field is not yet reset to the
    /// active player at the instant a stack item resolves; `Action::Pass`
    /// always flips it to the passer's opponent, so it lands back on the
    /// controller only when the controller happens to be the final of the
    /// two consecutive passers). `put_ninjutsu_source_onto_battlefield_
    /// attacking`'s legality re-check (the old shared `ninjutsu_timing_ok`)
    /// wrongly required the ability's own controller to currently hold
    /// priority in order for their own already-activated, already-paid
    /// ability to resolve, which `EffectOp::PutSourceOntoBattlefieldTapped
    /// AndAttacking` (`effect.rs`) turned into an engine halt, which
    /// `collect_episode` correctly refuses to turn into a training
    /// trajectory.
    ///
    /// Fixed by splitting the shared timing gate: `ninjutsu_resolution_
    /// window_ok` keeps the real resolution-time requirements (still that
    /// player's own combat, blockers declared, still Declare Blockers/
    /// Combat Damage/End Combat) but drops the priority-holder comparison,
    /// which is only ever meaningful at activation time (`ninjutsu_timing_
    /// ok`, unchanged, still gates staging/paying the activation itself).
    /// Real native-engine compute against a real trained checkpoint,
    /// deliberately opt-in like its siblings above.
    #[test]
    #[ignore = "root-owned native qualification: reproduces campaign-001 block1-cuda-2 iteration 95 slot 2 against the real evidence tree"]
    fn campaign_001_block1_cuda2_iteration_95_slot_2_ninjutsu_resolution_completes_naturally() {
        const Q: &str = "E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-preparation-001/phase1-training-qualification-001";
        let feature_transfer = FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest:
                "c4af415a3b0cf1e9c9960dbe2bc2d134c63e9f08206a9a364e113121fea5538b".into(),
            expected_feature_encoding_digest:
                "271c0e5a0fdce75663c897e89a9d7280ab1a3bbb6679bd10ecb5f524991952de".into(),
        };
        let shared_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/a-descriptor-windows.json").into(),
                sha256: "7b39fa26ef0ca72d7e3d660f32a266ef82692739b4d44f1870630fbd463d28f7".into(),
            },
            feature_transfer,
            checkpoint: Some(PinnedFileV1 {
                path: format!(
                    "{Q}/campaign-001/a/block1-cuda-2/run/iterations/000094/attempt-000000/update/checkpoint.json"
                )
                .into(),
                sha256: "502ca59eba7552626be4ca36a55c7eb33f2d8cf8c52390046c12320c0bcb9b5f".into(),
            }),
            s_learner: None,
            w_learner: None,
        };
        let learner_source = shared_source.clone();
        let opponent_source = shared_source;
        let (mut policy, learner_identity) = load_expanded_inference_v1(&learner_source).unwrap();
        let learner = ExpandedSeatBehaviorV1 {
            source: learner_source,
            identity: learner_identity,
        };
        let (opponent_policy, opponent_identity) =
            load_expanded_inference_v1(&opponent_source).unwrap();
        let mut opponent = LoadedOpponentV1 {
            policy: opponent_policy,
            behavior: ExpandedSeatBehaviorV1 {
                source: opponent_source,
                identity: opponent_identity,
            },
        };
        let faeries = ExpandedDeckListV1 {
            label: "Faeries/a8c6f236b1b4".into(),
            mainboard: vec![
                17, 17, 17, 17, 22, 22, 32, 32, 32, 32, 33, 33, 33, 33, 38, 38, 52, 52, 55, 55, 55,
                55, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 75, 75,
                75, 75, 80, 80, 80, 80, 82, 82, 82, 82, 99, 106, 106, 106, 110, 110, 110, 110,
            ],
            sideboard: vec![0, 0, 0, 4, 4, 4, 7, 7, 7, 7, 22, 57, 57, 113, 113],
        };
        let elves = ExpandedDeckListV1 {
            label: "Elves/0643b1494373".into(),
            mainboard: vec![
                1, 1, 1, 1, 26, 26, 26, 26, 40, 40, 40, 42, 42, 42, 42, 64, 64, 64, 64, 67, 67, 71,
                71, 71, 71, 81, 81, 81, 81, 87, 87, 87, 87, 91, 91, 91, 91, 108, 108, 108, 108,
                108, 108, 108, 108, 108, 108, 108, 108, 108, 119, 119, 119, 119, 129, 129, 130,
                130, 130, 130,
            ],
            sideboard: vec![
                43, 74, 74, 74, 74, 89, 89, 89, 111, 111, 111, 126, 126, 126, 126,
            ],
        };
        let episode = ExpandedEpisodeV1 {
            id: "breadth-3da0216e51fb249275cc26ab-b0-i95-s2".into(),
            seed: 14_378_628_175_672_525_038,
            starting_player: 0,
            learner_seat: 0,
            opponent: Some(opponent.behavior.source.clone()),
            opponent_kind: None,
            opponent_search: None,
            registered: [faeries.clone(), elves.clone()],
            selected: [faeries, elves],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 200_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, Some(&mut opponent), &episode)
            .unwrap_or_else(|error| {
                panic!(
                    "the ninjutsu-resolution-priority fix regressed: this exact seed/deck/\
                     checkpoint combination should complete naturally again, got: {error}"
                )
            });
        assert_eq!(
            trajectory.terminal.terminal_classification,
            TerminalClassificationV1::Natural
        );
        validate_trajectory(&trajectory).unwrap();
    }

    /// Root-cause regression for campaign-002 lineage a's block-1 dry block,
    /// iteration 99 (0-based), slot 9 (`breadth-471c72b49348799e7c232ce7-b0-
    /// i99-s9`), Faeries (opponent, fixed policy fresh-b, no checkpoint)
    /// versus Burn (learner, seat 1, the real iteration-98 checkpoint),
    /// starting player 1, seed 7192816189450623184. Every path, hash, seed
    /// and deck list below is copied verbatim from the real collection
    /// command receipt at `Q/campaign-002/a/block1/run/iterations/000099/
    /// attempt-000000/collect-command.json`. Reads the real evidence tree
    /// (Q = `E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-
    /// preparation-001/phase1-training-qualification-001`), never writes to
    /// it.
    ///
    /// Before the fix below, this game halted at step 119 with
    /// `engine_halted:InvalidEffectContinuation:source:19` (recorded
    /// verbatim in the same iteration's `collect/non-natural.json`). Object
    /// 19 (a Faeries ninjutsu creature, Ninja of the Deep Hours or
    /// Moon-Circuit Hacker) had attacked earlier in the same Declare
    /// Blockers step and was returned to hand by Snap's own "return target
    /// creature to its owner's hand" resolution effect
    /// (`effect::EffectOp::MoveObject`, executed through the ordinary
    /// `event::propose_and_commit`/`commit_zone_change` path, not a cost
    /// payment). That departure never removed object 19 from
    /// `state.engine.combat.attackers`; when it then legally ninjutsu'd
    /// back into the same combat, `put_ninjutsu_source_onto_battlefield_
    /// attacking`'s own-duplicate guard (`combat.attackers.contains`) found
    /// the stale id from its earlier, no-longer-live attack and rejected a
    /// legal ninjutsu chain as "ninjutsu source already appears in combat",
    /// which `collect_episode` correctly refuses to turn into a training
    /// trajectory.
    ///
    /// Fixed per 506.4 (a permanent that leaves the battlefield leaves
    /// combat) by pruning `combat.attackers` centrally in
    /// `event::commit_zone_change` for every departure from the
    /// battlefield, not only the two `pay_cost_components_with_x` cost
    /// components already covered. Real native-engine compute against a
    /// real trained checkpoint, deliberately opt-in like its siblings
    /// above.
    #[test]
    #[ignore = "root-owned native qualification: reproduces campaign-002 block1 iteration 99 slot 9 against the real evidence tree"]
    fn campaign_002_block1_iteration_99_slot_9_snap_then_ninjutsu_completes_naturally() {
        const Q: &str = "E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-preparation-001/phase1-training-qualification-001";
        let feature_transfer = FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest:
                "c4af415a3b0cf1e9c9960dbe2bc2d134c63e9f08206a9a364e113121fea5538b".into(),
            expected_feature_encoding_digest:
                "271c0e5a0fdce75663c897e89a9d7280ab1a3bbb6679bd10ecb5f524991952de".into(),
        };
        let learner_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/a-descriptor-windows.json").into(),
                sha256: "7b39fa26ef0ca72d7e3d660f32a266ef82692739b4d44f1870630fbd463d28f7".into(),
            },
            feature_transfer: feature_transfer.clone(),
            checkpoint: Some(PinnedFileV1 {
                path: format!(
                    "{Q}/campaign-002/a/block1/run/iterations/000098/attempt-000000/update/checkpoint.json"
                )
                .into(),
                sha256: "4f3cfdaed698e5d6cad84299072d468e36c339d6f0f11414e536015e7c3397b9".into(),
            }),
            s_learner: None,
            w_learner: None,
        };
        let opponent_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/b-descriptor-windows.json").into(),
                sha256: "6c2fcb3730e23df685836527f69ef3c2092c0bd121d7aedfc26e54072c60e808".into(),
            },
            feature_transfer,
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let (mut policy, learner_identity) = load_expanded_inference_v1(&learner_source).unwrap();
        let learner = ExpandedSeatBehaviorV1 {
            source: learner_source,
            identity: learner_identity,
        };
        let (opponent_policy, opponent_identity) =
            load_expanded_inference_v1(&opponent_source).unwrap();
        let mut opponent = LoadedOpponentV1 {
            policy: opponent_policy,
            behavior: ExpandedSeatBehaviorV1 {
                source: opponent_source,
                identity: opponent_identity,
            },
        };
        let faeries = ExpandedDeckListV1 {
            label: "Faeries/a8c6f236b1b4".into(),
            mainboard: vec![
                17, 17, 17, 17, 22, 22, 32, 32, 32, 32, 33, 33, 33, 33, 38, 38, 52, 52, 55, 55, 55,
                55, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 75, 75,
                75, 75, 80, 80, 80, 80, 82, 82, 82, 82, 99, 106, 106, 106, 110, 110, 110, 110,
            ],
            sideboard: vec![0, 0, 0, 4, 4, 4, 7, 7, 7, 7, 22, 57, 57, 113, 113],
        };
        let burn = ExpandedDeckListV1 {
            label: "Burn/767fd2c27db3".into(),
            mainboard: vec![
                34, 34, 36, 36, 36, 36, 37, 37, 37, 37, 47, 47, 47, 47, 51, 51, 51, 51, 54, 54, 54,
                54, 63, 63, 63, 63, 66, 66, 66, 66, 70, 70, 70, 70, 76, 76, 76, 76, 76, 76, 76, 76,
                76, 76, 76, 76, 76, 76, 76, 76, 76, 76, 107, 107, 107, 107, 127, 127, 127, 127,
            ],
            sideboard: vec![
                90, 90, 90, 90, 95, 95, 95, 97, 97, 97, 97, 101, 101, 101, 101,
            ],
        };
        let episode = ExpandedEpisodeV1 {
            id: "breadth-471c72b49348799e7c232ce7-b0-i99-s9".into(),
            seed: 7_192_816_189_450_623_184,
            starting_player: 1,
            learner_seat: 1,
            opponent: Some(opponent.behavior.source.clone()),
            opponent_kind: None,
            opponent_search: None,
            registered: [faeries.clone(), burn.clone()],
            selected: [faeries, burn],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 200_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, Some(&mut opponent), &episode)
            .unwrap_or_else(|error| {
                panic!(
                    "the combat.attackers 506.4 centralization fix regressed: this exact \
                     seed/deck/checkpoint combination (campaign-002 block1 iteration 99 slot 9) \
                     should complete naturally again, got: {error}"
                )
            });
        assert_eq!(
            trajectory.terminal.terminal_classification,
            TerminalClassificationV1::Natural
        );
        validate_trajectory(&trajectory).unwrap();
    }

    /// Sibling regression for campaign-002 lineage a's block-1 dry block,
    /// iteration 111 (0-based), slot 9 (`breadth-4472af672354ecd58b975bfd-
    /// b0-i111-s9`), Burn (learner, seat 0, the real iteration-110
    /// checkpoint) versus Faeries (opponent, fixed policy fresh-a, no
    /// checkpoint), starting player 1, seed 10638601314057086381. Every
    /// path, hash, seed and deck list below is copied verbatim from the
    /// real collection command receipt at `Q/campaign-002/a/block1/run/
    /// iterations/000111/attempt-000000/collect-command.json`. Reads the
    /// real evidence tree (Q = `E:/mtg-kernel-learned-sideboarding-
    /// evidence/bo3-post480-preparation-001/phase1-training-qualification-
    /// 001`), never writes to it.
    ///
    /// Before the fix below, this game halted at step 172 with
    /// `engine_halted:InvalidEffectContinuation:source:83` (recorded
    /// verbatim in the same iteration's `collect/non-natural.json`) --
    /// object 83 the same stale-`combat.attackers`-after-Snap defect as the
    /// sibling test above, in the same Faeries deck, reproduced against a
    /// different checkpoint, seed, starting player and learner seat. Fixed
    /// by the same central `event::commit_zone_change` prune.
    #[test]
    #[ignore = "root-owned native qualification: reproduces campaign-002 block1 iteration 111 slot 9 against the real evidence tree"]
    fn campaign_002_block1_iteration_111_slot_9_snap_then_ninjutsu_completes_naturally() {
        const Q: &str = "E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-preparation-001/phase1-training-qualification-001";
        let feature_transfer = FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest:
                "c4af415a3b0cf1e9c9960dbe2bc2d134c63e9f08206a9a364e113121fea5538b".into(),
            expected_feature_encoding_digest:
                "271c0e5a0fdce75663c897e89a9d7280ab1a3bbb6679bd10ecb5f524991952de".into(),
        };
        let learner_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/a-descriptor-windows.json").into(),
                sha256: "7b39fa26ef0ca72d7e3d660f32a266ef82692739b4d44f1870630fbd463d28f7".into(),
            },
            feature_transfer: feature_transfer.clone(),
            checkpoint: Some(PinnedFileV1 {
                path: format!(
                    "{Q}/campaign-002/a/block1/run/iterations/000110/attempt-000000/update/checkpoint.json"
                )
                .into(),
                sha256: "0a8f4228d22184c65a7e225f7425a9b6ccbb1b36617fc3d2c67ebe83b09ac464".into(),
            }),
            s_learner: None,
            w_learner: None,
        };
        let opponent_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/a-descriptor-windows.json").into(),
                sha256: "7b39fa26ef0ca72d7e3d660f32a266ef82692739b4d44f1870630fbd463d28f7".into(),
            },
            feature_transfer,
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let (mut policy, learner_identity) = load_expanded_inference_v1(&learner_source).unwrap();
        let learner = ExpandedSeatBehaviorV1 {
            source: learner_source,
            identity: learner_identity,
        };
        let (opponent_policy, opponent_identity) =
            load_expanded_inference_v1(&opponent_source).unwrap();
        let mut opponent = LoadedOpponentV1 {
            policy: opponent_policy,
            behavior: ExpandedSeatBehaviorV1 {
                source: opponent_source,
                identity: opponent_identity,
            },
        };
        let burn = ExpandedDeckListV1 {
            label: "Burn/767fd2c27db3".into(),
            mainboard: vec![
                34, 34, 36, 36, 36, 36, 37, 37, 37, 37, 47, 47, 47, 47, 51, 51, 51, 51, 54, 54, 54,
                54, 63, 63, 63, 63, 66, 66, 66, 66, 70, 70, 70, 70, 76, 76, 76, 76, 76, 76, 76, 76,
                76, 76, 76, 76, 76, 76, 76, 76, 76, 76, 107, 107, 107, 107, 127, 127, 127, 127,
            ],
            sideboard: vec![
                90, 90, 90, 90, 95, 95, 95, 97, 97, 97, 97, 101, 101, 101, 101,
            ],
        };
        let faeries = ExpandedDeckListV1 {
            label: "Faeries/a8c6f236b1b4".into(),
            mainboard: vec![
                17, 17, 17, 17, 22, 22, 32, 32, 32, 32, 33, 33, 33, 33, 38, 38, 52, 52, 55, 55, 55,
                55, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 75, 75,
                75, 75, 80, 80, 80, 80, 82, 82, 82, 82, 99, 106, 106, 106, 110, 110, 110, 110,
            ],
            sideboard: vec![0, 0, 0, 4, 4, 4, 7, 7, 7, 7, 22, 57, 57, 113, 113],
        };
        let episode = ExpandedEpisodeV1 {
            id: "breadth-4472af672354ecd58b975bfd-b0-i111-s9".into(),
            seed: 10_638_601_314_057_086_381,
            starting_player: 1,
            learner_seat: 0,
            opponent: Some(opponent.behavior.source.clone()),
            opponent_kind: None,
            opponent_search: None,
            registered: [burn.clone(), faeries.clone()],
            selected: [burn, faeries],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 200_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, Some(&mut opponent), &episode)
            .unwrap_or_else(|error| {
                panic!(
                    "the combat.attackers 506.4 centralization fix regressed: this exact \
                     seed/deck/checkpoint combination (campaign-002 block1 iteration 111 slot 9) \
                     should complete naturally again, got: {error}"
                )
            });
        assert_eq!(
            trajectory.terminal.terminal_classification,
            TerminalClassificationV1::Natural
        );
        validate_trajectory(&trajectory).unwrap();
    }

    /// Root-cause regression for campaign-001 lineage a's nine-deck block-2
    /// dry run, iteration 0 (0-based), collector 2, episode index 2
    /// (`breadth-8576bc14e77629db60f4b54b-b1-i0-s2`), CawGates (opponent,
    /// seat 0) versus Spy (learner, seat 1), both the real lineage-a
    /// block-1-cuda-3 iteration-199 end checkpoint (a self-play mirror: this
    /// is iteration 0 of block 2, so the learner's live weights are still
    /// byte-identical to that checkpoint), starting player 0, seed
    /// 3360537705903855079. Every path, hash, seed and deck list below is
    /// copied verbatim from the real collection command receipt at
    /// `Q/campaign-001/a/block2/run/iterations/000000/attempt-000000/
    /// collect-command.json`, episode index 2. Reads the real evidence tree
    /// (Q = `E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-preparation-001/
    /// phase1-training-qualification-001`), never writes to it.
    ///
    /// Before the fix, this game halted at step 478 (physical decision 439,
    /// CawGates' own Surface priority window, 12 legal actions) with `V4
    /// actor-visible encoding: InvalidReference`. Root cause (DECK-GAPS,
    /// CawGates vs. Spy): Spy's Mesmeric Fiend (card 158, `linked_exile`)
    /// had already resolved its own ETB, exiling CawGates' Spell Pierce and
    /// recording an `ObjectRelationPublicV4::ExiledBy` relation that names
    /// Mesmeric Fiend by its identity at that moment (Battlefield,
    /// zone_change_count 3). Before Mesmeric Fiend's own leaves-the-
    /// battlefield trigger (which still needs that identity to return the
    /// linked Spell Pierce) resolved, CawGates' Journey to Nowhere exiled
    /// Mesmeric Fiend itself, advancing its live identity to
    /// Exile/zone_change_count 4. `register_objects` deliberately gives a
    /// nonspell stack item (Mesmeric Fiend's pending trigger) no ordinary
    /// object row; `register_extensions_v3`/`_v4` registers its frozen
    /// source once instead, tagged "historical". `build_relations`
    /// (flat_policy_v2.rs, shared byte-for-byte by the V3 and V4 scoring
    /// builders) already resolved a stack item's own `source` through the
    /// historical-aware `resolve_reference` for exactly this reason, but
    /// its `ExiledBy` arm resolved `exiled_by` through the strict,
    /// historical-blind `resolve_live`, which can never see a
    /// historical-only registration. Fixed by giving `ExiledBy`'s
    /// `exiled_by` the same `resolve_reference`-when-available treatment
    /// the stack-source resolution already had. Hermetic unit-test coverage:
    /// `flat_policy_v2::tests::
    /// build_relations_resolves_exiled_by_through_a_historical_stack_registration`.
    #[test]
    #[ignore = "root-owned native qualification: reproduces campaign-001 block2 iteration 0 slot 2 against the real evidence tree"]
    fn campaign_001_a_block2_iteration_0_slot_2_cawgates_surface_encoding_completes_naturally() {
        const Q: &str = "E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-preparation-001/phase1-training-qualification-001";
        let feature_transfer = FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest:
                "c4af415a3b0cf1e9c9960dbe2bc2d134c63e9f08206a9a364e113121fea5538b".into(),
            expected_feature_encoding_digest:
                "271c0e5a0fdce75663c897e89a9d7280ab1a3bbb6679bd10ecb5f524991952de".into(),
        };
        let shared_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/a-descriptor-windows.json").into(),
                sha256: "7b39fa26ef0ca72d7e3d660f32a266ef82692739b4d44f1870630fbd463d28f7".into(),
            },
            feature_transfer,
            checkpoint: Some(PinnedFileV1 {
                path: format!(
                    "{Q}/campaign-001/a/block1-cuda-3/run/iterations/000199/attempt-000000/update/checkpoint.json"
                )
                .into(),
                sha256: "eba59f2ad70ce5e132fde3e6dc527dcd36705c02f73218c8f94747d2a1bc1ad3".into(),
            }),
            s_learner: None,
            w_learner: None,
        };
        let learner_source = shared_source.clone();
        let opponent_source = shared_source;
        let (mut policy, learner_identity) = load_expanded_inference_v1(&learner_source).unwrap();
        let learner = ExpandedSeatBehaviorV1 {
            source: learner_source,
            identity: learner_identity,
        };
        let (opponent_policy, opponent_identity) =
            load_expanded_inference_v1(&opponent_source).unwrap();
        let mut opponent = LoadedOpponentV1 {
            policy: opponent_policy,
            behavior: ExpandedSeatBehaviorV1 {
                source: opponent_source,
                identity: opponent_identity,
            },
        };
        let caw_gates = ExpandedDeckListV1 {
            label: "CawGates/e20cd1d12a56".into(),
            mainboard: vec![
                2, 2, 3, 3, 3, 3, 8, 8, 8, 14, 14, 14, 14, 17, 17, 17, 17, 49, 53, 53, 59, 60, 60,
                60, 60, 61, 61, 61, 61, 68, 68, 68, 83, 83, 86, 86, 88, 88, 88, 88, 98, 98, 98, 98,
                100, 100, 100, 100, 109, 109, 112, 112, 112, 112, 115, 115, 115, 115, 118, 118,
            ],
            sideboard: vec![7, 7, 7, 22, 22, 25, 25, 25, 28, 28, 57, 57, 90, 90, 90],
        };
        let spy = ExpandedDeckListV1 {
            label: "Spy/4d47f8a74557".into(),
            mainboard: vec![
                39, 39, 39, 42, 42, 42, 42, 64, 64, 64, 64, 71, 71, 71, 91, 91, 114, 130, 130, 130,
                130, 136, 136, 137, 137, 138, 138, 138, 138, 139, 139, 139, 139, 140, 140, 141,
                141, 141, 142, 142, 142, 142, 143, 145, 145, 145, 150, 150, 150, 150, 151, 151,
                152, 152, 152, 152, 153, 153, 158, 158,
            ],
            sideboard: vec![
                71, 114, 126, 126, 146, 146, 146, 146, 155, 155, 156, 157, 157, 158, 158,
            ],
        };
        let episode = ExpandedEpisodeV1 {
            id: "breadth-8576bc14e77629db60f4b54b-b1-i0-s2".into(),
            seed: 3_360_537_705_903_855_079,
            starting_player: 0,
            learner_seat: 1,
            opponent: Some(opponent.behavior.source.clone()),
            opponent_kind: None,
            opponent_search: None,
            registered: [caw_gates.clone(), spy.clone()],
            selected: [caw_gates, spy],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 200_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, Some(&mut opponent), &episode)
            .unwrap_or_else(|error| {
                panic!(
                    "the CawGates V4 Surface-encoding fix regressed: this exact seed/deck/\
                     checkpoint combination should complete naturally again, got: {error}"
                )
            });
        assert_eq!(
            trajectory.terminal.terminal_classification,
            TerminalClassificationV1::Natural
        );
        validate_trajectory(&trajectory).unwrap();
    }

    /// Root-cause reproduction for campaign-002's nine-deck block-2 dry run,
    /// iteration 2 (0-based), lineage a, collector 9, episode slot 7
    /// (`breadth-8f6cf0203feebd1abbd5726e-b1-i2-s7`), CawGates (opponent,
    /// seat 0, lineage b's block-1-end checkpoint) versus Rally (learner,
    /// seat 1, lineage a's own iteration-1 checkpoint), starting player 0,
    /// seed 18284309016128593444. Every path, hash, seed and deck list below
    /// is copied verbatim from the real collection command receipt at
    /// `Q/campaign-002/a/block2/run/iterations/000002/attempt-000000/
    /// collect-command.json`, episode index 7 (the learner source is that
    /// file's top-level `source`; the opponent source is the episode's own
    /// `opponent`). Reads the real evidence tree (Q = `E:/mtg-kernel-
    /// learned-sideboarding-evidence/bo3-post480-preparation-001/
    /// phase1-training-qualification-001`), never writes to it.
    ///
    /// Both lineages' block-2 iteration-2 collection aborted on this pairing
    /// with `V4 actor-visible encoding: Action(CorruptCurrentBinding)` on a
    /// Surface decision (this game: P0/CawGates at step 84, 3 legal
    /// actions). See the sibling `campaign_002_b_block2_iteration_2_slot_0_*`
    /// test below for lineage b's independent failure on the same two decks.
    ///
    /// Root cause (CawGates Journey to Nowhere vs. a Rally token): Journey
    /// to Nowhere exiles a Rally token (e.g. a Rally at the Hornburg Human),
    /// registering a `LinkedExileRecordV4`. `trigger::sba_fixed_point`'s
    /// 111.8/704.5d sweep then immediately ceases the token (a token is
    /// never on the battlefield once exiled), but `event::cease_to_exist`
    /// removed it from `state.exile` without dropping that record. The
    /// record's `exiled_zone_change_count` still matched the ceased token's
    /// unchanged `zone_change_count` (`cease_to_exist` deliberately never
    /// touches zone/zone_change_count), so `rl::
    /// validate_linked_exile_records_public_v4` expected that exact
    /// incarnation to be uniquely in `state.exile`, found it gone, and
    /// failed with "linked-exile exact card incarnation is not uniquely in
    /// exile" -- swallowed by `flat_policy_observation_v4`'s blanket
    /// `map_err` into the misleading `CorruptCurrentBinding`. Fixed by
    /// having `cease_to_exist` also drop every `linked_exile_records` row
    /// naming the ceasing identity on either side. Hermetic unit-test
    /// coverage: `event::tests::
    /// cease_to_exist_drops_stale_linked_exile_records_on_either_side`.
    #[test]
    #[ignore = "root-owned native qualification: reproduces campaign-002 block2 iteration 2 slot 7 against the real evidence tree"]
    fn campaign_002_a_block2_iteration_2_slot_7_cawgates_vs_rally_surface_encoding_completes_naturally(
    ) {
        const Q: &str = "E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-preparation-001/phase1-training-qualification-001";
        let feature_transfer = FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest:
                "c4af415a3b0cf1e9c9960dbe2bc2d134c63e9f08206a9a364e113121fea5538b".into(),
            expected_feature_encoding_digest:
                "271c0e5a0fdce75663c897e89a9d7280ab1a3bbb6679bd10ecb5f524991952de".into(),
        };
        let learner_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/a-descriptor-windows.json").into(),
                sha256: "7b39fa26ef0ca72d7e3d660f32a266ef82692739b4d44f1870630fbd463d28f7".into(),
            },
            feature_transfer: feature_transfer.clone(),
            checkpoint: Some(PinnedFileV1 {
                path: format!(
                    "{Q}/campaign-002/a/block2/run/iterations/000001/attempt-000000/update/checkpoint.json"
                )
                .into(),
                sha256: "7ab89dea50edbe10a546849a1dd71a39c8781264c0d82871008fd1c748a717c3".into(),
            }),
            s_learner: None,
            w_learner: None,
        };
        let opponent_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/b-descriptor-windows.json").into(),
                sha256: "6c2fcb3730e23df685836527f69ef3c2092c0bd121d7aedfc26e54072c60e808".into(),
            },
            feature_transfer,
            checkpoint: Some(PinnedFileV1 {
                path: format!(
                    "{Q}/campaign-002/b/block1/run/iterations/000199/attempt-000000/update/checkpoint.json"
                )
                .into(),
                sha256: "8519bd678cd9f4a09056176ae3821374476fabfa5100d0e078f4993028543d80".into(),
            }),
            s_learner: None,
            w_learner: None,
        };
        let (mut policy, learner_identity) = load_expanded_inference_v1(&learner_source).unwrap();
        let learner = ExpandedSeatBehaviorV1 {
            source: learner_source,
            identity: learner_identity,
        };
        let (opponent_policy, opponent_identity) =
            load_expanded_inference_v1(&opponent_source).unwrap();
        let mut opponent = LoadedOpponentV1 {
            policy: opponent_policy,
            behavior: ExpandedSeatBehaviorV1 {
                source: opponent_source,
                identity: opponent_identity,
            },
        };
        let caw_gates = ExpandedDeckListV1 {
            label: "CawGates/e20cd1d12a56".into(),
            mainboard: vec![
                2, 2, 3, 3, 3, 3, 8, 8, 8, 14, 14, 14, 14, 17, 17, 17, 17, 49, 53, 53, 59, 60, 60,
                60, 60, 61, 61, 61, 61, 68, 68, 68, 83, 83, 86, 86, 88, 88, 88, 88, 98, 98, 98, 98,
                100, 100, 100, 100, 109, 109, 112, 112, 112, 112, 115, 115, 115, 115, 118, 118,
            ],
            sideboard: vec![7, 7, 7, 22, 22, 25, 25, 25, 28, 28, 57, 57, 90, 90, 90],
        };
        let rally = ExpandedDeckListV1 {
            label: "Rally/1e349fa4fa7a".into(),
            mainboard: vec![
                10, 10, 10, 10, 13, 13, 16, 16, 16, 16, 27, 30, 30, 30, 41, 41, 41, 41, 44, 44, 44,
                44, 45, 45, 45, 45, 48, 48, 48, 48, 66, 66, 66, 66, 76, 76, 76, 76, 76, 76, 76, 76,
                76, 76, 76, 76, 76, 76, 92, 92, 92, 92, 93, 93, 93, 93, 127, 127, 127, 127,
            ],
            sideboard: vec![
                12, 12, 12, 27, 27, 95, 95, 95, 97, 97, 97, 97, 101, 101, 101,
            ],
        };
        let episode = ExpandedEpisodeV1 {
            id: "breadth-8f6cf0203feebd1abbd5726e-b1-i2-s7".into(),
            seed: 18_284_309_016_128_593_444,
            starting_player: 0,
            learner_seat: 1,
            opponent: Some(opponent.behavior.source.clone()),
            opponent_kind: None,
            opponent_search: None,
            registered: [caw_gates.clone(), rally.clone()],
            selected: [caw_gates, rally],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 200_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, Some(&mut opponent), &episode)
            .unwrap_or_else(|error| {
                panic!(
                    "campaign-002 a/block2 iteration 2 slot 7 (CawGates vs Rally) should \
                     complete naturally, got: {error}"
                )
            });
        assert_eq!(
            trajectory.terminal.terminal_classification,
            TerminalClassificationV1::Natural
        );
        validate_trajectory(&trajectory).unwrap();
    }

    /// Root-cause reproduction for campaign-002's nine-deck block-2 dry run,
    /// iteration 2 (0-based), lineage b, collector 1, episode slot 0
    /// (`breadth-1e5a1ccd4a462cd1fe3cb4f8-b1-i2-s0`), CawGates (learner, seat
    /// 0, lineage b's own iteration-1 checkpoint) versus Rally (opponent,
    /// seat 1, lineage a's block-1-end checkpoint), starting player 0, seed
    /// 9426649155461169341. Every path, hash, seed and deck list below is
    /// copied verbatim from the real collection command receipt at
    /// `Q/campaign-002/b/block2/run/iterations/000002/attempt-000000/
    /// collect-command.json`, episode index 0 (the learner source is that
    /// file's top-level `source`; the opponent source is the episode's own
    /// `opponent`). Reads the real evidence tree (Q = `E:/mtg-kernel-
    /// learned-sideboarding-evidence/bo3-post480-preparation-001/
    /// phase1-training-qualification-001`), never writes to it.
    ///
    /// Both lineages' block-2 iteration-2 collection aborted on this pairing
    /// with `V4 actor-visible encoding: Action(CorruptCurrentBinding)` on a
    /// Surface decision (this game: P1/Rally at step 214, 8 legal actions).
    /// Same two decks and same defect family as the sibling
    /// `campaign_002_a_block2_iteration_2_slot_7_*` test above, but the
    /// opposite learner/opponent assignment and a different seed, so this
    /// proves the defect is not specific to one lineage's checkpoint.
    ///
    /// Root cause and fix: see that sibling test's doc comment (a Rally
    /// token exiled by CawGates' Journey to Nowhere never had its
    /// `LinkedExileRecordV4` cleaned up when `trigger::sba_fixed_point`
    /// ceased it, `event::cease_to_exist` now does). Hermetic unit-test
    /// coverage: `event::tests::
    /// cease_to_exist_drops_stale_linked_exile_records_on_either_side`.
    #[test]
    #[ignore = "root-owned native qualification: reproduces campaign-002 block2 iteration 2 slot 0 against the real evidence tree"]
    fn campaign_002_b_block2_iteration_2_slot_0_cawgates_vs_rally_surface_encoding_completes_naturally(
    ) {
        const Q: &str = "E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-preparation-001/phase1-training-qualification-001";
        let feature_transfer = FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest:
                "c4af415a3b0cf1e9c9960dbe2bc2d134c63e9f08206a9a364e113121fea5538b".into(),
            expected_feature_encoding_digest:
                "271c0e5a0fdce75663c897e89a9d7280ab1a3bbb6679bd10ecb5f524991952de".into(),
        };
        let learner_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/b-descriptor-windows.json").into(),
                sha256: "6c2fcb3730e23df685836527f69ef3c2092c0bd121d7aedfc26e54072c60e808".into(),
            },
            feature_transfer: feature_transfer.clone(),
            checkpoint: Some(PinnedFileV1 {
                path: format!(
                    "{Q}/campaign-002/b/block2/run/iterations/000001/attempt-000000/update/checkpoint.json"
                )
                .into(),
                sha256: "1ba4135e286529be44cabe35357423fb794965854e9ec5f8b6f0eca8ff425d0e".into(),
            }),
            s_learner: None,
            w_learner: None,
        };
        let opponent_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/a-descriptor-windows.json").into(),
                sha256: "7b39fa26ef0ca72d7e3d660f32a266ef82692739b4d44f1870630fbd463d28f7".into(),
            },
            feature_transfer,
            checkpoint: Some(PinnedFileV1 {
                path: format!(
                    "{Q}/campaign-002/a/block1/run/iterations/000199/attempt-000000/update/checkpoint.json"
                )
                .into(),
                sha256: "97ac8aa60017c46d3e9c45688ca19e7fdf67a923a67d3c9d3a661563546c9299".into(),
            }),
            s_learner: None,
            w_learner: None,
        };
        let (mut policy, learner_identity) = load_expanded_inference_v1(&learner_source).unwrap();
        let learner = ExpandedSeatBehaviorV1 {
            source: learner_source,
            identity: learner_identity,
        };
        let (opponent_policy, opponent_identity) =
            load_expanded_inference_v1(&opponent_source).unwrap();
        let mut opponent = LoadedOpponentV1 {
            policy: opponent_policy,
            behavior: ExpandedSeatBehaviorV1 {
                source: opponent_source,
                identity: opponent_identity,
            },
        };
        let caw_gates = ExpandedDeckListV1 {
            label: "CawGates/e20cd1d12a56".into(),
            mainboard: vec![
                2, 2, 3, 3, 3, 3, 8, 8, 8, 14, 14, 14, 14, 17, 17, 17, 17, 49, 53, 53, 59, 60, 60,
                60, 60, 61, 61, 61, 61, 68, 68, 68, 83, 83, 86, 86, 88, 88, 88, 88, 98, 98, 98, 98,
                100, 100, 100, 100, 109, 109, 112, 112, 112, 112, 115, 115, 115, 115, 118, 118,
            ],
            sideboard: vec![7, 7, 7, 22, 22, 25, 25, 25, 28, 28, 57, 57, 90, 90, 90],
        };
        let rally = ExpandedDeckListV1 {
            label: "Rally/1e349fa4fa7a".into(),
            mainboard: vec![
                10, 10, 10, 10, 13, 13, 16, 16, 16, 16, 27, 30, 30, 30, 41, 41, 41, 41, 44, 44, 44,
                44, 45, 45, 45, 45, 48, 48, 48, 48, 66, 66, 66, 66, 76, 76, 76, 76, 76, 76, 76, 76,
                76, 76, 76, 76, 76, 76, 92, 92, 92, 92, 93, 93, 93, 93, 127, 127, 127, 127,
            ],
            sideboard: vec![
                12, 12, 12, 27, 27, 95, 95, 95, 97, 97, 97, 97, 101, 101, 101,
            ],
        };
        let episode = ExpandedEpisodeV1 {
            id: "breadth-1e5a1ccd4a462cd1fe3cb4f8-b1-i2-s0".into(),
            seed: 9_426_649_155_461_169_341,
            starting_player: 0,
            learner_seat: 0,
            opponent: Some(opponent.behavior.source.clone()),
            opponent_kind: None,
            opponent_search: None,
            registered: [caw_gates.clone(), rally.clone()],
            selected: [caw_gates, rally],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 200_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, Some(&mut opponent), &episode)
            .unwrap_or_else(|error| {
                panic!(
                    "campaign-002 b/block2 iteration 2 slot 0 (CawGates vs Rally) should \
                     complete naturally, got: {error}"
                )
            });
        assert_eq!(
            trajectory.terminal.terminal_classification,
            TerminalClassificationV1::Natural
        );
        validate_trajectory(&trajectory).unwrap();
    }

    /// Root-cause reproduction for campaign-002's nine-deck block-3 dry run
    /// (`block3-nine-attempt-1`), iteration 5 (0-based), lineage b, episode
    /// slot 8 (`breadth-f095edfd13e105770858346e-b2-i5-s8`), Elves (learner,
    /// seat 0, lineage b's own block3-nine-attempt-1 iteration-4 checkpoint)
    /// versus Spy (opponent, seat 1, lineage b's block2-repair-3e-4
    /// iteration-199 checkpoint), starting player 0, seed
    /// 8631497784021223748. Every path, hash, seed and deck list below is
    /// copied verbatim from the real collection command receipt at
    /// `D:/phase1-live/campaign-002/b/block3-nine-attempt-1/run/iterations/
    /// 000005/attempt-000000/collect-command.json`, episode index 8 (the
    /// learner source is that file's top-level `source`; the opponent
    /// source is the episode's own `opponent`). Reads the real evidence
    /// tree and the real `D:/phase1-live` run tree, never writes to either.
    ///
    /// Collection aborted on this pairing with `V4 actor-visible encoding:
    /// InvalidReference` on a Surface decision (this game: P1/Spy at step
    /// 245, 2 legal actions).
    ///
    /// Root cause: Mesmeric Fiend (card 158, `linked_exile`/
    /// `return_to_hand`) exiled a card from Spy's own ETB, recording an
    /// outstanding `state.engine.linked_exile_records` entry and an
    /// `object.v4.exiled_by` marker naming Mesmeric Fiend by its frozen
    /// departure identity (`AbilitySourceContractV4`, Battlefield/3).
    /// `object_relations_public_v4` (`rl.rs`) keeps surfacing
    /// `ObjectRelationPublicV4::ExiledBy`'s `exiled_by` with that exact
    /// frozen identity for as long as the record is outstanding, but
    /// `register_extensions_v4` (`flat_policy_v2.rs`) only ever registered
    /// a source's frozen identity while it was independently visible to
    /// *this* observation as a nonspell stack item or a hidden pending
    /// trigger; once Mesmeric Fiend's own leaves-the-battlefield trigger
    /// was no longer any of those three things this observation could see,
    /// nothing registered it, and `build_relations`'s `ExiledBy` arm
    /// (`resolve_reference`) failed with a bare `InvalidReference`. Fixed
    /// by having `register_extensions_v4` also register every outstanding
    /// `linked_exile_records` entry's frozen source, unconditionally (a
    /// pure safety net: `add_validated_historical_source_v3` already dedups
    /// against any row the existing historical-source loop or an ordinary
    /// live registration already added). Hermetic unit-test coverage:
    /// `flat_policy_v4::tests::
    /// v4_exiled_by_resolves_when_its_source_has_no_independent_historical_registration`.
    #[test]
    #[ignore = "root-owned native qualification: reproduces campaign-002 block3-nine-attempt-1 iteration 5 slot 8 against the real evidence tree"]
    fn campaign_002_b_block3_iteration_5_slot_8_elves_vs_spy_surface_encoding_completes_naturally()
    {
        const Q: &str = "E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-preparation-001/phase1-training-qualification-001";
        const D: &str = "D:/phase1-live/campaign-002/b";
        let feature_transfer = FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest:
                "c4af415a3b0cf1e9c9960dbe2bc2d134c63e9f08206a9a364e113121fea5538b".into(),
            expected_feature_encoding_digest:
                "271c0e5a0fdce75663c897e89a9d7280ab1a3bbb6679bd10ecb5f524991952de".into(),
        };
        let learner_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/b-descriptor-windows.json").into(),
                sha256: "6c2fcb3730e23df685836527f69ef3c2092c0bd121d7aedfc26e54072c60e808".into(),
            },
            feature_transfer: feature_transfer.clone(),
            checkpoint: Some(PinnedFileV1 {
                path: format!(
                    "{D}/block3-nine-attempt-1/run/iterations/000004/attempt-000000/update/checkpoint.json"
                )
                .into(),
                sha256: "382b5d3c259baa81ddfede7b76296ccbcf5b4746e8e4d6c107119689c065b1e3".into(),
            }),
            s_learner: None,
            w_learner: None,
        };
        let opponent_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/b-descriptor-windows.json").into(),
                sha256: "6c2fcb3730e23df685836527f69ef3c2092c0bd121d7aedfc26e54072c60e808".into(),
            },
            feature_transfer,
            checkpoint: Some(PinnedFileV1 {
                path: format!(
                    "{D}/block2-repair-3e-4/run/iterations/000199/attempt-000000/update/checkpoint.json"
                )
                .into(),
                sha256: "a5c66d7c17f6cfd7a8491ca6cdf747dc821474d70046ce8b344299177a8ec941".into(),
            }),
            s_learner: None,
            w_learner: None,
        };
        let (mut policy, learner_identity) = load_expanded_inference_v1(&learner_source).unwrap();
        let learner = ExpandedSeatBehaviorV1 {
            source: learner_source,
            identity: learner_identity,
        };
        let (opponent_policy, opponent_identity) =
            load_expanded_inference_v1(&opponent_source).unwrap();
        let mut opponent = LoadedOpponentV1 {
            policy: opponent_policy,
            behavior: ExpandedSeatBehaviorV1 {
                source: opponent_source,
                identity: opponent_identity,
            },
        };
        let elves = ExpandedDeckListV1 {
            label: "Elves/0643b1494373".into(),
            mainboard: vec![
                1, 1, 1, 1, 26, 26, 26, 26, 40, 40, 40, 42, 42, 42, 42, 64, 64, 64, 64, 67, 67, 71,
                71, 71, 71, 81, 81, 81, 81, 87, 87, 87, 87, 91, 91, 91, 91, 108, 108, 108, 108,
                108, 108, 108, 108, 108, 108, 108, 108, 108, 119, 119, 119, 119, 129, 129, 130,
                130, 130, 130,
            ],
            sideboard: vec![
                43, 74, 74, 74, 74, 89, 89, 89, 111, 111, 111, 126, 126, 126, 126,
            ],
        };
        let spy = ExpandedDeckListV1 {
            label: "Spy/4d47f8a74557".into(),
            mainboard: vec![
                39, 39, 39, 42, 42, 42, 42, 64, 64, 64, 64, 71, 71, 71, 91, 91, 114, 130, 130, 130,
                130, 136, 136, 137, 137, 138, 138, 138, 138, 139, 139, 139, 139, 140, 140, 141,
                141, 141, 142, 142, 142, 142, 143, 145, 145, 145, 150, 150, 150, 150, 151, 151,
                152, 152, 152, 152, 153, 153, 158, 158,
            ],
            sideboard: vec![
                71, 114, 126, 126, 146, 146, 146, 146, 155, 155, 156, 157, 157, 158, 158,
            ],
        };
        let episode = ExpandedEpisodeV1 {
            id: "breadth-f095edfd13e105770858346e-b2-i5-s8".into(),
            seed: 8_631_497_784_021_223_748,
            starting_player: 0,
            learner_seat: 0,
            opponent: Some(opponent.behavior.source.clone()),
            opponent_kind: None,
            opponent_search: None,
            registered: [elves.clone(), spy.clone()],
            selected: [elves, spy],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 200_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, Some(&mut opponent), &episode)
            .unwrap_or_else(|error| {
                panic!(
                    "campaign-002 b/block3-nine-attempt-1 iteration 5 slot 8 (Elves vs Spy) \
                     should complete naturally, got: {error}"
                )
            });
        assert_eq!(
            trajectory.terminal.terminal_classification,
            TerminalClassificationV1::Natural
        );
        validate_trajectory(&trajectory).unwrap();
    }

    /// Root-cause reproduction for campaign-002's lineage-c block-1 run,
    /// iteration 66 (0-based), collector 0, episode slot 8
    /// (`breadth-cad7af74b4d0299df3789c2d-b0-i66-s8`), Burn (opponent, seat
    /// 0, the run config's `initial_source` checkpoint, itself lineage b's
    /// block-10-end checkpoint) versus CawGates (learner, seat 1, lineage
    /// c's own iteration-65 checkpoint), starting player 0, seed
    /// 9088280813418980347. Every path, hash, seed and deck list below is
    /// copied verbatim from the real collection command receipt at
    /// `D:/phase1-live/campaign-002/c/block1/run/iterations/000066/
    /// attempt-000000/collect-command.json`, episode index 8 (the learner
    /// source is that file's top-level `source`; the opponent source is
    /// the episode's own `opponent`, resolved here to the run config's
    /// `initial_source` kind). Reads the real evidence tree and the real
    /// `D:/phase1-live` run tree, never writes to either.
    ///
    /// Collection halted on this pairing with the tolerant collector's
    /// fail-closed guard: `fail_closed:nonterminal decision produced zero
    /// legal actions` at policy step 74 (`D:/phase1-live/campaign-002/c/
    /// block1/run/iterations/000066/attempt-000000/collect/
    /// non-natural.json`).
    ///
    /// Root cause: CawGates' own Guardian of the Guildpact (protection
    /// from monocolored) was the only creature on either battlefield when
    /// CawGates cast Journey to Nowhere (itself monocolored white); its
    /// mandatory "exile target creature" ETB trigger therefore had zero
    /// legal targets (`legal_targets_for_controller_from_source` correctly
    /// excludes a protected creature). `drain_pending_triggers_or_decide`
    /// (`engine.rs`) still exposed that untargetable trigger as a real
    /// `Decision::ChooseTargets` (empty `legal_targets`, `can_finish:
    /// false`) instead of dropping it, unlike `drain_pending_cast_or_decide`,
    /// which already reverts an impossible spell cast rather than exposing
    /// an empty targeting decision. Fixed by adding the same
    /// `target_prefix_can_complete_for_controller_and_source` completability
    /// check to the trigger-targeting path and dropping the pending trigger
    /// (603.3c: a triggered ability with no legal targets does nothing)
    /// instead of returning the impossible decision. Hermetic unit-test
    /// coverage: `engine::tests::
    /// journey_to_nowhere_etb_trigger_is_dropped_when_its_only_possible_target_has_protection_from_monocolored`.
    #[test]
    #[ignore = "root-owned native qualification: reproduces campaign-002 c/block1 iteration 66 slot 8 against the real evidence tree"]
    fn campaign_002_c_block1_iteration_66_slot_8_burn_vs_cawgates_zero_legal_actions_completes_naturally(
    ) {
        const Q: &str = "E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-preparation-001/phase1-training-qualification-001";
        const D: &str = "D:/phase1-live/campaign-002";
        let feature_transfer = FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest:
                "c4af415a3b0cf1e9c9960dbe2bc2d134c63e9f08206a9a364e113121fea5538b".into(),
            expected_feature_encoding_digest:
                "271c0e5a0fdce75663c897e89a9d7280ab1a3bbb6679bd10ecb5f524991952de".into(),
        };
        // Seat 1 (CawGates), the learner: lineage c's own current policy,
        // the checkpoint iteration 66 collection actually loaded (iteration
        // 65's update), imported through the run config's `initial_source`
        // descriptor.
        let learner_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/b-descriptor-windows.json").into(),
                sha256: "6c2fcb3730e23df685836527f69ef3c2092c0bd121d7aedfc26e54072c60e808".into(),
            },
            feature_transfer: feature_transfer.clone(),
            checkpoint: Some(PinnedFileV1 {
                path: format!(
                    "{D}/c/block1/run/iterations/000065/attempt-000000/update/checkpoint.json"
                )
                .into(),
                sha256: "1917db9d1a132b9180ff638e991a7f2570f74577933cb10ce199125426da42c1".into(),
            }),
            s_learner: None,
            w_learner: None,
        };
        // Seat 0 (Burn), the opponent: this episode's `opponent.kind` is
        // "initial", i.e. the run config's own `initial_source` checkpoint
        // (lineage b's block-10-end checkpoint), not the lineage's current
        // policy and not the `fresh-a-block10-end` fixed opponent.
        let opponent_source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: format!("{Q}/campaign-001/block1/catalog/b-descriptor-windows.json").into(),
                sha256: "6c2fcb3730e23df685836527f69ef3c2092c0bd121d7aedfc26e54072c60e808".into(),
            },
            feature_transfer,
            checkpoint: Some(PinnedFileV1 {
                path: format!(
                    "{D}/b/block10/run/iterations/000199/attempt-000000/update/checkpoint.json"
                )
                .into(),
                sha256: "7af505e551efa5f524bc969a96f6fd00e0ab19d0e24570268a1fff1ae1906cc1".into(),
            }),
            s_learner: None,
            w_learner: None,
        };
        let (mut policy, learner_identity) = load_expanded_inference_v1(&learner_source).unwrap();
        let learner = ExpandedSeatBehaviorV1 {
            source: learner_source,
            identity: learner_identity,
        };
        let (opponent_policy, opponent_identity) =
            load_expanded_inference_v1(&opponent_source).unwrap();
        let mut opponent = LoadedOpponentV1 {
            policy: opponent_policy,
            behavior: ExpandedSeatBehaviorV1 {
                source: opponent_source,
                identity: opponent_identity,
            },
        };
        let burn = ExpandedDeckListV1 {
            label: "Burn/767fd2c27db3".into(),
            mainboard: vec![
                34, 34, 36, 36, 36, 36, 37, 37, 37, 37, 47, 47, 47, 47, 51, 51, 51, 51, 54, 54, 54,
                54, 63, 63, 63, 63, 66, 66, 66, 66, 70, 70, 70, 70, 76, 76, 76, 76, 76, 76, 76, 76,
                76, 76, 76, 76, 76, 76, 76, 76, 76, 76, 107, 107, 107, 107, 127, 127, 127, 127,
            ],
            sideboard: vec![
                90, 90, 90, 90, 95, 95, 95, 97, 97, 97, 97, 101, 101, 101, 101,
            ],
        };
        let caw_gates = ExpandedDeckListV1 {
            label: "CawGates/e20cd1d12a56".into(),
            mainboard: vec![
                2, 2, 3, 3, 3, 3, 8, 8, 8, 14, 14, 14, 14, 17, 17, 17, 17, 49, 53, 53, 59, 60, 60,
                60, 60, 61, 61, 61, 61, 68, 68, 68, 83, 83, 86, 86, 88, 88, 88, 88, 98, 98, 98, 98,
                100, 100, 100, 100, 109, 109, 112, 112, 112, 112, 115, 115, 115, 115, 118, 118,
            ],
            sideboard: vec![7, 7, 7, 22, 22, 25, 25, 25, 28, 28, 57, 57, 90, 90, 90],
        };
        let episode = ExpandedEpisodeV1 {
            id: "breadth-cad7af74b4d0299df3789c2d-b0-i66-s8".into(),
            seed: 9_088_280_813_418_980_347,
            starting_player: 0,
            learner_seat: 1,
            opponent: Some(opponent.behavior.source.clone()),
            opponent_kind: None,
            opponent_search: None,
            registered: [burn.clone(), caw_gates.clone()],
            selected: [burn, caw_gates],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 200_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, Some(&mut opponent), &episode)
            .unwrap_or_else(|error| {
                panic!(
                    "campaign-002 c/block1 iteration 66 slot 8 (Burn vs CawGates) should \
                     complete naturally, got: {error}"
                )
            });
        assert_eq!(
            trajectory.terminal.terminal_classification,
            TerminalClassificationV1::Natural
        );
        validate_trajectory(&trajectory).unwrap();
    }

    // ---- max_non_natural_episode_fraction: tolerant collection with a
    // ---- ledger (Part 2). `derived_retry_seed_v1` is exercised directly
    // ---- (no game); the retry/ledger bookkeeping tests use
    // ---- `set_force_non_natural_seeds_for_test_v1` to deterministically
    // ---- and quickly flag a real, naturally-completing self-play game's
    // ---- *own* seed as non-Natural, independent of any specific card
    // ---- interaction (Part 1's ninjutsu-chain test above already covers a
    // ---- real engine-defect non-Natural terminal end to end).

    fn fast_self_play_episode_v1(id: &str, seed: u64, slot_hint: u8) -> ExpandedEpisodeV1 {
        ExpandedEpisodeV1 {
            id: id.into(),
            seed,
            starting_player: slot_hint % 2,
            learner_seat: 0,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: [list("Affinity"), list("Terror")],
            selected: [list("Affinity"), list("Terror")],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        }
    }

    #[test]
    fn derived_retry_seed_v1_is_deterministic_and_domain_separated() {
        let a = derived_retry_seed_v1("episode-a", 42, 1);
        assert_eq!(
            a,
            derived_retry_seed_v1("episode-a", 42, 1),
            "same inputs must always derive the same seed"
        );
        assert_ne!(
            a,
            derived_retry_seed_v1("episode-b", 42, 1),
            "different episode ids must not derive colliding seeds"
        );
        assert_ne!(
            a,
            derived_retry_seed_v1("episode-a", 43, 1),
            "different original seeds must not derive colliding seeds"
        );
        assert_ne!(
            a,
            derived_retry_seed_v1("episode-a", 42, 2),
            "different retry indices must not derive colliding seeds"
        );
    }

    /// EX1 section 7 item 7: the hook never changes the trajectory (same
    /// frozen parameters and seeds, hook on against off), and its rows carry
    /// targets that recompute from the trajectory's own logits.
    #[test]
    fn ex1_hook_leaves_the_trajectory_unchanged_and_records_its_rows() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let learner = test_behavior(&policy, false);
        let episode = fast_self_play_episode_v1("ex1-hook", 2_026_102_901, 0);
        let plain = collect_episode(&mut policy, &learner, None, &episode).unwrap();
        let mut searched = 0;
        for update in 0..6 {
            let options = ex1_collect_v1::Ex1CollectOptionsV1 {
                run: "ex1-hook-test".into(),
                update,
                budget: 1_500,
                w5: None,
            };
            assert!(options.validate_v1().is_err(), "only B = 64k is admitted");
            let mut hook = ex1_collect_v1::Ex1EpisodeHookV1::with_test_budget_v1(
                &options, &policy, &episode, 0,
            )
            .unwrap();
            let hooked =
                collect_episode_hooked_v1(&mut policy, &learner, None, &episode, Some(&mut hook))
                    .unwrap();
            assert_eq!(
                serde_json::to_vec(&plain).unwrap(),
                serde_json::to_vec(&hooked).unwrap(),
                "update {update}"
            );
            let record = hook.finish_v1(&episode, true);
            let strata = record["strata"].as_object().unwrap();
            let decisions: u64 = strata
                .values()
                .map(|c| c["decisions"].as_u64().unwrap())
                .sum();
            let learner_multi = hooked
                .decisions
                .iter()
                .filter(|d| d.actor == 0 && d.logits.len() >= 2)
                .count() as u64;
            assert_eq!(decisions, learner_multi);
            let searches = record["searches"].as_array().unwrap();
            let triggers: u64 = strata
                .values()
                .map(|c| c["triggers"].as_u64().unwrap())
                .sum();
            assert_eq!(triggers, searches.len() as u64);
            searched += searches.len();
            // A burst row lies in its trigger's game turn (round and active
            // player), never in the other player's turn of the same round.
            for row in record["rows"].as_array().unwrap() {
                if row["kind"] == "burst" {
                    let trigger = searches
                        .iter()
                        .rfind(|s| s["step"].as_u64() < row["step"].as_u64())
                        .unwrap();
                    assert_eq!(
                        (&trigger["turn"], &trigger["active_player"]),
                        (&row["turn"], &row["active_player"])
                    );
                }
            }
            for row in record["rows"].as_array().unwrap() {
                let d = hooked
                    .decisions
                    .iter()
                    .find(|d| json!(d.step) == row["step"])
                    .unwrap();
                assert_eq!(row["selected"], json!(d.selected));
                let n: Vec<u64> = serde_json::from_value(row["n"].clone()).unwrap();
                let wins: Vec<u64> = serde_json::from_value(row["wins"].clone()).unwrap();
                let draws: Vec<u64> = serde_json::from_value(row["draws"].clone()).unwrap();
                let counts: Vec<crate::ex1_v1::Ex1EdgeCountsV1> = (0..n.len())
                    .map(|a| crate::ex1_v1::Ex1EdgeCountsV1 {
                        n: n[a],
                        wins: wins[a],
                        draws: draws[a],
                    })
                    .collect();
                let target = crate::ex1_v1::ex1_target_v1(&d.logits, &counts)
                    .unwrap()
                    .unwrap();
                let q: Vec<u64> = target
                    .target
                    .probabilities
                    .iter()
                    .map(|x| x.to_bits())
                    .collect();
                assert_eq!(row["q_bits"], json!(q));
            }
            if searched > 0 {
                break;
            }
        }
        assert!(searched > 0, "no update of the test triggered a search");
    }

    /// W5 (`w5-xact-v1`): one search per seat-episode at the drawn eligible
    /// index; at a root with a target the played action is q's draw, which
    /// the trajectory records, and the trajectory equals the unhooked one up
    /// to that decision; burst rows keep the learner's own action.
    #[test]
    fn w5_hook_searches_once_and_plays_the_move_drawn_from_q() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let learner = test_behavior(&policy, false);
        let episode = fast_self_play_episode_v1("w5-hook", 2_026_110_201, 0);
        let plain = collect_episode(&mut policy, &learner, None, &episode).unwrap();
        let w5_memo = |key_memo_mib: u64| {
            Some(ex1_collect_v1::W5CollectOptionsV1 {
                recipe: crate::w5_xact_v1::W5_XACT_VERSION_V1.into(),
                key_memo_mib,
                capture_0b: None,
            })
        };
        let w5 = w5_memo(512);
        let mut acted_rows = 0;
        for slot in 0..48_usize {
            let options = ex1_collect_v1::Ex1CollectOptionsV1 {
                run: "w5-hook-test".into(),
                update: 3,
                budget: 1_500,
                w5: w5.clone(),
            };
            assert!(options.validate_v1().is_ok(), "W5 admits its own budget");
            let mut hook =
                ex1_collect_v1::Ex1EpisodeHookV1::new(&options, &policy, &episode, slot).unwrap();
            let hooked =
                collect_episode_hooked_v1(&mut policy, &learner, None, &episode, Some(&mut hook))
                    .unwrap();
            let record = hook.finish_v1(&episode, true);
            // The exact key memo off gives the same trajectory, searches and
            // targets (wall time and the recorded memo setting aside).
            let off = ex1_collect_v1::Ex1CollectOptionsV1 {
                w5: w5_memo(0),
                ..options.clone()
            };
            let mut off_hook =
                ex1_collect_v1::Ex1EpisodeHookV1::new(&off, &policy, &episode, slot).unwrap();
            let off_trajectory = collect_episode_hooked_v1(
                &mut policy,
                &learner,
                None,
                &episode,
                Some(&mut off_hook),
            )
            .unwrap();
            assert_eq!(
                serde_json::to_vec(&hooked).unwrap(),
                serde_json::to_vec(&off_trajectory).unwrap(),
                "slot {slot}: the key memo changed the trajectory"
            );
            let off_record = off_hook.finish_v1(&episode, true);
            let strip = |record: &Value| {
                let mut record = record.clone();
                record["options"] = Value::Null;
                for search in record["searches"].as_array_mut().unwrap() {
                    search["wall"] = Value::Null;
                    search["key_memo_bytes"] = Value::Null;
                }
                record
            };
            assert_eq!(strip(&record), strip(&off_record), "slot {slot}");
            if let Some(search) = record["searches"].as_array().unwrap().first() {
                assert_eq!(search["key_memo_bytes"], 512 << 20);
                assert!(off_record["searches"][0]["key_memo_bytes"].is_null());
            }
            let placement = &record["w5"];
            let searches = record["searches"].as_array().unwrap();
            assert!(searches.len() <= 1, "at most one search per episode");
            assert_eq!(
                searches.len() as u64,
                placement["attempted"].as_u64().unwrap()
            );
            assert_eq!(placement["reached"], json!(!searches.is_empty()));
            let hash = crate::w5_xact_v1::w5_placement_hash_v1(
                "w5-hook-test",
                3,
                episode.seed,
                slot as u64,
            );
            assert_eq!(
                placement["placement_index"],
                json!(crate::w5_xact_v1::w5_placement_index_v1(hash))
            );
            let Some(search) = searches.first() else {
                assert_eq!(
                    serde_json::to_vec(&plain).unwrap(),
                    serde_json::to_vec(&hooked).unwrap()
                );
                continue;
            };
            assert_eq!(search["eligible_index"], placement["placement_index"]);
            let root_step = search["step"].as_u64().unwrap();
            let prefix = plain
                .decisions
                .iter()
                .take_while(|d| d.step < root_step)
                .count();
            assert_eq!(
                serde_json::to_vec(&plain.decisions[..prefix]).unwrap(),
                serde_json::to_vec(&hooked.decisions[..prefix]).unwrap(),
                "slot {slot}: the hook changed the trajectory before its root"
            );
            for row in record["rows"].as_array().unwrap() {
                let d = hooked
                    .decisions
                    .iter()
                    .find(|d| json!(d.step) == row["step"])
                    .unwrap();
                assert_eq!(row["selected"], json!(d.selected));
                if row["kind"] == "root" {
                    assert_eq!(row["acted"], true);
                    let q_bits: Vec<u64> = serde_json::from_value(row["q_bits"].clone()).unwrap();
                    let q: Vec<f64> = q_bits.into_iter().map(f64::from_bits).collect();
                    let played = crate::w5_xact_v1::w5_played_action_v1(
                        &q,
                        "w5-hook-test",
                        3,
                        episode.seed,
                        slot as u64,
                    )
                    .unwrap();
                    assert_eq!(d.selected as usize, played);
                    let entry = hooked
                        .search_played
                        .as_ref()
                        .unwrap()
                        .iter()
                        .find(|r| json!(r.step) == row["step"])
                        .unwrap();
                    assert_eq!(json!(entry.policy_selected), row["policy_selected"]);
                    acted_rows += 1;
                } else {
                    assert_eq!(row["acted"], false);
                    assert_eq!(row["policy_selected"], row["selected"]);
                }
            }
            if acted_rows > 0 {
                break;
            }
        }
        assert!(acted_rows > 0, "no slot reached a root with a target");
    }

    /// W5 Stage 0b capture mode: at the placed decision the hook records
    /// every candidate search and the Q_ref continuations, and the learner
    /// plays its own draw throughout (the trajectory equals the unhooked one).
    #[test]
    fn w5_capture_0b_records_candidates_and_qref_without_touching_the_episode() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let learner = test_behavior(&policy, false);
        let episode = fast_self_play_episode_v1("w5-capture", 2_026_110_202, 0);
        let plain = collect_episode(&mut policy, &learner, None, &episode).unwrap();
        let mut reached = 0;
        for slot in 0..48_usize {
            let options = ex1_collect_v1::Ex1CollectOptionsV1 {
                run: "w5/0b".into(),
                update: 0,
                budget: 600,
                w5: Some(ex1_collect_v1::W5CollectOptionsV1 {
                    recipe: crate::w5_xact_v1::W5_XACT_VERSION_V1.into(),
                    key_memo_mib: 64,
                    capture_0b: Some(ex1_collect_v1::W5CaptureOptionsV1 {
                        budgets: vec![300, 600],
                        search_seeds: vec![0, 1],
                        rollouts: 4,
                        value_leaf: None,
                    }),
                }),
            };
            options.validate_v1().unwrap();
            let mut hook =
                ex1_collect_v1::Ex1EpisodeHookV1::new(&options, &policy, &episode, slot).unwrap();
            let hooked =
                collect_episode_hooked_v1(&mut policy, &learner, None, &episode, Some(&mut hook))
                    .unwrap();
            assert_eq!(
                serde_json::to_vec(&plain).unwrap(),
                serde_json::to_vec(&hooked).unwrap(),
                "slot {slot}: capture changed the episode"
            );
            let record = hook.finish_v1(&episode, true);
            let capture = &record["capture_0b"];
            assert_eq!(capture["reached"], record["w5"]["reached"]);
            assert!(record["rows"].as_array().unwrap().is_empty());
            if capture["reached"] != true {
                continue;
            }
            reached += 1;
            let candidates = capture["candidates"].as_array().unwrap();
            assert_eq!(candidates.len(), 4);
            let roots: std::collections::BTreeSet<&str> = candidates
                .iter()
                .map(|c| c["seed_root"].as_str().unwrap())
                .collect();
            assert_eq!(roots.len(), 4);
            assert!(!roots.contains(capture["qref"]["seed_root"].as_str().unwrap()));
            let d = hooked
                .decisions
                .iter()
                .find(|d| json!(d.step) == capture["step"])
                .unwrap();
            assert_eq!(capture["policy"]["logit_bits"], json!(d.logits));
            let actions: Vec<usize> =
                serde_json::from_value(capture["qref"]["actions"].clone()).unwrap();
            let z: Vec<f64> = d
                .logits
                .iter()
                .map(|&b| f64::from(f32::from_bits(b)))
                .collect();
            let p = crate::line_b_teacher_target_v1::line_b_softmax_v1(&z)
                .unwrap()
                .probabilities;
            let argmax = (0..p.len()).fold(0, |b, a| if p[a] > p[b] { a } else { b });
            assert!(actions.contains(&argmax));
            for c in candidates.iter().filter(|c| c["status"] == "ok") {
                let n: Vec<u64> = serde_json::from_value(c["n"].clone()).unwrap();
                for (a, &count) in n.iter().enumerate() {
                    if count >= 8 {
                        assert!(actions.contains(&a));
                    }
                }
            }
            let n: Vec<u64> = serde_json::from_value(capture["qref"]["n"].clone()).unwrap();
            let wins: Vec<u64> = serde_json::from_value(capture["qref"]["wins"].clone()).unwrap();
            let draws: Vec<u64> = serde_json::from_value(capture["qref"]["draws"].clone()).unwrap();
            assert!(n.iter().all(|&x| x == 4));
            assert!((0..n.len()).all(|i| wins[i] + draws[i] <= n[i]));
            if reached >= 1 {
                break;
            }
        }
        assert!(reached > 0, "no slot reached its placed decision");
    }

    /// W5 Stage 2a capture: adding the value-leaf searches leaves the episode,
    /// the Stage 0b candidates and every shared Q_ref value unchanged (parity),
    /// records every horizon x count x seed search with its primary hash, and
    /// extends Q_ref to the value-leaf supported actions.
    #[test]
    fn w5_capture_2a_value_leaf_keeps_the_0b_record_and_extends_qref() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let learner = test_behavior(&policy, false);
        let episode = fast_self_play_episode_v1("w5-capture", 2_026_110_202, 0);
        let plain = collect_episode(&mut policy, &learner, None, &episode).unwrap();
        let options = |value_leaf: Option<ex1_collect_v1::W5ValueLeafCaptureV1>| {
            ex1_collect_v1::Ex1CollectOptionsV1 {
                run: "w5/0b".into(),
                update: 0,
                budget: 600,
                w5: Some(ex1_collect_v1::W5CollectOptionsV1 {
                    recipe: crate::w5_xact_v1::W5_XACT_VERSION_V1.into(),
                    key_memo_mib: 64,
                    capture_0b: Some(ex1_collect_v1::W5CaptureOptionsV1 {
                        budgets: vec![300],
                        search_seeds: vec![0],
                        rollouts: 2,
                        value_leaf,
                    }),
                }),
            }
        };
        let vl = ex1_collect_v1::W5ValueLeafCaptureV1 {
            horizons: vec!["h0".into(), "t0".into()],
            sims: vec![12],
            search_seeds: vec![0, 1],
        };
        let mut bad = vl.clone();
        bad.horizons = vec!["t1".into()];
        assert!(options(Some(bad)).validate_v1().is_err());
        let mut done = false;
        for slot in 0..48_usize {
            let mut records = Vec::new();
            for value_leaf in [None, Some(vl.clone())] {
                let options = options(value_leaf);
                options.validate_v1().unwrap();
                let mut hook =
                    ex1_collect_v1::Ex1EpisodeHookV1::new(&options, &policy, &episode, slot)
                        .unwrap();
                let hooked = collect_episode_hooked_v1(
                    &mut policy,
                    &learner,
                    None,
                    &episode,
                    Some(&mut hook),
                )
                .unwrap();
                assert_eq!(
                    serde_json::to_vec(&plain).unwrap(),
                    serde_json::to_vec(&hooked).unwrap(),
                    "slot {slot}: capture changed the episode"
                );
                records.push(hook.finish_v1(&episode, true)["capture_0b"].clone());
            }
            let (a, b) = (&records[0], &records[1]);
            assert_eq!(a["reached"], b["reached"]);
            if a["reached"] != true {
                continue;
            }
            assert!(a.get("value_leaf").is_none());
            assert_eq!((&a["step"], &a["policy"]), (&b["step"], &b["policy"]));
            let strip = |c: &Value| {
                let mut c = c.clone();
                for x in c.as_array_mut().unwrap() {
                    x.as_object_mut().unwrap().remove("cpu_s");
                    x["search"].as_object_mut().unwrap().remove("wall");
                }
                c
            };
            assert_eq!(strip(&a["candidates"]), strip(&b["candidates"]));
            let qref = |r: &Value| -> std::collections::BTreeMap<u64, (u64, u64)> {
                let q = &r["qref"];
                let actions: Vec<u64> = serde_json::from_value(q["actions"].clone()).unwrap();
                let wins: Vec<u64> = serde_json::from_value(q["wins"].clone()).unwrap();
                let draws: Vec<u64> = serde_json::from_value(q["draws"].clone()).unwrap();
                (0..actions.len())
                    .map(|i| (actions[i], (wins[i], draws[i])))
                    .collect()
            };
            assert_eq!(a["qref"], b["qref"], "the 0b Q_ref moved");
            let mut qb = qref(b);
            let extra = json!({"qref": b["qref_extra"].clone()});
            for (action, value) in qref(&extra) {
                assert!(
                    qb.insert(action, value).is_none(),
                    "extra repeats a 0b action"
                );
            }
            assert_ne!(b["qref_extra"]["seed_root"], b["qref"]["seed_root"]);
            let rows = b["value_leaf"].as_array().unwrap();
            assert_eq!(rows.len(), 4);
            let width = b["policy"]["logit_bits"].as_array().unwrap().len();
            let roots: std::collections::BTreeSet<&str> = rows
                .iter()
                .map(|r| r["seed_root"].as_str().unwrap())
                .collect();
            assert_eq!(roots.len(), 4);
            for r in rows {
                assert_eq!(r["primary_sha256"].as_str().unwrap().len(), 64);
                if r["status"] != "ok" {
                    continue;
                }
                let n: Vec<u64> = serde_json::from_value(r["n"].clone()).unwrap();
                let units: Vec<u64> = serde_json::from_value(r["value_units"].clone()).unwrap();
                assert_eq!((n.len(), units.len()), (width, width));
                assert!(n.iter().zip(&units).all(|(&n, &u)| u <= n << 20));
                for (action, &count) in n.iter().enumerate() {
                    if count >= 8 {
                        assert!(qb.contains_key(&(action as u64)));
                    }
                }
            }
            done = true;
            break;
        }
        assert!(done, "no slot reached its placed decision");
    }

    #[test]
    fn tolerant_collection_default_off_still_aborts_on_first_attempt_with_no_ledger() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let learner = test_behavior(&policy, false);
        let episode = fast_self_play_episode_v1("tolerant-off", 2_026_091_701, 0);
        set_force_non_natural_seeds_for_test_v1([episode.seed]);
        let outcome =
            collect_episode_tolerant_v1(&mut policy, &learner, None, &episode, 0, 0.0, None);
        clear_force_non_natural_seeds_for_test_v1([episode.seed]);
        let (error, ledger) = outcome.unwrap_err();
        assert_eq!(
            error, NON_NATURAL_ERROR_TEXT_V1,
            "the default (0.0, off) must reproduce today's exact fatal message"
        );
        assert!(
            ledger.is_empty(),
            "max_non_natural_episode_fraction at its 0.0 default must never record a ledger \
             entry or retry"
        );
    }

    #[test]
    fn tolerant_collection_retries_with_the_derived_seed_and_ledgers_only_the_failed_attempt() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let learner = test_behavior(&policy, false);
        let episode = fast_self_play_episode_v1("tolerant-retry", 2_026_091_702, 1);
        let retry_seed = derived_retry_seed_v1(&episode.id, episode.seed, 1);
        assert_ne!(retry_seed, episode.seed);
        set_force_non_natural_seeds_for_test_v1([episode.seed]);
        let outcome =
            collect_episode_tolerant_v1(&mut policy, &learner, None, &episode, 3, 0.5, None);
        clear_force_non_natural_seeds_for_test_v1([episode.seed]);
        let (trajectory, ledger, _) = outcome.unwrap();
        assert_eq!(
            trajectory.terminal.terminal_classification,
            TerminalClassificationV1::Natural
        );
        validate_trajectory(&trajectory).unwrap();
        assert_eq!(
            trajectory.episode.seed, retry_seed,
            "the only published trajectory must carry the derived retry seed, never the \
             non-Natural original: nothing is learned from the failed attempt"
        );
        assert_eq!(
            ledger.len(),
            1,
            "exactly the one failed attempt is ledgered"
        );
        assert_eq!(ledger[0].slot, 3);
        assert_eq!(ledger[0].attempt, 1);
        assert_eq!(ledger[0].seed, episode.seed);
        assert_eq!(ledger[0].episode_id, episode.id);
        assert_eq!(
            ledger[0].decks,
            ["Affinity".to_string(), "Terror".to_string()]
        );
        assert_eq!(ledger[0].starting_player, episode.starting_player);
        assert_eq!(ledger[0].error_text, NON_NATURAL_ERROR_TEXT_V1);
        assert_eq!(
            ledger[0].terminal_classification,
            trajectory.terminal.terminal_classification
        );
    }

    fn ledger_fixture_episodes() -> Vec<ExpandedEpisodeV1> {
        let mut first = test_episode(0, None);
        first.id = "ledger-slot-0".into();
        first.seed = 11;
        let mut second = test_episode(1, None);
        second.id = "ledger-slot-1".into();
        second.seed = 22;
        second.starting_player = 1;
        vec![first, second]
    }

    fn ledger_entry(
        episode: &ExpandedEpisodeV1,
        slot: usize,
        attempt: u32,
        seed: u64,
    ) -> NonNaturalLedgerEntryV1 {
        NonNaturalLedgerEntryV1 {
            slot,
            attempt,
            episode_id: episode.id.clone(),
            seed,
            decks: [
                episode.selected[0].label.clone(),
                episode.selected[1].label.clone(),
            ],
            starting_player: episode.starting_player,
            terminal_classification: TerminalClassificationV1::Natural,
            terminal_reason: "test".into(),
            error_text: NON_NATURAL_ERROR_TEXT_V1.into(),
            step: 1,
        }
    }

    fn write_ledger(label: &str, ledger: &NonNaturalLedgerV1) -> PinnedFileV1 {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "ledger-overrides-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        let bytes = serde_json::to_vec(ledger).unwrap();
        let path = directory.join("non-natural.json");
        fs::write(&path, &bytes).unwrap();
        PinnedFileV1 {
            path,
            sha256: sha(&bytes),
        }
    }

    #[test]
    fn ledgered_retry_seed_overrides_follow_the_derived_seed_chain_in_any_entry_order() {
        let episodes = ledger_fixture_episodes();
        let empty = write_ledger(
            "empty",
            &NonNaturalLedgerV1 {
                schema: NON_NATURAL_LEDGER_SCHEMA_V1.into(),
                entries: Vec::new(),
            },
        );
        assert_eq!(
            ledgered_retry_seed_overrides_v1(&empty, &episodes).unwrap(),
            vec![None, None]
        );

        // Slot 0 failed twice (attempts 1 and 2), slot 1 once; entries arrive in
        // completion order, not schedule order.
        let slot0_retry1 = derived_retry_seed_v1(&episodes[0].id, episodes[0].seed, 1);
        let ledger = NonNaturalLedgerV1 {
            schema: NON_NATURAL_LEDGER_SCHEMA_V1.into(),
            entries: vec![
                ledger_entry(&episodes[1], 1, 1, episodes[1].seed),
                ledger_entry(&episodes[0], 0, 2, slot0_retry1),
                ledger_entry(&episodes[0], 0, 1, episodes[0].seed),
            ],
        };
        let pin = write_ledger("chain", &ledger);
        assert_eq!(
            ledgered_retry_seed_overrides_v1(&pin, &episodes).unwrap(),
            vec![
                Some(derived_retry_seed_v1(&episodes[0].id, episodes[0].seed, 2)),
                Some(derived_retry_seed_v1(&episodes[1].id, episodes[1].seed, 1)),
            ]
        );
    }

    #[test]
    fn ledgered_retry_seed_overrides_reject_ledgers_that_do_not_re_derive_from_the_schedule() {
        let episodes = ledger_fixture_episodes();
        let write = |label: &str, entries: Vec<NonNaturalLedgerEntryV1>| {
            write_ledger(
                label,
                &NonNaturalLedgerV1 {
                    schema: NON_NATURAL_LEDGER_SCHEMA_V1.into(),
                    entries,
                },
            )
        };
        let reject = |label: &str, entries: Vec<NonNaturalLedgerEntryV1>, reason: &str| {
            let error =
                ledgered_retry_seed_overrides_v1(&write(label, entries), &episodes).unwrap_err();
            assert!(error.contains(reason), "{label}: {error}");
        };
        reject(
            "wrong-seed",
            vec![ledger_entry(&episodes[0], 0, 1, episodes[0].seed + 1)],
            "does not re-derive",
        );
        reject(
            "wrong-retry-seed",
            vec![
                ledger_entry(&episodes[0], 0, 1, episodes[0].seed),
                ledger_entry(&episodes[0], 0, 2, episodes[0].seed),
            ],
            "does not re-derive",
        );
        reject(
            "gap",
            vec![
                ledger_entry(&episodes[0], 0, 1, episodes[0].seed),
                ledger_entry(
                    &episodes[0],
                    0,
                    3,
                    derived_retry_seed_v1(&episodes[0].id, episodes[0].seed, 2),
                ),
            ],
            "not contiguous",
        );
        reject(
            "exhausted",
            vec![
                ledger_entry(&episodes[0], 0, 1, episodes[0].seed),
                ledger_entry(
                    &episodes[0],
                    0,
                    2,
                    derived_retry_seed_v1(&episodes[0].id, episodes[0].seed, 1),
                ),
                ledger_entry(
                    &episodes[0],
                    0,
                    3,
                    derived_retry_seed_v1(&episodes[0].id, episodes[0].seed, 2),
                ),
            ],
            "exhausted",
        );
        reject(
            "slot-range",
            vec![ledger_entry(&episodes[0], 2, 1, episodes[0].seed)],
            "outside the schedule",
        );
        let mut foreign = ledger_entry(&episodes[0], 0, 1, episodes[0].seed);
        foreign.episode_id = "someone-else".into();
        reject(
            "foreign-id",
            vec![foreign],
            "does not match the scheduled episode",
        );
        let mut seat = ledger_entry(&episodes[1], 1, 1, episodes[1].seed);
        seat.starting_player = 0;
        reject("seat", vec![seat], "does not match the scheduled episode");

        let wrong_schema = write_ledger(
            "schema",
            &NonNaturalLedgerV1 {
                schema: "something-else/v9".into(),
                entries: Vec::new(),
            },
        );
        assert!(ledgered_retry_seed_overrides_v1(&wrong_schema, &episodes)
            .unwrap_err()
            .contains("schema differs"));
        let mut tampered = write_ledger(
            "sha",
            &NonNaturalLedgerV1 {
                schema: NON_NATURAL_LEDGER_SCHEMA_V1.into(),
                entries: Vec::new(),
            },
        );
        tampered.sha256 = "0".repeat(64);
        assert!(ledgered_retry_seed_overrides_v1(&tampered, &episodes)
            .unwrap_err()
            .contains("SHA differs"));
    }

    #[test]
    fn tolerant_collection_exhausts_the_retry_limit_and_returns_the_ledger_with_the_fatal_error() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let learner = test_behavior(&policy, false);
        let episode = fast_self_play_episode_v1("tolerant-exhausted", 2_026_091_703, 0);
        let retry_1 = derived_retry_seed_v1(&episode.id, episode.seed, 1);
        let retry_2 = derived_retry_seed_v1(&episode.id, episode.seed, 2);
        set_force_non_natural_seeds_for_test_v1([episode.seed, retry_1, retry_2]);
        let outcome =
            collect_episode_tolerant_v1(&mut policy, &learner, None, &episode, 7, 0.9, None);
        clear_force_non_natural_seeds_for_test_v1([episode.seed, retry_1, retry_2]);
        let (error, ledger) = outcome.unwrap_err();
        assert_eq!(
            error, NON_NATURAL_ERROR_TEXT_V1,
            "a slot that fails NON_NATURAL_RETRY_LIMIT times aborts exactly as today"
        );
        assert_eq!(ledger.len(), NON_NATURAL_RETRY_LIMIT as usize);
        assert_eq!(
            ledger.iter().map(|e| e.attempt).collect::<Vec<_>>(),
            vec![1, 2, 3],
            "the ledger preserved alongside the fatal error covers every attempt"
        );
        assert_eq!(
            ledger.iter().map(|e| e.seed).collect::<Vec<_>>(),
            vec![episode.seed, retry_1, retry_2]
        );
        assert!(ledger.iter().all(|e| e.slot == 7));
    }

    /// End to end through the real `execute_v1(Collect{..})` command: proves
    /// the ledger file, the `collection.json` receipt's `non_natural_ledger`
    /// pin, the reported trajectory count (one per slot, retries included --
    /// "counts of actual completed work"), and the fraction cap, all through
    /// the same dispatch production uses. `CollectParallel` reuses the exact
    /// same `collect_episode_tolerant_v1` and only differs in how ledger
    /// entries reach the shared accumulator (a `Mutex` instead of a plain
    /// `Vec`, since workers run concurrently); this is covered directly by
    /// `phase1_parallel_collection::tests::phase1_parallel_tolerant_collection_ledgers_and_enforces_the_fraction_cap`.
    #[test]
    fn execute_v1_collect_writes_ledger_records_its_hash_and_enforces_the_fraction_cap() {
        let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V3;
        let root =
            std::env::temp_dir().join(format!("expanded-collect-tolerant-{}", std::process::id()));
        let source_struct =
            fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
                &root.join("source"),
                feature_identity,
                |_parameters| {},
            );
        let descriptor_path = root.join("descriptor.json");
        let descriptor_bytes = serde_json::to_vec(&source_struct).unwrap();
        fs::write(&descriptor_path, &descriptor_bytes).unwrap();
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: descriptor_path.canonicalize().unwrap(),
                sha256: sha(&descriptor_bytes),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: feature_identity.feature_contract_digest.into(),
                expected_feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let episodes: Vec<_> = (0..4u64)
            .map(|index| {
                fast_self_play_episode_v1(
                    &format!("tolerant-batch-{index}"),
                    2_026_091_800 + index,
                    index as u8,
                )
            })
            .collect();

        // One slot (index 1) fails its original attempt and must be
        // re-collected with the derived seed; a generous fraction budget
        // (1 of 4 = 0.25, budget 0.5) admits it.
        set_force_non_natural_seeds_for_test_v1([episodes[1].seed]);
        let result = execute_v1(ExpandedTrainingCommandV1::Collect {
            source: source.clone(),
            episodes: episodes.clone(),
            max_non_natural_episode_fraction: 0.5,
            collection_sampler: CollectionSamplerV1::Legacy,
            training_math: TrainingMathV1::PlatformLibm,
            ex1: None,
            output_directory: root.join("collect-admitted"),
        });
        clear_force_non_natural_seeds_for_test_v1([episodes[1].seed]);
        let result = result.unwrap();
        let trajectories = result["trajectories"].as_array().unwrap();
        assert_eq!(
            trajectories.len(),
            episodes.len(),
            "counts of actual completed work: exactly one trajectory per slot, however many \
             attempts a slot needed"
        );
        let ledger_pin: PinnedFileV1 =
            serde_json::from_value(result["non_natural_ledger"].clone()).unwrap();
        let ledger_document: Value = read_pinned(&ledger_pin).unwrap();
        assert_eq!(ledger_document["schema"], NON_NATURAL_LEDGER_SCHEMA_V1);
        let entries = ledger_document["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["slot"], 1);
        assert_eq!(entries[0]["seed"], episodes[1].seed);
        assert_eq!(entries[0]["attempt"], 1);

        // Same setup, but a fraction budget too tight for even one failed
        // slot out of four (1/4 = 0.25 exceeds 0.1) must abort, with the
        // ledger still preserved on disk.
        let forced_seed = episodes[1].seed;
        set_force_non_natural_seeds_for_test_v1([forced_seed]);
        let error = execute_v1(ExpandedTrainingCommandV1::Collect {
            source,
            episodes,
            max_non_natural_episode_fraction: 0.1,
            collection_sampler: CollectionSamplerV1::Legacy,
            training_math: TrainingMathV1::PlatformLibm,
            ex1: None,
            output_directory: root.join("collect-fraction-capped"),
        })
        .unwrap_err();
        clear_force_non_natural_seeds_for_test_v1([forced_seed]);
        assert!(
            error.contains("non-natural episode fraction"),
            "got: {error}"
        );
        assert!(
            root.join("collect-fraction-capped/non-natural.json")
                .exists(),
            "the ledger must be preserved on disk even though the fraction cap aborted the run"
        );
    }

    /// Multi-seed regression soak for the V4 actor-visible encoder gaps
    /// fixed in `rl_session/flat_action_v4.rs` (see the doc comment on
    /// `ordinary_trainer_two_iteration_v4_fixture_stamps_v4_and_restores_cleanly`
    /// for the original single-seed reproduction; on
    /// `validate_origin_decision_against_reordered_candidates_v4` /
    /// `flat_validate_current_binding_staleness_v4` for the two further
    /// instances an earlier run of this soak found; and on
    /// `FlatResolvedActionObjectV4` for the burst-2
    /// `InvalidActionReference`/`DuplicateCanonicalObject` pair fixed
    /// alongside this extension). 20 real, untrained, unmanipulated V4
    /// self-play games across exactly the seven standard runtime decks
    /// (Wildfire, Rally, Affinity, Elves, Burn, Terror, Faeries -- cycled
    /// as consecutive pairs, so every deck appears as both learner and
    /// opponent mainboard multiple times across the run), each seeded
    /// distinctly. Real complete games (native engine compute), deliberately
    /// opt-in like its single-game sibling above.
    ///
    /// Still excludes `CawGates` and `Spy`/`SpyV2`, though both gaps that
    /// motivated the exclusion are now fixed (DECK-GAPS-001.md):
    /// `CawGates`'s Gate lands staged a `Decision::ChooseEffectOption`
    /// color choice that `core_policy_action_candidates_v5` legitimately
    /// relabels as `ActionSemanticV1::ChooseEffectColor`, which two
    /// `rl_session.rs` validators (`flat_validate_origin_decision_v1`,
    /// `flat_validate_semantic_policy_pair_v1`) rejected outright with no
    /// case for that relabeling; `Spy`/`SpyV2`'s Saruli Caretaker hit
    /// `ActionReferenceShape` in the native tensorizer's
    /// `FlatScorerActionKindV1::ActivateManaAbility` arm, which read only
    /// the source reference and never the second `Candidate`-role
    /// reference the wire encoder already wrote for its cost target. Both
    /// were pre-existing, generation-agnostic gaps unrelated to the
    /// V4-vs-V3 divergence this soak exists to catch (confirmed identical
    /// under the V3 encoder), fixed without any contract, digest, or
    /// golden change, and covered by their own real-game regressions
    /// (`caw_gates_choose_effect_color_v3_regression`,
    /// `spy_activate_mana_ability_cost_target_v3_regression`, both
    /// above). Re-admitting them to this specific soak's rotation (and to
    /// the breadth-training fixtures/campaign configs that also exclude
    /// them) is a separate follow-up, not done by that fix. The eight V2
    /// archetype variants (BurnV2,
    /// DelverV2, AffinityV2, RallyV2, WildfireV2, ElvesV2, TerrorV2,
    /// DimirTerrorV2) this soak previously also cycled through are dropped
    /// here to focus exactly on the seven standard decks the task named;
    /// they are not a coverage loss for the two burst-2 defects specifically, since
    /// both are demonstrated and fixed by the real-game regressions above
    /// and the synthetic fixture in `flat_action_v4.rs`, not by this soak.
    /// Extended from 20 to 60 games (more seeds) as part of the
    /// campaign-001 block-1 V4 actor-visible-encoding fix (a card that is
    /// itself a spell on the stack sourcing a `TriggerCondition::CastSelf`/
    /// `home_zone: Zone::Stack` triggered ability of its own, e.g. Writhing
    /// Chrysalis): re-run to completion once against the fixed encoder.
    #[test]
    #[ignore = "root-owned native qualification: 60 real V4 games across the seven standard Pauper decks"]
    fn v4_gameplay_soak_over_standard_decks_completes_every_seed() {
        const DECK_IDS: [&str; 7] = [
            "Wildfire", "Rally", "Affinity", "Elves", "Burn", "Terror", "Faeries",
        ];
        const GAME_COUNT: usize = 60;
        let mut failures = Vec::new();
        for game_index in 0..GAME_COUNT {
            let deck_a_id = DECK_IDS[game_index % DECK_IDS.len()];
            let deck_b_id = DECK_IDS[(game_index + 1) % DECK_IDS.len()];
            let mut policy = FrozenPlayPolicyV1::training_fixture_v4();
            let learner = test_behavior(&policy, false);
            let episode = ExpandedEpisodeV1 {
                id: format!("v4-soak-{game_index}"),
                seed: 2_026_091_601 + game_index as u64,
                starting_player: (game_index % 2) as u8,
                learner_seat: 0,
                opponent: None,
                opponent_kind: None,
                opponent_search: None,
                registered: [list(deck_a_id), list(deck_b_id)],
                selected: [list(deck_a_id), list(deck_b_id)],
                postboard: false,
                max_physical_decisions: 100_000,
                max_policy_steps: 1_000_000,
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                london_keep_offset: None,
                priority_windows: None,
                priority_pass_offset: None,
            };
            if let Err(error) = collect_episode(&mut policy, &learner, None, &episode) {
                failures.push(format!(
                    "game {game_index} seed {} decks ({deck_a_id}, {deck_b_id}): {error}",
                    episode.seed
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "V4 gameplay soak failures:\n{}",
            failures.join("\n")
        );
    }

    /// CawGates deck-gap regression (DECK-GAPS-001). Real V3 self-play,
    /// CawGates vs Burn, seed 2026090001, starting player 0: before the fix
    /// this failed at step 6/turn 2 Main1 with `V3 actor-visible encoding:
    /// Action(InvalidDecisionRelation)` when a Gate land (Citadel Gate or
    /// Sea Gate) staged its `Decision::ChooseEffectOption` color choice,
    /// which `core_policy_action_candidates_v5` legitimately relabels as
    /// `ActionSemanticV1::ChooseEffectColor` candidates (see
    /// `caw_gates_future_v1.rs`'s
    /// `chosen_color_gates_stage_before_entry_and_expose_only_fixed_plus_chosen_mana`,
    /// which already proved that relabeling correct at the candidate-list
    /// level). Two validators in `rl_session.rs` had never been updated for
    /// that relabeling and rejected it outright: `flat_validate_origin_decision_v1`'s
    /// `Decision::ChooseEffectOption` arm only matched the
    /// `ActionSemanticV1::ChooseEffectOption` semantic, and
    /// `flat_validate_semantic_policy_pair_v1` unconditionally rejected
    /// every `ChooseEffectColor` semantic with `UnsupportedActionSemantic`.
    /// Both functions are shared (not V3/V4-specific), so this reproduces
    /// identically under the V4 encoder; the fix is generation-agnostic and
    /// touches no contract, digest, or golden file (`FlatActionKindV1::
    /// ChooseEffectColor` and its full tensorizer/wire-core support already
    /// existed and are already golden-tested, e.g.
    /// `data/flat_policy_v2/python_action_features_v2.json`'s
    /// `choose_effect_color` rows).
    #[test]
    #[ignore = "root-owned native qualification: real V3 self-play, CawGates deck gap"]
    fn caw_gates_choose_effect_color_v3_regression() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let learner = test_behavior(&policy, false);
        let episode = ExpandedEpisodeV1 {
            id: "caw-gates-choose-effect-color-v3".into(),
            seed: 2_026_090_001,
            starting_player: 0,
            learner_seat: 0,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: [list("CawGates"), list("Burn")],
            selected: [list("CawGates"), list("Burn")],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        collect_episode(&mut policy, &learner, None, &episode).unwrap();
    }

    /// Spy/SpyV2 deck-gap regression (DECK-GAPS-001). Real V3 self-play,
    /// Spy vs SpyV2, seed 2026090001, starting player 0: before the fix
    /// this failed at step 30 with `V3 visible tensorization:
    /// ActionReferenceShape` on Saruli Caretaker's mana ability (its
    /// printed cost pays with mana and taps another untapped controlled
    /// creature, `engine::Action::ActivateManaAbilityWithCostTarget`,
    /// `ActionSemanticV1::ActivateManaAbility { cost_target: Some(_), .. }`).
    /// The wire encoder in `rl_session.rs` already wrote a second
    /// `Candidate`-role reference for the cost target when present, but the
    /// `FlatScorerActionKindV1::ActivateManaAbility` arm in
    /// `native_flat_tensorizer_v2.rs` called `require_only_ref` (exactly
    /// one reference), rejecting the two-reference shape outright. That
    /// tensorizer function is shared across V3 and V4 (no per-generation
    /// copy), so this reproduces identically under the V4 encoder; the fix
    /// is generation-agnostic and touches no contract, digest, or golden
    /// file (`FlatActionRefRoleV1::Candidate` already existed and is
    /// already used, by `ChooseCostTarget`, for an unrelated action kind).
    #[test]
    #[ignore = "root-owned native qualification: real V3 self-play, Spy/SpyV2 deck gap"]
    fn spy_activate_mana_ability_cost_target_v3_regression() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let learner = test_behavior(&policy, false);
        let episode = ExpandedEpisodeV1 {
            id: "spy-activate-mana-ability-cost-target-v3".into(),
            seed: 2_026_090_001,
            starting_player: 0,
            learner_seat: 0,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: [list("Spy"), list("SpyV2")],
            selected: [list("Spy"), list("SpyV2")],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        collect_episode(&mut policy, &learner, None, &episode).unwrap();
    }

    /// Loads the real `fresh-initialization-checks-002` inspection-a
    /// weights (the actual Python-producer output the burst-2 WSL run used
    /// when it found both defects below), via the production
    /// `load_policy_v1` loader, so a self-play game driven by these exact
    /// weights reproduces the exact recorded decision step, not merely an
    /// analogous one under `training_fixture_v4()`'s fixed/synthetic
    /// weights (confirmed empirically: the fixed-weight fixture completes
    /// both games below in under 400 decisions without ever reaching
    /// either defect). Depends on
    /// `E:/mtg-kernel-learned-sideboarding-evidence` (the burst-2
    /// preparation's own evidence tree, sha256-pinned below), so both
    /// tests that use it are `#[ignore]`d qualification tests, matching
    /// this module's existing `collect_episode_v4_real_game_...`/
    /// `v4_gameplay_soak_over_standard_decks_...` convention for
    /// real-weight, real-game evidence.
    fn burst2_evidence_fresh_v4_policy_v1() -> FrozenPlayPolicyV1 {
        let root = std::path::Path::new(
            "E:/mtg-kernel-learned-sideboarding-evidence/bo3-post480-preparation-001/phase1-training-qualification-001/fresh-initialization-checks-002/generated-a",
        );
        let source = fresh_initialization_source::ExpandedFreshInitializationSourceV1 {
            schema: fresh_initialization_source::SOURCE_SCHEMA.into(),
            initialization: PinnedFileV1 {
                path: root.join("initialization.json"),
                sha256: "524b5ab409236ace22de794c6512d3adf302b654d15b64bc95a07c389e8cbc2f".into(),
            },
            parameters: PinnedFileV1 {
                path: root.join("parameters.f32le"),
                sha256: "6346acf09188d19c8d320006131fe715da60e88758bf660b8ad5af93c238a001".into(),
            },
        };
        let features = FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V4.into(),
            expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V4.into(),
        };
        fresh_initialization_source::load_policy_v1(&source, &features).unwrap()
    }

    /// Card-id arrays taken verbatim from `a-sized-v2.json`'s failing
    /// episode's own "registered"/"selected" fields (iteration 0, episode
    /// index 37), byte-equal to `list("Faeries")`/`list("Affinity")`
    /// (asserted once here rather than at every call site).
    fn burst2_faeries_affinity_decks_v1() -> [ExpandedDeckListV1; 2] {
        let faeries = ExpandedDeckListV1 {
            label: "Faeries".into(),
            mainboard: vec![
                17, 17, 17, 17, 22, 22, 32, 32, 32, 32, 33, 33, 33, 33, 38, 38, 52, 52, 55, 55, 55,
                55, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 75, 75,
                75, 75, 80, 80, 80, 80, 82, 82, 82, 82, 99, 106, 106, 106, 110, 110, 110, 110,
            ],
            sideboard: vec![0, 0, 0, 4, 4, 4, 7, 7, 7, 7, 22, 57, 57, 113, 113],
        };
        let affinity = ExpandedDeckListV1 {
            label: "Affinity".into(),
            mainboard: vec![
                5, 5, 5, 6, 6, 18, 23, 23, 23, 23, 35, 41, 41, 41, 41, 48, 48, 48, 56, 58, 58, 58,
                58, 62, 62, 62, 69, 73, 73, 73, 73, 78, 78, 78, 78, 79, 79, 79, 94, 94, 94, 94, 96,
                96, 96, 96, 102, 102, 103, 103, 114, 117, 117, 117, 117, 121, 121, 125, 125, 125,
            ],
            sideboard: vec![7, 7, 9, 46, 57, 57, 57, 57, 62, 90, 90, 90, 90, 95, 124],
        };
        assert_eq!(
            faeries.mainboard,
            list("Faeries").mainboard,
            "registry deck differs from evidence"
        );
        assert_eq!(
            faeries.sideboard,
            list("Faeries").sideboard,
            "registry deck differs from evidence"
        );
        assert_eq!(
            affinity.mainboard,
            list("Affinity").mainboard,
            "registry deck differs from evidence"
        );
        assert_eq!(
            affinity.sideboard,
            list("Affinity").sideboard,
            "registry deck differs from evidence"
        );
        [faeries, affinity]
    }

    /// Burst-2 defect 1 regression (`InvalidActionReference`): real V4
    /// fresh-lineage self-play, Elves vs Wildfire, seed
    /// 8736899219446983818, starting player 0 -- byte-identical to the
    /// WSL `native_expanded_training_run_v1` run that crashed at exactly
    /// step 275, `physical_decision_id` 264, actor P1, a `Surface`
    /// decision with `legal_action_count` 2 (confirmed by reproducing the
    /// pre-fix crash with this exact fixture before landing the fix in
    /// `rl_session/flat_action_v4.rs`). Root cause: a `Source`-role
    /// reference to a `PendingEffect`-context historical row (frozen at
    /// the object's battlefield zone/`zone_change_count`) and a later
    /// `TargetObject`-role reference to the same physical `arena_id` (now
    /// a known library card, a different zone/`zone_change_count`) both
    /// default `position` to 0, so the old `(arena_id, position)` dedup
    /// key forced them through the "must resolve identically" check even
    /// though they legitimately differ. Now completes the full real game.
    #[test]
    #[ignore = "root-owned native qualification: real V4 self-play against burst-2 evidence weights"]
    fn burst2_defect_a_elves_vs_wildfire_v4_regression() {
        let mut policy = burst2_evidence_fresh_v4_policy_v1();
        let learner = test_behavior(&policy, false);
        let episode = ExpandedEpisodeV1 {
            id: "burst2-defect-a".into(),
            seed: 8_736_899_219_446_983_818,
            starting_player: 0,
            learner_seat: 0,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: [list("Elves"), list("Wildfire")],
            selected: [list("Elves"), list("Wildfire")],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, None, &episode).expect(
            "V4 self-play must complete this real game without an actor-visible encoding error",
        );
        assert!(
            trajectory.decisions.len() > 275,
            "must play well past the formerly-crashing step 275"
        );
        validate_trajectory(&trajectory).unwrap();
    }

    /// Burst-2 defect 2 regression (`DuplicateCanonicalObject`): real V4
    /// fresh-lineage self-play, Faeries vs Affinity, seed
    /// 16977991839826055713 (found by a bounded local seed sweep around
    /// the originally reported seed 16977991839826055697, whose exact
    /// game did not reproduce under this evidence policy -- almost
    /// certainly because the WSL run's "current" opponent-pool member was
    /// not byte-identical to this "initial" fresh policy; no preserved
    /// evidence of the exact WSL weights exists to confirm further. This
    /// nearby seed reproduces the same error kind on the same reported
    /// deck pair with direct diagnostic confirmation of the exact
    /// mechanism during root-causing), starting player 1 -- crashed
    /// pre-fix at step 303, actor P1, a `Surface` decision with
    /// `legal_action_count` 6. Root cause: two `Decision::OrderTriggers`
    /// positions (0 and 1) sharing one VISIBLE (not hidden) physical
    /// source both resolve through the position-INSENSITIVE ordinary zone
    /// lookup to the byte-identical row, yet the old dedup key still
    /// treated `position` as significant unconditionally, so the second
    /// occurrence was flagged as a canonical-key collision against the
    /// first. See `rl_session/flat_action_v4.rs`'s
    /// `v4_two_visible_order_triggers_positions_sharing_one_physical_source_share_one_row`
    /// for the same mechanism reproduced as a fast, self-contained unit
    /// fixture (that test, not this one, is the primary regression floor
    /// for CI; this one additionally proves the fix against the real
    /// reported deck pair and real fresh-lineage weights).
    #[test]
    #[ignore = "root-owned native qualification: real V4 self-play against burst-2 evidence weights"]
    fn burst2_defect_b_faeries_vs_affinity_v4_regression() {
        let [faeries, affinity] = burst2_faeries_affinity_decks_v1();
        let mut policy = burst2_evidence_fresh_v4_policy_v1();
        let learner = test_behavior(&policy, false);
        let episode = ExpandedEpisodeV1 {
            id: "burst2-defect-b".into(),
            seed: 16_977_991_839_826_055_713,
            starting_player: 1,
            learner_seat: 0,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: [faeries.clone(), affinity.clone()],
            selected: [faeries, affinity],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, None, &episode).expect(
            "V4 self-play must complete this real game without an actor-visible encoding error",
        );
        assert!(
            trajectory.decisions.len() > 303,
            "must play well past the formerly-crashing step 303"
        );
        validate_trajectory(&trajectory).unwrap();
    }

    /// The originally reported burst-2 defect-B seed (16977991839826055697,
    /// Faeries vs Affinity, starting player 1) never reproduced the crash
    /// against this evidence policy (see
    /// `burst2_defect_b_faeries_vs_affinity_v4_regression`'s doc comment),
    /// but is still worth a non-regression floor: this exact
    /// originally-reported (seed, deck pair) must keep completing cleanly.
    /// Like its siblings, this is part of the `#[ignore]`d root-owned
    /// qualification suite, not an always-checked test: it depends on the
    /// burst-2 evidence tree (the real evidence-weight policy), not the
    /// synthetic fixtures the always-run suite uses.
    #[test]
    #[ignore = "root-owned native qualification: real V4 self-play against burst-2 evidence weights"]
    fn burst2_originally_reported_defect_b_seed_completes_cleanly() {
        let [faeries, affinity] = burst2_faeries_affinity_decks_v1();
        let mut policy = burst2_evidence_fresh_v4_policy_v1();
        let learner = test_behavior(&policy, false);
        let episode = ExpandedEpisodeV1 {
            id: "burst2-defect-b-original-seed".into(),
            seed: 16_977_991_839_826_055_697,
            starting_player: 1,
            learner_seat: 0,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: [faeries.clone(), affinity.clone()],
            selected: [faeries, affinity],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, None, &episode).expect(
            "V4 self-play must complete this real game without an actor-visible encoding error",
        );
        validate_trajectory(&trajectory).unwrap();
    }

    /// Item 1 of the fix procedure: confirm the V3 (frozen) path is
    /// unaffected by playing the identical seeds/deck pairs both burst-2
    /// defects were found on through a real V3 self-play game. `V3` has no
    /// `fresh_successor`/`FreshLineageGenerationV1::V4` concept at all, so
    /// there is no way to force the literal WSL run's V4 weights through
    /// the V3 encoder; this instead uses `training_fixture_v3()`
    /// (self-contained, deterministic, no evidence dependency, the same
    /// generation-comparison idiom `ordinary_trainer_two_iteration_v3_fixture_state_hash_is_unchanged`
    /// already uses alongside its V4 sibling), always-run since it needs
    /// no external weights. `flat_action_v4.rs`'s
    /// `v4_two_visible_order_triggers_positions_sharing_one_physical_source_share_one_row`
    /// additionally proves V3 unaffected on the EXACT synthetic state that
    /// reproduces defect 2's mechanism, by calling the V3 encoder directly
    /// against it.
    #[test]
    fn burst2_defect_seeds_complete_cleanly_through_v3_encoder() {
        for (seed, starting_player, decks) in [
            (
                8_736_899_219_446_983_818u64,
                0u8,
                [list("Elves"), list("Wildfire")],
            ),
            (
                16_977_991_839_826_055_713u64,
                1u8,
                burst2_faeries_affinity_decks_v1(),
            ),
            (
                16_977_991_839_826_055_697u64,
                1u8,
                burst2_faeries_affinity_decks_v1(),
            ),
        ] {
            let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
            let learner = test_behavior(&policy, false);
            let episode = ExpandedEpisodeV1 {
                id: format!("burst2-v3-check-{seed}"),
                seed,
                starting_player,
                learner_seat: 0,
                opponent: None,
                opponent_kind: None,
                opponent_search: None,
                registered: decks.clone(),
                selected: decks,
                postboard: false,
                max_physical_decisions: 100_000,
                max_policy_steps: 1_000_000,
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                london_keep_offset: None,
                priority_windows: None,
                priority_pass_offset: None,
            };
            let trajectory =
                collect_episode(&mut policy, &learner, None, &episode).unwrap_or_else(|e| {
                    panic!("V3 self-play must never fail on these seeds/decks (seed {seed}): {e}")
                });
            validate_trajectory(&trajectory).unwrap();
        }
    }

    /// Campaign-001 block-1 dry-block regression (`InvalidActionReference`):
    /// real V4 fresh-lineage self-play, Wildfire (seat 0) vs Terror (seat 1,
    /// the learner), seed 3157112932801185221, starting player 0, against
    /// the real `fresh-initialization-checks-002` inspection-a evidence
    /// weights -- byte-identical to the Windows-native
    /// `native_expanded_training_run_v1` campaign run (campaign-001 block 1,
    /// iteration 26 slot 6) that crashed with `V4 actor-visible encoding:
    /// Action(InvalidActionReference)` at step 155, actor P1, decision_kind
    /// Surface, legal_action_count 1 (`CAMPAIGN-001-BLOCK1-DRY-001.md`
    /// section 6a). Root cause: Terror's own `Counterspell`, in the process
    /// of being cast, chose its only legal target -- Wildfire's `Writhing
    /// Chrysalis` spell -- while Writhing Chrysalis's own
    /// `TriggerCondition::CastSelf`/`home_zone: Zone::Stack` triggered
    /// ability (`trigger.rs`'s `WRITHING_CHRYSALIS_TRIGGERS`) also sat on
    /// the stack, sharing the identical physical `source`; see
    /// `flat_stack_action_object_ordinal_v4`'s doc comment for the fix.
    ///
    /// This exact reproduction confirms both fixes: the game no longer
    /// fails at the V4 encoding layer (playing well past the
    /// formerly-crashing step 155), and, once the encoder let the game
    /// actually resolve Counterspell countering Writhing Chrysalis's spell,
    /// it no longer halts resolving Writhing Chrysalis's still-pending cast
    /// trigger with `engine_halted:InvalidEffectContinuation:source:<arena_id>`
    /// either. That halt was a separate, pre-existing, generation-agnostic
    /// engine defect (`engine.rs`'s `UnsupportedMechanic::
    /// InvalidEffectContinuation`, entirely outside `rl_session`/V3/V4):
    /// `validate_spell_sourced_trigger` required a live producing spell
    /// stack item for every spell-sourced (`home_zone: Zone::Stack`) cast
    /// trigger's own resolution, contrary to CR 603.3e (a triggered ability
    /// exists independently of its source once it triggers) and CR 608.2b
    /// (only an ability whose targets are all illegal fizzles; this cast
    /// trigger has none). The fix relaxes that check to CR 603.3e's actual
    /// requirement: once `zone_change_count` proves the producing spell
    /// left the stack at a later generation than this trigger's frozen
    /// contract recorded, the trigger resolves from that last-known
    /// incarnation instead of demanding a live producer. See
    /// `validate_spell_sourced_trigger`'s doc comment in `engine.rs`, and
    /// `writhing_chrysalis_cast_trigger_resolves_after_its_own_spell_is_countered`
    /// there for the fast, self-contained regression floor for the
    /// mechanism itself. The game now reaches natural completion. See also
    /// the always-run, self-contained
    /// `v4_spell_resolves_to_its_own_stack_position_despite_its_own_cast_trigger_sharing_source`
    /// (`flat_action_v4.rs`) for the encoding-layer regression floor.
    #[test]
    #[ignore = "root-owned native qualification: real V4 self-play against burst-2 evidence weights"]
    fn campaign001_block1_wildfire_vs_terror_v4_regression() {
        let mut policy = burst2_evidence_fresh_v4_policy_v1();
        let learner = test_behavior(&policy, false);
        let episode = ExpandedEpisodeV1 {
            id: "campaign001-block1-a-i26-s6".into(),
            seed: 3_157_112_932_801_185_221,
            starting_player: 0,
            learner_seat: 1,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: [list("Wildfire"), list("Terror")],
            selected: [list("Wildfire"), list("Terror")],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory =
            collect_episode(&mut policy, &learner, None, &episode).unwrap_or_else(|e| {
                panic!(
                    "both the V4 encoding defect and the engine InvalidEffectContinuation defect \
                 must be fixed, so this game now completes naturally: got {e}"
                )
            });
        validate_trajectory(&trajectory).unwrap();
    }

    /// V3 check for the campaign-001 block-1 seed/decks above, matching
    /// `burst2_defect_seeds_complete_cleanly_through_v3_encoder`'s idiom
    /// (`training_fixture_v3()`, self-contained, no evidence dependency).
    /// Always-run.
    #[test]
    fn campaign001_block1_seed_completes_cleanly_through_v3_encoder() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let learner = test_behavior(&policy, false);
        let episode = ExpandedEpisodeV1 {
            id: "campaign001-block1-v3-check".into(),
            seed: 3_157_112_932_801_185_221,
            starting_player: 0,
            learner_seat: 1,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: [list("Wildfire"), list("Terror")],
            selected: [list("Wildfire"), list("Terror")],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, None, &episode)
            .unwrap_or_else(|e| panic!("V3 self-play must never fail on this seed/decks: {e}"));
        validate_trajectory(&trajectory).unwrap();
    }

    /// Campaign-001 block-1 sweep-offset-26 regression (`InvalidDecisionRelation`):
    /// real V4 fresh-lineage self-play, same decks/policy/starting player as
    /// `campaign001_block1_wildfire_vs_terror_v4_regression`, seed
    /// 3157112932801185247 (offset 26 of the bounded 30-seed local sweep
    /// around the defect-1 seed). Root cause was the identical, already-fixed
    /// `engine::validate_spell_sourced_trigger` defect from defect 1, not a
    /// separate V4-encoder bug: this game's Writhing Chrysalis cast trigger
    /// is left pending on the stack after its own spell is countered
    /// (exactly the defect-1 mechanism), but is not the very next thing to
    /// resolve, so the engine itself never halts on it. Instead, `rl.rs`'s
    /// `stack_source_ref` revalidates every stack item's producer -- this
    /// still-pending one included -- every time ANY later decision's
    /// observation is built, which failed pre-fix well before the trigger
    /// ever reached the top of the stack. Both V3's and V4's actor-visible
    /// encoders call into the identical shared validation chain (see
    /// `rl_session::flat_action_v4::tests::
    /// v3_and_v4_encode_a_later_decision_despite_a_still_pending_departed_producer_trigger`'s
    /// doc comment for the exact call chain, and
    /// `policy_observation_v6::tests::
    /// v6_spell_sourced_trigger_survives_producer_countered_while_still_pending`
    /// for the fast, self-contained mechanism fixture both real-game
    /// regressions below reduce to), so the defect-1 engine fix alone
    /// resolves this too: no V4-only or V3-only file needed a change.
    /// Byte-identical to the real crash this reproduced pre-fix (V4
    /// actor-visible encoding: `Action(InvalidDecisionRelation)`, step 457,
    /// actor P0, decision_kind Surface, legal_action_count 4).
    #[test]
    #[ignore = "root-owned native qualification: real V4 self-play against burst-2 evidence weights"]
    fn campaign001_block1_sweep_offset26_wildfire_vs_terror_v4_regression() {
        let mut policy = burst2_evidence_fresh_v4_policy_v1();
        let learner = test_behavior(&policy, false);
        let episode = ExpandedEpisodeV1 {
            id: "campaign001-block1-sweep-offset26".into(),
            seed: 3_157_112_932_801_185_247,
            starting_player: 0,
            learner_seat: 1,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: [list("Wildfire"), list("Terror")],
            selected: [list("Wildfire"), list("Terror")],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory =
            collect_episode(&mut policy, &learner, None, &episode).unwrap_or_else(|e| {
                panic!(
                    "both the V4 encoding defect (InvalidDecisionRelation) and its root cause \
                 (the engine's validate_spell_sourced_trigger defect) must be fixed, so this \
                 game now completes naturally: got {e}"
                )
            });
        validate_trajectory(&trajectory).unwrap();
    }

    /// V3 check for the campaign-001 block-1 sweep-offset-26 seed/decks
    /// above, matching `campaign001_block1_seed_completes_cleanly_through_v3_encoder`'s
    /// idiom (`training_fixture_v3()`, self-contained, no evidence
    /// dependency). Always-run.
    #[test]
    fn campaign001_block1_sweep_offset26_seed_completes_cleanly_through_v3_encoder() {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let learner = test_behavior(&policy, false);
        let episode = ExpandedEpisodeV1 {
            id: "campaign001-block1-sweep-offset26-v3-check".into(),
            seed: 3_157_112_932_801_185_247,
            starting_player: 0,
            learner_seat: 1,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: [list("Wildfire"), list("Terror")],
            selected: [list("Wildfire"), list("Terror")],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, None, &episode)
            .unwrap_or_else(|e| panic!("V3 self-play must never fail on this seed/decks: {e}"));
        validate_trajectory(&trajectory).unwrap();
    }

    /// The burst-2 fixture: two full ordinary-trainer iterations (Collect,
    /// Update, Collect, Update) driven through the real `execute_v1` command
    /// entry points against a real, on-disk fresh source, not a direct
    /// `collect_episode`/`execute_update_v1` call. `execute_update_v1`'s own
    /// internal readback (`initialize(&resumed_source)` plus a state-hash
    /// equality check, run every time it publishes a checkpoint) already
    /// proves the first checkpoint restores cleanly; the second iteration's
    /// Collect against that same checkpoint additionally proves the
    /// ordinary Collect path (not just Update's own readback) loads it.
    ///
    /// `mutate`/`decks` let a caller apply an arbitrary weight manipulation
    /// and deck pair. Both the V3 and V4 callers below pass a no-op mutation
    /// and the real constructed-deck pair (Affinity/Terror): the V4 caller
    /// used to need the `compact_board_policy_v4`-style Pass-biased weights
    /// and an all-basic-land opponent to sidestep a real V4 actor-visible
    /// encoder gap on a library-search "Surface" decision
    /// (`Action(InvalidDecisionRelation)`, see the fix at
    /// `rl_session/flat_action_v4.rs`'s
    /// `validate_origin_decision_against_reordered_candidates_v4` and
    /// `flat_visible_action_object_extension_aware_v4`); now that the gap is
    /// fixed, it plays the same real decks as V3, unmanipulated.
    ///
    /// Returns (final checkpoint's feature_contract_digest,
    /// feature_encoding_digest, after_state_sha256).
    fn run_ordinary_two_iteration_fixture_v1(
        feature_identity: crate::sideboard_play_policy_v1::FreshFeatureIdentityV1,
        label: &str,
        mutate: impl FnOnce(&mut Vec<NativeNamedParameterV1>),
        decks: [ExpandedDeckListV1; 2],
        backward_execution: UpdateBackwardExecutionV1,
        update_backend: ExpandedUpdateBackendV1,
        loss_selection: ExpandedLossSelectionV1,
    ) -> Result<(String, String, String), String> {
        run_ordinary_two_iteration_fixture_with_math_v1(
            feature_identity,
            label,
            mutate,
            decks,
            backward_execution,
            update_backend,
            loss_selection,
            TrainingMathV1::PlatformLibm,
        )
    }

    /// [`run_ordinary_two_iteration_fixture_v1`] with every Collect and
    /// Update under `training_math`.
    #[allow(clippy::too_many_arguments)]
    fn run_ordinary_two_iteration_fixture_with_math_v1(
        feature_identity: crate::sideboard_play_policy_v1::FreshFeatureIdentityV1,
        label: &str,
        mutate: impl FnOnce(&mut Vec<NativeNamedParameterV1>),
        decks: [ExpandedDeckListV1; 2],
        backward_execution: UpdateBackwardExecutionV1,
        update_backend: ExpandedUpdateBackendV1,
        loss_selection: ExpandedLossSelectionV1,
        training_math: TrainingMathV1,
    ) -> Result<(String, String, String), String> {
        run_two_iteration_fixture_declared_v1(
            feature_identity,
            None,
            label,
            mutate,
            decks,
            backward_execution,
            update_backend,
            loss_selection,
            training_math,
        )
    }

    /// [`run_ordinary_two_iteration_fixture_with_math_v1`] whose source
    /// declares `declared` (a FlatV7 transfer of the V4 descriptor, with
    /// London openings when `opening`) instead of the descriptor's own
    /// identity.
    #[allow(clippy::too_many_arguments)]
    fn run_two_iteration_fixture_declared_v1(
        feature_identity: crate::sideboard_play_policy_v1::FreshFeatureIdentityV1,
        declared: Option<(
            crate::sideboard_play_policy_v1::FreshFeatureIdentityV1,
            bool,
        )>,
        label: &str,
        mutate: impl FnOnce(&mut Vec<NativeNamedParameterV1>),
        decks: [ExpandedDeckListV1; 2],
        backward_execution: UpdateBackwardExecutionV1,
        update_backend: ExpandedUpdateBackendV1,
        loss_selection: ExpandedLossSelectionV1,
        training_math: TrainingMathV1,
    ) -> Result<(String, String, String), String> {
        let opening = declared.is_some_and(|(_, opening)| opening);
        let root = std::env::temp_dir().join(format!(
            "ordinary-two-iteration-{label}-{}",
            std::process::id()
        ));
        let source_struct =
            fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
                &root.join("source"),
                feature_identity,
                mutate,
            );
        let descriptor_path = root.join("descriptor.json");
        let descriptor_bytes = serde_json::to_vec(&source_struct).unwrap();
        std::fs::write(&descriptor_path, &descriptor_bytes).unwrap();
        let play_import = PinnedFileV1 {
            path: descriptor_path.canonicalize().unwrap(),
            sha256: sha(&descriptor_bytes),
        };
        let declared_identity = declared.map_or(feature_identity, |(identity, _)| identity);
        let feature_transfer = FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: declared_identity.feature_contract_digest.into(),
            expected_feature_encoding_digest: declared_identity.feature_encoding_digest.into(),
        };
        let mut source = ExpandedModelSourceV1 {
            play_import,
            feature_transfer,
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let mut final_contract = String::new();
        let mut final_encoding = String::new();
        let mut final_state_sha256 = String::new();
        for iteration in 0..2u64 {
            let episode = ExpandedEpisodeV1 {
                id: format!("{label}-iter-{iteration}"),
                seed: 2_026_091_601 + iteration,
                starting_player: 0,
                learner_seat: 0,
                opponent: None,
                opponent_kind: None,
                opponent_search: None,
                registered: decks.clone(),
                selected: decks.clone(),
                postboard: false,
                max_physical_decisions: 100_000,
                max_policy_steps: 1_000_000,
                runtime_rules: None,
                reset: None,
                opening: opening.then_some(PauperOpeningV1::LondonV1),
                mulligan_modes: opening
                    .then_some([PauperMulliganModeV1::Learned, PauperMulliganModeV1::Learned]),
                london_keep_offset: None,
                priority_windows: None,
                priority_pass_offset: None,
            };
            let collect_result = execute_v1(ExpandedTrainingCommandV1::Collect {
                source: source.clone(),
                episodes: vec![episode],
                max_non_natural_episode_fraction: 0.0,
                collection_sampler: CollectionSamplerV1::Legacy,
                training_math,
                ex1: None,
                output_directory: root.join(format!("collect-{iteration}")),
            })?;
            let trajectories: Vec<PinnedFileV1> =
                serde_json::from_value(collect_result["trajectories"].clone()).unwrap();
            let update_result = execute_v1(ExpandedTrainingCommandV1::Update {
                line_b: None,
                source: source.clone(),
                trajectories,
                learning_rate: 0.0003,
                value_coefficient: 0.5,
                update_backend,
                update_backward_execution: backward_execution,
                loss_selection,
                training_math,
                record_format: crate::expanded_deck_training_v1::CheckpointRecordFormatV1::V1,
                output_directory: root.join(format!("update-{iteration}")),
            })?;
            // Engineering timing note only (never a claim): visible in the
            // test log so `learner_update_seconds` sequential vs.
            // fixed_partition_4 vs. CUDA, and the whole `update_elapsed_seconds`,
            // can be read off this fixture directly (also on disk in the
            // real `update.json` receipt under `output_directory` above).
            eprintln!(
                "timing note: label={label} iteration={iteration} update_backend={update_backend:?} \
                 backward_execution={backward_execution:?} learner_update_seconds={} \
                 update_elapsed_seconds={}",
                update_result["learner_update_seconds"],
                update_result["update_elapsed_seconds"]
            );
            let checkpoint: PinnedFileV1 =
                serde_json::from_value(update_result["checkpoint"].clone()).unwrap();
            let saved: ExpandedCheckpointV1 = read_pinned(&checkpoint).unwrap();
            final_contract = saved.feature_contract_digest.clone();
            final_encoding = saved.feature_encoding_digest.clone();
            final_state_sha256 = update_result["after_state_sha256"]
                .as_str()
                .unwrap()
                .to_owned();
            source.checkpoint = Some(checkpoint);
        }
        Ok((final_contract, final_encoding, final_state_sha256))
    }

    /// Regression fixture for the V4 actor-visible encoder gap discovered
    /// during the V4 fresh-lineage update-path follow-up: an
    /// untrained/default-weight V4 policy playing two full natural games of
    /// real constructed decks (Affinity/Terror, unmanipulated weights, same
    /// seeds/decks as the V3 sibling below) used to fail deterministically
    /// at seed 2_026_091_601 (this fixture's first iteration), step 42,
    /// physical_decision_id 42, actor P1, a "Surface" decision (a
    /// `Decision::ChooseEffectTargets` library search) with
    /// `Action(InvalidDecisionRelation)`. Root cause: `current.candidates`
    /// is reordered into decision-local-library canonical order by the
    /// shared `flat_action_v3::prepare_and_build_v3` step every physical
    /// decision runs through regardless of scoring generation, but
    /// `encode_current_flat_action_slice_v4` validated the origin decision
    /// directly against that already-reordered list (which
    /// `flat_validate_origin_decision_v1`'s `ChooseEffectTargets` arm
    /// assumes is still in raw engine-surfaced order), and separately never
    /// resolved a decision-local-library target's `Zone::Library` reference
    /// to an action-object row at all. Fixed by
    /// `validate_origin_decision_against_reordered_candidates_v4` (re-derive
    /// the raw order, validate that, then require the live, reordered
    /// `current.candidates` to equal the proven normalization of it -- V3's
    /// own technique, reused) and
    /// `flat_visible_action_object_extension_aware_v4` (resolve a
    /// decision-local-library/historical-PendingEffect reference through the
    /// extension row first, exactly as V3's `build_with_extensions` closure
    /// does, before falling back to the ordinary live zone lookup) in
    /// `rl_session/flat_action_v4.rs`. The V3 path never needed either fix
    /// (`ordinary_trainer_two_iteration_v3_fixture_state_hash_is_unchanged`,
    /// same seeds/decks, has always passed) because `build_with_extensions`
    /// already re-derives and validates the raw order itself.
    #[test]
    fn ordinary_trainer_two_iteration_v4_fixture_stamps_v4_and_restores_cleanly() {
        let (contract, encoding, state) = run_ordinary_two_iteration_fixture_v1(
            crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
            "v4",
            |_parameters| {},
            [list("Affinity"), list("Terror")],
            UpdateBackwardExecutionV1::Sequential,
            ExpandedUpdateBackendV1::Cpu,
            ExpandedLossSelectionV1::default(),
        )
        .unwrap();
        assert_eq!(contract, FEATURE_CONTRACT_DIGEST_V4);
        assert_eq!(encoding, FEATURE_ENCODING_DIGEST_V4);
        // Pinned against the value this fixture actually produced running it
        // post-fix, 2026-09-16 (identical to the V3 sibling's pinned hash
        // below: a fresh/default-weight V3 and V4 policy select the same
        // action at every one of this seed pair's decisions here, so the two
        // real games -- and their post-update state -- are byte-identical;
        // this pin is this test's own independent measurement, not copied
        // from the V3 constant).
        assert_eq!(
            state, ORDINARY_SEQUENTIAL_STATE_SHA256_V1,
            "the V4 ordinary-trainer path over real constructed decks must stay reproducible"
        );
    }

    /// FlatV7 training without London: the V4 descriptor under a FlatV7
    /// source collects, updates, saves a FlatV7 checkpoint, and the second
    /// iteration resumes from it as FlatV7 (no second transfer). In-game V7
    /// tensors and arithmetic are V4's, so the state equals the V4 sibling's
    /// pinned state bit for bit.
    #[test]
    fn flat_v7_training_without_london_equals_v4_and_resumes_as_v7() {
        use crate::native_flat_tensorizer_v7::{
            FEATURE_CONTRACT_DIGEST_V7, FEATURE_ENCODING_DIGEST_V7,
        };
        let (contract, encoding, state) = run_two_iteration_fixture_declared_v1(
            crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
            Some((
                crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V7,
                false,
            )),
            "v7-in-game",
            |_parameters| {},
            [list("Affinity"), list("Terror")],
            UpdateBackwardExecutionV1::Sequential,
            ExpandedUpdateBackendV1::Cpu,
            ExpandedLossSelectionV1::default(),
            TrainingMathV1::PlatformLibm,
        )
        .unwrap();
        assert_eq!(contract, FEATURE_CONTRACT_DIGEST_V7);
        assert_eq!(encoding, FEATURE_ENCODING_DIGEST_V7);
        assert_eq!(state, ORDINARY_SEQUENTIAL_STATE_SHA256_V1);
    }

    /// FlatV7 training with London pregame rows (Spy against Burn, both
    /// seats learned): collect, update, save and resume through two
    /// iterations of the GAE recipe under the fixed-partition backward.
    #[test]
    #[ignore = "root-owned native qualification: two real London games"]
    fn flat_v7_london_training_updates_saves_and_resumes() {
        use crate::native_flat_tensorizer_v7::FEATURE_CONTRACT_DIGEST_V7;
        let deck = |id: &str| {
            let registered =
                crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
            ExpandedDeckListV1 {
                label: id.into(),
                mainboard: registered.registered_configuration().mainboard().to_vec(),
                sideboard: registered.registered_configuration().sideboard().to_vec(),
            }
        };
        let (contract, _, _) = run_two_iteration_fixture_declared_v1(
            crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
            Some((
                crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V7,
                true,
            )),
            "v7-london",
            |_parameters| {},
            [deck("Spy"), deck("Burn")],
            UpdateBackwardExecutionV1::FixedPartition4,
            ExpandedUpdateBackendV1::Cpu,
            ExpandedLossSelectionV1::GaeAdvantageValueV1 {
                gamma: 1.0,
                lambda: 0.95,
                entropy_coefficient: 0.0,
                pregame_advantage: PregameAdvantageV1::default(),
                pregame_announcement_step_scale: None,
            },
            TrainingMathV1::PlatformLibm,
        )
        .unwrap();
        assert_eq!(contract, FEATURE_CONTRACT_DIGEST_V7);
    }

    /// Pinned against the value this exact fixture (same seeds, decks,
    /// learning rate, value coefficient, unmanipulated real weights)
    /// produced by actually running it at commit a94dce64, one commit
    /// before the update-path follow-up that added this test:
    /// `28faac998142e07ddc5368238f45ff05e6a0578140d0e490a24daefe95fff878`.
    /// Proves the V3 ordinary-trainer path is byte-for-byte unchanged by
    /// this follow-up's dispatch/generic-tensor refactor, not merely
    /// "should be unchanged by inspection".
    #[test]
    fn ordinary_trainer_two_iteration_v3_fixture_state_hash_is_unchanged() {
        let (contract, encoding, state) = run_ordinary_two_iteration_fixture_v1(
            crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V3,
            "v3",
            |_parameters| {},
            [list("Affinity"), list("Terror")],
            UpdateBackwardExecutionV1::Sequential,
            ExpandedUpdateBackendV1::Cpu,
            ExpandedLossSelectionV1::default(),
        )
        .unwrap();
        assert_eq!(contract, FEATURE_CONTRACT_DIGEST_V3);
        assert_eq!(encoding, FEATURE_ENCODING_DIGEST_V3);
        assert_eq!(
            state, ORDINARY_SEQUENTIAL_STATE_SHA256_V1,
            "the V3 ordinary-trainer path must be byte-for-byte unchanged by \
             the V4 update-path follow-up"
        );
    }

    /// Real-fixture topology invariance for the config-driven fixed-partition
    /// option: the same two-iteration ordinary-trainer fixture as the tests
    /// above, run end to end through the real `execute_v1`/`execute_update_v1`
    /// production path with `update_backward_execution=fixed_partition_4`, at
    /// backward worker limits 1, 2, 3 and 4 (the
    /// `#[cfg(test)]`-only override installed for exactly this). Complements
    /// `native_policy_train_step_v1::fixed_partition_parallel_backward_is_deterministic_topology_invariant_and_bounded`,
    /// which proves the same property on a synthetic batch directly against
    /// the lower-level primitive; this proves it on real collected games
    /// through the whole config/dispatch path added by this change.
    ///
    /// Timing note (engineering only, not a claim; single CPU, this small
    /// two-iteration fixture, 103 then 88 physical decisions; measured
    /// 2026-09-16 with `cargo test ... -- --nocapture`, reading
    /// `learner_update_seconds` straight from the real `update.json`
    /// receipts): Sequential 2.22-2.42s; fixed_partition_4 at worker_limit=1
    /// 2.26-2.41s (about the same, as expected: same 4-way logical split,
    /// one thread); worker_limit=2 1.93-1.95s; worker_limit=3 1.92-2.03s;
    /// worker_limit=4 1.47-1.50s, roughly 33-38% below Sequential on this
    /// fixture. See `UPDATE-PHASE-STUDY-001.md`/`PARALLEL-REPLAY-SMOKE-001.md`
    /// for the larger, representative fixture this small correctness fixture
    /// does not attempt to reproduce.
    #[test]
    fn ordinary_trainer_two_iteration_v4_fixture_fixed_partition_is_topology_invariant_and_pinned()
    {
        let mut reference: Option<String> = None;
        for worker_limit in [1usize, 2, 3, 4] {
            set_fixed_partition_backward_worker_limit_override_for_test_v1(Some(worker_limit));
            let (contract, encoding, state) = run_ordinary_two_iteration_fixture_v1(
                crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
                &format!("v4-fixed-partition-w{worker_limit}"),
                |_parameters| {},
                [list("Affinity"), list("Terror")],
                UpdateBackwardExecutionV1::FixedPartition4,
                ExpandedUpdateBackendV1::Cpu,
                ExpandedLossSelectionV1::default(),
            )
            .unwrap();
            set_fixed_partition_backward_worker_limit_override_for_test_v1(None);
            assert_eq!(contract, FEATURE_CONTRACT_DIGEST_V4);
            assert_eq!(encoding, FEATURE_ENCODING_DIGEST_V4);
            match &reference {
                None => reference = Some(state),
                Some(reference) => assert_eq!(
                    &state, reference,
                    "fixed_partition_4 must be topology invariant across backward worker limits \
                     on the real two-iteration fixture (worker_limit={worker_limit})"
                ),
            }
        }
        // Pinned against the value this fixture actually produced running it
        // 2026-09-16: the fresh lineage's partitioned-backward reference for
        // this fixture. Deliberately not equal to the Sequential pin above
        // (`28faac99...`); `native_policy_train_step_v1`'s own determinism
        // test already proves fixed-partition and sequential are not
        // expected to be bit-identical to each other.
        assert_eq!(
            reference.unwrap(),
            ORDINARY_FIXED_PARTITION_STATE_SHA256_V1,
            "the V4 fixed-partition ordinary-trainer path over real constructed decks \
             must stay reproducible"
        );
    }

    /// B5's cross-system check on the real ordinary fixture. Under the
    /// platform math the pins above differ between Windows and Linux, since
    /// each system's libm rounds `tanhf`, `expf` and `logf` its own way;
    /// under `portable-math-v1` each case has one pin for every system, and
    /// CI runs this test on both. Each case also trains other bits than the
    /// platform math, so the switch reaches the run.
    #[test]
    fn ordinary_trainer_portable_math_trains_one_state_on_every_system() {
        let cases = [
            (
                "portable-sequential",
                UpdateBackwardExecutionV1::Sequential,
                ExpandedLossSelectionV1::default(),
                ORDINARY_SEQUENTIAL_STATE_SHA256_V1,
                ORDINARY_PORTABLE_SEQUENTIAL_STATE_SHA256_V1,
            ),
            (
                "portable-fixed-partition",
                UpdateBackwardExecutionV1::FixedPartition4,
                ExpandedLossSelectionV1::default(),
                ORDINARY_FIXED_PARTITION_STATE_SHA256_V1,
                ORDINARY_PORTABLE_FIXED_PARTITION_STATE_SHA256_V1,
            ),
            (
                "portable-gae",
                UpdateBackwardExecutionV1::Sequential,
                gae_loss_selection_v1(),
                ORDINARY_GAE_STATE_SHA256_V1,
                ORDINARY_PORTABLE_GAE_STATE_SHA256_V1,
            ),
        ];
        let mut states = Vec::new();
        let mut pins = Vec::new();
        for (label, backward_execution, loss_selection, platform, portable) in cases {
            let (contract, encoding, state) = run_ordinary_two_iteration_fixture_with_math_v1(
                crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
                label,
                |_parameters| {},
                [list("Affinity"), list("Terror")],
                backward_execution,
                ExpandedUpdateBackendV1::Cpu,
                loss_selection,
                TrainingMathV1::PortableV1,
            )
            .unwrap();
            assert_eq!(contract, FEATURE_CONTRACT_DIGEST_V4);
            assert_eq!(encoding, FEATURE_ENCODING_DIGEST_V4);
            assert_ne!(state, platform, "{label}");
            states.push(state);
            pins.push(portable);
        }
        assert_eq!(states, pins);
    }

    /// B5's identity binding through the real commands: an update refuses
    /// trajectories collected under the other math, a command refuses a
    /// learner or opponent checkpoint trained under the other math, and the
    /// records name the portable math only. Readers that bind no math (plain
    /// inference, the BO3 transition) refuse a portable checkpoint.
    #[test]
    fn portable_math_binds_trajectories_and_checkpoints_to_their_math() {
        use TrainingMathV1::{PlatformLibm, PortableV1};
        let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4;
        let root =
            std::env::temp_dir().join(format!("portable-math-binding-{}", std::process::id()));
        let descriptor =
            fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
                &root.join("source"),
                feature_identity,
                |_parameters| {},
            );
        let descriptor_path = root.join("descriptor.json");
        let descriptor_bytes = serde_json::to_vec(&descriptor).unwrap();
        std::fs::write(&descriptor_path, &descriptor_bytes).unwrap();
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: descriptor_path.canonicalize().unwrap(),
                sha256: sha(&descriptor_bytes),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: feature_identity.feature_contract_digest.into(),
                expected_feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let decks = [list("Affinity"), list("Terror")];
        let collect = |learner: &ExpandedModelSourceV1,
                       opponent: Option<&ExpandedModelSourceV1>,
                       math,
                       name: &str| {
            execute_v1(ExpandedTrainingCommandV1::Collect {
                source: learner.clone(),
                episodes: vec![ExpandedEpisodeV1 {
                    id: format!("binding-{name}"),
                    seed: 2_026_091_601,
                    starting_player: 0,
                    learner_seat: 0,
                    opponent: opponent.cloned(),
                    opponent_kind: None,
                    opponent_search: None,
                    registered: decks.clone(),
                    selected: decks.clone(),
                    postboard: false,
                    max_physical_decisions: 100_000,
                    max_policy_steps: 1_000_000,
                    runtime_rules: None,
                    reset: None,
                    opening: None,
                    mulligan_modes: None,
                    london_keep_offset: None,
                    priority_windows: None,
                    priority_pass_offset: None,
                }],
                max_non_natural_episode_fraction: 0.0,
                collection_sampler: CollectionSamplerV1::Legacy,
                training_math: math,
                ex1: None,
                output_directory: root.join(name),
            })
        };
        let update = |trajectories, math, name: &str| {
            execute_v1(ExpandedTrainingCommandV1::Update {
                line_b: None,
                source: source.clone(),
                trajectories,
                learning_rate: 0.0003,
                value_coefficient: 0.5,
                update_backend: ExpandedUpdateBackendV1::Cpu,
                update_backward_execution: UpdateBackwardExecutionV1::Sequential,
                loss_selection: ExpandedLossSelectionV1::default(),
                training_math: math,
                record_format: crate::expanded_deck_training_v1::CheckpointRecordFormatV1::V1,
                output_directory: root.join(name),
            })
        };
        let pins = |result: &Value| -> Vec<PinnedFileV1> {
            serde_json::from_value(result["trajectories"].clone()).unwrap()
        };
        let resumed = |result: &Value| ExpandedModelSourceV1 {
            checkpoint: Some(serde_json::from_value(result["checkpoint"].clone()).unwrap()),
            ..source.clone()
        };
        // The default math's records gain no field.
        let platform = collect(&source, None, PlatformLibm, "collect-platform").unwrap();
        assert!(platform.get("training_math").is_none());
        let platform_pins = pins(&platform);
        let bytes = std::fs::read(&platform_pins[0].path).unwrap();
        assert!(!String::from_utf8(bytes).unwrap().contains("training_math"));
        let portable = collect(&source, None, PortableV1, "collect-portable").unwrap();
        assert_eq!(portable["training_math"], "portable-math-v1");
        let portable_pins = pins(&portable);
        let saved: ExpandedTrajectoryV1 = read_pinned(&portable_pins[0]).unwrap();
        assert_eq!(saved.training_math, PortableV1);
        // Trajectories collected under the other math are refused, both ways.
        for (trajectories, math, name) in [
            (platform_pins.clone(), PortableV1, "update-mixed-portable"),
            (portable_pins.clone(), PlatformLibm, "update-mixed-platform"),
        ] {
            let error = update(trajectories, math, name).unwrap_err();
            assert!(
                error.contains("trajectory training math differs from the command's"),
                "{error}"
            );
        }
        let platform_update = update(platform_pins, PlatformLibm, "update-platform").unwrap();
        assert!(platform_update.get("training_math").is_none());
        let platform_checkpoint = resumed(&platform_update);
        let portable_update = update(portable_pins, PortableV1, "update-portable").unwrap();
        assert_eq!(portable_update["training_math"], "portable-math-v1");
        let portable_checkpoint = resumed(&portable_update);
        let saved: ExpandedCheckpointV1 =
            read_pinned(portable_checkpoint.checkpoint.as_ref().unwrap()).unwrap();
        assert_eq!(saved.training_math, PortableV1);
        // A command runs a learner or opponent checkpoint only under its own math.
        for (learner, opponent, math, name) in [
            (&portable_checkpoint, None, PlatformLibm, "learner-platform"),
            (&platform_checkpoint, None, PortableV1, "learner-portable"),
            (
                &source,
                Some(&portable_checkpoint),
                PlatformLibm,
                "opponent-platform",
            ),
            (
                &source,
                Some(&platform_checkpoint),
                PortableV1,
                "opponent-portable",
            ),
        ] {
            let error = collect(learner, opponent, math, name).unwrap_err();
            assert!(
                error.contains("checkpoint training math differs from the command's"),
                "{name}: {error}"
            );
        }
        let continued = collect(
            &portable_checkpoint,
            Some(&portable_checkpoint),
            PortableV1,
            "collect-continued",
        )
        .unwrap();
        assert_eq!(continued["training_math"], "portable-math-v1");
        let (policy, _) =
            load_expanded_inference_bound_v1(&portable_checkpoint, PortableV1).unwrap();
        assert_eq!(policy.training_math_v1(), PortableV1);
        // Readers that bind no math refuse a portable checkpoint.
        let Err(error) = load_expanded_inference_v1(&portable_checkpoint) else {
            panic!("a reader without a math loaded a portable checkpoint");
        };
        assert!(error.contains("portable-math-v1"), "{error}");
        let Err(error) = load_ordinary_bo3_parent_v1(&portable_checkpoint) else {
            panic!("the BO3 transition loaded a portable checkpoint");
        };
        assert!(error.contains("portable training math"), "{error}");
    }

    /// V3 must reject `fixed_partition_4` with a clear error, before any
    /// game is even collected: the imported/frozen V3 path cannot change via
    /// this config.
    #[test]
    fn ordinary_trainer_v3_update_rejects_fixed_partition_backward() {
        let error = run_ordinary_two_iteration_fixture_v1(
            crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V3,
            "v3-rejects-fixed-partition",
            |_parameters| {},
            [list("Affinity"), list("Terror")],
            UpdateBackwardExecutionV1::FixedPartition4,
            ExpandedUpdateBackendV1::Cpu,
            ExpandedLossSelectionV1::default(),
        )
        .unwrap_err();
        assert!(
            error.contains("V4 fresh lineage"),
            "error should clearly explain the V3 rejection: {error}"
        );
    }

    /// V4 must also reject `fixed_partition_4` on the CUDA backend with a
    /// clear error, before any device is touched:
    /// `NativeTrainingNumericalBackendV1::CudaBurnDense` accepts only
    /// `worker_limit == 1` (`accepts_backward_worker_limit_v1`), and
    /// `execute_update_v1` enforces the config-level equivalent of that rule
    /// (`update_backend` must be `Cpu` for any non-`Sequential`
    /// `backward_execution`) ahead of the backend/generation dispatch, after
    /// collection and behavior replay but before any encoded substep is
    /// built or any CPU/CUDA train-step function is called. The assertion
    /// itself does not exercise a real device; this test is gated on the
    /// CUDA feature only because `require_compiled_v1` refuses an
    /// uncompiled `Cuda` backend before this check ever runs, which would
    /// otherwise report a different (also correct, but not this test's
    /// target) error.
    #[test]
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn ordinary_trainer_v4_update_rejects_fixed_partition_backward_on_cuda() {
        let error = run_ordinary_two_iteration_fixture_v1(
            crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
            "v4-cuda-rejects-fixed-partition",
            |_parameters| {},
            [list("Affinity"), list("Terror")],
            UpdateBackwardExecutionV1::FixedPartition4,
            ExpandedUpdateBackendV1::Cuda { device_ordinal: 1 },
            ExpandedLossSelectionV1::default(),
        )
        .unwrap_err();
        assert!(
            error.contains("fixed-partition backward requires the CPU update backend"),
            "error should clearly explain the CUDA rejection: {error}"
        );
    }

    // ------------------------------------------------------------------
    // CUDA V4 arm: completion/restoration, per-device determinism (one
    // process and across processes), and a pinned golden. All three
    // require the real GPU1 and are `#[ignore]`d; run explicitly with:
    // cargo test --release --features experimental-burn-net8-packed-cuda-v1
    //   -- --ignored --test-threads=1
    //   expanded_deck_training_v1::tests::ordinary_trainer_two_iteration_v4_fixture_cuda
    // ------------------------------------------------------------------

    /// Device selection reuses exactly the mechanism the V3 CUDA path
    /// already uses: `ExpandedUpdateBackendV1::Cuda { device_ordinal }`,
    /// the same config value `execute_update_v1` matches on and
    /// `train_step_cuda_feature_transfer_v3`/`_v4` take directly. That
    /// mechanism has no built-in default device (the enum's `#[default]`
    /// variant is `Cpu`, and `device_ordinal` carries no
    /// `#[serde(default)]`), so a caller must always name a device
    /// explicitly; this constant is this test module's one explicit
    /// choice, not a new default added anywhere in production code. Device
    /// ordinal 1 is the RTX 3050 on this machine; ordinal 0 is the RTX
    /// 4070 SUPER GUI device and stays out of scope for training.
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    const V4_CUDA_DEVICE_ORDINAL_V1: usize = 1;

    /// Refreshed from the current-rules merge-preparation witness at
    /// bba7779a, GPU1 (RTX 3050, driver 596.36), 2026-10-01, through
    /// the real `execute_v1`/`execute_update_v1` production path.
    /// See docs/reports/pr112_merge_readiness_v1/cuda_ordinary_witness_bba7779a.json.
    /// Deliberately NOT equal to
    /// `ordinary_trainer_two_iteration_v4_fixture_stamps_v4_and_restores_cleanly`'s
    /// platform-specific CPU-sequential pin:
    /// CUDA is tolerance-bounded against the CPU reference and run-to-run
    /// bit-deterministic on one device, but never bit-identical to the CPU
    /// identities (`CUDA_BURN_DENSE_NUMERICAL_BACKEND_IDENTITY_V1`'s own
    /// doc comment; already the case for the existing V3 CUDA backend).
    /// This difference is by design, not a defect; the `assert_ne!` below
    /// makes that an explicit, checked property rather than only prose.
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    const V4_CUDA_GOLDEN_STATE_SHA256_V1: &str =
        "b3ec22aa8823e6e51d30acdac6b69883eb4a737eb57b55f0b7e2405d26242892";

    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn run_v4_cuda_fixture_v1(label: &str) -> (String, String, String) {
        run_ordinary_two_iteration_fixture_v1(
            crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
            label,
            |_parameters| {},
            [list("Affinity"), list("Terror")],
            UpdateBackwardExecutionV1::Sequential,
            ExpandedUpdateBackendV1::Cuda {
                device_ordinal: V4_CUDA_DEVICE_ORDINAL_V1,
            },
            ExpandedLossSelectionV1::default(),
        )
        .unwrap()
    }

    /// The V4 two-iteration ordinary-trainer fixture completes and
    /// restores on the CUDA backend: `run_ordinary_two_iteration_fixture_v1`
    /// only returns `Ok` if `execute_update_v1`'s own internal readback
    /// (`initialize(&resumed_source)` plus a state-hash equality check,
    /// exercised after each of the two iterations) succeeded, exactly the
    /// same proof the CPU-sequential and CPU-fixed-partition-4 siblings
    /// above rely on.
    #[test]
    #[ignore = "requires the real GPU1 (RTX 3050); explicit GPU execution only"]
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn ordinary_trainer_two_iteration_v4_fixture_cuda_stamps_v4_and_restores_cleanly() {
        let (contract, encoding, state) = run_v4_cuda_fixture_v1("v4-cuda-golden");
        assert_eq!(contract, FEATURE_CONTRACT_DIGEST_V4);
        assert_eq!(encoding, FEATURE_ENCODING_DIGEST_V4);
        assert_ne!(
            state, ORDINARY_SEQUENTIAL_STATE_SHA256_V1,
            "CUDA differs from CPU sequential by design (tolerance-bounded, never bit-identical); \
             an exact match here would itself be suspicious"
        );
        assert_eq!(
            state, V4_CUDA_GOLDEN_STATE_SHA256_V1,
            "the V4 CUDA ordinary-trainer path over real constructed decks must stay reproducible"
        );
    }

    /// Bit-identical final state across two consecutive runs of the V4
    /// fixture on CUDA in the same process (fresh model/state each run,
    /// same seeds/decks/device; only the output directories differ).
    #[test]
    #[ignore = "requires the real GPU1 (RTX 3050); explicit GPU execution only"]
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn ordinary_trainer_two_iteration_v4_fixture_cuda_is_bit_identical_across_two_runs_in_one_process(
    ) {
        let (contract_a, encoding_a, state_a) = run_v4_cuda_fixture_v1("v4-cuda-det-inprocess-a");
        let (contract_b, encoding_b, state_b) = run_v4_cuda_fixture_v1("v4-cuda-det-inprocess-b");
        assert_eq!(contract_a, FEATURE_CONTRACT_DIGEST_V4);
        assert_eq!(encoding_a, FEATURE_ENCODING_DIGEST_V4);
        assert_eq!(contract_b, FEATURE_CONTRACT_DIGEST_V4);
        assert_eq!(encoding_b, FEATURE_ENCODING_DIGEST_V4);
        assert_eq!(
            state_a, state_b,
            "two consecutive CUDA V4 updates in one process must be bit-identical"
        );
        assert_eq!(state_a, V4_CUDA_GOLDEN_STATE_SHA256_V1);
    }

    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    const V4_CUDA_SUBPROCESS_MARKER_ENV_V1: &str = "MTG_KERNEL_V4_CUDA_DETERMINISM_SUBPROCESS_V1";
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    const V4_CUDA_SUBPROCESS_HASH_PREFIX_V1: &str = "MTG_KERNEL_V4_CUDA_STATE_SHA256_V1=";

    /// Bit-identical final state across two separate OS processes on the
    /// same device (GPU1, RTX 3050): spawns the compiled test binary
    /// itself twice (`std::env::current_exe()`), each invocation selecting
    /// only the one-shot worker test below via `--exact`, mirroring
    /// `native_forward_determinism_probe_v1::tests::forward_probe_subprocess_worker_v1`'s
    /// established pattern for this crate.
    #[test]
    #[ignore = "requires the real GPU1 (RTX 3050); explicit GPU execution only"]
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn ordinary_trainer_two_iteration_v4_fixture_cuda_is_bit_identical_across_two_processes() {
        let exe = std::env::current_exe().expect("current_exe must resolve for the test binary");
        let mut hashes = Vec::with_capacity(2);
        for attempt in 0..2u32 {
            let output = std::process::Command::new(&exe)
                .arg("--ignored")
                .arg("--exact")
                .arg("--nocapture")
                .arg(
                    "expanded_deck_training_v1::tests::\
                     ordinary_trainer_two_iteration_v4_fixture_cuda_subprocess_worker_v1",
                )
                .env(V4_CUDA_SUBPROCESS_MARKER_ENV_V1, "1")
                .output()
                .expect("subprocess spawn must succeed");
            assert!(
                output.status.success(),
                "subprocess {attempt} exited non-zero: stdout={} stderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let stdout = String::from_utf8_lossy(&output.stdout);
            let hash_line = stdout
                .lines()
                .find(|line| line.starts_with(V4_CUDA_SUBPROCESS_HASH_PREFIX_V1))
                .unwrap_or_else(|| {
                    panic!("subprocess {attempt} printed no hash line; stdout was: {stdout}")
                });
            hashes.push(hash_line[V4_CUDA_SUBPROCESS_HASH_PREFIX_V1.len()..].to_owned());
        }
        assert_eq!(
            hashes[0], hashes[1],
            "two separate OS processes on the same device (GPU1, RTX 3050) must be bit-identical"
        );
        assert_eq!(hashes[0], V4_CUDA_GOLDEN_STATE_SHA256_V1);
    }

    /// One-shot worker invoked as a subprocess by
    /// `ordinary_trainer_two_iteration_v4_fixture_cuda_is_bit_identical_across_two_processes`.
    /// Not a real assertion test on its own. Left `#[ignore]`d and gated on
    /// the marker env var so a normal `--ignored` sweep does not also run
    /// this as an unselected duplicate measurement; only meant to be
    /// invoked with `--exact`.
    #[test]
    #[ignore = "subprocess worker for ordinary_trainer_two_iteration_v4_fixture_cuda_is_bit_identical_across_two_processes; do not run directly"]
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn ordinary_trainer_two_iteration_v4_fixture_cuda_subprocess_worker_v1() {
        if std::env::var_os(V4_CUDA_SUBPROCESS_MARKER_ENV_V1).is_none() {
            panic!(
                "this test is a subprocess worker; run it via \
                 ordinary_trainer_two_iteration_v4_fixture_cuda_is_bit_identical_across_two_processes"
            );
        }
        let (contract, encoding, state) = run_v4_cuda_fixture_v1("v4-cuda-det-subprocess");
        assert_eq!(contract, FEATURE_CONTRACT_DIGEST_V4);
        assert_eq!(encoding, FEATURE_ENCODING_DIGEST_V4);
        // Serial libtest writes its test-name prefix without a newline.
        // Keep the worker marker on its own line for the strict parent reader.
        println!("\n{V4_CUDA_SUBPROCESS_HASH_PREFIX_V1}{state}");
    }

    // --- Task 3 (`TRAINING-SIGNAL-DESIGN-001.md` section 5): new hermetic
    // two-iteration fixtures for `gae_advantage_value/v1`, CPU and CUDA,
    // built on `run_ordinary_two_iteration_fixture_v1` exactly as directed,
    // including its own determinism check mirroring the V4 CUDA pair above.
    // Pre-registered constants (the lead's decision; not tuned against any
    // read): gamma 1.0, lambda 0.9, entropy_coefficient 0.0.

    fn gae_loss_selection_v1() -> ExpandedLossSelectionV1 {
        ExpandedLossSelectionV1::GaeAdvantageValueV1 {
            gamma: 1.0,
            lambda: 0.9,
            entropy_coefficient: 0.0,
            pregame_advantage: PregameAdvantageV1::default(),
            pregame_announcement_step_scale: None,
        }
    }

    /// Line (b) head-only mask (`line-b-head-only-mask-v1`) through the real
    /// Collect and Update commands with the production GAE loss on real
    /// games: after every one of four updates each frozen tensor's parameter
    /// and both Adam moments are byte-identical to the initial state, the
    /// receipt repeats the initial frozen digest, the Adam age advances once
    /// per update, the gauge keeps its anchor, and all seven head tensors
    /// move. The play policy's copied embedding table is unchanged. Without
    /// the mask the same schedule moves the trunk (power check).
    #[test]
    fn line_b_head_only_mask_freezes_trunk_bytes_across_real_updates() {
        assert_line_b_mask_fixture_v1("cpu", ExpandedUpdateBackendV1::Cpu);
    }

    /// The same four-update mask fixture through the production CUDA bridge
    /// on device 1: the restore runs after the device step and the next step
    /// re-imports the restored host snapshot.
    #[test]
    #[ignore = "requires the real GPU1 (RTX 3050); explicit GPU execution only"]
    fn line_b_head_only_mask_freezes_trunk_bytes_across_real_cuda_updates() {
        assert_line_b_mask_fixture_v1("cuda", ExpandedUpdateBackendV1::Cuda { device_ordinal: 1 });
    }

    fn assert_line_b_mask_fixture_v1(backend_label: &str, update_backend: ExpandedUpdateBackendV1) {
        let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4;
        let run = |label: &str, line_b: Option<LineBUpdateOptionsV1>, updates: u64| {
            let root = std::env::temp_dir().join(format!(
                "line-b-mask-{backend_label}-{label}-{}",
                std::process::id()
            ));
            let source_struct =
                fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
                    &root.join("source"),
                    feature_identity,
                    |_parameters| {},
                );
            let descriptor_path = root.join("descriptor.json");
            let descriptor_bytes = serde_json::to_vec(&source_struct).unwrap();
            std::fs::write(&descriptor_path, &descriptor_bytes).unwrap();
            let mut source = ExpandedModelSourceV1 {
                play_import: PinnedFileV1 {
                    path: descriptor_path.canonicalize().unwrap(),
                    sha256: sha(&descriptor_bytes),
                },
                feature_transfer: FrozenPlayObservationTransferV3 {
                    expected_feature_contract_digest: feature_identity
                        .feature_contract_digest
                        .into(),
                    expected_feature_encoding_digest: feature_identity
                        .feature_encoding_digest
                        .into(),
                },
                checkpoint: None,
                s_learner: None,
                w_learner: None,
            };
            let initial_source = source.clone();
            let decks = [list("Affinity"), list("Terror")];
            let mut outputs = Vec::new();
            for iteration in 0..updates {
                let episode = ExpandedEpisodeV1 {
                    id: format!("line-b-mask-{label}-{iteration}"),
                    seed: 2_026_092_711 + iteration,
                    starting_player: (iteration % 2) as u8,
                    learner_seat: 0,
                    opponent: None,
                    opponent_search: None,
                    opponent_kind: None,
                    registered: decks.clone(),
                    selected: decks.clone(),
                    postboard: false,
                    max_physical_decisions: 100_000,
                    max_policy_steps: 1_000_000,
                    runtime_rules: None,
                    reset: None,
                    opening: None,
                    mulligan_modes: None,
                    london_keep_offset: None,
                    priority_windows: None,
                    priority_pass_offset: None,
                };
                let collected = execute_v1(ExpandedTrainingCommandV1::Collect {
                    source: source.clone(),
                    episodes: vec![episode],
                    max_non_natural_episode_fraction: 0.0,
                    collection_sampler: CollectionSamplerV1::Legacy,
                    training_math: TrainingMathV1::PlatformLibm,
                    ex1: None,
                    output_directory: root.join(format!("collect-{iteration}")),
                })
                .unwrap();
                let receipt = execute_v1(ExpandedTrainingCommandV1::Update {
                    source: source.clone(),
                    trajectories: serde_json::from_value(collected["trajectories"].clone())
                        .unwrap(),
                    learning_rate: 0.0003,
                    value_coefficient: 0.5,
                    update_backend,
                    update_backward_execution: UpdateBackwardExecutionV1::Sequential,
                    loss_selection: gae_loss_selection_v1(),
                    line_b: line_b.clone(),
                    training_math: TrainingMathV1::PlatformLibm,
                    record_format: crate::expanded_deck_training_v1::CheckpointRecordFormatV1::V1,
                    output_directory: root.join(format!("update-{iteration}")),
                })
                .unwrap();
                let pin: PinnedFileV1 =
                    serde_json::from_value(receipt["checkpoint"].clone()).unwrap();
                let checkpoint: ExpandedCheckpointV1 = read_pinned(&pin).unwrap();
                source.checkpoint = Some(pin);
                outputs.push((checkpoint, receipt));
            }
            (initial_source, source, outputs)
        };
        let bits_of = |tensors: &[NativeNamedParameterV1]| -> Vec<Vec<u32>> {
            tensors.iter().map(|t| bits(&t.values)).collect()
        };
        let saved_bits = |tensors: &[ParameterBitsV1]| -> Vec<Vec<u32>> {
            tensors.iter().map(|t| t.values.clone()).collect()
        };
        let options = LineBUpdateOptionsV1 {
            optimizer_mask: OptimizerMaskV1::LineBHeadOnlyV1,
            teacher: None,
        };
        let (initial_source, final_source, masked) = run("masked", Some(options), 4);
        let (initial_policy, initial_state) = initialize(&initial_source).unwrap();
        let initial = initial_state.snapshot_v1().unwrap();
        let mask = HeadOnlyMaskV1::for_snapshot_v1(&initial).unwrap();
        let initial_frozen = line_b_frozen_sha256_v1(&initial_source).unwrap();
        let (initial_parameters, initial_first, initial_second) = (
            bits_of(&initial.parameters),
            bits_of(&initial.first_moments),
            bits_of(&initial.second_moments),
        );
        for (update, (checkpoint, receipt)) in masked.iter().enumerate() {
            assert_eq!(checkpoint.adam_step, initial.adam_step + update as u64 + 1);
            assert_eq!(
                checkpoint.scorer_bias_anchor_bits,
                initial.scorer_bias_anchor_bits
            );
            assert_eq!(
                receipt["line_b"]["optimizer_mask"],
                HEAD_ONLY_MASK_VERSION_V1
            );
            assert_eq!(
                receipt["line_b"]["frozen_tensor_sha256"],
                initial_frozen.as_str()
            );
            let (parameters, first, second) = (
                saved_bits(&checkpoint.parameters),
                saved_bits(&checkpoint.first_moments),
                saved_bits(&checkpoint.second_moments),
            );
            for index in 0..initial_parameters.len() {
                if mask.is_trainable_v1(index) {
                    continue;
                }
                assert_eq!(
                    parameters[index], initial_parameters[index],
                    "update {update}"
                );
                assert_eq!(first[index], initial_first[index], "update {update}");
                assert_eq!(second[index], initial_second[index], "update {update}");
            }
        }
        let last = saved_bits(&masked.last().unwrap().0.parameters);
        let moved = (0..initial_parameters.len())
            .filter(|&index| mask.is_trainable_v1(index))
            .filter(|&index| last[index] != initial_parameters[index])
            .count();
        assert_eq!(moved, 7, "every head tensor must move on this fixture");
        let (final_policy, _) = initialize(&final_source).unwrap();
        assert_eq!(
            final_policy
                .actual_model_identity_v1()
                .embedding_table_sha256,
            initial_policy
                .actual_model_identity_v1()
                .embedding_table_sha256
        );
        let (_, _, unmasked) = run("unmasked", None, 2);
        assert!(unmasked
            .iter()
            .all(|(_, receipt)| receipt.get("line_b").is_none()));
        let trunk = saved_bits(&unmasked.last().unwrap().0.parameters);
        assert!(
            (0..initial_parameters.len())
                .filter(|&index| !mask.is_trainable_v1(index))
                .any(|index| trunk[index] != initial_parameters[index]),
            "without the mask the same schedule must move the trunk"
        );
    }

    /// Line (b) root selection on one real self-play game: the replayed root
    /// is the minimum-rank eligible learner decision, repeats exactly, moves
    /// with the root seed, and an altered trajectory fails the replay.
    #[test]
    fn line_b_root_selection_replays_a_real_game_and_takes_the_minimum_rank() {
        use line_b_root_selection_v1::{
            line_b_learner_row_v1, line_b_root_eligible_v1, line_b_root_rank_v1,
            select_line_b_root_v1,
        };
        let mut policy = FrozenPlayPolicyV1::training_fixture_v4();
        let learner = test_behavior(&policy, false);
        let registered =
            crate::sideboard::checked_in_pauper_registered_deck_by_id_v1("Burn").unwrap();
        let deck = ExpandedDeckListV1 {
            label: "Burn".into(),
            mainboard: registered.registered_configuration().mainboard().to_vec(),
            sideboard: registered.registered_configuration().sideboard().to_vec(),
        };
        let episode = ExpandedEpisodeV1 {
            id: "line-b-root-fixture".into(),
            seed: 2_026_092_701,
            starting_player: 1,
            learner_seat: 0,
            opponent: None,
            opponent_search: None,
            opponent_kind: None,
            registered: [deck.clone(), deck.clone()],
            selected: [deck.clone(), deck],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, None, &episode).unwrap();

        // Independent replay: the visible key of every eligible decision.
        let configs = trajectory.episode.configurations().unwrap();
        let mut session = episode_session_v1(&trajectory.episode, &configs).unwrap();
        let mut eligible = Vec::new();
        for (index, row) in trajectory.decisions.iter().enumerate() {
            let FastActorResponseV1::Decision(d) = session.current_response() else {
                panic!("replay ended early");
            };
            if line_b_root_eligible_v1(&d, line_b_learner_row_v1(&trajectory.episode, row.actor)) {
                let key = session.kernel_search_visible_key_v4(0).unwrap();
                eligible.push((key, d.physical_decision_id, index));
            }
            session.step(d.episode_id, d.step, row.selected).unwrap();
        }
        assert!(
            eligible.len() >= 8,
            "fixture needs several eligible decisions"
        );
        let mut chosen = std::collections::BTreeSet::new();
        for root_seed in 11_u64..=18 {
            let root = select_line_b_root_v1(&trajectory, root_seed)
                .unwrap()
                .expect("the fixture has eligible roots");
            let minimum = eligible
                .iter()
                .map(|(key, id, index)| (line_b_root_rank_v1(root_seed, key), *id, *index))
                .min()
                .unwrap();
            assert_eq!(
                (root.rank, root.physical_decision_id, root.decision_index),
                minimum
            );
            assert_eq!(root.eligible_decisions, eligible.len());
            let row = &trajectory.decisions[root.decision_index];
            let FastActorResponseV1::Decision(d) = root.session.current_response() else {
                panic!("the root session must be live at the root decision");
            };
            assert_eq!(
                (d.step, d.physical_decision_id, root.actor),
                (row.step, row.physical_decision_id, row.actor)
            );
            assert_eq!(
                root.session.kernel_search_visible_key_v4(0).unwrap(),
                root.visible_key
            );
            // A fresh fork of the collection policy scores the replayed root
            // exactly as collection did: the rollouts can start from it.
            let mut fork = policy.fork_for_collection_v3().unwrap();
            fork.reset_sampling_v1([0, 0]);
            let scores = fork.score_fast_session_v1(&root.session).unwrap();
            assert_eq!(bits(&scores.logits), row.logits);
            assert_eq!(scores.value.to_bits(), row.value);
            chosen.insert(root.decision_index);
        }
        assert!(chosen.len() >= 2, "the root seed must move the root");
        let first = select_line_b_root_v1(&trajectory, 11).unwrap().unwrap();
        let again = select_line_b_root_v1(&trajectory, 11).unwrap().unwrap();
        assert_eq!(
            (
                first.decision_index,
                first.rank,
                first.session.diagnostic_state_hash()
            ),
            (
                again.decision_index,
                again.rank,
                again.session.diagnostic_state_hash()
            )
        );

        // Altered trajectories fail the replay instead of yielding a root.
        let mut truncated = trajectory.clone();
        truncated.decisions.pop();
        assert!(select_line_b_root_v1(&truncated, 11).is_err());
        let mut reseeded = trajectory.clone();
        reseeded.episode.seed ^= 1;
        assert!(select_line_b_root_v1(&reseeded, 11).is_err());
        let mut widened = trajectory.clone();
        widened.decisions[0].logits.push(0);
        assert!(select_line_b_root_v1(&widened, 11).is_err());

        // Learner rows: both seats in self-play, only the learner seat otherwise.
        assert!(line_b_learner_row_v1(&episode, 0) && line_b_learner_row_v1(&episode, 1));
        let against = ExpandedEpisodeV1 {
            opponent: Some(test_behavior(&policy, true).source),
            learner_seat: 1,
            ..episode.clone()
        };
        assert!(!line_b_learner_row_v1(&against, 0) && line_b_learner_row_v1(&against, 1));
    }

    /// One real self-play game (Burn mirror, fixture V4 policy) collected
    /// with the line (b) unclamped learner sampler.
    fn line_b_operator_fixture_v1() -> (FrozenPlayPolicyV1, ExpandedTrajectoryV1) {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v4();
        policy.enable_unclamped_collection_sampler_v1();
        let learner = test_behavior(&policy, false);
        let registered =
            crate::sideboard::checked_in_pauper_registered_deck_by_id_v1("Burn").unwrap();
        let deck = ExpandedDeckListV1 {
            label: "Burn".into(),
            mainboard: registered.registered_configuration().mainboard().to_vec(),
            sideboard: registered.registered_configuration().sideboard().to_vec(),
        };
        let episode = ExpandedEpisodeV1 {
            id: "line-b-operator-fixture".into(),
            seed: 2_026_092_702,
            starting_player: 0,
            learner_seat: 0,
            opponent: None,
            opponent_search: None,
            opponent_kind: None,
            registered: [deck.clone(), deck.clone()],
            selected: [deck.clone(), deck],
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let trajectory = collect_episode(&mut policy, &learner, None, &episode).unwrap();
        assert_eq!(
            trajectory.learner_sampler.as_deref(),
            Some(UNCLAMPED_SOFTMAX_SAMPLER_VERSION_V1)
        );
        (policy, trajectory)
    }

    fn line_b_root_input_v1<'a>(
        root: &'a line_b_root_selection_v1::LineBRootV1,
        policy: &'a FrozenPlayPolicyV1,
        teacher_seed: u64,
        learner_sampler: Option<&'static str>,
    ) -> line_b_teacher_operator_v1::LineBTeacherRootInputV1<'a> {
        line_b_teacher_operator_v1::LineBTeacherRootInputV1 {
            root,
            teacher_seed,
            learner_sampler,
            policies: line_b_teacher_operator_v1::LineBRolloutPoliciesV1 {
                student: policy,
                opponent: None,
                learner_seat: 0,
            },
        }
    }

    /// Line (b) rollouts from the replayed root of the fixture game: no
    /// defect in the census, records identical for one and three workers,
    /// fork reuse equal to brand-new forks, the teacher seed changes the
    /// records, and a legacy-sampler trajectory is refused.
    #[test]
    fn line_b_teacher_rollouts_are_worker_invariant_fresh_and_seeded() {
        use line_b_root_selection_v1::select_line_b_root_v1;
        use line_b_teacher_operator_v1::{
            line_b_rollout_with_new_forks_v1, line_b_root_status_v1, line_b_teacher_rollouts_v1,
            LineBRolloutOutcomeV1, LineBRootStatusV1,
        };
        let (policy, trajectory) = line_b_operator_fixture_v1();
        let root = select_line_b_root_v1(&trajectory, 11)
            .unwrap()
            .expect("the fixture has eligible roots");
        let unclamped = Some(UNCLAMPED_SOFTMAX_SAMPLER_VERSION_V1);
        let input = |seed: u64, sampler| line_b_root_input_v1(&root, &policy, seed, sampler);
        let rollouts = 2_u32;
        let width = trajectory.decisions[root.decision_index].logits.len() as u32;
        let serial = line_b_teacher_rollouts_v1(&[input(21, unclamped)], rollouts, 1).unwrap();
        assert_eq!(serial.len(), 1);
        let records = &serial[0];
        assert_eq!(records.len(), (rollouts * width) as usize);
        for (index, record) in records.iter().enumerate() {
            let index = index as u32;
            assert_eq!(
                (record.ordinal, record.action),
                (index / width, index % width)
            );
            assert!(
                !matches!(record.outcome, LineBRolloutOutcomeV1::Defect(_)),
                "defect in the census: {record:?}"
            );
        }
        assert_eq!(
            line_b_teacher_rollouts_v1(&[input(21, unclamped)], rollouts, 3).unwrap(),
            serial
        );
        // The ordinal's last action ran on the most reused fork pair.
        for ordinal in 0..rollouts {
            let index = (ordinal * width + width - 1) as usize;
            assert_eq!(
                line_b_rollout_with_new_forks_v1(&input(21, unclamped), ordinal, width - 1)
                    .unwrap(),
                records[index]
            );
        }
        let reseeded = line_b_teacher_rollouts_v1(&[input(22, unclamped)], 1, 1).unwrap();
        assert_ne!(
            reseeded[0].as_slice(),
            &records[..width as usize],
            "the teacher seed must change the rollouts"
        );
        assert!(line_b_teacher_rollouts_v1(&[input(21, None)], rollouts, 1).is_err());
        let logits: Vec<f32> = trajectory.decisions[root.decision_index]
            .logits
            .iter()
            .map(|bits| f32::from_bits(*bits))
            .collect();
        match line_b_root_status_v1(records, rollouts, &logits, 0.25).unwrap() {
            LineBRootStatusV1::Complete {
                mean_returns,
                log_target,
            } => {
                assert_eq!(mean_returns.len(), width as usize);
                assert_eq!(log_target.len(), width as usize);
                assert!(mean_returns
                    .iter()
                    .all(|m| [-1.0, -0.5, 0.0, 0.5, 1.0].contains(m)));
            }
            LineBRootStatusV1::Censored { censored_rollouts } => assert!(censored_rollouts > 0),
        }
    }

    /// Fable change 5, construction stated. Root pairs in one actor
    /// information set that hold the same (object id, card) objects give
    /// byte-identical rollout records: a FutureChanceV3 redeterminized clone
    /// of the root (hidden hand and library placement and engine randomness
    /// all differ), the root with an unobserved library reversed, and the
    /// root with its engine randomness replaced. The Legacy sample mode keeps
    /// the true engine randomness, so the replaced-randomness pair must
    /// differ there (power).
    #[test]
    fn line_b_teacher_rollouts_are_invariant_to_hidden_placement_and_engine_rng() {
        use crate::rl_session::V4SearchSampleMode;
        use line_b_root_selection_v1::{select_line_b_root_v1, LineBRootV1};
        use line_b_teacher_operator_v1::line_b_teacher_rollouts_mode_v1;
        let (policy, trajectory) = line_b_operator_fixture_v1();
        let root = select_line_b_root_v1(&trajectory, 11).unwrap().unwrap();
        let unclamped = Some(UNCLAMPED_SOFTMAX_SAMPLER_VERSION_V1);
        let run = |root: &LineBRootV1, mode: V4SearchSampleMode| {
            line_b_teacher_rollouts_mode_v1(
                &[line_b_root_input_v1(root, &policy, 21, unclamped)],
                1,
                1,
                mode,
            )
            .unwrap()
        };
        let base = run(&root, V4SearchSampleMode::FutureChanceV3);
        let mut pairs = vec![
            (
                "redeterminized clone",
                root.session
                    .kernel_search_redeterminized_clone_mode_v4(
                        0x5eed,
                        V4SearchSampleMode::FutureChanceV3,
                    )
                    .unwrap(),
            ),
            (
                "engine randomness",
                root.session
                    .diagnostic_certificate_perturbed_clone_v1(None, true)
                    .unwrap(),
            ),
        ];
        for owner in 0..2 {
            if let Ok(session) = root
                .session
                .diagnostic_certificate_perturbed_clone_v1(Some(owner), false)
            {
                pairs.push(("library order", session));
            }
        }
        assert!(
            pairs.len() >= 3,
            "the fixture root needs an unobserved library"
        );
        for (label, session) in pairs {
            assert_ne!(
                session.diagnostic_state_hash(),
                root.session.diagnostic_state_hash(),
                "{label}"
            );
            assert_eq!(
                session.kernel_search_visible_key_v4(0).unwrap(),
                root.visible_key,
                "{label}"
            );
            let other = LineBRootV1 {
                session,
                ..root.clone()
            };
            assert_eq!(
                run(&other, V4SearchSampleMode::FutureChanceV3),
                base,
                "{label}"
            );
        }
        let replaced = LineBRootV1 {
            session: root
                .session
                .diagnostic_certificate_perturbed_clone_v1(None, true)
                .unwrap(),
            ..root.clone()
        };
        assert_ne!(
            run(&replaced, V4SearchSampleMode::Legacy),
            run(&root, V4SearchSampleMode::Legacy),
            "Legacy keeps the true engine randomness"
        );
    }

    /// Fable change 5c, distribution level; statistic and bound declared
    /// before any run. A different-shuffle partner of the fixture root (the
    /// card identities of two unseen opponent objects exchanged: the same
    /// actor information set, another (object id, card) assignment) gives
    /// different worlds at a fixed seed and the same distribution over seeds.
    /// Statistic: the card on top of the opponent's library in the
    /// FutureChanceV3 world, 400 seeds per root from disjoint ranges; the
    /// total variation distance between the two empirical distributions must
    /// be at most 0.2 (about five standard deviations above its null mean for
    /// a Burn library). Power: a partner whose unseen opponent objects all
    /// hold one card must exceed the bound.
    #[test]
    fn line_b_teacher_worlds_of_different_shuffles_agree_in_distribution() {
        use crate::rl_session::{FastActorSessionV1, V4SearchSampleMode};
        use line_b_root_selection_v1::select_line_b_root_v1;
        use std::collections::BTreeMap;
        let (_, trajectory) = line_b_operator_fixture_v1();
        let root = select_line_b_root_v1(&trajectory, 11).unwrap().unwrap();
        let (actor, opponent) = (PlayerId(root.actor), PlayerId(1 - root.actor));
        let partner = root
            .session
            .diagnostic_exchanged_unseen_cards_clone_v1(actor, opponent)
            .unwrap();
        assert_eq!(
            partner.kernel_search_visible_key_v4(0).unwrap(),
            root.visible_key
        );
        assert_ne!(
            partner.diagnostic_state_hash(),
            root.session.diagnostic_state_hash()
        );
        let uniform = root
            .session
            .diagnostic_uniform_unseen_cards_clone_v1(actor, opponent)
            .unwrap();
        let world = |session: &FastActorSessionV1, seed: u64| {
            session
                .kernel_search_redeterminized_clone_mode_v4(
                    seed,
                    V4SearchSampleMode::FutureChanceV3,
                )
                .unwrap()
        };
        for seed in 0..8 {
            assert_ne!(
                world(&root.session, seed).diagnostic_state_hash(),
                world(&partner, seed).diagnostic_state_hash(),
                "a different shuffle gives a different world at seed {seed}"
            );
        }
        let distribution = |session: &FastActorSessionV1, first: u64| {
            let mut counts = BTreeMap::<Option<u16>, f64>::new();
            for seed in first..first + 400 {
                let top = world(session, seed).diagnostic_library_top_card_v1(opponent);
                *counts.entry(top).or_default() += 1.0 / 400.0;
            }
            counts
        };
        let distance = |a: &BTreeMap<Option<u16>, f64>, b: &BTreeMap<Option<u16>, f64>| {
            let keys: std::collections::BTreeSet<_> = a.keys().chain(b.keys()).collect();
            0.5 * keys
                .into_iter()
                .map(|key| {
                    (a.get(key).copied().unwrap_or(0.0) - b.get(key).copied().unwrap_or(0.0)).abs()
                })
                .sum::<f64>()
        };
        let base = distribution(&root.session, 0);
        assert!(base.len() >= 3, "the statistic needs several cards");
        let shuffled = distance(&base, &distribution(&partner, 10_000));
        let power = distance(&base, &distribution(&uniform, 20_000));
        eprintln!(
            "top-card categories {}; different-shuffle TVD {shuffled:.4}; one-card TVD {power:.4}",
            base.len()
        );
        assert!(shuffled <= 0.2, "different-shuffle TVD {shuffled}");
        assert!(power > 0.2, "one-card TVD {power}");
    }

    /// Line (b) teach step on the fixture game, entered twice: once as a
    /// teacher game and once as a canonical game. The packet's games and
    /// census are identical for one and three workers, the census counts
    /// match the records, and invalid options are refused.
    #[test]
    fn line_b_teach_step_builds_a_worker_invariant_packet() {
        use crate::line_b_teacher_target_v1::LineBDivergenceV1;
        use line_b_teacher_operator_v1::{LineBRolloutOutcomeV1, LineBRootStatusV1};
        use line_b_teacher_packet_v1::{
            line_b_teach_v1, LineBGameSeedsV1, LineBPacketGameV1, LineBTeacherOptionsV1,
            LINE_B_TEACHER_PACKET_SCHEMA_V1,
        };
        let (policy, trajectory) = line_b_operator_fixture_v1();
        let trajectories = [trajectory.clone(), trajectory];
        let options = |workers: usize| LineBTeacherOptionsV1 {
            direction: LineBDivergenceV1::Reverse,
            coefficient: 0.1,
            temperature: 0.25,
            rollouts: 2,
            workers,
            games: vec![
                Some(LineBGameSeedsV1 {
                    root_seed: 11,
                    teacher_seed: 21,
                }),
                None,
            ],
            permuted_control: false,
        };
        let student = "0".repeat(64);
        let serial = line_b_teach_v1(&trajectories, &policy, &student, &options(1)).unwrap();
        let pooled = line_b_teach_v1(&trajectories, &policy, &student, &options(3)).unwrap();
        assert_eq!(serial.games, pooled.games);
        assert_eq!(serial.census, pooled.census);
        // The published bytes too: the packet records no execution setting.
        assert_eq!(
            serde_json::to_vec(&serial).unwrap(),
            serde_json::to_vec(&pooled).unwrap()
        );
        assert!(matches!(
            serial.games[1],
            LineBPacketGameV1::Canonical {
                trajectory_index: 1
            }
        ));
        let LineBPacketGameV1::Root(root) = &serial.games[0] else {
            panic!("the fixture game has an eligible root");
        };
        let width = root.collection_logits.len();
        assert_eq!(root.rollouts.len(), 2 * width);
        let census = &serial.census;
        assert_eq!(
            (census.teacher_games, census.selected_roots, census.rollouts),
            (1, 1, 2 * width)
        );
        assert_eq!(census.complete_roots + census.censored_roots, 1);
        let censored = root
            .rollouts
            .iter()
            .filter(|record| matches!(record.outcome, LineBRolloutOutcomeV1::Censored(_)))
            .count();
        assert_eq!(census.censored_rollouts, censored);
        assert_eq!(
            census.physical_decisions,
            root.rollouts
                .iter()
                .map(|r| r.physical_decisions)
                .sum::<u64>()
        );
        match &root.status {
            LineBRootStatusV1::Complete { log_target, .. } => {
                assert_eq!((census.complete_roots, log_target.len()), (1, width))
            }
            LineBRootStatusV1::Censored { censored_rollouts } => {
                assert_eq!((census.censored_roots, *censored_rollouts), (1, censored))
            }
        }
        let json = serde_json::to_value(&serial).unwrap();
        assert_eq!(json["schema"], LINE_B_TEACHER_PACKET_SCHEMA_V1);
        assert_eq!(json["games"][0]["kind"], "root");
        assert_eq!(json["games"][1]["kind"], "canonical");
        assert_eq!(
            serde_json::to_vec(&serial).unwrap(),
            serde_json::to_vec(
                &line_b_teach_v1(&trajectories, &policy, &student, &options(1)).unwrap()
            )
            .unwrap(),
            "the packet bytes repeat"
        );
        let mut refused = Vec::new();
        let mut short = options(1);
        short.games.pop();
        refused.push(short);
        for change in 0..4 {
            let mut bad = options(1);
            match change {
                0 => bad.rollouts = 0,
                1 => bad.temperature = 0.0,
                2 => bad.coefficient = -1.0,
                _ => bad.workers = 0,
            }
            refused.push(bad);
        }
        for bad in refused {
            assert!(line_b_teach_v1(&trajectories, &policy, &student, &bad).is_err());
        }
    }

    /// Line (b) treatment through the real Collect and Update commands on the
    /// CPU reference: the learner collects with the unclamped sampler; the
    /// update runs the teach step, trains with the auxiliary term, keeps the
    /// frozen digest, and publishes the packet (SHA-256 bound) and the
    /// telemetry. Control, reverse and forward start from the same source and
    /// trajectory; seed entries that do not match the batch are refused.
    #[test]
    fn line_b_teacher_update_publishes_packet_and_telemetry() {
        assert_line_b_teacher_update_v1("cpu", ExpandedUpdateBackendV1::Cpu);
    }

    /// The same treatment updates through the CUDA device-1 path: the
    /// auxiliary term runs on the device and the receipt adds the envelope
    /// (device root-row log-probabilities against the collection softmax).
    #[test]
    #[ignore = "requires the real GPU1 (RTX 3050); explicit GPU execution only"]
    fn line_b_teacher_cuda_update_publishes_packet_telemetry_and_envelope() {
        assert_line_b_teacher_update_v1(
            "cuda",
            ExpandedUpdateBackendV1::Cuda { device_ordinal: 1 },
        );
    }

    /// CPU regression states after the caster-priority correction in b752c044c
    /// (CR 117.3c/117.5). Paired Native235/236 inputs first differ at the actual
    /// off-turn Ward trigger; initial parameters match. Both-seat paid Ward/
    /// Mystic tests also verify native restore and the following priority pass.
    // Exact CPU outputs: Native236 (Windows), CI39598628050 (Linux).
    #[cfg(target_os = "windows")]
    const LINE_B_TEACHER_UPDATE_GOLDEN_CPU_V1: [&str; 2] = [
        "6f8c26c98ed04629736de73f66fda34079e6608c7a42c1e2a4de2dc0fbe0c63e",
        "81a23cc9045ed28b0630ea34f9b4bc379d49faeef120e606d617b8450ad5dcc7",
    ];
    #[cfg(not(target_os = "windows"))]
    const LINE_B_TEACHER_UPDATE_GOLDEN_CPU_V1: [&str; 2] = [
        "edaa78f4aa822d845aacc5cf829577cc832dc64109bbee1574671662f366b3a5",
        "2ffea00f50926f435738cf80c5fabc1e4ad01b991e9c3328471b87f6e6e4b7d5",
    ];
    // Current GPU1 outputs: cuda_teacher_witness_bba7779a.json, 2026-10-01.
    const LINE_B_TEACHER_UPDATE_GOLDEN_CUDA_V1: [&str; 2] = [
        "8c9e77a2bc923c12bd883ef45d9f96eb8efbfe9b3909fdfe8fd8a10d62ad76cd",
        "0f04932d69bcb05687126f9c01c554039c718aefada39abc0e44b219e3566d88",
    ];

    fn assert_line_b_teacher_update_v1(label: &str, update_backend: ExpandedUpdateBackendV1) {
        use crate::line_b_teacher_target_v1::LineBDivergenceV1;
        let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4;
        let root = std::env::temp_dir().join(format!(
            "line-b-teacher-update-{label}-{}",
            std::process::id()
        ));
        let source_struct =
            fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
                &root.join("source"),
                feature_identity,
                |_parameters| {},
            );
        let descriptor_path = root.join("descriptor.json");
        let descriptor_bytes = serde_json::to_vec(&source_struct).unwrap();
        std::fs::write(&descriptor_path, &descriptor_bytes).unwrap();
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: descriptor_path.canonicalize().unwrap(),
                sha256: sha(&descriptor_bytes),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: feature_identity.feature_contract_digest.into(),
                expected_feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let decks = [list("Affinity"), list("Terror")];
        let episode = ExpandedEpisodeV1 {
            id: "line-b-teacher-update".into(),
            seed: 2_026_092_721,
            starting_player: 0,
            learner_seat: 0,
            opponent: None,
            opponent_search: None,
            opponent_kind: None,
            registered: decks.clone(),
            selected: decks.clone(),
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let collected = execute_v1(ExpandedTrainingCommandV1::Collect {
            source: source.clone(),
            episodes: vec![episode],
            max_non_natural_episode_fraction: 0.0,
            collection_sampler: CollectionSamplerV1::UnclampedSoftmaxF64IcdfU53V1,
            training_math: TrainingMathV1::PlatformLibm,
            ex1: None,
            output_directory: root.join("collect"),
        })
        .unwrap();
        let trajectories: Vec<PinnedFileV1> =
            serde_json::from_value(collected["trajectories"].clone()).unwrap();
        let teacher = |direction, games: Vec<Option<LineBGameSeedsV1>>| LineBTeacherOptionsV1 {
            direction,
            coefficient: 0.1,
            temperature: 0.25,
            rollouts: 2,
            workers: 2,
            games,
            permuted_control: true,
        };
        let seeds = || {
            vec![Some(LineBGameSeedsV1 {
                root_seed: 11,
                teacher_seed: 21,
            })]
        };
        let update = |label: &str, teacher: Option<LineBTeacherOptionsV1>| {
            execute_v1(ExpandedTrainingCommandV1::Update {
                source: source.clone(),
                trajectories: trajectories.clone(),
                learning_rate: 0.0003,
                value_coefficient: 0.5,
                update_backend,
                update_backward_execution: UpdateBackwardExecutionV1::Sequential,
                loss_selection: gae_loss_selection_v1(),
                line_b: Some(LineBUpdateOptionsV1 {
                    optimizer_mask: OptimizerMaskV1::LineBHeadOnlyV1,
                    teacher,
                }),
                training_math: TrainingMathV1::PlatformLibm,
                record_format: crate::expanded_deck_training_v1::CheckpointRecordFormatV1::V1,
                output_directory: root.join(format!("update-{label}")),
            })
        };
        let control = update("control", None).unwrap();
        assert!(control["line_b"].get("teacher").is_none());
        let assert_gauge = |receipt: &Value| {
            let gauge = &receipt["line_b"]["scorer_bias_gauge"];
            assert_eq!(gauge["within_bound"], true, "{gauge}");
            assert_eq!(gauge["anchor_preserved"], true, "{gauge}");
        };
        assert_gauge(&control);
        let initial_frozen = line_b_frozen_sha256_v1(&source).unwrap();
        let mut moved = Vec::new();
        let mut checkpoints = Vec::new();
        for (label, direction) in [
            ("reverse", LineBDivergenceV1::Reverse),
            ("forward", LineBDivergenceV1::Forward),
        ] {
            let receipt = update(label, Some(teacher(direction, seeds()))).unwrap();
            assert_eq!(
                receipt["line_b"]["frozen_tensor_sha256"],
                initial_frozen.as_str()
            );
            let taught = &receipt["line_b"]["teacher"];
            let pin: PinnedFileV1 = serde_json::from_value(taught["packet"].clone()).unwrap();
            let bytes = std::fs::read(&pin.path).unwrap();
            assert_eq!(sha(&bytes), pin.sha256);
            let packet: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                packet["options"]["direction"],
                serde_json::to_value(direction).unwrap()
            );
            assert_eq!(taught["census"], packet["census"]);
            assert_eq!(taught["census"]["selected_roots"], 1);
            // Census by learner list (review change 10) sums to the census.
            let by_list = taught["census_by_list"].as_object().unwrap();
            for key in [
                "selected_roots",
                "complete_roots",
                "censored_roots",
                "rollouts",
                "censored_rollouts",
            ] {
                let sum: u64 = by_list.values().map(|row| row[key].as_u64().unwrap()).sum();
                assert_eq!(Some(sum), taught["census"][key].as_u64(), "{key}");
            }
            let telemetry = &taught["telemetry"];
            assert_eq!(telemetry["roots"].as_array().unwrap().len(), 1);
            if matches!(update_backend, ExpandedUpdateBackendV1::Cpu) {
                assert!(taught.get("cuda_envelope").is_none());
            } else {
                let envelope = &taught["cuda_envelope"];
                assert_eq!(envelope["within_bound"], true, "{envelope}");
                assert_eq!(envelope["declared_envelope"], 1e-3, "{envelope}");
                assert_eq!(envelope["within_declared_envelope"], true, "{envelope}");
                assert!(envelope["max_abs_log_probability_discrepancy"]
                    .as_f64()
                    .unwrap()
                    .is_finite());
                // The host refold is binary32 arithmetic on the same logits:
                // rounding-scale on the fixture's small logits.
                let refold = envelope["max_host_refold_abs_discrepancy"]
                    .as_f64()
                    .unwrap();
                assert!(refold.is_finite() && refold < 1e-5, "{envelope}");
                eprintln!("{label} {direction:?} envelope {envelope} telemetry {telemetry}");
            }
            eprintln!(
                "{label} {direction:?} after_state_sha256 {}",
                receipt["after_state_sha256"]
            );
            assert_gauge(&receipt);
            let permuted = &taught["permuted_control"];
            assert_eq!(permuted["backend"], "cpu");
            let auxiliary = telemetry["auxiliary_head_l2"].as_f64().unwrap();
            let root = &telemetry["roots"][0];
            if taught["census"]["complete_roots"] == 1 {
                // A single root is its width's only member: its own target
                // rotated by one action, so a different divergence.
                assert_eq!(permuted["kinds"], json!(["within_root"]));
                assert_ne!(permuted["divergences_before"][0], root["divergence_before"]);
                assert!(permuted["rescore_after"][0].as_f64().unwrap().is_finite());
                assert_ne!(
                    permuted["after_state_sha256"],
                    receipt["after_state_sha256"]
                );
                eprintln!("{label} {direction:?} permuted control {permuted}");
                let before = root["divergence_before"].as_f64().unwrap();
                let rescore_before = root["rescore_before"].as_f64().unwrap();
                let rescore_after = root["rescore_after"].as_f64().unwrap();
                assert_eq!(
                    root["signed_difference"].as_f64().unwrap(),
                    rescore_after - rescore_before
                );
                if matches!(update_backend, ExpandedUpdateBackendV1::Cpu) {
                    // The CPU tape is the recorded collection forward.
                    assert_eq!(rescore_before.to_bits(), before.to_bits());
                } else {
                    assert!((rescore_before - before).abs() < 1e-6);
                }
            } else {
                assert!(root["divergence_before"].is_null());
                assert!(root["rescore_after"].is_null());
                assert_eq!(auxiliary, 0.0);
                assert_eq!(permuted["kinds"], json!([null]));
            }
            moved.push((auxiliary > 0.0, receipt["after_state_sha256"].clone()));
            checkpoints.push(receipt["checkpoint"].clone());
        }
        // Pinned treatment goldens (FABLE-REVIEW-20260927 change 4).
        let goldens = match update_backend {
            ExpandedUpdateBackendV1::Cpu => LINE_B_TEACHER_UPDATE_GOLDEN_CPU_V1,
            ExpandedUpdateBackendV1::Cuda { .. } => LINE_B_TEACHER_UPDATE_GOLDEN_CUDA_V1,
        };
        let observed: Vec<&str> = moved
            .iter()
            .map(|(_, state)| state.as_str().unwrap())
            .collect();
        assert_eq!(
            observed.as_slice(),
            goldens,
            "{label}: pinned line (b) goldens"
        );
        // End-of-run head distance (proposal 12:51) through the command.
        let checkpoint_source = |pin: &Value| ExpandedModelSourceV1 {
            checkpoint: Some(serde_json::from_value(pin.clone()).unwrap()),
            ..source.clone()
        };
        let distance = |treatment: &Value, control_pin: &Value| {
            execute_v1(ExpandedTrainingCommandV1::LineBHeadDistance {
                treatment: checkpoint_source(treatment),
                control: checkpoint_source(control_pin),
            })
            .unwrap()
        };
        let same = distance(&control["checkpoint"], &control["checkpoint"]);
        assert_eq!(same["l2"], 0.0);
        assert_eq!(same["relative_l2"], 0.0);
        let treated = distance(&checkpoints[0], &control["checkpoint"]);
        let (l2, reference) = (
            treated["l2"].as_f64().unwrap(),
            treated["reference_l2"].as_f64().unwrap(),
        );
        assert!(reference > 0.0);
        assert_eq!(treated["relative_l2"].as_f64().unwrap(), l2 / reference);
        if moved[0].0 {
            assert!(l2 > 0.0, "the teacher must move the heads");
        }
        if moved.iter().all(|(nonzero, _)| *nonzero) {
            assert_ne!(
                moved[0].1, control["after_state_sha256"],
                "the teacher must change the update"
            );
            assert_ne!(moved[0].1, moved[1].1, "the directions must differ");
        }
        for games in [Vec::new(), vec![None, None]] {
            assert!(update("refused", Some(teacher(LineBDivergenceV1::Reverse, games))).is_err());
        }
    }

    /// Pinned against the value this exact fixture (same seeds, decks,
    /// learning rate, value coefficient, unmanipulated real weights, CPU
    /// sequential backend) actually produced running it end to end through
    /// the real `execute_v1`/`execute_update_v1` production path, 2026-09-17.
    #[test]
    fn ordinary_trainer_two_iteration_gae_fixture_cpu_state_hash_is_pinned() {
        let (contract, encoding, state) = run_ordinary_two_iteration_fixture_v1(
            crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
            "gae-cpu",
            |_parameters| {},
            [list("Affinity"), list("Terror")],
            UpdateBackwardExecutionV1::Sequential,
            ExpandedUpdateBackendV1::Cpu,
            gae_loss_selection_v1(),
        )
        .unwrap();
        assert_eq!(contract, FEATURE_CONTRACT_DIGEST_V4);
        assert_eq!(encoding, FEATURE_ENCODING_DIGEST_V4);
        assert_eq!(
            state, ORDINARY_GAE_STATE_SHA256_V1,
            "the gae_advantage_value/v1 CPU ordinary-trainer path over real constructed decks \
             must stay reproducible"
        );
    }

    /// Config-driven fixed-partition GAE update, same real fixture: the
    /// Sequential and FixedPartitions backward arms of
    /// `train_step_gae_with_input_config_v1` are both exercised by real
    /// data (not only the synthetic unit fixtures in
    /// `native_policy_train_step_v1::gae_v1::tests`), mirroring the
    /// existing `fixed_partition_4`-vs-`sequential` real-fixture topology
    /// tests above for the unweighted path.
    #[test]
    fn ordinary_trainer_two_iteration_gae_fixture_cpu_fixed_partition_completes() {
        let (contract, encoding, state) = run_ordinary_two_iteration_fixture_v1(
            crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
            "gae-cpu-fixed-partition",
            |_parameters| {},
            [list("Affinity"), list("Terror")],
            UpdateBackwardExecutionV1::FixedPartition4,
            ExpandedUpdateBackendV1::Cpu,
            gae_loss_selection_v1(),
        )
        .unwrap();
        assert_eq!(contract, FEATURE_CONTRACT_DIGEST_V4);
        assert_eq!(encoding, FEATURE_ENCODING_DIGEST_V4);
        assert!(!state.is_empty());
    }

    /// Bit-identical final state across two consecutive runs of the GAE CPU
    /// fixture in the same process (fresh model/state each run, same
    /// seeds/decks; only the output directories differ), mirroring the V4
    /// CUDA in-process determinism check for the CPU GAE path.
    #[test]
    fn ordinary_trainer_two_iteration_gae_fixture_cpu_is_bit_identical_across_two_runs_in_one_process(
    ) {
        let (contract_a, encoding_a, state_a) = run_ordinary_two_iteration_fixture_v1(
            crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
            "gae-cpu-det-inprocess-a",
            |_parameters| {},
            [list("Affinity"), list("Terror")],
            UpdateBackwardExecutionV1::Sequential,
            ExpandedUpdateBackendV1::Cpu,
            gae_loss_selection_v1(),
        )
        .unwrap();
        let (contract_b, encoding_b, state_b) = run_ordinary_two_iteration_fixture_v1(
            crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
            "gae-cpu-det-inprocess-b",
            |_parameters| {},
            [list("Affinity"), list("Terror")],
            UpdateBackwardExecutionV1::Sequential,
            ExpandedUpdateBackendV1::Cpu,
            gae_loss_selection_v1(),
        )
        .unwrap();
        assert_eq!(contract_a, FEATURE_CONTRACT_DIGEST_V4);
        assert_eq!(encoding_a, FEATURE_ENCODING_DIGEST_V4);
        assert_eq!(contract_b, FEATURE_CONTRACT_DIGEST_V4);
        assert_eq!(encoding_b, FEATURE_ENCODING_DIGEST_V4);
        assert_eq!(
            state_a, state_b,
            "two consecutive CPU GAE updates in one process must be bit-identical"
        );
    }

    /// Device ordinal 0 (RTX 4070 SUPER) for this one short GAE CUDA
    /// validation only, by explicit instruction for this task: every other
    /// CUDA fixture in this module deliberately stays on ordinal 1 (see
    /// `V4_CUDA_DEVICE_ORDINAL_V1`'s own doc comment) to avoid the GUI
    /// device; this is a one-off exception, not a new default.
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    const GAE_CUDA_DEVICE_ORDINAL_V1: usize = 0;

    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn run_gae_cuda_fixture_v1(label: &str) -> (String, String, String) {
        run_ordinary_two_iteration_fixture_v1(
            crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
            label,
            |_parameters| {},
            [list("Affinity"), list("Terror")],
            UpdateBackwardExecutionV1::Sequential,
            ExpandedUpdateBackendV1::Cuda {
                device_ordinal: GAE_CUDA_DEVICE_ORDINAL_V1,
            },
            gae_loss_selection_v1(),
        )
        .unwrap()
    }

    /// Pinned against the value this exact fixture actually produced
    /// running it end to end through the real `execute_v1`/
    /// `execute_update_v1` production path, CUDA backend, device ordinal 0,
    /// 2026-09-17. Deliberately not equal to the CPU pin above: CUDA is
    /// tolerance-bounded against the CPU reference and run-to-run
    /// bit-deterministic on one device, but never bit-identical to the CPU
    /// identity, exactly as already established for the unweighted V4 CUDA
    /// path.
    #[test]
    #[ignore = "requires a real GPU; explicit GPU execution only"]
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn ordinary_trainer_two_iteration_gae_fixture_cuda_stamps_and_restores_cleanly() {
        let (contract, encoding, state) = run_gae_cuda_fixture_v1("gae-cuda-golden");
        assert_eq!(contract, FEATURE_CONTRACT_DIGEST_V4);
        assert_eq!(encoding, FEATURE_ENCODING_DIGEST_V4);
        assert_ne!(
            state, ORDINARY_GAE_STATE_SHA256_V1,
            "CUDA differs from CPU sequential by design (tolerance-bounded, never bit-identical); \
             an exact match here would itself be suspicious"
        );
        assert_eq!(
            state, GAE_CUDA_GOLDEN_STATE_SHA256_V1,
            "the gae_advantage_value/v1 CUDA ordinary-trainer path over real constructed decks \
             must stay reproducible"
        );
    }

    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    const GAE_CUDA_GOLDEN_STATE_SHA256_V1: &str =
        "cdbfb9784ef841839b6c1f6cc3611e050b0c63187c7757bd80a3b329fa8a2645";

    /// Bit-identical final state across two consecutive runs of the GAE
    /// fixture on CUDA in the same process, mirroring
    /// `ordinary_trainer_two_iteration_v4_fixture_cuda_is_bit_identical_across_two_runs_in_one_process`.
    #[test]
    #[ignore = "requires a real GPU; explicit GPU execution only"]
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn ordinary_trainer_two_iteration_gae_fixture_cuda_is_bit_identical_across_two_runs_in_one_process(
    ) {
        let (contract_a, encoding_a, state_a) = run_gae_cuda_fixture_v1("gae-cuda-det-inprocess-a");
        let (contract_b, encoding_b, state_b) = run_gae_cuda_fixture_v1("gae-cuda-det-inprocess-b");
        assert_eq!(contract_a, FEATURE_CONTRACT_DIGEST_V4);
        assert_eq!(encoding_a, FEATURE_ENCODING_DIGEST_V4);
        assert_eq!(contract_b, FEATURE_CONTRACT_DIGEST_V4);
        assert_eq!(encoding_b, FEATURE_ENCODING_DIGEST_V4);
        assert_eq!(
            state_a, state_b,
            "two consecutive CUDA GAE updates in one process must be bit-identical"
        );
        assert_eq!(state_a, GAE_CUDA_GOLDEN_STATE_SHA256_V1);
    }

    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    const GAE_CUDA_SUBPROCESS_MARKER_ENV_V1: &str = "MTG_KERNEL_GAE_CUDA_DETERMINISM_SUBPROCESS_V1";
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    const GAE_CUDA_SUBPROCESS_HASH_PREFIX_V1: &str = "MTG_KERNEL_GAE_CUDA_STATE_SHA256_V1=";

    /// Bit-identical final state across two separate OS processes on the
    /// same device, mirroring
    /// `ordinary_trainer_two_iteration_v4_fixture_cuda_is_bit_identical_across_two_processes`.
    #[test]
    #[ignore = "requires a real GPU; explicit GPU execution only"]
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn ordinary_trainer_two_iteration_gae_fixture_cuda_is_bit_identical_across_two_processes() {
        let exe = std::env::current_exe().expect("current_exe must resolve for the test binary");
        let mut hashes = Vec::with_capacity(2);
        for attempt in 0..2u32 {
            let output = std::process::Command::new(&exe)
                .arg("--ignored")
                .arg("--exact")
                .arg("--nocapture")
                .arg(
                    "expanded_deck_training_v1::tests::\
                     ordinary_trainer_two_iteration_gae_fixture_cuda_subprocess_worker_v1",
                )
                .env(GAE_CUDA_SUBPROCESS_MARKER_ENV_V1, "1")
                .output()
                .expect("subprocess spawn must succeed");
            assert!(
                output.status.success(),
                "subprocess {attempt} exited non-zero: stdout={} stderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let stdout = String::from_utf8_lossy(&output.stdout);
            let hash_line = stdout
                .lines()
                .find(|line| line.starts_with(GAE_CUDA_SUBPROCESS_HASH_PREFIX_V1))
                .unwrap_or_else(|| {
                    panic!("subprocess {attempt} printed no hash line; stdout was: {stdout}")
                });
            hashes.push(hash_line[GAE_CUDA_SUBPROCESS_HASH_PREFIX_V1.len()..].to_owned());
        }
        assert_eq!(
            hashes[0], hashes[1],
            "two separate OS processes on the same device must be bit-identical"
        );
        assert_eq!(hashes[0], GAE_CUDA_GOLDEN_STATE_SHA256_V1);
    }

    /// One-shot worker invoked as a subprocess by
    /// `ordinary_trainer_two_iteration_gae_fixture_cuda_is_bit_identical_across_two_processes`.
    #[test]
    #[ignore = "subprocess worker for ordinary_trainer_two_iteration_gae_fixture_cuda_is_bit_identical_across_two_processes; do not run directly"]
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn ordinary_trainer_two_iteration_gae_fixture_cuda_subprocess_worker_v1() {
        if std::env::var_os(GAE_CUDA_SUBPROCESS_MARKER_ENV_V1).is_none() {
            panic!(
                "this test is a subprocess worker; run it via \
                 ordinary_trainer_two_iteration_gae_fixture_cuda_is_bit_identical_across_two_processes"
            );
        }
        let (contract, encoding, state) = run_gae_cuda_fixture_v1("gae-cuda-det-subprocess");
        assert_eq!(contract, FEATURE_CONTRACT_DIGEST_V4);
        assert_eq!(encoding, FEATURE_ENCODING_DIGEST_V4);
        println!("{GAE_CUDA_SUBPROCESS_HASH_PREFIX_V1}{state}");
    }

    #[test]
    fn e_supported_real_update_binds_packet_replays_and_preserves_zero_treatment() {
        use e_supported_teacher_v1::{ESupportedSlotV1, ESupportedTeacherOptionsV1};
        let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4;
        let root = std::env::temp_dir().join(format!("e-supported-update-{}", std::process::id()));
        let descriptor =
            fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
                &root.join("source"),
                feature_identity,
                |_parameters| {},
            );
        let descriptor_path = root.join("descriptor.json");
        let bytes = serde_json::to_vec(&descriptor).unwrap();
        fs::write(&descriptor_path, &bytes).unwrap();
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: descriptor_path.canonicalize().unwrap(),
                sha256: hex(&Sha256::digest(bytes)),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: feature_identity.feature_contract_digest.into(),
                expected_feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let decks = [list("Affinity"), list("Terror")];
        let episode = ExpandedEpisodeV1 {
            id: "e-generic-engineering".into(),
            seed: 2026101201,
            starting_player: 0,
            learner_seat: 0,
            opponent: Some(source.clone()),
            opponent_search: None,
            opponent_kind: None,
            registered: decks.clone(),
            selected: decks,
            postboard: false,
            max_physical_decisions: 100000,
            max_policy_steps: 1000000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let collection = execute_v1(ExpandedTrainingCommandV1::Collect {
            source: source.clone(),
            episodes: vec![episode],
            max_non_natural_episode_fraction: 0.0,
            collection_sampler: CollectionSamplerV1::Legacy,
            training_math: TrainingMathV1::PlatformLibm,
            ex1: None,
            output_directory: root.join("collect"),
        })
        .unwrap();
        let trajectories: Vec<PinnedFileV1> =
            serde_json::from_value(collection["trajectories"].clone()).unwrap();
        let teacher = |treatment| ESupportedTeacherOptionsV1 {
            teacher: source.clone(),
            treatment,
            slots: vec![ESupportedSlotV1 {
                trajectory_index: 0,
                case_id: "lineage/engineering/update/0/episode/0".into(),
            }],
            prior_deck_indices: vec![0, 1, 2, 3, 4, 5, 6, 7, 8],
            selection_transition_cap: 128,
        };
        let ordinary = execute_v1(ExpandedTrainingCommandV1::Update {
            source: source.clone(),
            trajectories: trajectories.clone(),
            learning_rate: 0.0001,
            value_coefficient: 0.5,
            update_backend: ExpandedUpdateBackendV1::Cpu,
            update_backward_execution: UpdateBackwardExecutionV1::Sequential,
            loss_selection: gae_loss_selection_v1(),
            line_b: None,
            training_math: TrainingMathV1::PlatformLibm,
            record_format: crate::expanded_deck_training_v1::CheckpointRecordFormatV1::V1,
            output_directory: root.join("ordinary"),
        })
        .unwrap();
        let run = |label, treatment| {
            execute_v1(ExpandedTrainingCommandV1::ESupportedUpdate {
                source: source.clone(),
                trajectories: trajectories.clone(),
                learning_rate: 0.0001,
                value_coefficient: 0.5,
                loss_selection: gae_loss_selection_v1(),
                teacher: teacher(treatment),
                output_directory: root.join(label),
            })
            .unwrap()
        };
        let control = run("control", false);
        assert_eq!(
            control["after_state_sha256"],
            ordinary["after_state_sha256"]
        );
        let a = run("treatment-a", true);
        let b = run("treatment-b", true);
        assert_eq!(a["after_state_sha256"], b["after_state_sha256"]);
        assert_eq!(
            a["e_supported"]["packet"]["sha256"],
            b["e_supported"]["packet"]["sha256"]
        );
        let pin: PinnedFileV1 = serde_json::from_value(a["e_supported"]["packet"].clone()).unwrap();
        let packet: Value = serde_json::from_slice(&read_pinned_bytes(&pin).unwrap()).unwrap();
        assert_eq!(packet["scheduled"], 1);
        assert!(!packet["slots"][0]["encoded_input_sha256"]
            .as_str()
            .unwrap()
            .is_empty());
        assert!(packet["slots"][0]["cost"]["transitions"].as_u64().unwrap() <= 128);
        // The fixed-probe readout replays the same row through the source's own
        // collection scorer: its logits are the recorded collection logits.
        let row_index = packet["slots"][0]["row_ordinal"].as_u64().unwrap() as usize;
        let target_live = packet["slots"][0]["actual_student_action"]
            .as_u64()
            .unwrap() as usize;
        let probe = execute_v1(ExpandedTrainingCommandV1::ESupportedProbeScore {
            source: source.clone(),
            probes: vec![e_supported_teacher_v1::ESupportedProbeV1 {
                probe_id: "engineering-probe".into(),
                trajectory: trajectories[0].clone(),
                row_index,
                target_live,
            }],
            output_directory: root.join("probe"),
        })
        .unwrap();
        assert_eq!(
            probe["rows"][0]["logits_bits"],
            packet["slots"][0]["collection_logits"]
        );
        assert!(probe["rows"][0]["ce"].as_f64().unwrap().is_finite());
        let checkpoint: PinnedFileV1 = serde_json::from_value(a["checkpoint"].clone()).unwrap();
        let checkpoint: Value =
            serde_json::from_slice(&read_pinned_bytes(&checkpoint).unwrap()).unwrap();
        assert_eq!(checkpoint["e_supported"]["packet"]["sha256"], pin.sha256);
        assert_eq!(a["adam_step"], 1);
        assert!(a.get("line_b").is_none());
        println!(
            "E replay primary state SHA256 {} packet SHA256 {}",
            a["after_state_sha256"], pin.sha256
        );
    }

    #[test]
    fn e_teacher_diagnostic_replays_binds_teacher_root_and_couples_identical_choices() {
        let started = std::time::Instant::now();
        let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4;
        let root =
            std::env::temp_dir().join(format!("e-teacher-diagnostic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let descriptor =
            fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
                &root.join("source"),
                feature_identity,
                |_parameters| {},
            );
        let descriptor_path = root.join("descriptor.json");
        let bytes = serde_json::to_vec(&descriptor).unwrap();
        fs::write(&descriptor_path, &bytes).unwrap();
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: descriptor_path.canonicalize().unwrap(),
                sha256: hex(&Sha256::digest(bytes)),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: feature_identity.feature_contract_digest.into(),
                expected_feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let decks = [list("Affinity"), list("Terror")];
        let episode = ExpandedEpisodeV1 {
            id: "e-teacher-diagnostic-engineering".into(),
            seed: 2026101201,
            starting_player: 0,
            learner_seat: 0,
            opponent: Some(source.clone()),
            opponent_search: None,
            opponent_kind: None,
            registered: decks.clone(),
            selected: decks,
            postboard: false,
            max_physical_decisions: 100000,
            max_policy_steps: 1000000,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            london_keep_offset: None,
            priority_windows: None,
            priority_pass_offset: None,
        };
        let collection = execute_v1(ExpandedTrainingCommandV1::Collect {
            source: source.clone(),
            episodes: vec![episode],
            max_non_natural_episode_fraction: 0.0,
            collection_sampler: CollectionSamplerV1::Legacy,
            training_math: TrainingMathV1::PlatformLibm,
            ex1: None,
            output_directory: root.join("collect"),
        })
        .unwrap();
        let trajectories: Vec<PinnedFileV1> =
            serde_json::from_value(collection["trajectories"].clone()).unwrap();
        let trajectory: ExpandedTrajectoryV1 = read_pinned(&trajectories[0]).unwrap();
        // A nonforced learner row in the middle of the game.
        let rows: Vec<usize> = (0..trajectory.decisions.len())
            .filter(|&i| {
                trajectory.decisions[i].actor == trajectory.episode.learner_seat
                    && trajectory.decisions[i].logits.len() >= 2
            })
            .collect();
        let row_index = rows[rows.len() / 2];
        let run = |label: &str, teacher_live: usize| {
            let result = execute_v1(ExpandedTrainingCommandV1::ESupportedTeacherDiagnostic {
                teacher: source.clone(),
                prior_deck_indices: vec![0, 1, 2, 3, 4, 5, 6, 7, 8],
                worlds_per_probe: 3,
                max_transitions: 256,
                probes: vec![e_supported_teacher_v1::ETeacherDiagnosticProbeV1 {
                    probe_id: "engineering-diagnostic-probe".into(),
                    trajectory: trajectories[0].clone(),
                    row_index,
                    teacher_live,
                }],
                output_directory: root.join(label),
            })
            .unwrap();
            let bytes = fs::read(root.join(label).join("diagnostic.json")).unwrap();
            (result, bytes)
        };
        let (first, first_bytes) = run("first", 0);
        let (_, replay_bytes) = run("replay", 0);
        assert_eq!(first_bytes, replay_bytes, "deterministic replay");
        let worlds = first["probes"][0]["worlds"].as_array().unwrap();
        assert_eq!(worlds.len(), 3);
        assert_eq!(first["totals"]["worlds_attempted"], 3);
        let sampled: Vec<&Value> = worlds.iter().filter(|w| w["rejected"] == false).collect();
        assert!(!sampled.is_empty(), "every engineering world was rejected");
        assert_eq!(
            first["totals"]["worlds_rejected"].as_u64().unwrap() + sampled.len() as u64,
            3
        );
        for w in &sampled {
            // Branch A starts with the bound teacher choice, branch B with the raw draw.
            assert_eq!(w["teacher"]["first_action"], 0);
            assert_eq!(w["raw"]["first_action"], w["raw_choice"]);
            for b in ["teacher", "raw"] {
                assert!(w[b]["transitions"].as_u64().unwrap() <= 256);
                assert_eq!(w[b]["truncated"], w[b]["end"] == "truncated");
            }
        }
        // Bind the teacher to the raw draw of the first sampled world: both
        // branches there must produce the same suffix.
        let w0 = sampled[0]["world"].as_u64().unwrap() as usize;
        let raw = sampled[0]["raw_choice"].as_u64().unwrap() as usize;
        let (equal, _) = run("equal", raw);
        let world = &equal["probes"][0]["worlds"][w0];
        assert_eq!(world["first_actions_coincide"], true);
        assert_eq!(world["raw_choice"], raw);
        assert_eq!(world["teacher"], world["raw"]);
        assert_eq!(world["world_state_hash"], sampled[0]["world_state_hash"]);
        // The raw draw and the world do not depend on the teacher's choice.
        for (a, b) in worlds
            .iter()
            .zip(equal["probes"][0]["worlds"].as_array().unwrap())
        {
            assert_eq!(a["raw_choice"], b["raw_choice"]);
            assert_eq!(a["world_seed"], b["world_seed"]);
            assert_eq!(a["raw"], b["raw"]);
        }
        println!(
            "E teacher diagnostic row {row_index} receipt SHA256 {} totals {} elapsed {:.2}s",
            hex(&Sha256::digest(&first_bytes)),
            first["totals"],
            started.elapsed().as_secs_f64()
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// Issue #433: the named profiles carrying the loss-terminal rule, and
    /// the unchanged name and rules of `resolution-boundary-v1`.
    #[test]
    fn runtime_rules_profiles_name_their_engine_rules() {
        use crate::engine::RuntimeRulesV1;
        for (profile, name, rules) in [
            (
                EpisodeRuntimeRulesV1::ResolutionBoundaryV1,
                "resolution-boundary-v1",
                RuntimeRulesV1::RESOLUTION_BOUNDARY_V1,
            ),
            (
                EpisodeRuntimeRulesV1::LossTerminalV1,
                "loss-terminal-v1",
                RuntimeRulesV1::LOSS_TERMINAL_V1,
            ),
            (
                EpisodeRuntimeRulesV1::ResolutionBoundaryLossTerminalV1,
                "resolution-boundary-loss-terminal-v1",
                RuntimeRulesV1 {
                    auto_unobservable_graveyard_order: true,
                    loss_ends_game: true,
                },
            ),
        ] {
            assert_eq!(serde_json::to_value(profile).unwrap(), name);
            assert_eq!(
                serde_json::from_value::<EpisodeRuntimeRulesV1>(name.into()).unwrap(),
                profile
            );
            assert_eq!(profile.rules(), rules);
        }
    }

    #[test]
    fn borrowed_v2_restore_seeds_verified_state_digest_and_refuses_tampered_digest() {
        use crate::native_policy_train_step_v1::{
            compute_owned_train_snapshot_sha256_v1, live_state_hash_compute_count_for_test_v1,
            reset_live_state_hash_compute_count_for_test_v1,
        };

        let (policy, imported_model, saved) = checkpoint_fixture_v1();
        let container = checkpoint_container_v1::encode_v1(&saved).unwrap();
        let borrowed = checkpoint_container_v1::decode_borrowed_v1(&container).unwrap();
        if cfg!(target_endian = "little") {
            assert!(borrowed
                .parameters
                .iter()
                .all(checkpoint_container_v1::BorrowedParameterBitsV1::is_borrowed_v1));
        }

        reset_live_state_hash_compute_count_for_test_v1();
        let mut restored_policy = policy.fork_for_collection_v3().unwrap();
        let mut restored =
            restore_checkpoint_fields_v1(&borrowed, &mut restored_policy, imported_model.clone())
                .unwrap();
        let expected_digest =
            compute_owned_train_snapshot_sha256_v1(&restored.snapshot_v1().unwrap());
        assert_eq!(hex(&expected_digest), saved.state_sha256);

        // Verified restore seeds the live state's memoized digest, so repeated
        // readback queries and clones do not re-hash the tensors.
        assert_eq!(restored.state_sha256_v1().unwrap(), expected_digest);
        assert_eq!(restored.state_sha256_v1().unwrap(), expected_digest);
        let cloned = restored.clone();
        assert_eq!(cloned.state_sha256_v1().unwrap(), expected_digest);
        assert_eq!(live_state_hash_compute_count_for_test_v1(), 0);

        // Clearing the live cache forces a single cold hash to the same digest.
        restored.clear_cached_state_sha256_v1();
        assert_eq!(restored.state_sha256_v1().unwrap(), expected_digest);
        assert_eq!(live_state_hash_compute_count_for_test_v1(), 1);
        assert_eq!(restored.state_sha256_v1().unwrap(), expected_digest);
        assert_eq!(live_state_hash_compute_count_for_test_v1(), 1);

        // A container with a tampered document state_sha256 decodes structurally
        // as a canonical v2 container of that modified document, and restore
        // refuses it before any state or digest can be returned.
        let mut tampered = saved.clone();
        let replacement = if tampered.state_sha256.starts_with('0') {
            '1'
        } else {
            '0'
        };
        tampered
            .state_sha256
            .replace_range(0..1, &replacement.to_string());
        let tampered_container = checkpoint_container_v1::encode_v1(&tampered).unwrap();
        let tampered_borrowed =
            checkpoint_container_v1::decode_borrowed_v1(&tampered_container).unwrap();
        let mut rejected_policy = policy.fork_for_collection_v3().unwrap();
        let err =
            restore_checkpoint_fields_v1(&tampered_borrowed, &mut rejected_policy, imported_model)
                .expect_err("tampered state_sha256 must be refused");
        assert_eq!(err, "checkpoint state hash differs");
    }

    mod pauper_opening_tests;
    mod pregame_advantage_tests;
    mod pregame_announcement_step_tests;
    mod priority_pass_offset_tests;
    mod reset_start_tests;
    mod v8_inclusion_tests;
    mod widening_b512_tests;
}
