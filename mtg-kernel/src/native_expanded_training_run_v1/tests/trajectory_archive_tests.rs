//! Archive-light (`trajectory_archive_v1`) through the run driver. A matched
//! full and light pair trains the same bytes and chain, and every update of
//! the light run regenerates to the full run's exact trajectory bytes. A light
//! run resumes from a crash around its prune to the uninterrupted bytes. The
//! mode never switches in place, and a continuation chains from its parent.
//! Every receipt pins the archive, and retained files stay hash-resolving.

use super::*;
use crate::native_expanded_training_run_v1::trajectory_archive_v1::{
    arm_fail_before_prune_for_test_v1, arm_fail_during_prune_for_test_v1, chain_genesis_v1,
    chain_link_v1, regenerate_trajectories_v1, sample_offset_v1, verify_trajectory_archive_v1,
    TrajectoryArchiveV1,
};

fn light_v1(sample_interval: u32, sample_seed: u64) -> TrajectoryArchiveV1 {
    TrajectoryArchiveV1::Light {
        sample_interval,
        sample_seed,
        previous_iteration: None,
    }
}

/// Seed 11 at interval 2 keeps lineage updates 0 and 3 of 0..4 (golden
/// offsets 0 and 1, computed independently with Python's hashlib).
const RETAINED_V1: [usize; 2] = [0, 3];

/// Four updates of two games each, with parallel collection, a prepared
/// update and the tolerant retry ledger. One game plays the current learner
/// and the other the initial source (updates 0 and 1) or the output of
/// update `u - 2`, so a regeneration resolves every kind of committed source.
fn archive_config_v1(
    label: &str,
) -> (
    crate::test_temp_dir_v1::TempTestDir,
    NativeExpandedTrainingRunV1,
) {
    let (root, mut config) = parallel_two_iteration_config_v1(label);
    let template = config.iterations[0].clone();
    config.iterations = (0..4usize)
        .map(|iteration| {
            let mut planned = template.clone();
            for (slot, scheduled) in planned.episodes.iter_mut().enumerate() {
                scheduled.episode.id = format!("{label}-archive-{iteration}-{slot}");
                scheduled.episode.seed = 2_026_113_001 + 10 * iteration as u64 + slot as u64;
            }
            planned.episodes[1].opponent = if iteration < 2 {
                ExpandedOpponentAssignmentV1::Initial
            } else {
                ExpandedOpponentAssignmentV1::CompletedIteration {
                    index: iteration - 2,
                }
            };
            planned
        })
        .collect();
    config.max_non_natural_episode_fraction = 0.5;
    (root, config)
}

fn committed_trajectories_v1(receipt: &Value) -> Vec<PinnedFileV1> {
    let collection = read_pin(&parse_pin(receipt, "collection").unwrap()).unwrap();
    serde_json::from_value(collection["trajectories"].clone()).unwrap()
}

/// What two runs of one plan must share in each receipt kind: every member
/// but timing telemetry, the pins of timed receipts and the archive record.
fn training_members_v1(name: &str, document: &Value) -> Value {
    let pick = |keys: &[&str]| -> Value {
        keys.iter()
            .map(|key| ((*key).to_owned(), document[*key].clone()))
            .collect::<serde_json::Map<_, _>>()
            .into()
    };
    match name {
        "collection.json" => pick(&[
            "complete",
            "source",
            "behavior_state_sha256",
            "trajectories",
            "non_natural_ledger",
        ]),
        "update.json" => pick(&[
            "complete",
            "source",
            "trajectories",
            "before_state_sha256",
            "after_state_sha256",
            "adam_step",
            "checkpoint",
        ]),
        "update-input.json" => document["collection"]["path"].clone(),
        "complete.json" => json!({
            "members": pick(&["schema", "iteration", "source", "episodes_sha256",
                "output_identity", "engine", "non_natural_ledger"]),
            "collection": document["collection"]["path"],
            "update": document["update"]["path"],
        }),
        "completion.json" => pick(&[
            "complete",
            "completed_iterations",
            "planned_iterations",
            "source",
            "actual_identity",
            "engine",
        ]),
        "run.json" => {
            let mut plan = document.clone();
            plan.as_object_mut().unwrap().remove("trajectory_archive");
            plan["config"]
                .as_object_mut()
                .unwrap()
                .remove("trajectory_archive");
            plan
        }
        other => panic!("{other} is not a receipt"),
    }
}

