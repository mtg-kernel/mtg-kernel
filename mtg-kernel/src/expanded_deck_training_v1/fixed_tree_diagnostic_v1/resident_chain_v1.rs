//! E4 M1 on archived tapes: a chain of resident GPU updates against the
//! CPU v2 learner (`MTG_ARCHIVED_RESIDENT_CHAIN=K`, with
//! `--gpu-batched-v2-resident`).
//!
//! From the pooled predecessor (its portable clone), K updates run on the
//! pooled tape, each from the previous committed state: P(k+1) = step(P(k)).
//! Each update's scorer witnesses come from P(k) (the independent inference
//! forward, as the archived diagnostic makes them for P(0)), outside every
//! timed span. Per update both arms run, in alternating order (ABBA over
//! the chain): the CPU v2 fixed tree, and the resident batched GPU learner
//! named its predecessor by the verified token. Each arm commits its
//! successor as a run does: the canonical encoder, the durable publisher,
//! a verified readback, then a marker; the GPU arm promotes its device
//! candidate after its marker. Both arms' committed bytes, states, results
//! and logits digests must be equal at every step.
//!
//! Records (stdout report): per update and arm the learner wall, the commit
//! spans (encode, publish, readback, marker, promotion), the batched
//! learner's spans, the resident events, and the host/device transfer
//! counters, so steady-state round trips can be read off.

use super::*;
use crate::durable_publication_v1::{capture_existing_publication_parent_v1, publish_new_bytes_v1};
use crate::gpu_exact_v1::batched_v2;
use sha2::{Digest, Sha256};
use std::time::Instant;

/// A width's checkpoint encoder.
pub(super) type StateEncoderV1<'a, D> =
    dyn Fn(&NativePolicyValueTrainStateDimsV1<D>) -> Result<Vec<u8>, String> + 'a;

/// How a width's checkpoint is encoded and read back.
pub(super) struct ChainCodecV1<'a, D: NetDimsV1> {
    pub(super) name: &'static str,
    pub(super) encode: &'a StateEncoderV1<'a, D>,
    /// The decoded record's state digest, Adam step and tensors
    /// (parameters, first moments, second moments) in manifest order.
    #[allow(clippy::type_complexity)]
    pub(super) decode: &'a dyn Fn(&[u8]) -> Result<(String, u64, [Vec<Vec<f32>>; 3]), String>,
}

/// The chain length, when one is asked for.
pub(super) fn requested_v1() -> Result<Option<usize>, String> {
    match std::env::var("MTG_ARCHIVED_RESIDENT_CHAIN") {
        Err(_) => Ok(None),
        Ok(text) => {
            let updates: usize = text
                .parse()
                .map_err(|e| format!("MTG_ARCHIVED_RESIDENT_CHAIN: {e}"))?;
            ensure(
                (1..=64).contains(&updates),
                "MTG_ARCHIVED_RESIDENT_CHAIN must be 1 to 64",
            )?;
            Ok(Some(updates))
        }
    }
}

fn sections_of<D: NetDimsV1>(
    state: &NativePolicyValueTrainStateDimsV1<D>,
) -> Result<[Vec<Vec<f32>>; 3], String> {
    let tensors = state.tensors_dims_v1().map_err(err)?;
    let part = |p: &[crate::native_policy_value_net_v1::NativeNamedTensorRefV1<'_>]| {
        p.iter().map(|t| t.values.to_vec()).collect::<Vec<_>>()
    };
    Ok([
        part(&tensors.parameters),
        part(&tensors.first_moments),
        part(&tensors.second_moments),
    ])
}

fn same_bits(a: &[Vec<f32>], b: &[Vec<f32>]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.len() == y.len() && x.iter().zip(y).all(|(u, v)| u.to_bits() == v.to_bits())
        })
}

/// One arm's commit: encode, durable publication, verified readback, marker.
struct CommittedV1 {
    checkpoint_sha256: String,
    checkpoint_bytes: usize,
    state_sha256: String,
    sections: [Vec<Vec<f32>>; 3],
    spans: Value,
}

