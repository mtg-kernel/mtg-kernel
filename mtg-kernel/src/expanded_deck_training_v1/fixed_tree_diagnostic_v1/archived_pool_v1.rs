//! Scratch-only concatenation of verified archived GAE inputs.

use super::*;
use crate::native_policy_value_net_v1::{
    NativeEncodedDecisionSchemaV1, NativeEncodedDecisionViewV1,
};
use crate::training_math_v1::TrainingMathV1;
use sha2::{Digest, Sha256};
use std::cell::RefCell;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivePoolPlanV1 {
    pub width: usize,
    pub episodes: usize,
    pub wide_state: Option<WideAnchorPinV1>,
    pub updates: Vec<ArchiveUpdatePinV1>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WideAnchorPinV1 {
    path: PathBuf,
    sha256: String,
    state_sha256: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveUpdatePinV1 {
    pub command: PathBuf,
    pub command_sha256: String,
    pub before_state_sha256: String,
    pub after_state_sha256: String,
    pub episodes: usize,
}

struct ArchivedRow {
    schema: NativeEncodedDecisionSchemaV1,
    tensor: NativeFlatDecisionTensorV2,
    selected: usize,
    archived_logits: Vec<u32>,
    archived_value: u32,
}

impl ArchivedRow {
    fn copy_v1(row: &NativePolicySubstepV1<'_>) -> Result<Self, String> {
        let NativePolicyForwardInputV1::Encoded(view) = &row.forward else {
            return Err("archived pool needs encoded learner inputs".into());
        };
        ensure(
            view.pairing_node_indices.is_empty(),
            "archived pool has unexpected pairing rows",
        )?;
        Ok(Self {
            schema: view.schema,
            tensor: NativeFlatDecisionTensorV2 {
                state: view.state.to_vec(),
                object_features: view.object_features.to_vec(),
                object_card_ids: view.object_card_ids.to_vec(),
                object_groups: view.object_groups.to_vec(),
                object_node_ids: view.object_node_ids.to_vec(),
                edge_features: view.edge_features.to_vec(),
                edge_source_indices: view.edge_source_indices.to_vec(),
                edge_target_indices: view.edge_target_indices.to_vec(),
                action_features: view.action_features.to_vec(),
                action_ref_features: view.action_ref_features.to_vec(),
                action_ref_card_ids: view.action_ref_card_ids.to_vec(),
                action_ref_action_indices: view.action_ref_action_indices.to_vec(),
                action_ref_node_indices: view.action_ref_node_indices.to_vec(),
            },
            selected: row.selected_action_index,
            archived_logits: row.expected_raw_action_logit_bits.to_vec(),
            archived_value: row.expected_value_bits,
        })
    }

    fn borrow_v1(&self) -> NativePolicySubstepV1<'_> {
        let t = &self.tensor;
        NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Encoded(Box::new(
                NativeEncodedDecisionViewV1::from_slices_unvalidated(
                    self.schema,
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
                ),
            )),
            selected_action_index: self.selected,
            expected_raw_action_logit_bits: &self.archived_logits,
            expected_value_bits: self.archived_value,
        }
    }
}

struct ArchivedGroup {
    rows: Vec<ArchivedRow>,
    terminal_return: i8,
    baseline_bits: u32,
}

struct Anchor {
    state: NativePolicyValueTrainStateV1,
    generation: FreshLineageGenerationV1,
    value_coefficient: f32,
    learning_rate: f32,
    before_state_sha256: String,
}

#[derive(Default)]
struct Capture {
    anchor: Option<Anchor>,
    groups: Vec<ArchivedGroup>,
    value_targets: Vec<f32>,
    advantages: Vec<f32>,
    tape_results: Vec<Value>,
    expected: Option<(String, String, usize)>,
    input_read_seconds: f64,
    behavior_replay_seconds: f64,
}

thread_local! {
    static ARCHIVE_CAPTURE: RefCell<Option<Capture>> = const { RefCell::new(None) };
}