/// `candidate` holds the files of `reference` but `absent` (relative paths),
/// and nothing else. Every file that is not a timed receipt has the same
/// bytes (trajectories, checkpoints, commands, retry ledgers), and every
/// receipt has the same training members. With `same_archive`, the archive
/// records of the iteration receipts and the completion match too.
fn assert_runs_train_alike_v1(
    reference: &Path,
    candidate: &Path,
    absent: &BTreeSet<PathBuf>,
    same_archive: bool,
    label: &str,
) {
    let reference_files = files_under_v1(reference);
    let candidate_files = files_under_v1(candidate);
    let expected: Vec<&PathBuf> = reference_files
        .keys()
        .filter(|path| !absent.contains(*path))
        .collect();
    assert_eq!(
        candidate_files.keys().collect::<Vec<_>>(),
        expected,
        "{label}: file set"
    );
    for (path, bytes) in &candidate_files {
        let name = path.file_name().unwrap().to_str().unwrap();
        let reference_bytes = &reference_files[path];
        match name {
            "run.lock" => {}
            "run.json" | "complete.json" | "completion.json" | "collection.json"
            | "update.json" | "update-input.json" => {
                let document: Value = serde_json::from_slice(bytes).unwrap();
                let reference_document: Value = serde_json::from_slice(reference_bytes).unwrap();
                assert_eq!(
                    training_members_v1(name, &document),
                    training_members_v1(name, &reference_document),
                    "{label}: {}",
                    path.display()
                );
                if same_archive {
                    assert_eq!(
                        document.get("trajectory_archive"),
                        reference_document.get("trajectory_archive"),
                        "{label}: {} archive record",
                        path.display()
                    );
                }
            }
            _ => assert!(
                bytes == reference_bytes,
                "{label}: {} differs",
                path.display()
            ),
        }
    }
}