fn commit_v1<D: NetDimsV1>(
    codec: &ChainCodecV1<'_, D>,
    directory: &Path,
    successor: &NativePolicyValueTrainStateDimsV1<D>,
) -> Result<CommittedV1, String> {
    let started = Instant::now();
    let bytes = (codec.encode)(successor)?;
    let encode_s = started.elapsed().as_secs_f64();
    std::fs::create_dir_all(directory).map_err(err)?;
    let parent = capture_existing_publication_parent_v1(directory).map_err(err)?;
    let published = Instant::now();
    let receipt =
        publish_new_bytes_v1(&parent, ".checkpoint.json.stage", "checkpoint.json", &bytes)
            .map_err(err)?;
    let publish_s = published.elapsed().as_secs_f64();
    let checkpoint_sha256 = hex(&receipt.sha256());
    let read = Instant::now();
    let back = std::fs::read(directory.join("checkpoint.json")).map_err(err)?;
    ensure(
        hex(&Sha256::digest(&back)) == checkpoint_sha256,
        "checkpoint readback hash differs",
    )?;
    let (digest, step, sections) = (codec.decode)(&back)?;
    let state_sha256 = hex(&successor.state_sha256_dims_v1().map_err(err)?);
    let own = sections_of(successor)?;
    ensure(
        digest == state_sha256
            && step == successor.adam_step_dims_v1()
            && (0..3).all(|s| same_bits(&own[s], &sections[s])),
        "checkpoint readback differs from the committed state",
    )?;
    let readback_s = read.elapsed().as_secs_f64();
    let marked = Instant::now();
    let marker = serde_json::to_vec(&serde_json::json!({"complete": true, "adam_step": step,
        "state_sha256": state_sha256, "checkpoint_sha256": checkpoint_sha256}))
    .map_err(err)?;
    publish_new_bytes_v1(&parent, ".update.json.stage", "update.json", &marker).map_err(err)?;
    let marker_s = marked.elapsed().as_secs_f64();
    Ok(CommittedV1 {
        checkpoint_sha256,
        checkpoint_bytes: bytes.len(),
        state_sha256,
        sections,
        spans: serde_json::json!({"encode_s": encode_s, "publish_s": publish_s,
            "readback_s": readback_s, "marker_s": marker_s, "commit_s": started.elapsed().as_secs_f64()}),
    })
}

/// `score_witnesses_v1` over `threads` workers: the same rows and digest
/// (each group is scored by one worker; the digest is taken in order).
fn score_witnesses_parallel_v1<D: NetDimsV1>(
    state: &NativePolicyValueTrainStateDimsV1<D>,
    generation: FreshLineageGenerationV1,
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    threads: usize,
) -> Result<ScoreWitnessesV1, String>
where
    D::Net: ArchiveScorerV1 + Sync,
{
    use crate::training_math_v1::TrainingMathV1;
    let math = TrainingMathV1::PortableV1;
    let model = state.model_dims_v1();
    let threads = threads.clamp(1, 32);
    let span = groups.len().div_ceil(threads).max(1);
    type Rows = Vec<Vec<(Vec<u32>, u32)>>;
    let parts: Vec<Result<Rows, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = groups
            .chunks(span)
            .map(|part| {
                scope.spawn(move || -> Result<Rows, String> {
                    let mut out = Vec::with_capacity(part.len());
                    for group in part {
                        let mut rows = Vec::with_capacity(group.substeps.len());
                        for row in group.substeps {
                            let NativePolicyForwardInputV1::Encoded(view) = &row.forward else {
                                return Err(
                                    "archived companion needs original encoded views".into()
                                );
                            };
                            let scored = model.score_archived_v1(generation, **view, math)?;
                            ensure(
                                scored.logits.len() == row.expected_raw_action_logit_bits.len(),
                                "independent scorer changed the archived action shape",
                            )?;
                            rows.push((
                                scored.logits.iter().map(|l| l.to_bits()).collect(),
                                scored.value.to_bits(),
                            ));
                        }
                        out.push(rows);
                    }
                    Ok(out)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err("witness worker panicked".into()))
            })
            .collect()
    });
    let mut rows = Vec::with_capacity(groups.len());
    for part in parts {
        rows.extend(part?);
    }
    let mut witness_hash = Sha256::new();
    witness_hash.update(b"mtg-archived-fixed-scoring-witness/v1");
    witness_hash.update(serde_json::to_vec(&math).map_err(err)?);
    let (mut changed_logit_bits, mut changed_value_bits) = (0usize, 0usize);
    for (group, scored) in groups.iter().zip(&rows) {
        witness_hash.update((group.substeps.len() as u64).to_le_bytes());
        for (row, (logits, value)) in group.substeps.iter().zip(scored) {
            witness_hash.update((logits.len() as u64).to_le_bytes());
            for (&bits, &archived) in logits.iter().zip(row.expected_raw_action_logit_bits) {
                witness_hash.update(bits.to_le_bytes());
                changed_logit_bits += usize::from(bits != archived);
            }
            witness_hash.update(value.to_le_bytes());
            changed_value_bits += usize::from(*value != row.expected_value_bits);
        }
    }
    Ok(ScoreWitnessesV1 {
        rows,
        sha256: format!("{:x}", witness_hash.finalize()),
        label_logit_differences: changed_logit_bits,
        label_value_differences: changed_value_bits,
    })
}