pub(super) fn active_v1() -> bool {
    ARCHIVE_CAPTURE.with_borrow(|capture| capture.is_some())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn capture_v1(
    state: &NativePolicyValueTrainStateV1,
    generation: FreshLineageGenerationV1,
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    value_targets: &[f32],
    advantages: &[f32],
    value_coefficient: f32,
    learning_rate: f32,
    batch: PreparedBatchV1,
    threads: usize,
) -> Result<Value, String> {
    ARCHIVE_CAPTURE.with_borrow_mut(|capture| {
        let capture = capture.as_mut().ok_or("archive capture is missing")?;
        let (before, after, episodes) = capture
            .expected
            .take()
            .ok_or("archive update pin is missing")?;
        ensure(
            batch.before_state_sha256 == before && batch.episodes == episodes,
            "archived input state or episode count differs",
        )?;
        ensure(
            state.training_math_v1() == TrainingMathV1::PlatformLibm,
            "archived inputs must use the original platform math",
        )?;
        ensure(
            groups.len() == value_targets.len() && groups.len() == advantages.len(),
            "archived target dimensions differ",
        )?;
        let (_, successor, _, _) = step_v1(
            ModeV1::Sequential,
            threads,
            state,
            generation,
            groups,
            value_targets,
            advantages,
            value_coefficient,
            learning_rate,
        )?;
        ensure(
            hex(&successor.state_sha256_v1().map_err(err)?) == after,
            "archived CPU v1 successor differs",
        )?;
        if let Some(anchor) = &capture.anchor {
            ensure(
                anchor.value_coefficient.to_bits() == value_coefficient.to_bits()
                    && anchor.learning_rate.to_bits() == learning_rate.to_bits()
                    && anchor.generation == generation,
                "pooled update settings differ",
            )?;
        } else {
            capture.anchor = Some(Anchor {
                state: state.clone(),
                generation,
                value_coefficient,
                learning_rate,
                before_state_sha256: before.clone(),
            });
        }
        for group in groups {
            capture.groups.push(ArchivedGroup {
                rows: group
                    .substeps
                    .iter()
                    .map(ArchivedRow::copy_v1)
                    .collect::<Result<_, _>>()?,
                terminal_return: group.terminal_return,
                baseline_bits: group.baseline_bits,
            });
        }
        capture.value_targets.extend_from_slice(value_targets);
        capture.advantages.extend_from_slice(advantages);
        capture.input_read_seconds += batch.input_read_seconds;
        capture.behavior_replay_seconds += batch.behavior_replay_seconds;
        capture.tape_results.push(serde_json::json!({
            "before_state_sha256": before, "after_state_sha256": after,
            "episodes": episodes, "groups": groups.len(),
            "substeps": groups.iter().map(|group| group.substeps.len()).sum::<usize>(),
            "one_step_settings": state.one_step_settings_v1(),
        }));
        Ok(Value::Null)
    })
}

fn checked_command_v1(pin: &ArchiveUpdatePinV1) -> Result<ExpandedTrainingCommandV1, String> {
    ensure(
        pin.command.is_absolute(),
        "archive command must be absolute",
    )?;
    let bytes = std::fs::read(&pin.command).map_err(err)?;
    ensure(
        format!("{:x}", Sha256::digest(&bytes)) == pin.command_sha256,
        "archive command bytes differ",
    )?;
    let wire: Value = serde_json::from_slice(&bytes).map_err(err)?;
    let objective = wire
        .get("loss_selection")
        .and_then(Value::as_object)
        .ok_or("missing archived GAE objective")?;
    // All selected archives use plain GAE. Refuse position-specific companion
    // controls until there is an explicit pooling contract for those marks.
    let fields = [
        "kind",
        "gamma",
        "lambda",
        "entropy_coefficient",
        "pregame_advantage",
    ];
    ensure(
        objective.keys().all(|key| fields.contains(&key.as_str()))
            && objective.get("kind").and_then(Value::as_str) == Some("gae_advantage_value_v1"),
        "unsupported pooled archive objective",
    )?;
    serde_json::from_value(wire).map_err(err)
}

pub fn diagnose_archive_pool_v1(
    plan: ArchivePoolPlanV1,
    options: FixedTreeDiagnosticOptionsV1,
) -> Result<Value, String> {
    ensure(
        (plan.width == 64 && plan.wide_state.is_none())
            || (plan.width == 128 && plan.episodes == 1920 && plan.wide_state.is_some()),
        "expected net-8 or the width-128 B1920 control",
    )?;
    ensure(
        matches!(plan.episodes, 120 | 480 | 960 | 1920)
            && (1..=16).contains(&plan.updates.len())
            && plan.updates.iter().map(|pin| pin.episodes).sum::<usize>() == plan.episodes,
        "invalid archive pool size",
    )?;
    ensure(
        plan.updates
            .windows(2)
            .all(|p| p[0].after_state_sha256 == p[1].before_state_sha256),
        "nonconsecutive archived tape states",
    )?;
    ensure(!active_v1(), "nested archive pool")?;
    ARCHIVE_CAPTURE.set(Some(Capture::default()));
    let outcome = (|| -> Result<(), String> {
        for pin in &plan.updates {
            let command = checked_command_v1(pin)?;
            ARCHIVE_CAPTURE.with_borrow_mut(|capture| {
                capture.as_mut().expect("active").expected = Some((
                    pin.before_state_sha256.clone(),
                    pin.after_state_sha256.clone(),
                    pin.episodes,
                ));
            });
            diagnose_fixed_tree_v1(command, options)?;
            eprintln!(
                "ARCHIVED_POOL_VERIFIED {} {}",
                pin.episodes, pin.after_state_sha256
            );
        }
        Ok(())
    })();
    let capture = ARCHIVE_CAPTURE.take().expect("active");
    outcome?;
    let Capture {
        anchor,
        groups,
        value_targets,
        advantages,
        tape_results,
        input_read_seconds,
        behavior_replay_seconds,
        ..
    } = capture;
    let anchor = anchor.ok_or("missing verified pool anchor")?;
    let archived_rows: Vec<Vec<_>> = groups
        .iter()
        .map(|group| group.rows.iter().map(ArchivedRow::borrow_v1).collect())
        .collect();
    let archived_groups: Vec<_> = groups
        .iter()
        .zip(&archived_rows)
        .map(|(group, substeps)| NativePolicyPhysicalDecisionV1 {
            substeps,
            terminal_return: group.terminal_return,
            baseline_bits: group.baseline_bits,
        })
        .collect();
    let mut result = if let Some(pin) = plan.wide_state {
        ensure(pin.path.is_absolute(), "wide state path must be absolute")?;
        let bytes = std::fs::read(&pin.path).map_err(err)?;
        ensure(
            format!("{:x}", Sha256::digest(&bytes)) == pin.sha256,
            "wide state container file pin differs",
        )?;
        let mut wide = crate::expanded_deck_training_v1::w_learner_v1::decode_w_state_v1(
            &crate::expanded_deck_training_v1::record_envelope_v1::open_v1(&bytes, MAX_FILE_BYTES)?,
        )?;
        ensure(
            hex(&wide.state_sha256_dims_v1().map_err(err)?) == pin.state_sha256,
            "wide full-state pin differs",
        )?;
        // Set the CPU reference arithmetic on the copy only. The pinned
        // encoded container has already passed its original version check.
        wide.set_training_math_dims_v1(TrainingMathV1::PlatformLibm);
        let mut report = time_pooled_v1(
            &wide,
            anchor.generation,
            &archived_groups,
            &value_targets,
            &advantages,
            anchor.value_coefficient,
            anchor.learning_rate,
            &options,
            PreparedBatchV1 {
                episodes: plan.episodes,
                before_state_sha256: pin.state_sha256.clone(),
                preparation_workers: options.threads,
                input_read_seconds,
                behavior_replay_seconds,
            },
            None,
        )?;
        report["width_128_anchor"] = serde_json::json!({
            "container_sha256": pin.sha256, "state_sha256": pin.state_sha256,
            "scope": "existing wide checkpoint fixture, original archive rows and frozen v1 targets",
        });
        report
    } else {
        let v1_expected =
            (plan.updates.len() == 1).then(|| plan.updates[0].after_state_sha256.clone());
        time_pooled_v1(
            &anchor.state,
            anchor.generation,
            &archived_groups,
            &value_targets,
            &advantages,
            anchor.value_coefficient,
            anchor.learning_rate,
            &options,
            PreparedBatchV1 {
                episodes: plan.episodes,
                before_state_sha256: anchor.before_state_sha256,
                preparation_workers: options.threads,
                input_read_seconds,
                behavior_replay_seconds,
            },
            v1_expected,
        )?
    };
    result["source_tapes"] = serde_json::json!(tape_results);
    result["pooled_common_predecessor"] = serde_json::json!(plan.updates.len() > 1);
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
fn time_pooled_v1<D: NetDimsV1>(
    state: &NativePolicyValueTrainStateDimsV1<D>,
    generation: FreshLineageGenerationV1,
    archived_groups: &[NativePolicyPhysicalDecisionV1<'_>],
    value_targets: &[f32],
    advantages: &[f32],
    value_coefficient: f32,
    learning_rate: f32,
    options: &FixedTreeDiagnosticOptionsV1,
    batch: PreparedBatchV1,
    expected: Option<String>,
) -> Result<Value, String>
where
    D::Net: ArchiveScorerV1,
{
    let common_v1 = expected
        .is_none()
        .then(|| {
            score_witnesses_v1(
                state,
                generation,
                archived_groups,
                TrainingMathV1::PlatformLibm,
            )
        })
        .transpose()?;
    let companion_rows = common_v1
        .as_ref()
        .map(|witness| bind_witness_rows_v1(archived_groups, witness));
    let companion_groups = companion_rows
        .as_ref()
        .map(|rows| bind_witness_groups_v1(archived_groups, rows));
    let mut result = measure_archived_v1(
        options,
        state,
        generation,
        companion_groups.as_deref().unwrap_or(archived_groups),
        value_targets,
        advantages,
        value_coefficient,
        learning_rate,
        batch,
        options.threads.unwrap_or(1),
        expected,
    )?;
    if let Some(witness) = common_v1 {
        result["pooled_v1_witness_sha256"] = serde_json::json!(witness.sha256);
    }
    Ok(result)
}