/// Absent and an explicit plain `full` are the same config bytes and run
/// identity; light is explicit; the sample keeps exactly one seeded update per
/// aligned block; and the sample and chain digests are pinned to values
/// computed independently of this code.
#[test]
fn the_archive_default_changes_no_byte_and_light_keeps_one_seeded_update_per_block() {
    let config = schedule();
    let bytes = serde_json::to_vec(&config).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("trajectory_archive"));
    let mut explicit = serde_json::to_value(&config).unwrap();
    explicit["trajectory_archive"] = json!({"mode":"full"});
    let decoded: NativeExpandedTrainingRunV1 = serde_json::from_value(explicit).unwrap();
    assert!(decoded.trajectory_archive.is_default_full());
    assert_eq!(serde_json::to_vec(&decoded).unwrap(), bytes);

    let mut light = config.clone();
    light.trajectory_archive = light_v1(16, 11);
    light.validate_v1().unwrap();
    let wire = serde_json::to_value(&light).unwrap();
    assert_eq!(
        wire["trajectory_archive"],
        json!({"mode":"light","sample_interval":16,"sample_seed":11})
    );
    assert_ne!(identity(&light).unwrap(), identity(&config).unwrap());
    let text = serde_json::to_string(&wire).unwrap();
    let decoded = NativeExpandedTrainingRunV1::from_json_v1(&text).unwrap();
    assert_eq!(decoded.trajectory_archive, light.trajectory_archive);
    for refused in [
        json!({"mode":"light","sample_interval":16,"sample_seed":11,"extra":1}),
        json!({"mode":"light","sample_interval":16}),
        json!({"mode":"thin"}),
        json!({}),
    ] {
        let mut value = wire.clone();
        value["trajectory_archive"] = refused.clone();
        assert!(
            serde_json::from_value::<NativeExpandedTrainingRunV1>(value).is_err(),
            "{refused}"
        );
    }
    for interval in [0, 1, 4097] {
        let mut refused = config.clone();
        refused.trajectory_archive = light_v1(interval, 11);
        let error = refused.validate_v1().unwrap_err();
        assert!(error.contains("sample_interval"), "{interval}: {error}");
    }
    let mut relative = config.clone();
    relative.trajectory_archive = TrajectoryArchiveV1::Full {
        previous_iteration: Some(PinnedFileV1 {
            path: PathBuf::from("complete.json"),
            sha256: "a".repeat(64),
        }),
    };
    assert!(relative
        .validate_v1()
        .unwrap_err()
        .contains("absolute SHA-256 pin"));
    let mut fresh = config.clone();
    fresh.trajectory_archive = TrajectoryArchiveV1::Full {
        previous_iteration: Some(PinnedFileV1 {
            path: std::env::temp_dir().join("complete.json"),
            sha256: "a".repeat(64),
        }),
    };
    assert!(fresh
        .validate_v1()
        .unwrap_err()
        .contains("starts from a checkpoint"));
    // A non-default archive covers the ordinary update only.
    let (_soft_q_root, mut soft_q) =
        soft_q_run_config_v1("archive-refusal", SoftQArmV1::Treatment, 1);
    soft_q.validate_v1().unwrap();
    soft_q.trajectory_archive = light_v1(16, 11);
    assert!(soft_q
        .validate_v1()
        .unwrap_err()
        .contains("ordinary update only"));

    // Golden sample offsets (Python hashlib over the same bytes).
    assert_eq!(
        (0..8)
            .map(|block| sample_offset_v1(11, block, 16))
            .collect::<Vec<_>>(),
        vec![12, 11, 0, 10, 14, 6, 14, 2]
    );
    assert_eq!(
        (0..4)
            .filter(|&update| light_v1(2, 11).retains_update_v1(update))
            .collect::<Vec<_>>(),
        vec![0, 3]
    );
    for (interval, seed) in [(2u32, 11u64), (3, 5), (16, 11), (16, 12)] {
        let archive = light_v1(interval, seed);
        let interval = u64::from(interval);
        let offsets: BTreeSet<u64> = (0..64u64)
            .map(|block| {
                let kept: Vec<u64> = (0..interval)
                    .filter(|offset| archive.retains_update_v1(block * interval + offset))
                    .collect();
                assert_eq!(
                    kept.len(),
                    1,
                    "interval {interval} seed {seed} block {block}"
                );
                kept[0]
            })
            .collect();
        assert!(offsets.len() > 1, "the offset varies with the block");
    }
    assert!(TrajectoryArchiveV1::default().retains_update_v1(12_345));

    // Golden chain digests (Python hashlib over the same bytes).
    assert_eq!(chain_genesis_v1(None), "0".repeat(64));
    let parent = PinnedFileV1 {
        path: PathBuf::from("complete.json"),
        sha256: "ab".repeat(32),
    };
    assert_eq!(
        chain_genesis_v1(Some(&parent)),
        "73321a41d6f84b6b9331d648607963fba973fbf9f5a94753e1635d6f4a724b01"
    );
    let pins = |shas: &[String]| -> Vec<PinnedFileV1> {
        shas.iter()
            .map(|sha256| PinnedFileV1 {
                path: PathBuf::from(format!("{sha256}.json")),
                sha256: sha256.clone(),
            })
            .collect()
    };
    let (zeros, state) = ("0".repeat(64), "cd".repeat(32));
    let games = ["ef".repeat(32), "01".repeat(32)];
    let link = chain_link_v1(&zeros, 3, 19, &state, &pins(&games)).unwrap();
    assert_eq!(
        link,
        "dadb626ef5eba43667937e55a18a9af4b07e515e7f5ee6c1af90b2d9c52ddf5c"
    );
    // Paths do not enter it; every other input moves it.
    let mut moved = pins(&games);
    moved[0].path = PathBuf::from("elsewhere.json");
    assert_eq!(chain_link_v1(&zeros, 3, 19, &state, &moved).unwrap(), link);
    let swapped = [games[1].clone(), games[0].clone()];
    for other in [
        chain_link_v1(&"11".repeat(32), 3, 19, &state, &pins(&games)),
        chain_link_v1(&zeros, 4, 19, &state, &pins(&games)),
        chain_link_v1(&zeros, 3, 20, &state, &pins(&games)),
        chain_link_v1(&zeros, 3, 19, &"ce".repeat(32), &pins(&games)),
        chain_link_v1(&zeros, 3, 19, &state, &pins(&swapped)),
        chain_link_v1(&zeros, 3, 19, &state, &pins(&games[..1])),
    ] {
        assert_ne!(other.unwrap(), link);
    }
    assert!(chain_link_v1(&zeros, 3, 19, &state.to_uppercase(), &pins(&games)).is_err());
    assert!(chain_link_v1("00", 3, 19, &state, &pins(&games)).is_err());
}

