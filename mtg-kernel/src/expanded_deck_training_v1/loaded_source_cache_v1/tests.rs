use super::*;
use crate::card_def::KERNEL_CARDDB_HASH;
use crate::expanded_deck_training_v1::archive_distillation_v1::{
    ArchiveDistillationArmV1, ArchiveDistillationProvenanceV1,
};
use crate::expanded_deck_training_v1::{
    bits, hex, inference_identity_v1, initialize, load_expanded_update_inference_v1,
    ordinary_checkpoint_schema_v1, publish_json, sha,
    write_synthetic_fresh_source_with_parameters_v1, CollectionSamplerV1, ParameterBitsV1,
    GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1,
};
use crate::sideboard_play_policy_v1::{FrozenPlayObservationTransferV3, FRESH_FEATURE_IDENTITY_V3};
use crate::training_math_v1::TrainingMathV1;
use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};

const LEARNING_RATE: f32 = 0.0001;
const VALUE_COEFFICIENT: f32 = 0.5;

type LoadedV1 = (FrozenPlayPolicyV1, NativePolicyValueTrainStateV1);

/// Lookups on this thread that found an entry.
fn matches() -> u64 {
    MATCHES_FOR_TEST_V1.with(Cell::get)
}

/// Runs `load` on this thread with the cache switched off: a full load that
/// neither reads nor fills the cache.
fn bypassed<T>(load: impl FnOnce() -> T) -> T {
    BYPASS_FOR_TEST_V1.with(|bypass| bypass.set(true));
    let result = load();
    BYPASS_FOR_TEST_V1.with(|bypass| bypass.set(false));
    result
}

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "loaded-source-cache-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    root
}

/// A fresh-initialization source without a checkpoint, written under `root`.
fn fresh_source(root: &Path) -> ExpandedModelSourceV1 {
    fresh_source_with_v1(root, FRESH_FEATURE_IDENTITY_V3)
}

/// [`fresh_source`] under the feature identity `identity`.
fn fresh_source_with_v1(
    root: &Path,
    identity: crate::sideboard_play_policy_v1::FreshFeatureIdentityV1,
) -> ExpandedModelSourceV1 {
    let descriptor =
        write_synthetic_fresh_source_with_parameters_v1(&root.join("source"), identity, |_| {});
    let bytes = serde_json::to_vec(&descriptor).unwrap();
    let path = root.join("descriptor.json");
    fs::write(&path, &bytes).unwrap();
    ExpandedModelSourceV1 {
        play_import: PinnedFileV1 {
            path,
            sha256: sha(&bytes),
        },
        feature_transfer: FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: identity.feature_contract_digest.into(),
            expected_feature_encoding_digest: identity.feature_encoding_digest.into(),
        },
        checkpoint: None,
        s_learner: None,
        w_learner: None,
    }
}

/// A GAE checkpoint of `source` with moved parameters, Adam moments and step,
/// as an update would publish it, and the source that resumes it.
fn write_checkpoint(
    root: &Path,
    source: &ExpandedModelSourceV1,
) -> (ExpandedModelSourceV1, ExpandedCheckpointV1) {
    let (policy, state) = bypassed(|| initialize(source)).unwrap();
    let mut snapshot = state.snapshot_v1().unwrap();
    snapshot
        .parameters
        .iter_mut()
        .find(|p| p.name == "card_embedding.weight")
        .unwrap()
        .values[16] = 0.4375;
    snapshot.first_moments[0].values[16] = 0.125;
    snapshot.second_moments[0].values[16] = 0.0625;
    snapshot.adam_step = 12;
    let as_bits = |rows: &[crate::native_policy_value_net_v1::NativeNamedParameterV1]| {
        rows.iter().map(ParameterBitsV1::from_native).collect()
    };
    let identity = policy.feature_identity_v1();
    let saved = ExpandedCheckpointV1 {
        card_semantics: None,
        model_architecture_version: None,
        schema: ordinary_checkpoint_schema_v1(policy.identity_v1()).into(),
        feature_contract_digest: identity.feature_contract_digest.into(),
        feature_encoding_digest: identity.feature_encoding_digest.into(),
        card_db_hash: format!("{KERNEL_CARDDB_HASH:016x}"),
        source_import: policy.identity_v1().clone(),
        state_sha256: hex(&snapshot.state_sha256_v1().unwrap()),
        e_supported: None,
        soft_q: None,
        search_targets: None,
        ex1: None,
        adam_step: snapshot.adam_step,
        scorer_bias_anchor_bits: snapshot.scorer_bias_anchor_bits,
        parameters: as_bits(&snapshot.parameters),
        first_moments: as_bits(&snapshot.first_moments),
        second_moments: as_bits(&snapshot.second_moments),
        trajectories: (0..2)
            .map(|index| PinnedFileV1 {
                path: root.join(format!("episode-{index:04}.json")),
                sha256: format!("{index}").repeat(64),
            })
            .collect(),
        loss_identity: GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1.into(),
        gamma_bits: Some(1.0_f32.to_bits()),
        gae_lambda_bits: Some(0.9_f32.to_bits()),
        entropy_coefficient_bits: Some(0.0_f32.to_bits()),
        exploration: None,
        learning_rate_bits: LEARNING_RATE.to_bits(),
        value_coefficient_bits: VALUE_COEFFICIENT.to_bits(),
        registry_transfer: None,
        archive_distillation: None,
        training_math: TrainingMathV1::PlatformLibm,
        input_contract: None,
    };
    let directory = root.join("update-0000");
    fs::create_dir_all(&directory).unwrap();
    let pin = publish_json(&directory, "checkpoint.json", &saved).unwrap();
    let resumed = ExpandedModelSourceV1 {
        checkpoint: Some(pin),
        ..source.clone()
    };
    (resumed, saved)
}

fn assert_same_load(actual: &LoadedV1, expected: &LoadedV1, source: &ExpandedModelSourceV1) {
    let ((policy, state), (expected_policy, expected_state)) = (actual, expected);
    assert_eq!(
        state.state_sha256_v1().unwrap(),
        expected_state.state_sha256_v1().unwrap()
    );
    assert_eq!(state.adam_step_v1(), expected_state.adam_step_v1());
    assert_eq!(policy.identity_v1(), expected_policy.identity_v1());
    assert_eq!(
        policy.actual_model_identity_v1(),
        expected_policy.actual_model_identity_v1()
    );
    assert_eq!(
        bits(policy.embedding_rows_v1()),
        bits(expected_policy.embedding_rows_v1())
    );
    assert_eq!(
        inference_identity_v1(source, policy, state).unwrap(),
        inference_identity_v1(source, expected_policy, expected_state).unwrap()
    );
    // Every duplicate is handed out in its loaded state.
    policy.duplicate_loaded_v1().unwrap();
}