/// The transfer counters of the batched device, for per-update deltas.
fn counters() -> Value {
    crate::gpu_exact_v1::batched_v2_receipt()
        .map(|r| {
            serde_json::json!({"h2d": r["host_to_device_bytes"], "d2h": r["device_to_host_bytes"],
            "state_uploads": r["state_uploads"], "chunks": r["chunks"], "passes": r["passes"]})
        })
        .unwrap_or(Value::Null)
}

/// The chain (see the module documentation).
#[allow(clippy::too_many_arguments)]
pub(super) fn run_v1<D: NetDimsV1>(
    updates: usize,
    state: &NativePolicyValueTrainStateDimsV1<D>,
    generation: FreshLineageGenerationV1,
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    value_targets: &[f32],
    advantages: &[f32],
    value_coefficient: f32,
    learning_rate: f32,
    threads: usize,
    codec: ChainCodecV1<'_, D>,
) -> Result<Value, String>
where
    D::Net: ArchiveScorerV1 + Sync,
{
    use crate::training_math_v1::TrainingMathV1;
    ensure(
        batched_v2::resident_installed(),
        "the resident chain needs --gpu-batched-v2-resident",
    )?;
    let root = std::path::PathBuf::from(
        std::env::var_os("MTG_ARCHIVED_CHAIN_DIR")
            .ok_or("MTG_ARCHIVED_CHAIN_DIR names the commit directory")?,
    );
    ensure(
        root.is_absolute(),
        "MTG_ARCHIVED_CHAIN_DIR must be absolute",
    )?;
    std::fs::create_dir_all(&root).map_err(err)?;
    ensure(
        std::fs::read_dir(&root).map_err(err)?.next().is_none(),
        "MTG_ARCHIVED_CHAIN_DIR must be empty",
    )?;
    // Per-arm CPU sets (MTG_ARCHIVED_ARM_CPUS with the arms cpu_v2 and
    // gpu_resident; Linux): each arm's step and commit run on its own set.
    let arm_cpus = arm_cpu_sets_v1()?;
    ensure(
        arm_cpus
            .keys()
            .all(|arm| arm == "cpu_v2" || arm == "gpu_resident"),
        "MTG_ARCHIVED_ARM_CPUS names an arm other than cpu_v2 or gpu_resident",
    )?;
    let process_cpus = thread_affinity_v1(None)?;
    let mut current = state.clone();
    current.set_training_math_dims_v1(TrainingMathV1::PortableV1);
    let start_sha256 = hex(&current.state_sha256_dims_v1().map_err(err)?);
    let lineage =
        batched_v2::lineage_sha256_v1(&["archived-resident-chain", &start_sha256, codec.name]);
    let mut steps = Vec::new();
    for k in 0..updates {
        // The predecessor's own scorer witnesses (outside the timed spans).
        let witness_started = Instant::now();
        let witnesses = if k == 0 {
            // The first update's witnesses by the M0 scorer itself, and the
            // parallel scorer must give the same digest.
            let serial =
                score_witnesses_v1(&current, generation, groups, TrainingMathV1::PortableV1)?;
            let parallel = score_witnesses_parallel_v1(&current, generation, groups, threads)?;
            ensure(
                parallel.sha256 == serial.sha256 && parallel.rows == serial.rows,
                "the parallel witness scorer differs from the serial one",
            )?;
            serial
        } else {
            score_witnesses_parallel_v1(&current, generation, groups, threads)?
        };
        let rows = bind_witness_rows_v1(groups, &witnesses);
        let bound = bind_witness_groups_v1(groups, &rows);
        let witness_s = witness_started.elapsed().as_secs_f64();
        let before = hex(&current.state_sha256_dims_v1().map_err(err)?);
        let order = if k % 2 == 0 {
            ["cpu_v2", "gpu_resident"]
        } else {
            ["gpu_resident", "cpu_v2"]
        };
        let mut arms = serde_json::Map::new();
        let mut outcomes = Vec::new();
        for arm in order {
            let gpu = arm == "gpu_resident";
            let pinned = arm_cpus.get(arm);
            let step_cpus = match pinned {
                Some(set) => thread_affinity_v1(Some(set))?,
                None => process_cpus.clone(),
            };
            let counters_before = counters();
            // The GPU arm's lease, held until this arm's promotion returns.
            let _lease = if gpu {
                Some(batched_v2::begin_update_v1(
                    batched_v2::ExpectedPredecessorV2 {
                        lineage_sha256: lineage.clone(),
                        adam_step: current.adam_step_dims_v1(),
                        state_sha256: before.clone(),
                    },
                )?)
            } else {
                None
            };
            let mode = if gpu {
                ModeV1::BatchedGpu
            } else {
                ModeV1::FixedTree
            };
            let (result, successor, seconds, capture) = step_v1(
                mode,
                threads,
                &current,
                generation,
                &bound,
                value_targets,
                advantages,
                value_coefficient,
                learning_rate,
            )?;
            let spans = if gpu {
                batched_v2::last_spans()
            } else {
                Value::Null
            };
            let committed = commit_v1(&codec, &root.join(arm).join(format!("{k:03}")), &successor)?;
            let promote_s = if gpu {
                let promoted = Instant::now();
                let views: [Vec<&[f32]>; 3] =
                    [0, 1, 2].map(|s| committed.sections[s].iter().map(Vec::as_slice).collect());
                batched_v2::promote_v1(&committed.state_sha256, [&views[0], &views[1], &views[2]])?;
                Some(promoted.elapsed().as_secs_f64())
            } else {
                None
            };
            if pinned.is_some() {
                thread_affinity_v1(Some(&process_cpus))?;
            }
            arms.insert(
                arm.to_owned(),
                serde_json::json!({"learner_s": seconds.step, "commit": committed.spans, "promote_s": promote_s,
                    "batched_spans": spans, "counters_before": counters_before, "counters_after": counters(),
                    "checkpoint_sha256": committed.checkpoint_sha256, "checkpoint_bytes": committed.checkpoint_bytes,
                    "step_cpus": step_cpus,
                    "state_sha256": committed.state_sha256,
                    "logits_sha256": hex(&capture.logits_sha256)}),
            );
            outcomes.push((arm, result, successor, committed, capture));
        }
        let (cpu, gpu) = if outcomes[0].0 == "cpu_v2" {
            (&outcomes[0], &outcomes[1])
        } else {
            (&outcomes[1], &outcomes[0])
        };
        let equal = cpu.1 == gpu.1
            && cpu.3.checkpoint_sha256 == gpu.3.checkpoint_sha256
            && cpu.3.state_sha256 == gpu.3.state_sha256
            && cpu.4.logits_sha256 == gpu.4.logits_sha256;
        let record = serde_json::json!({"update": k, "order": order, "predecessor_sha256": before,
            "witness_sha256": witnesses.sha256, "witness_s": witness_s, "cpu_equals_gpu": equal,
            "successor_sha256": cpu.3.state_sha256, "arms": arms});
        eprintln!("RESIDENT_CHAIN {record}");
        ensure(
            equal,
            &format!("resident chain update {k}: CPU v2 and resident GPU differ"),
        )?;
        steps.push(record);
        current = cpu.2.clone();
    }
    Ok(serde_json::json!({
        "schema": "mtg-kernel-archived-resident-chain/m1",
        "updates": updates,
        "codec": codec.name,
        "start_sha256": start_sha256,
        "lineage_sha256": lineage,
        "threads": threads,
        "steps": steps,
        "resident": batched_v2::resident_record_v1(),
        "batched": crate::gpu_exact_v1::batched_v2_receipt(),
    }))
}