/// The matched pair: a full run and a light run of one plan, in one output
/// directory in turn, train the same checkpoints, states, trajectories and
/// chain; only the unretained trajectory files are gone and only the archive
/// record is added. Every update of the light run, retained or not,
/// regenerates to the full run's exact trajectory bytes; an update whose
/// collecting checkpoint is gone is unresolvable, and a committed digest the
/// regeneration does not reproduce fails it.
#[test]
fn matched_full_and_light_runs_train_the_same_bytes_and_every_update_regenerates() {
    let (root, full) = archive_config_v1("matched");
    full.validate_v1().unwrap();
    let mut light = full.clone();
    light.trajectory_archive = light_v1(2, 11);
    light.validate_v1().unwrap();
    let directory = full.output_directory.clone();

    let full_result = run_native_expanded_training_v1(&full, None).unwrap();
    assert_eq!(full_result["complete"], true);
    assert_eq!(full_result["actual_identity"]["adam_step"], 4);
    // The default records nothing new; its chain is a function of its receipts.
    for name in ["run.json", "completion.json"] {
        let text = fs::read_to_string(directory.join(name)).unwrap();
        assert!(!text.contains("trajectory_archive"), "{name}");
    }
    for index in 0..4 {
        assert!(iteration_receipt_v1(&full_result, index)
            .get("trajectory_archive")
            .is_none());
    }
    let full_audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(full_audit["committed_iterations"], 4);
    assert_eq!(full_audit["verified_trajectory_files"], 8);
    assert_eq!(full_audit["resolve_by_regeneration"], json!([]));
    let full_directory = root.join("full");
    fs::rename(&directory, &full_directory).unwrap();

    let light_result = run_native_expanded_training_v1(&light, None).unwrap();
    assert_eq!(light_result["complete"], true);
    assert_eq!(
        light_result["actual_identity"],
        full_result["actual_identity"]
    );
    let mut pruned = BTreeSet::new();
    for index in 0..4 {
        let receipt = iteration_receipt_v1(&light_result, index);
        let record = &receipt["trajectory_archive"];
        let retained = RETAINED_V1.contains(&index);
        assert_eq!(record["options"], json!(light.trajectory_archive));
        assert_eq!(record["lineage_update"], index);
        assert_eq!(record["retained"], retained);
        assert_eq!(record["chain"], full_audit["iterations"][index]["chain"]);
        assert!(record["trajectory_bytes"].as_u64().unwrap() > 0);
        for trajectory in committed_trajectories_v1(&receipt) {
            assert_eq!(trajectory.path.exists(), retained, "{index}");
            if !retained {
                pruned.insert(
                    trajectory
                        .path
                        .strip_prefix(&directory)
                        .unwrap()
                        .to_path_buf(),
                );
            }
        }
    }
    assert_eq!(pruned.len(), 4);
    assert_eq!(
        light_result["trajectory_archive"]["chain"],
        full_audit["chain"]
    );
    assert_eq!(
        light_result["trajectory_archive"]["retained_iterations"],
        json!(RETAINED_V1)
    );
    assert_runs_train_alike_v1(&full_directory, &directory, &pruned, false, "full vs light");
    let plan = read_json(&directory.join("run.json"), SMALL_CAP).unwrap();
    assert_eq!(plan["trajectory_archive"], json!(light.trajectory_archive));
    assert_eq!(
        plan["config"]["trajectory_archive"],
        json!(light.trajectory_archive)
    );
    let light_audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(light_audit["chain"], full_audit["chain"]);
    assert_eq!(light_audit["verified_trajectory_files"], 4);
    assert_eq!(light_audit["resolve_by_regeneration"], json!([1, 2]));

    // One walk of the receipts regenerates the whole range.
    let all = regenerate_trajectories_v1(&directory, 0, 3, &root.join("regenerate"), true).unwrap();
    assert_eq!(all["matched"], true);
    assert_eq!(all["options"], json!(light.trajectory_archive));
    eprintln!(
        "fixture regeneration of updates 0..=3: {} s in all; per update {:?}",
        all["regeneration_seconds"],
        (0..4)
            .map(|index| all["iterations"][index]["seconds"].clone())
            .collect::<Vec<_>>()
    );
    for index in 0..4 {
        let record = &all["iterations"][index];
        assert_eq!(record["iteration"], index);
        assert_eq!(record["retained"], RETAINED_V1.contains(&index));
        assert_eq!(record["chain"], full_audit["iterations"][index]["chain"]);
        assert_eq!(
            record["trajectory_bytes"],
            iteration_receipt_v1(&light_result, index)["trajectory_archive"]["trajectory_bytes"]
        );
        let regenerated = read_pin(&parse_pin(record, "regenerated_collection").unwrap()).unwrap();
        let regenerated: Vec<PinnedFileV1> =
            serde_json::from_value(regenerated["trajectories"].clone()).unwrap();
        let committed = committed_trajectories_v1(&iteration_receipt_v1(&light_result, index));
        assert_eq!(regenerated.len(), 2);
        for (fresh, committed) in regenerated.iter().zip(&committed) {
            let original = full_directory.join(committed.path.strip_prefix(&directory).unwrap());
            assert!(
                fs::read(&fresh.path).unwrap() == fs::read(original).unwrap(),
                "update {index}: {} differs from the full run's bytes",
                fresh.path.display()
            );
        }
    }
    // Without --keep-trajectories only the regenerated receipts stay.
    let audit = regenerate_trajectories_v1(&directory, 1, 2, &root.join("audit"), false).unwrap();
    assert_eq!(audit["matched"], true);
    for index in [1, 2] {
        let record = &audit["iterations"][index - 1];
        let regenerated = read_pin(&parse_pin(record, "regenerated_collection").unwrap()).unwrap();
        let regenerated: Vec<PinnedFileV1> =
            serde_json::from_value(regenerated["trajectories"].clone()).unwrap();
        assert!(regenerated
            .iter()
            .all(|trajectory| !trajectory.path.exists()));
        assert_eq!(record["chain"], full_audit["iterations"][index]["chain"]);
    }

    // Update 1 collects from update 0's checkpoint: without it, unresolvable.
    let source: ExpandedModelSourceV1 = serde_json::from_value(
        read_pin(&parse_pin(&iteration_receipt_v1(&light_result, 1), "collection").unwrap())
            .unwrap()["source"]
            .clone(),
    )
    .unwrap();
    let checkpoint = source.checkpoint.unwrap();
    let hidden = checkpoint.path.with_file_name("checkpoint.hidden");
    fs::rename(&checkpoint.path, &hidden).unwrap();
    let error =
        regenerate_trajectories_v1(&directory, 1, 1, &root.join("missing"), true).unwrap_err();
    assert!(error.contains("unresolvable"), "{error}");
    fs::rename(&hidden, &checkpoint.path).unwrap();
    // Only at the run's original logical paths, into fresh scratch outside it.
    let error =
        regenerate_trajectories_v1(&full_directory, 1, 1, &root.join("moved"), true).unwrap_err();
    assert!(error.contains("original logical paths"), "{error}");
    for scratch in [directory.join("scratch"), root.join("regenerate")] {
        let error = regenerate_trajectories_v1(&directory, 1, 1, &scratch, true).unwrap_err();
        assert!(error.contains("fresh absolute scratch"), "{error}");
    }

    // A committed digest that the regeneration does not reproduce fails it.
    // Update 3's receipts are rewritten consistently (collection, update, the
    // iteration receipt's pins and chain link), so only regeneration can tell.
    let complete_path = directory.join("iterations/000003/complete.json");
    let mut receipt = read_json(&complete_path, SMALL_CAP).unwrap();
    let collection_pin = parse_pin(&receipt, "collection").unwrap();
    let update_pin = parse_pin(&receipt, "update").unwrap();
    let mut collection = read_json(&collection_pin.path, SMALL_CAP).unwrap();
    let mut update = read_json(&update_pin.path, SMALL_CAP).unwrap();
    let forged = "5".repeat(64);
    collection["trajectories"][0]["sha256"] = json!(forged);
    update["trajectories"][0]["sha256"] = json!(forged);
    fs::write(
        &collection_pin.path,
        serde_json::to_vec(&collection).unwrap(),
    )
    .unwrap();
    fs::write(&update_pin.path, serde_json::to_vec(&update).unwrap()).unwrap();
    receipt["collection"] = json!(pin(&collection_pin.path).unwrap());
    receipt["update"] = json!(pin(&update_pin.path).unwrap());
    let trajectories: Vec<PinnedFileV1> =
        serde_json::from_value(collection["trajectories"].clone()).unwrap();
    let link = chain_link_v1(
        receipt["trajectory_archive"]["chain_previous"]
            .as_str()
            .unwrap(),
        3,
        3,
        collection["behavior_state_sha256"].as_str().unwrap(),
        &trajectories,
    )
    .unwrap();
    receipt["trajectory_archive"]["chain"] = json!(link);
    fs::write(&complete_path, serde_json::to_vec(&receipt).unwrap()).unwrap();
    let error =
        regenerate_trajectories_v1(&directory, 3, 3, &root.join("forged"), true).unwrap_err();
    assert!(
        error.contains(&format!("the committed digest is {forged}")),
        "{error}"
    );
}