#[test]
fn a_cache_hit_equals_a_full_load_and_binds_the_update_inputs() {
    let root = temp_root("hit");
    let source = fresh_source(&root);
    let (resumed, saved) = write_checkpoint(&root, &source);
    for source in [&source, &resumed] {
        let full = bypassed(|| initialize(source)).unwrap();
        let before = matches();
        let first = initialize(source).unwrap();
        assert_eq!(matches(), before, "the first load reads everything");
        let second = initialize(source).unwrap();
        assert_eq!(matches(), before + 1, "the second load is a cache hit");
        assert_same_load(&first, &full, source);
        assert_same_load(&second, &full, source);
    }
    assert_ne!(
        initialize(&source).unwrap().1.state_sha256_v1().unwrap(),
        initialize(&resumed).unwrap().1.state_sha256_v1().unwrap(),
        "a checkpoint and its initial source are separate entries"
    );

    // Update validation's input binding, on a hit as on a full load.
    let trajectories = saved.trajectories.clone();
    let before = matches();
    load_expanded_update_inference_v1(&resumed, &trajectories, LEARNING_RATE, VALUE_COEFFICIENT)
        .unwrap();
    assert_eq!(matches(), before + 1);
    let mut other_trajectory = trajectories.clone();
    other_trajectory[1].sha256 = "d".repeat(64);
    let cases = [
        (other_trajectory, LEARNING_RATE, VALUE_COEFFICIENT),
        (trajectories[..1].to_vec(), LEARNING_RATE, VALUE_COEFFICIENT),
        (trajectories.clone(), 0.0003, VALUE_COEFFICIENT),
        (trajectories.clone(), LEARNING_RATE, 0.25),
    ];
    for (inputs, learning_rate, value_coefficient) in cases {
        let load = || {
            load_expanded_update_inference_v1(&resumed, &inputs, learning_rate, value_coefficient)
                .unwrap_err()
        };
        let full = bypassed(load);
        let before = matches();
        assert_eq!(load(), full);
        assert_eq!(matches(), before + 1);
        assert_eq!(full, "checkpoint inputs or optimizer settings differ");
    }
    let load = || {
        load_expanded_update_inference_v1(&source, &[], LEARNING_RATE, VALUE_COEFFICIENT)
            .unwrap_err()
    };
    let full = bypassed(load);
    let before = matches();
    assert_eq!(load(), full);
    assert_eq!(matches(), before + 1);
    assert_eq!(full, "update requires checkpoint");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_changed_or_missing_file_fails_a_hit_as_it_fails_a_full_load() {
    let root = temp_root("files");
    let source = fresh_source(&root);
    let (resumed, _) = write_checkpoint(&root, &source);
    let descriptor: ExpandedFreshInitializationSourceV1 =
        serde_json::from_slice(&fs::read(&source.play_import.path).unwrap()).unwrap();
    let reference = initialize(&resumed).unwrap();
    let files = [
        resumed.checkpoint.as_ref().unwrap().path.clone(),
        descriptor.parameters.path.clone(),
        descriptor.initialization.path.clone(),
    ];
    for path in files {
        let original = fs::read(&path).unwrap();
        let mut changed = original.clone();
        changed[original.len() / 2] ^= 1;
        for (label, bytes) in [("changed", Some(changed)), ("missing", None)] {
            match bytes {
                Some(bytes) => fs::write(&path, bytes).unwrap(),
                None => fs::remove_file(&path).unwrap(),
            }
            let full = bypassed(|| initialize(&resumed)).err().unwrap();
            let before = matches();
            let cached = initialize(&resumed).err().unwrap();
            assert_eq!(matches(), before + 1, "{label} {}", path.display());
            assert_eq!(cached, full, "{label} {}", path.display());
            fs::write(&path, &original).unwrap();
        }
        // The restored bytes load from the cache again.
        let before = matches();
        let restored = initialize(&resumed).unwrap();
        assert_eq!(matches(), before + 1);
        assert_same_load(&restored, &reference, &resumed);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn handed_out_duplicates_do_not_share_state_with_the_cache() {
    let root = temp_root("duplicates");
    let source = fresh_source(&root);
    let (resumed, _) = write_checkpoint(&root, &source);
    let reference = initialize(&resumed).unwrap();
    let (mut policy, _) = initialize(&resumed).unwrap();
    CollectionSamplerV1::UnclampedSoftmaxF64IcdfU53V1
        .apply_to_learner_v1(&mut policy)
        .unwrap();
    assert!(
        policy.duplicate_loaded_v1().is_err(),
        "a policy with a collection sampler is no longer in its loaded state"
    );
    let mut parameters = policy.training_parameters_v3();
    parameters[0].values[16] = -0.75;
    policy.replace_training_parameters_v3(&parameters).unwrap();
    assert_ne!(
        policy.actual_model_identity_v1(),
        reference.0.actual_model_identity_v1()
    );
    let before = matches();
    let again = initialize(&resumed).unwrap();
    assert_eq!(matches(), before + 1);
    assert_same_load(&again, &reference, &resumed);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn checkpoints_that_name_another_file_are_not_cached() {
    let root = temp_root("phase1");
    let source = fresh_source(&root);
    let (resumed, saved) = write_checkpoint(&root, &source);
    let descriptor_bytes = fs::read(&source.play_import.path).unwrap();
    let (policy, state) = bypassed(|| initialize(&resumed)).unwrap();
    let pin = |name: &str, fill: char| PinnedFileV1 {
        path: root.join(name),
        sha256: fill.to_string().repeat(64),
    };
    let mut phase1 = saved.clone();
    phase1.archive_distillation = Some(ArchiveDistillationProvenanceV1 {
        method: "archive-distillation".into(),
        lineage: "r1".into(),
        arm: ArchiveDistillationArmV1::Uniform,
        parent: resumed.checkpoint.clone().unwrap(),
        parent_state_sha256: saved.state_sha256.clone(),
        games: pin("games.jsonl", 'd'),
        archive_sources: vec![pin("ARCHIVE.jsonl", '5')],
        bank: pin("bank.json", 'e'),
        bank_rows_sha256: "f".repeat(64),
        anchor_sha256: "1".repeat(64),
        steps: 179,
        learning_rate_bits: LEARNING_RATE.to_bits(),
        phase1_state_sha256: "2".repeat(64),
        runtime_commit: "test".into(),
        cell: None,
        update_scope: Default::default(),
        rules_pathway: None,
    });
    remember_v1(&resumed, &descriptor_bytes, &policy, &state, Some(&phase1));
    let before = matches();
    assert!(lookup_v1(&resumed, &descriptor_bytes, None)
        .unwrap()
        .is_none());
    assert_eq!(matches(), before);
    // A checkpoint pin without the checkpoint it restored is refused too.
    remember_v1::<ParameterBitsV1>(&resumed, &descriptor_bytes, &policy, &state, None);
    assert!(lookup_v1(&resumed, &descriptor_bytes, None)
        .unwrap()
        .is_none());
    // The same load with an ordinary checkpoint is kept.
    remember_v1(&resumed, &descriptor_bytes, &policy, &state, Some(&saved));
    assert!(lookup_v1(&resumed, &descriptor_bytes, None)
        .unwrap()
        .is_some());
    assert_eq!(matches(), before + 1);
    fs::remove_dir_all(root).unwrap();
}

/// Flat-checkpoint hits on this thread.
fn flat_matches() -> u64 {
    FLAT_MATCHES_FOR_TEST_V1.with(Cell::get)
}

/// A V4 fresh source with a GAE checkpoint, its FlatV8 conversion, a FlatV7
/// checkpoint of the same state and the FlatV8 checkpoint's FlatV9
/// conversion: the three flat sources in that order, each with the update
/// inputs its checkpoint records.
fn flat_sources_v1(root: &Path) -> Vec<(ExpandedModelSourceV1, Vec<PinnedFileV1>)> {
    use crate::native_flat_tensorizer_v7::{
        FEATURE_CONTRACT_DIGEST_V7, FEATURE_ENCODING_DIGEST_V7,
    };
    use crate::native_flat_tensorizer_v8::{
        FEATURE_CONTRACT_DIGEST_V8, FEATURE_ENCODING_DIGEST_V8,
    };
    use crate::native_flat_tensorizer_v9::{
        FEATURE_CONTRACT_DIGEST_V9, FEATURE_ENCODING_DIGEST_V9,
    };
    let v4 = fresh_source_with_v1(
        root,
        crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
    );
    let (resumed, saved) = write_checkpoint(root, &v4);
    let v8 = crate::expanded_deck_training_v1::v8_inclusion_conversion_v1::write_v8_checkpoint_v1(
        resumed.checkpoint.as_ref().unwrap(),
        &root.join("v8").join("checkpoint.json"),
        7,
    )
    .unwrap();
    let v9 = crate::expanded_deck_training_v1::flat_v9_conversion_v1::write_v9_checkpoint_v1(
        &v8.pin,
        &root.join("v9-from-v8").join("checkpoint.json"),
    )
    .unwrap();
    let v7_saved = ExpandedCheckpointV1 {
        feature_contract_digest: FEATURE_CONTRACT_DIGEST_V7.into(),
        feature_encoding_digest: FEATURE_ENCODING_DIGEST_V7.into(),
        ..saved.clone()
    };
    let directory = root.join("v7");
    fs::create_dir_all(&directory).unwrap();
    let v7_pin = publish_json(&directory, "checkpoint.json", &v7_saved).unwrap();
    let flat = |contract: &str, encoding: &str, pin: PinnedFileV1| ExpandedModelSourceV1 {
        feature_transfer: FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: contract.into(),
            expected_feature_encoding_digest: encoding.into(),
        },
        checkpoint: Some(pin),
        ..v4.clone()
    };
    vec![
        (
            flat(
                FEATURE_CONTRACT_DIGEST_V8,
                FEATURE_ENCODING_DIGEST_V8,
                v8.pin,
            ),
            v8.parent.trajectories,
        ),
        (
            flat(
                FEATURE_CONTRACT_DIGEST_V7,
                FEATURE_ENCODING_DIGEST_V7,
                v7_pin,
            ),
            saved.trajectories,
        ),
        (
            flat(
                FEATURE_CONTRACT_DIGEST_V9,
                FEATURE_ENCODING_DIGEST_V9,
                v9.pin,
            ),
            v9.parent.trajectories,
        ),
    ]
}

#[test]
fn a_flat_checkpoint_hit_equals_a_full_load_and_binds_the_update_inputs() {
    let root = temp_root("flat-hit");
    for (source, trajectories) in flat_sources_v1(&root) {
        let full = bypassed(|| initialize(&source)).unwrap();
        let before = flat_matches();
        let first = initialize(&source).unwrap();
        assert_eq!(flat_matches(), before, "the first load reads everything");
        let second = initialize(&source).unwrap();
        assert_eq!(flat_matches(), before + 1, "the second load is a cache hit");
        assert_same_load(&first, &full, &source);
        assert_same_load(&second, &full, &source);
        assert_eq!(
            second.0.feature_identity_v1(),
            full.0.feature_identity_v1(),
            "a hit keeps the flat identity"
        );
        // Every parameter and moment bit of the restored state.
        assert_eq!(
            second.1.snapshot_v1().unwrap(),
            full.1.snapshot_v1().unwrap()
        );

        let before = flat_matches();
        load_expanded_update_inference_v1(&source, &trajectories, LEARNING_RATE, VALUE_COEFFICIENT)
            .unwrap();
        assert_eq!(flat_matches(), before + 1);
        let mut other_trajectory = trajectories.clone();
        other_trajectory[1].sha256 = "d".repeat(64);
        let cases = [
            (other_trajectory, LEARNING_RATE, VALUE_COEFFICIENT),
            (trajectories[..1].to_vec(), LEARNING_RATE, VALUE_COEFFICIENT),
            (trajectories.clone(), 0.0003, VALUE_COEFFICIENT),
            (trajectories.clone(), LEARNING_RATE, 0.25),
        ];
        for (inputs, learning_rate, value_coefficient) in cases {
            let load = || {
                load_expanded_update_inference_v1(
                    &source,
                    &inputs,
                    learning_rate,
                    value_coefficient,
                )
                .unwrap_err()
            };
            let full = bypassed(load);
            let before = flat_matches();
            assert_eq!(load(), full);
            assert_eq!(flat_matches(), before + 1);
            assert_eq!(full, "checkpoint inputs or optimizer settings differ");
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_changed_or_missing_file_fails_a_flat_hit_as_it_fails_a_full_load() {
    let root = temp_root("flat-files");
    for (source, _) in flat_sources_v1(&root) {
        let descriptor: ExpandedFreshInitializationSourceV1 =
            serde_json::from_slice(&fs::read(&source.play_import.path).unwrap()).unwrap();
        let reference = initialize(&source).unwrap();
        // The import itself is read and checked before any lookup.
        let files = [
            (source.play_import.path.clone(), 0),
            (source.checkpoint.as_ref().unwrap().path.clone(), 1),
            (descriptor.parameters.path.clone(), 1),
            (descriptor.initialization.path.clone(), 1),
        ];
        for (path, lookups) in files {
            let original = fs::read(&path).unwrap();
            let mut changed = original.clone();
            changed[original.len() / 2] ^= 1;
            let shortened = original[..original.len() - 1].to_vec();
            for (label, bytes) in [
                ("changed", Some(changed)),
                ("shortened", Some(shortened)),
                ("missing", None),
            ] {
                match bytes {
                    Some(bytes) => fs::write(&path, bytes).unwrap(),
                    None => fs::remove_file(&path).unwrap(),
                }
                let full = bypassed(|| initialize(&source)).err().unwrap();
                let before = flat_matches();
                let cached = initialize(&source).err().unwrap();
                let hits = before + lookups;
                assert_eq!(flat_matches(), hits, "{label} {}", path.display());
                assert_eq!(cached, full, "{label} {}", path.display());
                fs::write(&path, &original).unwrap();
            }
            let before = flat_matches();
            let restored = initialize(&source).unwrap();
            assert_eq!(flat_matches(), before + 1);
            assert_same_load(&restored, &reference, &source);
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn flat_entries_serve_only_flat_lookups() {
    let root = temp_root("flat-kinds");
    let (source, _) = flat_sources_v1(&root).remove(0);
    let descriptor_bytes = fs::read(&source.play_import.path).unwrap();
    initialize(&source).unwrap();
    // The generic lookup never serves a flat entry, even for its own source.
    let before = matches();
    assert!(lookup_v1(&source, &descriptor_bytes, None)
        .unwrap()
        .is_none());
    assert_eq!(matches(), before);
    assert!(lookup_flat_checkpoint_v1(&source, &descriptor_bytes, None)
        .unwrap()
        .is_some());
    // Other descriptor bytes, or the source without its checkpoint, miss.
    let mut other = descriptor_bytes.clone();
    other.push(b' ');
    assert!(lookup_flat_checkpoint_v1(&source, &other, None)
        .unwrap()
        .is_none());
    let without = ExpandedModelSourceV1 {
        checkpoint: None,
        ..source.clone()
    };
    assert!(lookup_flat_checkpoint_v1(&without, &descriptor_bytes, None)
        .unwrap()
        .is_none());
    fs::remove_dir_all(root).unwrap();
}

/// The same files under another requested identity: each of the three flat
/// checkpoints is refused as FlatV7, FlatV8 and FlatV9 unless it is one, with
/// the full load's error, while the right entry is in the cache.
#[test]
fn a_flat_entry_never_answers_for_another_flat_identity() {
    let root = temp_root("flat-identities");
    let sources: Vec<ExpandedModelSourceV1> = flat_sources_v1(&root)
        .into_iter()
        .map(|(source, _)| source)
        .collect();
    let descriptor_bytes = fs::read(&sources[0].play_import.path).unwrap();
    for (own, source) in sources.iter().enumerate() {
        for (other, requested) in sources.iter().enumerate() {
            let mixed = ExpandedModelSourceV1 {
                feature_transfer: requested.feature_transfer.clone(),
                ..source.clone()
            };
            clear_for_test_v1();
            let (policy, state) = initialize(source).unwrap();
            let before = flat_matches();
            initialize(source).unwrap();
            assert_eq!(flat_matches(), before + 1);
            if own == other {
                continue;
            }
            let full = bypassed(|| initialize(&mixed)).err().unwrap();
            assert_eq!(initialize(&mixed).err().unwrap(), full, "{own} as {other}");
            assert_eq!(flat_matches(), before + 1, "{own} as {other}");
            // Even a caller that offers this network under the other identity
            // keeps nothing.
            let bytes = fs::read(&source.checkpoint.as_ref().unwrap().path).unwrap();
            let saved: ExpandedCheckpointV1 = serde_json::from_slice(&bytes).unwrap();
            let identity = inference_identity_v1(source, &policy, &state).unwrap();
            remember_flat_checkpoint_v1(&mixed, &descriptor_bytes, &policy, &state, &saved);
            remember_flat_checkpoint_policy_v1(
                &mixed,
                &descriptor_bytes,
                &policy,
                &identity,
                &saved,
            );
            assert!(
                lookup_flat_checkpoint_policy_v1(&mixed, &descriptor_bytes, None)
                    .unwrap()
                    .is_none(),
                "{own} as {other}"
            );
        }
    }
    fs::remove_dir_all(root).unwrap();
}

/// Two FlatV9 checkpoints over one import, loaded in turn: every load gives
/// its own checkpoint's state, whether the cache still holds it or not.
#[test]
fn two_flat_v9_sources_in_turn_each_load_their_own_checkpoint() {
    let root = temp_root("flat-v9-turns");
    let (first, _) = flat_sources_v1(&root).remove(2);
    let bytes = fs::read(&first.checkpoint.as_ref().unwrap().path).unwrap();
    let mut saved: ExpandedCheckpointV1 = serde_json::from_slice(&bytes).unwrap();
    let (_, state) = bypassed(|| initialize(&first)).unwrap();
    let mut snapshot = state.snapshot_v1().unwrap();
    snapshot.parameters[0].values[17] += 0.25;
    snapshot.adam_step += 1;
    saved.parameters[0] = ParameterBitsV1::from_native(&snapshot.parameters[0]);
    saved.adam_step = snapshot.adam_step;
    saved.state_sha256 = hex(&snapshot.state_sha256_v1().unwrap());
    let second = ExpandedModelSourceV1 {
        checkpoint: Some(publish_json(&root, "second-v9.json", &saved).unwrap()),
        ..first.clone()
    };
    let sources = [&first, &second];
    let full = sources.map(|source| bypassed(|| initialize(source)).unwrap());
    assert_ne!(
        full[0].1.state_sha256_v1().unwrap(),
        full[1].1.state_sha256_v1().unwrap()
    );
    for round in 0..3 {
        for (source, full) in sources.iter().zip(&full) {
            for _ in 0..=round {
                assert_same_load(&initialize(source).unwrap(), full, source);
            }
        }
    }
    fs::remove_dir_all(root).unwrap();
}

/// A FlatV9 policy served from the cache computes the output bits of a loaded
/// one, through the plain forward and through the row cache.
#[test]
fn a_served_flat_v9_policy_scores_with_the_bits_of_a_loaded_one() {
    use crate::expanded_deck_training_v1::load_expanded_inference_v1;
    use crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2;
    use crate::native_flat_tensorizer_v9::schema_v9;
    use crate::sideboard_play_policy_v1::{FreshLineageGenerationV1, ReplayForwardRowsV1};
    let root = temp_root("flat-v9-scores");
    let (source, _) = flat_sources_v1(&root).remove(2);
    let (objects, actions) = (3, 4);
    let schema = schema_v9();
    let values = |count: usize| -> Vec<f32> {
        (0..count)
            .map(|i| ((i * 37 + 11) % 64) as f32 / 32.0 - 1.0)
            .collect()
    };
    let tensor = NativeFlatDecisionTensorV2 {
        state: values(schema.state_dim),
        object_features: values(objects * schema.object_feature_dim),
        object_card_ids: vec![1, 2, 700],
        object_groups: vec![0, 1, 2],
        object_node_ids: vec![0, 1, 2],
        edge_features: values(2 * schema.edge_feature_dim),
        edge_source_indices: vec![0, 1],
        edge_target_indices: vec![2, 0],
        action_features: values(actions * schema.action_feature_dim),
        action_ref_features: values(2 * schema.action_ref_feature_dim),
        action_ref_card_ids: vec![1, 700],
        action_ref_action_indices: vec![0, 3],
        action_ref_node_indices: vec![0, 2],
    };
    let score = |policy: &FrozenPlayPolicyV1, rows: Option<&mut ReplayForwardRowsV1>| {
        let output = policy
            .score_replay_tensor_ref_v1(FreshLineageGenerationV1::V4, &tensor, &[1, 2], rows)
            .unwrap();
        assert_eq!(output.logits.len(), actions);
        let mut bits: Vec<u32> = output.logits.iter().map(|x| x.to_bits()).collect();
        bits.push(output.value.to_bits());
        bits
    };
    let (loaded, _) = bypassed(|| load_expanded_inference_v1(&source)).unwrap();
    let expected = score(&loaded, None);
    assert!(expected.windows(2).any(|pair| pair[0] != pair[1]));
    load_expanded_inference_v1(&source).unwrap();
    let before = flat_matches();
    let (served, _) = load_expanded_inference_v1(&source).unwrap();
    assert_eq!(flat_matches(), before + 1);
    assert_eq!(served.training_math_v1(), loaded.training_math_v1());
    assert_eq!(score(&served, None), expected);
    let mut rows = ReplayForwardRowsV1::default();
    for _ in 0..2 {
        assert_eq!(score(&served, Some(&mut rows)), expected);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_flat_v7_source_with_a_v4_checkpoint_is_never_kept_and_still_refuses_an_update() {
    use crate::native_flat_tensorizer_v7::{
        FEATURE_CONTRACT_DIGEST_V7, FEATURE_ENCODING_DIGEST_V7,
    };
    let root = temp_root("flat-v7-transfer");
    let v4 = fresh_source_with_v1(
        &root,
        crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
    );
    let (resumed, saved) = write_checkpoint(&root, &v4);
    let source = ExpandedModelSourceV1 {
        feature_transfer: FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V7.into(),
            expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V7.into(),
        },
        ..resumed
    };
    let descriptor_bytes = fs::read(&source.play_import.path).unwrap();
    let full = bypassed(|| initialize(&source)).unwrap();
    let before = flat_matches();
    for _ in 0..2 {
        assert_same_load(&initialize(&source).unwrap(), &full, &source);
    }
    assert_eq!(
        flat_matches(),
        before,
        "the V4-to-V7 transfer is never a flat hit"
    );
    assert!(lookup_flat_checkpoint_v1(&source, &descriptor_bytes, None)
        .unwrap()
        .is_none());
    let load = || {
        load_expanded_update_inference_v1(
            &source,
            &saved.trajectories,
            LEARNING_RATE,
            VALUE_COEFFICIENT,
        )
        .unwrap_err()
    };
    let refusal = bypassed(load);
    assert_eq!(
        refusal,
        "a FlatV7 update's checkpoint has the FlatV7 identity"
    );
    assert_eq!(load(), refusal);
    assert_eq!(load(), refusal);
    assert_eq!(flat_matches(), before);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_flat_checkpoint_that_names_another_file_is_never_kept() {
    let root = temp_root("flat-phase1");
    let (source, _) = flat_sources_v1(&root).remove(0);
    let descriptor_bytes = fs::read(&source.play_import.path).unwrap();
    let saved: ExpandedCheckpointV1 =
        serde_json::from_slice(&fs::read(&source.checkpoint.as_ref().unwrap().path).unwrap())
            .unwrap();
    let (policy, state) = bypassed(|| initialize(&source)).unwrap();
    clear_for_test_v1();
    let pin = |name: &str, fill: char| PinnedFileV1 {
        path: root.join(name),
        sha256: fill.to_string().repeat(64),
    };
    let mut phase1 = saved.clone();
    phase1.archive_distillation = Some(ArchiveDistillationProvenanceV1 {
        method: "archive-distillation".into(),
        lineage: "r1".into(),
        arm: ArchiveDistillationArmV1::Uniform,
        parent: source.checkpoint.clone().unwrap(),
        parent_state_sha256: saved.state_sha256.clone(),
        games: pin("games.jsonl", 'd'),
        archive_sources: vec![pin("ARCHIVE.jsonl", '5')],
        bank: pin("bank.json", 'e'),
        bank_rows_sha256: "f".repeat(64),
        anchor_sha256: "1".repeat(64),
        steps: 179,
        learning_rate_bits: LEARNING_RATE.to_bits(),
        phase1_state_sha256: "2".repeat(64),
        runtime_commit: "test".into(),
        cell: None,
        update_scope: Default::default(),
        rules_pathway: None,
    });
    remember_flat_checkpoint_v1(&source, &descriptor_bytes, &policy, &state, &phase1);
    let before = flat_matches();
    assert!(lookup_flat_checkpoint_v1(&source, &descriptor_bytes, None)
        .unwrap()
        .is_none());
    assert_eq!(flat_matches(), before);
    // The same load with its own checkpoint record is kept.
    remember_flat_checkpoint_v1(&source, &descriptor_bytes, &policy, &state, &saved);
    assert!(lookup_flat_checkpoint_v1(&source, &descriptor_bytes, None)
        .unwrap()
        .is_some());
    assert_eq!(flat_matches(), before + 1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn policy_and_identity_lookups_copy_zero_state_bytes_and_upgrade_cleanly() {
    use crate::expanded_deck_training_v1::load_expanded_inference_v1;
    use crate::expanded_deck_training_v1::loaded_source_profile_v1::{
        counts_v1, reset_for_test_v1, scoped_v1, LoadRoleV1,
    };

    let root = crate::test_temp_dir_v1::TempTestDir::new_v1("loaded-source-cache-policy-split");
    let source = fresh_source(&root);
    let (resumed, saved) = write_checkpoint(&root, &source);
    let descriptor_bytes = fs::read(&resumed.play_import.path).unwrap();

    clear_for_test_v1();
    reset_for_test_v1();

    // First inference load populates a policy-only entry: zero kept state bytes.
    let (first_policy, first_identity) = scoped_v1(LoadRoleV1::Opponent, || {
        load_expanded_inference_v1(&resumed)
    })
    .unwrap();
    let counts = counts_v1(LoadRoleV1::Opponent);
    assert_eq!(
        (
            counts.cache_misses,
            counts.cache_kept,
            counts.kept_state_bytes,
            counts.served_state_bytes,
        ),
        (1, 1, 0, 0)
    );
    let policy_bytes = counts.kept_policy_bytes;
    assert!(policy_bytes > 0);

    // Second inference load hits `serve_policy_v1`: zero served state bytes.
    let (second_policy, second_identity) = scoped_v1(LoadRoleV1::Opponent, || {
        load_expanded_inference_v1(&resumed)
    })
    .unwrap();
    assert_eq!(second_identity, first_identity);
    assert_eq!(
        second_policy.actual_model_identity_v1(),
        first_policy.actual_model_identity_v1()
    );
    let counts = counts_v1(LoadRoleV1::Opponent);
    assert_eq!(
        (
            counts.cache_hits,
            counts.policy_served,
            counts.state_served,
            counts.identity_served,
            counts.served_state_bytes,
            counts.served_policy_bytes,
        ),
        (1, 1, 0, 0, 0, policy_bytes)
    );

    // Update validation hits `serve_identity_v1`: zero policy bytes and zero state bytes.
    let validated_identity = scoped_v1(LoadRoleV1::UpdateValidation, || {
        load_expanded_update_inference_v1(
            &resumed,
            &saved.trajectories,
            LEARNING_RATE,
            VALUE_COEFFICIENT,
        )
    })
    .unwrap();
    assert_eq!(validated_identity, first_identity);
    let val_counts = counts_v1(LoadRoleV1::UpdateValidation);
    assert_eq!(
        (
            val_counts.cache_hits,
            val_counts.identity_served,
            val_counts.policy_served,
            val_counts.state_served,
            val_counts.served_state_bytes,
            val_counts.served_policy_bytes,
        ),
        (1, 1, 0, 0, 0, 0)
    );

    // State-requiring lookup misses cleanly on a policy-only entry, then upgrades in place.
    assert!(scoped_v1(LoadRoleV1::UpdateLearner, || {
        lookup_v1(&resumed, &descriptor_bytes, None)
    })
    .unwrap()
    .is_none());
    let full = scoped_v1(LoadRoleV1::UpdateLearner, || initialize(&resumed)).unwrap();
    let hit = scoped_v1(LoadRoleV1::UpdateLearner, || initialize(&resumed)).unwrap();
    assert_same_load(&hit, &full, &resumed);
    let learner_counts = counts_v1(LoadRoleV1::UpdateLearner);
    assert_eq!(learner_counts.state_served, 1);
    assert!(learner_counts.served_state_bytes > 0);

    // Re-remembering policy-only never downgrades an upgraded entry that already holds state.
    remember_policy_v1(
        &resumed,
        &descriptor_bytes,
        &full.0,
        &first_identity,
        Some(&saved),
    );
    assert!(lookup_v1(&resumed, &descriptor_bytes, None)
        .unwrap()
        .is_some());

    // Flat checkpoints obey the exact same policy/identity split.
    let flat_root = root.join("flat");
    fs::create_dir_all(&flat_root).unwrap();
    for (flat_source, trajectories) in flat_sources_v1(&flat_root) {
        clear_for_test_v1();
        reset_for_test_v1();
        let (_, flat_identity) = scoped_v1(LoadRoleV1::Opponent, || {
            load_expanded_inference_v1(&flat_source)
        })
        .unwrap();
        let (_, flat_identity_hit) = scoped_v1(LoadRoleV1::Opponent, || {
            load_expanded_inference_v1(&flat_source)
        })
        .unwrap();
        assert_eq!(flat_identity_hit, flat_identity);
        let opp = counts_v1(LoadRoleV1::Opponent);
        assert_eq!(
            (
                opp.kept_state_bytes,
                opp.served_state_bytes,
                opp.policy_served
            ),
            (0, 0, 1)
        );
        let check_id = scoped_v1(LoadRoleV1::UpdateValidation, || {
            load_expanded_update_inference_v1(
                &flat_source,
                &trajectories,
                LEARNING_RATE,
                VALUE_COEFFICIENT,
            )
        })
        .unwrap();
        assert_eq!(check_id, flat_identity);
        let val = counts_v1(LoadRoleV1::UpdateValidation);
        assert_eq!(
            (
                val.identity_served,
                val.served_policy_bytes,
                val.served_state_bytes
            ),
            (1, 0, 0)
        );
    }
}

#[test]
fn streaming_pin_checks_verify_multi_chunk_files_without_changing_errors() {
    use crate::expanded_deck_training_v1::fresh_initialization_source::{
        check_actual_in_v1, read_actual_in_v1,
    };
    use crate::expanded_deck_training_v1::verified_bytes_cache_v1::VerifiedBytesCacheV1;
    use crate::expanded_deck_training_v1::{check_pinned_in_v1, read_pinned_bytes_in_v1};

    let root = crate::test_temp_dir_v1::TempTestDir::new_v1("streaming-pin-checks");
    let payload: Vec<u8> = (0..205_113usize)
        .map(|index| ((index.wrapping_mul(37) ^ (index >> 8)) & 0xff) as u8)
        .collect();
    let file_path = root.join("multi-chunk.bin");
    fs::write(&file_path, &payload).unwrap();
    let pin = PinnedFileV1 {
        path: file_path.canonicalize().unwrap(),
        sha256: sha(&payload),
    };
    let cap = payload.len() + 16;

    for resident in [false, true] {
        let cache = VerifiedBytesCacheV1::new_v1(16 * 1024 * 1024, 64);
        if resident {
            cache.enable_resident_for_test_v1();
        }
        // Cold pass hashes by streaming 64 KiB chunks; after a full read
        // populates the memo, the warm pass streams against memoized bytes.
        check_pinned_in_v1(&cache, &pin).unwrap();
        check_actual_in_v1(&cache, &pin, cap).unwrap();
        assert_eq!(read_pinned_bytes_in_v1(&cache, &pin).unwrap(), payload);
        check_pinned_in_v1(&cache, &pin).unwrap();
        check_actual_in_v1(&cache, &pin, cap).unwrap();
        let diag = cache.diagnostics_v1();
        assert_eq!(diag["hashed"], 3);
        assert_eq!(diag["compared_hits"], if resident { 0 } else { 2 });
        assert_eq!(diag["resident_hits"], if resident { 2 } else { 0 });

        if !resident {
            for offset in [0usize, 65_535, 65_536, 150_000, payload.len() - 1] {
                let mut mutated = payload.clone();
                mutated[offset] ^= 0x01;
                fs::write(&pin.path, &mutated).unwrap();
                assert_eq!(
                    check_pinned_in_v1(&cache, &pin).unwrap_err(),
                    read_pinned_bytes_in_v1(&cache, &pin).unwrap_err(),
                    "offset {offset}"
                );
                assert_eq!(
                    check_actual_in_v1(&cache, &pin, cap).unwrap_err(),
                    read_actual_in_v1(&cache, &pin, cap).unwrap_err(),
                    "actual offset {offset}"
                );
            }
            for variant in [
                payload[..payload.len() - 1].to_vec(),
                [&payload[..], &[0xaa]].concat(),
                vec![0u8; cap + 1],
            ] {
                fs::write(&pin.path, &variant).unwrap();
                assert_eq!(
                    check_pinned_in_v1(&cache, &pin).unwrap_err(),
                    read_pinned_bytes_in_v1(&cache, &pin).unwrap_err(),
                );
                assert_eq!(
                    check_actual_in_v1(&cache, &pin, cap).unwrap_err(),
                    read_actual_in_v1(&cache, &pin, cap).unwrap_err(),
                );
            }
            fs::remove_file(&pin.path).unwrap();
            assert_eq!(
                check_pinned_in_v1(&cache, &pin).is_err(),
                read_pinned_bytes_in_v1(&cache, &pin).is_err(),
            );
            assert_eq!(
                check_actual_in_v1(&cache, &pin, cap).is_err(),
                read_actual_in_v1(&cache, &pin, cap).is_err(),
            );
            let dir_pin = PinnedFileV1 {
                path: root.path().canonicalize().unwrap(),
                sha256: pin.sha256.clone(),
            };
            assert_eq!(
                check_pinned_in_v1(&cache, &dir_pin).unwrap_err(),
                read_pinned_bytes_in_v1(&cache, &dir_pin).unwrap_err(),
            );
            assert_eq!(
                check_actual_in_v1(&cache, &dir_pin, cap).unwrap_err(),
                read_actual_in_v1(&cache, &dir_pin, cap).unwrap_err(),
            );
            fs::write(&pin.path, &payload).unwrap();
            check_pinned_in_v1(&cache, &pin).unwrap();
            check_actual_in_v1(&cache, &pin, cap).unwrap();
        }
    }
}

/// FlatV9 genesis (M2 task T6): a V4 checkpoint converts to FlatV8 and then
/// to FlatV9, which loads under a FlatV9 source with the FlatV9 identity and
/// the parent's Adam step; a second conversion to the same path, a FlatV9
/// parent and a non-FlatV8 parent are refused.
#[test]
fn a_flat_v8_checkpoint_converts_to_a_loadable_flat_v9_genesis() {
    use crate::expanded_deck_training_v1::flat_v9_conversion_v1::write_v9_checkpoint_v1;
    use crate::native_flat_tensorizer_v9::{
        FEATURE_CONTRACT_DIGEST_V9, FEATURE_ENCODING_DIGEST_V9,
    };
    let root = temp_root("flat-v9-genesis");
    let (v8_source, _) = flat_sources_v1(&root).into_iter().next().unwrap();
    let v8_pin = v8_source.checkpoint.clone().unwrap();
    let output = root.join("v9").join("checkpoint.json");
    let written = write_v9_checkpoint_v1(&v8_pin, &output).unwrap();
    assert!(
        write_v9_checkpoint_v1(&v8_pin, &output).is_err(),
        "no overwrite"
    );
    let v9_source = ExpandedModelSourceV1 {
        feature_transfer: FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V9.into(),
            expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V9.into(),
        },
        checkpoint: Some(written.pin.clone()),
        ..v8_source.clone()
    };
    let (policy, state) = initialize(&v9_source).unwrap();
    assert_eq!(
        policy.feature_identity_v1(),
        crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V9
    );
    assert_eq!(
        state.snapshot_v1().unwrap().adam_step,
        written.parent.adam_step
    );
    assert_eq!(
        hex(&state.state_sha256_v1().unwrap()),
        written.provenance.child_state_sha256
    );
    let mut invalid = written.parent;
    invalid.card_db_hash = "0000000000000000".into();
    let bad_registry = publish_json(&root, "bad-registry.json", &invalid).unwrap();
    let invalid_output = root.join("invalid-v9.json");
    assert!(write_v9_checkpoint_v1(&bad_registry, &invalid_output)
        .err()
        .unwrap()
        .contains("registry differs"));
    invalid.card_db_hash = format!("{KERNEL_CARDDB_HASH:016x}");
    invalid.gae_lambda_bits = Some(f32::NAN.to_bits());
    let bad_loss = publish_json(&root, "bad-loss.json", &invalid).unwrap();
    assert!(write_v9_checkpoint_v1(&bad_loss, &invalid_output)
        .err()
        .unwrap()
        .contains("checkpoint GAE scalars"));
    assert!(!invalid_output.exists());

    // Only a FlatV8 parent converts.
    assert!(write_v9_checkpoint_v1(&written.pin, &root.join("v9b").join("c.json")).is_err());
    let v4_pin = flat_sources_v1(&temp_root("flat-v9-genesis-v4"))
        .into_iter()
        .nth(1)
        .unwrap()
        .0
        .checkpoint
        .unwrap();
    assert!(write_v9_checkpoint_v1(&v4_pin, &root.join("v9c").join("c.json")).is_err());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn fresh_flat_v9_portable_genesis_restores_with_zero_adam_state() {
    use crate::expanded_deck_training_v1::flat_v9_conversion_v1::{
        write_flat_v9_portable_genesis_v1, write_flat_v9_receipt_v1,
        FlatV9PortableGenesisRequestV1, V9_PORTABLE_GENESIS_REQUEST_SCHEMA_V1,
    };
    use crate::expanded_deck_training_v1::initialize_any_math_v1;
    use crate::native_flat_tensorizer_v9::{
        FEATURE_CONTRACT_DIGEST_V9, FEATURE_ENCODING_DIGEST_V9,
    };

    let root = temp_root("flat-v9-portable-genesis");
    let source = fresh_source_with_v1(
        &root,
        crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
    );
    let output = root.join("v9").join("checkpoint.json");
    let mut request = FlatV9PortableGenesisRequestV1 {
        schema: V9_PORTABLE_GENESIS_REQUEST_SCHEMA_V1.into(),
        source: source.clone(),
        output_checkpoint: output.clone(),
    };
    let receipt = write_flat_v9_portable_genesis_v1(&request).unwrap();
    let checkpoint_pin: PinnedFileV1 =
        serde_json::from_value(receipt["checkpoint"].clone()).unwrap();
    let bytes = fs::read(&output).unwrap();
    assert_eq!(checkpoint_pin.sha256, sha(&bytes));
    let saved: ExpandedCheckpointV1 = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved.loss_identity, GAE_ADVANTAGE_VALUE_LOSS_IDENTITY_V1);
    assert_eq!(saved.gamma_bits, Some(1.0_f32.to_bits()));
    assert_eq!(saved.gae_lambda_bits, Some(0.9_f32.to_bits()));
    assert_eq!(saved.entropy_coefficient_bits, Some(0));
    assert_eq!(saved.learning_rate_bits, LEARNING_RATE.to_bits());
    assert_eq!(saved.value_coefficient_bits, VALUE_COEFFICIENT.to_bits());
    assert!(saved.trajectories.is_empty());

    let v9_source = ExpandedModelSourceV1 {
        feature_transfer: FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V9.into(),
            expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V9.into(),
        },
        checkpoint: Some(checkpoint_pin),
        ..source
    };
    let (policy, state) = initialize_any_math_v1(&v9_source).unwrap();
    assert_eq!(
        policy.feature_identity_v1(),
        crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V9
    );
    assert_eq!(policy.training_math_v1(), TrainingMathV1::PortableV1);
    assert_eq!(hex(&state.state_sha256_v1().unwrap()), saved.state_sha256);
    let snapshot = state.snapshot_v1().unwrap();
    assert_eq!(snapshot.parameters.len(), 37);
    let state_weight = snapshot
        .parameters
        .iter()
        .find(|tensor| tensor.name == "state_encoder.0.weight")
        .unwrap();
    let state_width = crate::native_flat_tensorizer_v9::V9_STATE_FEATURE_DIM_V1;
    let v8_width = crate::native_flat_tensorizer_v2::NATIVE_FLAT_STATE_FEATURE_DIM_V2;
    for row in state_weight.values.chunks_exact(state_weight.shape[1]) {
        assert!(row[v8_width..state_width]
            .iter()
            .all(|value| value.to_bits() == 0));
    }
    let object_weight = snapshot
        .parameters
        .iter()
        .find(|tensor| tensor.name == "object_encoder.0.weight")
        .unwrap();
    let object_width = crate::native_flat_tensorizer_v9::V9_OBJECT_FEATURE_DIM_V1;
    let v8_object_width = crate::native_flat_tensorizer_v2::NATIVE_FLAT_OBJECT_FEATURE_DIM_V2;
    for row in object_weight.values.chunks_exact(object_weight.shape[1]) {
        assert!(row[v8_object_width..object_width]
            .iter()
            .all(|value| value.to_bits() == 0));
    }
    assert_eq!(snapshot.adam_step, 0);
    for tensor in snapshot
        .first_moments
        .iter()
        .chain(&snapshot.second_moments)
    {
        assert!(tensor.values.iter().all(|value| value.to_bits() == 0));
    }

    assert!(write_flat_v9_receipt_v1(&output, &receipt).is_err());
    assert_eq!(fs::read(&output).unwrap(), bytes);
    let receipt_path = root.join("receipt.json");
    write_flat_v9_receipt_v1(&receipt_path, &receipt).unwrap();
    let readback: serde_json::Value =
        serde_json::from_slice(&fs::read(receipt_path).unwrap()).unwrap();
    assert_eq!(readback, receipt);

    request.source.checkpoint = v9_source.checkpoint;
    request.output_checkpoint = root.join("unexpected.json");
    assert!(write_flat_v9_portable_genesis_v1(&request).is_err());
    assert!(!request.output_checkpoint.exists());
    let _ = fs::remove_dir_all(root);
}

const RESIDENT_FLAT_V9_CHILD_ENV_V1: &str = "MTG_KERNEL_RESIDENT_FLAT_V9_CHILD_V1";

/// With resident reads on, a damaged parameter file fails a repeated FlatV9
/// load exactly as it does without this cache. Resident reads only turn on
/// and the byte budget is read once, so the case runs in its own process.
#[test]
fn a_resident_flat_v9_load_still_finds_a_damaged_parameter_file() {
    let root = temp_root("resident-flat-v9-size");
    let (source, _) = flat_sources_v1(&root).remove(2);
    let (checkpoint, parameters) = resident_flat_v9_files_v1(&source);
    let length = |pin: &PinnedFileV1| fs::metadata(&pin.path).unwrap().len();
    // Room for the checkpoint and its entry, not for the parameters as well.
    let budget_mib = (length(&checkpoint) + (64 << 10)).div_ceil(1 << 20);
    assert!(budget_mib << 20 < length(&checkpoint) + length(&parameters));
    fs::remove_dir_all(root).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "expanded_deck_training_v1::loaded_source_cache_v1::tests::resident_flat_v9_child_v1",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(RESIDENT_FLAT_V9_CHILD_ENV_V1, "1")
        .env(
            "MTG_KERNEL_VERIFIED_BYTES_CACHE_MIB",
            budget_mib.to_string(),
        )
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "child failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The checkpoint and the parameter file of a flat source.
fn resident_flat_v9_files_v1(source: &ExpandedModelSourceV1) -> (PinnedFileV1, PinnedFileV1) {
    let descriptor: ExpandedFreshInitializationSourceV1 =
        serde_json::from_slice(&fs::read(&source.play_import.path).unwrap()).unwrap();
    (source.checkpoint.clone().unwrap(), descriptor.parameters)
}

#[test]
#[ignore = "run by a_resident_flat_v9_load_still_finds_a_damaged_parameter_file"]
fn resident_flat_v9_child_v1() {
    if std::env::var(RESIDENT_FLAT_V9_CHILD_ENV_V1).as_deref() != Ok("1") {
        return;
    }
    use crate::expanded_deck_training_v1::load_expanded_inference_v1;
    let root = temp_root("resident-flat-v9");
    let (source, _) = flat_sources_v1(&root).remove(2);
    let (checkpoint, parameters) = resident_flat_v9_files_v1(&source);
    let cache = verified_bytes_cache_v1::global_v1();
    let held = |pin: &PinnedFileV1| cache.peek_held_v1(&pin.path, &pin.sha256).is_some();
    let flat_entries = || {
        with_entries_v1(|entries| {
            entries
                .iter()
                .filter(|entry| matches!(entry.kind, VerifiableSourceKindV1::FlatCheckpoint(_)))
                .count()
        })
        .unwrap()
    };
    clear_for_test_v1();
    load_expanded_inference_v1(&source).unwrap();
    assert_eq!(flat_entries(), 1, "without resident reads the load is kept");
    clear_for_test_v1();

    // A run may load its source between its admission and its acceptance,
    // which turns resident reads on (`line_b_frozen_sha256_v1`).
    let mut run = cache.enter_run_v1(true).unwrap();
    load_expanded_inference_v1(&source).unwrap();
    assert!(!cache.resident_v1());
    assert_eq!(flat_entries(), 0);
    run.accept_v1();
    assert!(cache.resident_v1());

    load_expanded_inference_v1(&source).unwrap();
    assert_eq!(flat_entries(), 0);
    assert!(held(&checkpoint) && !held(&parameters));
    let length = fs::metadata(&parameters.path).unwrap().len();
    fresh_initialization_source::read_actual_in_v1(cache, &parameters, length as usize).unwrap();
    assert!(held(&parameters) && !held(&checkpoint));

    let mut damaged = fs::read(&parameters.path).unwrap();
    let middle = damaged.len() / 2;
    damaged[middle] ^= 1;
    fs::write(&parameters.path, &damaged).unwrap();
    assert_eq!(fs::metadata(&parameters.path).unwrap().len(), length);
    // The full load reads and holds the checkpoint again, which drops the
    // parameters' held bytes, so the damaged file itself is read.
    assert_eq!(
        load_expanded_inference_v1(&source).err().as_deref(),
        Some("fresh input bytes differ from their size bound or SHA256 pin")
    );
    fs::remove_dir_all(root).unwrap();
}