/// A light run that fails just before an unretained update's receipt, just
/// after it, or after its prune deleted one file, resumes to the uninterrupted
/// light run's bytes, file set and chain. An interrupted prune is already a
/// committed state the audit accepts.
#[test]
fn a_light_run_resumes_from_a_crash_around_its_prune_to_the_same_bytes() {
    let (root, mut config) = archive_config_v1("light-crash");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    let reference_result = run_native_expanded_training_v1(&config, None).unwrap();
    assert_eq!(reference_result["complete"], true);
    let reference = root.join("uninterrupted");
    fs::rename(&directory, &reference).unwrap();
    type ArmV1 = fn(usize);
    let cases: [(&str, usize, ArmV1, &str); 4] = [
        (
            "before complete.json",
            1,
            arm_fail_before_complete_for_test_v1,
            "failpoint: before complete.json",
        ),
        (
            "before the prune",
            1,
            arm_fail_before_prune_for_test_v1,
            "failpoint: before prune",
        ),
        (
            "during the prune",
            1,
            arm_fail_during_prune_for_test_v1,
            "failpoint: during prune",
        ),
        (
            "during the prune",
            2,
            arm_fail_during_prune_for_test_v1,
            "failpoint: during prune",
        ),
    ];
    for (point, iteration, arm, message) in cases {
        let label = format!("crash {point} of update {iteration}");
        arm(iteration);
        let error = run_native_expanded_training_v1(&config, None).unwrap_err();
        assert_eq!(error, message, "{label}");
        let receipt = directory.join(format!("iterations/{iteration:06}/complete.json"));
        assert_eq!(receipt.exists(), point != "before complete.json", "{label}");
        let collect = directory.join(format!("iterations/{iteration:06}/attempt-000000/collect"));
        let present = (0..2)
            .filter(|slot| collect.join(format!("episode-{slot:04}.json")).exists())
            .count();
        assert_eq!(
            present,
            if point == "during the prune" { 1 } else { 2 },
            "{label}"
        );
        if receipt.exists() {
            let audit = verify_trajectory_archive_v1(&directory).unwrap();
            assert_eq!(audit["committed_iterations"], iteration + 1, "{label}");
        }
        let resumed = run_native_expanded_training_v1(&config, None).unwrap();
        assert_eq!(resumed["complete"], true, "{label}");
        assert_eq!(
            resumed["trajectory_archive"], reference_result["trajectory_archive"],
            "{label}"
        );
        assert_runs_train_alike_v1(&reference, &directory, &BTreeSet::new(), true, &label);
        fs::remove_dir_all(&directory).unwrap();
    }
}

/// Resuming a run directory under other archive options (another mode,
/// interval or seed) is refused before any work, in both directions. A switch
/// is a continuation from the last checkpoint in a new output directory,
/// whose chain starts from the continued receipt; a continued receipt that is
/// not the start checkpoint's is refused.
#[test]
fn the_archive_mode_never_switches_in_place_and_a_continuation_chains_from_its_parent() {
    let (root, mut light) = archive_config_v1("switch");
    light.trajectory_archive = light_v1(2, 11);
    let directory = light.output_directory.clone();
    let paused = run_native_expanded_training_v1(&light, Some(2)).unwrap();
    assert_eq!(paused["complete"], false);
    assert_eq!(paused["completed_iterations"], 2);
    let mut full = light.clone();
    full.trajectory_archive = TrajectoryArchiveV1::default();
    let mut denser = light.clone();
    denser.trajectory_archive = light_v1(4, 11);
    let mut reseeded = light.clone();
    reseeded.trajectory_archive = light_v1(2, 12);
    for (label, other) in [("full", &full), ("interval", &denser), ("seed", &reseeded)] {
        let error = run_native_expanded_training_v1(other, None).unwrap_err();
        assert!(
            error.contains("never switches in place"),
            "{label}: {error}"
        );
        assert!(!directory.join("iterations/000002").exists(), "{label}");
    }
    let mut full_run = full.clone();
    full_run.output_directory = root.join("full-run");
    run_native_expanded_training_v1(&full_run, Some(1)).unwrap();
    let mut light_in_place = light.clone();
    light_in_place.output_directory = full_run.output_directory.clone();
    let error = run_native_expanded_training_v1(&light_in_place, None).unwrap_err();
    assert!(error.contains("never switches in place"), "{error}");
    assert!(!full_run.output_directory.join("iterations/000001").exists());

    let parent = pin(&directory.join("iterations/000001/complete.json")).unwrap();
    let mut continuation = full.clone();
    continuation.initial_source = serde_json::from_value(paused["source"].clone()).unwrap();
    continuation.iterations = light.iterations[2..]
        .iter()
        .cloned()
        .map(|mut planned| {
            planned.episodes[1].opponent = ExpandedOpponentAssignmentV1::Initial;
            planned
        })
        .collect();
    continuation.output_directory = root.join("continuation");
    continuation.trajectory_archive = TrajectoryArchiveV1::Full {
        previous_iteration: Some(parent.clone()),
    };
    continuation.validate_v1().unwrap();
    let result = run_native_expanded_training_v1(&continuation, None).unwrap();
    assert_eq!(result["complete"], true);
    assert_eq!(result["actual_identity"]["adam_step"], 4);
    assert_eq!(
        result["trajectory_archive"]["chain_genesis"],
        chain_genesis_v1(Some(&parent))
    );
    assert_eq!(
        result["trajectory_archive"]["retained_iterations"],
        json!([0, 1])
    );
    let first = iteration_receipt_v1(&result, 0);
    assert_eq!(
        first["trajectory_archive"]["chain_previous"],
        chain_genesis_v1(Some(&parent))
    );
    let audit = verify_trajectory_archive_v1(&continuation.output_directory).unwrap();
    assert_eq!(audit["chain"], result["trajectory_archive"]["chain"]);
    assert_eq!(audit["resolve_by_regeneration"], json!([]));

    let mut wrong = continuation.clone();
    wrong.output_directory = root.join("wrong-parent");
    wrong.trajectory_archive = TrajectoryArchiveV1::Full {
        previous_iteration: Some(pin(&directory.join("iterations/000000/complete.json")).unwrap()),
    };
    let error = run_native_expanded_training_v1(&wrong, None).unwrap_err();
    assert!(
        error.contains("does not match the start checkpoint"),
        "{error}"
    );
    assert!(!wrong.output_directory.join("iterations/000000").exists());
    let resumed = run_native_expanded_training_v1(&light, None).unwrap();
    assert_eq!(resumed["complete"], true);
}

/// run.json, every iteration receipt and the completion carry the archive
/// options, and every iteration receipt its sample decision and chain link.
/// A record that differs from what the run derives is refused on resume and
/// by the audit. A retained trajectory that is missing or changed fails both,
/// and so does a leftover at a pruned path that differs from its pin.
#[test]
fn every_light_receipt_pins_the_archive_and_retained_files_stay_hash_resolving() {
    let (_root, mut config) = archive_config_v1("pinning");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, None).unwrap();
    let options = json!(config.trajectory_archive);
    let plan = read_json(&directory.join("run.json"), SMALL_CAP).unwrap();
    assert_eq!(plan["trajectory_archive"], options);
    assert_eq!(plan["config"]["trajectory_archive"], options);
    let completion = read_json(&directory.join("completion.json"), SMALL_CAP).unwrap();
    assert_eq!(completion["trajectory_archive"]["options"], options);
    assert_eq!(
        completion["trajectory_archive"]["chain_genesis"],
        "0".repeat(64)
    );
    let mut chain = "0".repeat(64);
    for index in 0..4 {
        let record = iteration_receipt_v1(&result, index)["trajectory_archive"].clone();
        assert_eq!(record["options"], options);
        assert_eq!(record["chain_previous"], chain);
        chain = record["chain"].as_str().unwrap().to_owned();
    }
    assert_eq!(completion["trajectory_archive"]["chain"], chain);

    let receipt_path =
        |index: usize| directory.join(format!("iterations/{index:06}/complete.json"));
    let tampers: [(usize, &str, Option<Value>, &str); 5] = [
        (
            1,
            "options",
            Some(json!(light_v1(4, 11))),
            "archive options differ",
        ),
        (0, "options", None, "archive options differ"),
        (1, "retained", Some(json!(true)), "record or chain differs"),
        (
            2,
            "chain",
            Some(json!("0".repeat(64))),
            "record or chain differs",
        ),
        (
            3,
            "trajectory_bytes",
            Some(json!(1)),
            "byte count differs from its files",
        ),
    ];
    for (index, member, tampered, message) in tampers {
        let path = receipt_path(index);
        let original = fs::read(&path).unwrap();
        let mut receipt: Value = serde_json::from_slice(&original).unwrap();
        match tampered {
            Some(tampered) => receipt["trajectory_archive"][member] = tampered,
            None => {
                receipt
                    .as_object_mut()
                    .unwrap()
                    .remove("trajectory_archive");
            }
        }
        fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        let error = run_native_expanded_training_v1(&config, None).unwrap_err();
        assert!(error.contains(message), "{index} {member}: {error}");
        let error = verify_trajectory_archive_v1(&directory).unwrap_err();
        assert!(error.contains(message), "{index} {member} audit: {error}");
        fs::write(&path, &original).unwrap();
    }

    // Update 3 is retained: its files are required and must match their pins.
    let trajectory = committed_trajectories_v1(&iteration_receipt_v1(&result, 3))[0].clone();
    let original = fs::read(&trajectory.path).unwrap();
    fs::remove_file(&trajectory.path).unwrap();
    assert!(run_native_expanded_training_v1(&config, None).is_err());
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(
        error.contains("retained trajectory file is missing"),
        "{error}"
    );
    let mut changed = original.clone();
    changed[original.len() / 2] ^= 1;
    fs::write(&trajectory.path, &changed).unwrap();
    let error = run_native_expanded_training_v1(&config, None).unwrap_err();
    assert!(error.contains("hash differs"), "{error}");
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(error.contains("hash differs"), "{error}");
    fs::write(&trajectory.path, &original).unwrap();
    // Update 1 was pruned: a leftover that differs from its pin is refused,
    // never deleted unread.
    let leftover = committed_trajectories_v1(&iteration_receipt_v1(&result, 1))[0].clone();
    assert!(!leftover.path.exists());
    fs::write(&leftover.path, b"{}").unwrap();
    let error = run_native_expanded_training_v1(&config, None).unwrap_err();
    assert!(error.contains("hash differs"), "{error}");
    assert!(verify_trajectory_archive_v1(&directory)
        .unwrap_err()
        .contains("hash differs"));
    assert!(leftover.path.exists());
    fs::remove_file(&leftover.path).unwrap();

    let resumed = run_native_expanded_training_v1(&config, None).unwrap();
    assert_eq!(resumed["actual_identity"], result["actual_identity"]);
    assert_eq!(resumed["trajectory_archive"], result["trajectory_archive"]);
    let audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(audit["chain"], json!(chain));
}

/// Removes the staging debris a crashed publication leaves (a stage file, or
/// the stage link of a published file), which no reader opens.
fn remove_staging_debris_v1(directory: &Path) {
    for path in files_under_v1(directory).keys() {
        let name = path.file_name().unwrap().to_str().unwrap();
        if name.starts_with('.') && name.contains(".stage") {
            fs::remove_file(directory.join(path)).unwrap();
        }
    }
}

/// Stage 1's crash-state check on a light run: a crash just before or just
/// after any publication leaves only files the uninterrupted light run
/// publishes (or published and pruned), plus staging debris. The resume
/// reaches the uninterrupted final state, keeps exactly the retained updates'
/// trajectory files and passes the audit. A resume that reused every attempt
/// also reproduces the uninterrupted bytes, file set and chain.
#[test]
#[ignore = "slow: one crashed light run and its resume per crash point"]
fn a_light_run_crashed_at_any_publication_resumes_to_the_uninterrupted_result() {
    use crate::durable_publication_v1::crash_points_for_test_v1::{
        with_crash_point_v1, CrashPointV1,
    };
    let (root, mut config) = archive_config_v1("light-crash-points");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    // Publications name their canonical parent (`\\?\C:\...` on Windows), so
    // the crash plan's root is the canonical output directory; the run
    // accepts it existing and empty, and recreates it after each case.
    fs::create_dir_all(&directory).unwrap();
    let crash_root = fs::canonicalize(&directory).unwrap();
    let (reference, publications, crashed) = with_crash_point_v1(&crash_root, None, || {
        run_native_expanded_training_v1(&config, None)
    });
    let reference = reference.unwrap();
    assert!(!crashed);
    assert_eq!(reference["complete"], true);
    let reference_directory = root.join("uninterrupted");
    fs::rename(&directory, &reference_directory).unwrap();
    let reference_files = files_under_v1(&reference_directory);
    assert!(publications >= 40, "{publications} publications");
    let mut exact_resumes = 0;
    for index in 0..publications {
        for point in [CrashPointV1::BeforeFinal, CrashPointV1::AfterFinal] {
            let case = format!("publication {index} {point:?}");
            let (crashed_run, _, crashed) =
                with_crash_point_v1(&crash_root, Some((index, point)), || {
                    run_native_expanded_training_v1(&config, None)
                });
            assert!(crashed, "{case}: never reached");
            let error = crashed_run.unwrap_err();
            assert!(error.contains("injected crash"), "{case}: {error}");
            for path in files_under_v1(&directory).keys() {
                let name = path.file_name().unwrap().to_str().unwrap();
                assert!(
                    (name.starts_with('.') && name.contains(".stage"))
                        || reference_files.contains_key(path)
                        || name.starts_with("episode-"),
                    "{case}: unexpected file {}",
                    path.display()
                );
            }
            let resumed = run_native_expanded_training_v1(&config, None)
                .unwrap_or_else(|error| panic!("{case}: resume failed: {error}"));
            assert_eq!(resumed["complete"], true, "{case}");
            assert_eq!(
                resumed["actual_identity"]["state_sha256"],
                reference["actual_identity"]["state_sha256"],
                "{case}"
            );
            assert_eq!(
                resumed["trajectory_archive"]["retained_iterations"],
                json!(RETAINED_V1),
                "{case}"
            );
            for iteration in 0..4 {
                let retained = RETAINED_V1.contains(&iteration);
                for trajectory in
                    committed_trajectories_v1(&iteration_receipt_v1(&resumed, iteration))
                {
                    assert_eq!(
                        trajectory.path.exists(),
                        retained,
                        "{case}: update {iteration}"
                    );
                }
            }
            let audit = verify_trajectory_archive_v1(&directory).unwrap();
            assert_eq!(
                audit["chain"], resumed["trajectory_archive"]["chain"],
                "{case}"
            );
            if !directory.join("restarts.log").exists() {
                remove_staging_debris_v1(&directory);
                assert_eq!(
                    resumed["trajectory_archive"], reference["trajectory_archive"],
                    "{case}"
                );
                assert_runs_train_alike_v1(
                    &reference_directory,
                    &directory,
                    &BTreeSet::new(),
                    true,
                    &case,
                );
                exact_resumes += 1;
            }
            fs::remove_dir_all(&directory).unwrap();
        }
    }
    assert!(exact_resumes > 0);
}
