//! Archive-light (`trajectory_archive_v1`) through the run driver. A matched
//! full and light pair trains the same bytes and chain, and every update of
//! the light run regenerates to the full run's exact trajectory bytes. A light
//! run resumes from a crash around its prune to the uninterrupted bytes. The
//! mode never switches in place, and a continuation chains from its parent.
//! Every receipt pins the archive, and retained files stay hash-resolving.
//!
//! The review round of 65f1c83f adds one test per finding: audits refuse a
//! damaged prefix or completion and open every artifact they rely on;
//! regeneration requires the run's exact executable; a prune makes its
//! receipt durable first; a protected episode survives the prune; the run
//! lock keeps audits and a live writer apart; a byte count edited after a
//! partial prune is refused; a switch into light needs its parent's last
//! receipt; and regeneration scratch must resolve outside the run.
//!
//! Rounds 2 and 3 add one test per finding as well; round 3's audits load
//! every source the run reads, read every byte on disk in a process with
//! resident reads, check the evidence writer recovery checks and a default
//! full run's build pins, delete only regenerated files at their own scratch
//! slots, and take an unreadable receipt for an error, never an absence.
//!
//! Round 4: under the lead's scope ruling (V1) both audits refuse a run of
//! each class a light archive does not admit, by name and before any audit
//! work (one test per class). Its direct fixes have one test each: an update
//! resolves by regeneration only with its saved collection command, whose
//! output directory binds; the audits apply the writer's trained-start rule;
//! a completion must be the one writer recovery rebuilds; and the resident
//! child changes a held transitive parameter file, which only the guarded
//! load reads.
//!
//! Round 5 (the r5 reviewer's interim note): verification checks every
//! committed iteration's saved collection command, not only a pruned
//! update's. One test each covers a retained update's command, the exact
//! bytes in both audits, a default full run's commands, and a committed
//! collection that must lie in one of its iteration's own attempts.
//!
//! Round 6 (the r6 reviews): one test each. Both audits refuse a member of
//! an excluded run class in a collection and in an output checkpoint, and
//! verification in the start checkpoint; both require run.json whole; and
//! regenerating a subrange checks every committed iteration's saved
//! collection command.

use super::*;
use crate::native_expanded_training_run_v1::trajectory_archive_v1::{
    arm_fail_before_prune_for_test_v1, arm_fail_during_prune_for_test_v1, chain_genesis_v1,
    chain_link_v1, record_prune_events_for_test_v1, regenerate_trajectories_v1,
    running_executable_sha256_v1, sample_offset_v1, set_after_regenerated_collection_for_test_v1,
    set_executable_sha256_for_test_v1, set_unreadable_for_test_v1, take_prune_events_for_test_v1,
    verify_trajectory_archive_v1, TrajectoryArchiveV1,
};

fn light_v1(sample_interval: u32, sample_seed: u64) -> TrajectoryArchiveV1 {
    TrajectoryArchiveV1::Light {
        sample_interval,
        sample_seed,
        protected_episodes: BTreeSet::new(),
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

/// Iteration `index`'s receipt path, joined as the run joins it.
fn receipt_path_v1(directory: &Path, index: usize) -> PathBuf {
    directory
        .join("iterations")
        .join(format!("{index:06}"))
        .join("complete.json")
}

/// The pinned file `field` of the document `pin` names.
fn member_pin_v1(pin: &PinnedFileV1, field: &str) -> PinnedFileV1 {
    parse_pin(&read_pin(pin).unwrap(), field).unwrap()
}

/// Flips one byte in the middle of `path` (same length) and returns the
/// original bytes.
fn flip_middle_byte_v1(path: &Path) -> Vec<u8> {
    let original = fs::read(path).unwrap();
    let mut changed = original.clone();
    changed[original.len() / 2] ^= 1;
    fs::write(path, &changed).unwrap();
    original
}

/// Writes `document` as the JSON bytes of `path`.
fn write_json_v1(path: &Path, document: &Value) {
    fs::write(path, serde_json::to_vec(document).unwrap()).unwrap();
}

/// Rewrites every light iteration receipt from `first` on, and the
/// completion, so that each chain link, receipt pin and the chain head again
/// follow from the stored collections: a consistent rewrite from `first` on
/// that only regeneration can tell.
fn relink_from_v1(directory: &Path, first: usize, iterations: usize) {
    let mut previous: Option<String> = None;
    for index in first..iterations {
        let path = receipt_path_v1(directory, index);
        let mut receipt = read_json(&path, SMALL_CAP).unwrap();
        let record = &receipt["trajectory_archive"];
        let chain_previous = previous
            .clone()
            .unwrap_or_else(|| record["chain_previous"].as_str().unwrap().to_owned());
        let collection = read_pin(&parse_pin(&receipt, "collection").unwrap()).unwrap();
        let trajectories: Vec<PinnedFileV1> =
            serde_json::from_value(collection["trajectories"].clone()).unwrap();
        let link = chain_link_v1(
            &chain_previous,
            index,
            record["lineage_update"].as_u64().unwrap(),
            collection["behavior_state_sha256"].as_str().unwrap(),
            &trajectories,
            record["trajectory_bytes"].as_u64().unwrap(),
        )
        .unwrap();
        receipt["trajectory_archive"]["chain_previous"] = json!(chain_previous);
        receipt["trajectory_archive"]["chain"] = json!(link);
        write_json_v1(&path, &receipt);
        previous = Some(link);
    }
    let completion_path = directory.join("completion.json");
    let mut completion = read_json(&completion_path, SMALL_CAP).unwrap();
    for index in 0..iterations {
        completion["iterations"][index] = json!(pin(&receipt_path_v1(directory, index)).unwrap());
    }
    completion["trajectory_archive"]["chain"] = json!(previous.unwrap());
    write_json_v1(&completion_path, &completion);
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
            for key in ["trajectory_archive", "executable_sha256"] {
                plan.as_object_mut().unwrap().remove(key);
            }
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
    let link = chain_link_v1(&zeros, 3, 19, &state, &pins(&games), 4242).unwrap();
    assert_eq!(
        link,
        "87a38b26115484ad7486dae94ca15d90304bba60172b5a34601862705455818c"
    );
    // Paths do not enter it; every other input moves it, the byte count too.
    let mut moved = pins(&games);
    moved[0].path = PathBuf::from("elsewhere.json");
    assert_eq!(
        chain_link_v1(&zeros, 3, 19, &state, &moved, 4242).unwrap(),
        link
    );
    let swapped = [games[1].clone(), games[0].clone()];
    for other in [
        chain_link_v1(&"11".repeat(32), 3, 19, &state, &pins(&games), 4242),
        chain_link_v1(&zeros, 4, 19, &state, &pins(&games), 4242),
        chain_link_v1(&zeros, 3, 20, &state, &pins(&games), 4242),
        chain_link_v1(&zeros, 3, 19, &"ce".repeat(32), &pins(&games), 4242),
        chain_link_v1(&zeros, 3, 19, &state, &pins(&swapped), 4242),
        chain_link_v1(&zeros, 3, 19, &state, &pins(&games[..1]), 4242),
    ] {
        assert_ne!(other.unwrap(), link);
    }
    assert_eq!(
        chain_link_v1(&zeros, 3, 19, &state, &pins(&games), 4243).unwrap(),
        "8ae489d863fa682e785c4ff5b36bdebb9549f075e09d53d3a3a1b663c730f1c8"
    );
    assert!(chain_link_v1(&zeros, 3, 19, &state.to_uppercase(), &pins(&games), 4242).is_err());
    assert!(chain_link_v1("00", 3, 19, &state, &pins(&games), 4242).is_err());
}

/// The matched pair: a full run and a light run of one plan, in one output
/// directory in turn, train the same checkpoints, states, trajectories and
/// chain; only the unretained trajectory files are gone and only the archive
/// record and executable pin are added. Every update of the light run,
/// retained or not, regenerates to the full run's exact trajectory bytes; an
/// update whose collecting checkpoint is gone is unresolvable, and a
/// committed digest the regeneration does not reproduce fails it.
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
        assert!(!text.contains("executable_sha256"), "{name}");
    }
    for index in 0..4 {
        assert!(iteration_receipt_v1(&full_result, index)
            .get("trajectory_archive")
            .is_none());
    }
    let full_audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(full_audit["committed_iterations"], 4);
    assert_eq!(full_audit["completion_verified"], true);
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
    assert_eq!(
        plan["executable_sha256"],
        running_executable_sha256_v1().unwrap()
    );
    let light_audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(light_audit["chain"], full_audit["chain"]);
    assert_eq!(light_audit["completion_verified"], true);
    assert_eq!(light_audit["verified_trajectory_files"], 4);
    assert_eq!(light_audit["resolve_by_regeneration"], json!([1, 2]));
    assert_eq!(light_audit["verified_checkpoints"], 4);
    assert_eq!(
        light_audit["executable_sha256"],
        running_executable_sha256_v1().unwrap()
    );

    // One walk of the receipts regenerates the whole range.
    let all = regenerate_trajectories_v1(&directory, 0, 3, &root.join("regenerate"), true).unwrap();
    assert_eq!(all["matched"], true);
    assert_eq!(all["options"], json!(light.trajectory_archive));
    assert_eq!(all["executable_sha256"], plan["executable_sha256"]);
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
            record["stored_trajectories_verified"],
            if RETAINED_V1.contains(&index) { 2 } else { 0 }
        );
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
    // Unretained update 2's receipts are rewritten consistently (collection,
    // update, the iteration receipts' pins and chain links from 2 on, and the
    // completion's pins and chain head). Since round 3 verification runs
    // writer recovery's checks, and update 2's checkpoint binds the
    // trajectory pins it trained on, so verification refuses it as well.
    let complete_path = receipt_path_v1(&directory, 2);
    let mut receipt = read_json(&complete_path, SMALL_CAP).unwrap();
    let collection_pin = parse_pin(&receipt, "collection").unwrap();
    let update_pin = parse_pin(&receipt, "update").unwrap();
    let mut collection = read_json(&collection_pin.path, SMALL_CAP).unwrap();
    let mut update = read_json(&update_pin.path, SMALL_CAP).unwrap();
    let altered_digest = "5".repeat(64);
    collection["trajectories"][0]["sha256"] = json!(altered_digest);
    update["trajectories"][0]["sha256"] = json!(altered_digest);
    write_json_v1(&collection_pin.path, &collection);
    write_json_v1(&update_pin.path, &update);
    receipt["collection"] = json!(pin(&collection_pin.path).unwrap());
    receipt["update"] = json!(pin(&update_pin.path).unwrap());
    write_json_v1(&complete_path, &receipt);
    relink_from_v1(&directory, 2, 4);
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(
        error.contains("iteration 2") && error.contains("checkpoint inputs"),
        "{error}"
    );
    let error = regenerate_trajectories_v1(&directory, 2, 2, &root.join("altered-digest"), true)
        .unwrap_err();
    assert!(
        error.contains(&format!("the committed digest is {altered_digest}")),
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
        let receipt = receipt_path_v1(&directory, iteration);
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
/// not the start checkpoint's is refused, and every audit opens the
/// continued receipt against its pin.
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

    let parent = pin(&receipt_path_v1(&directory, 1)).unwrap();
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
    assert_eq!(audit["previous_iteration"], json!(parent));
    assert_eq!(audit["resolve_by_regeneration"], json!([]));

    // Review finding 2: both audits derive the genesis from the opened
    // parent receipt, so a same-length change to it fails them.
    let original = flip_middle_byte_v1(&parent.path);
    let error = verify_trajectory_archive_v1(&continuation.output_directory).unwrap_err();
    assert!(error.contains("does not open against its pin"), "{error}");
    let error = regenerate_trajectories_v1(
        &continuation.output_directory,
        0,
        0,
        &root.join("continuation-scratch"),
        false,
    )
    .unwrap_err();
    assert!(error.contains("does not open against its pin"), "{error}");
    fs::write(&parent.path, &original).unwrap();
    verify_trajectory_archive_v1(&continuation.output_directory).unwrap();

    let mut wrong = continuation.clone();
    wrong.output_directory = root.join("wrong-parent");
    wrong.trajectory_archive = TrajectoryArchiveV1::Full {
        previous_iteration: Some(pin(&receipt_path_v1(&directory, 0)).unwrap()),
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

    let alterations: [(usize, &str, Option<Value>, &str); 5] = [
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
    for (index, member, replacement, message) in alterations {
        let path = receipt_path_v1(&directory, index);
        let original = fs::read(&path).unwrap();
        let mut receipt: Value = serde_json::from_slice(&original).unwrap();
        match replacement {
            Some(replacement) => receipt["trajectory_archive"][member] = replacement,
            None => {
                receipt
                    .as_object_mut()
                    .unwrap()
                    .remove("trajectory_archive");
            }
        }
        write_json_v1(&path, &receipt);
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

/// Review finding 1: both audits require the iteration receipts to form a
/// contiguous prefix of the plan (a missing iteration 0 with later receipts
/// present, or a gap, is refused where 65f1c83f reported a shorter run), and
/// a completion must pin exactly the stored receipts, the chain head and the
/// retained inventory.
#[test]
fn audits_refuse_a_receipt_gap_and_a_completion_that_differs_from_its_receipts() {
    let (root, mut config) = archive_config_v1("audit-prefix");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    run_native_expanded_training_v1(&config, None).unwrap();
    let audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(audit["committed_iterations"], 4);
    assert_eq!(audit["completion_verified"], true);
    assert_eq!(audit["retained_iterations"], json!(RETAINED_V1));
    let scratch = |name: &str| root.join(format!("scratch-{name}"));

    for (hidden, message) in [
        (0, "not a contiguous prefix"),
        (2, "not a contiguous prefix"),
        (3, "iteration receipts are missing"),
    ] {
        let path = receipt_path_v1(&directory, hidden);
        let aside = path.with_file_name("complete.hidden");
        fs::rename(&path, &aside).unwrap();
        let error = verify_trajectory_archive_v1(&directory).unwrap_err();
        assert!(error.contains(message), "hidden {hidden}: {error}");
        let error =
            regenerate_trajectories_v1(&directory, 0, 0, &scratch(&format!("gap-{hidden}")), true)
                .unwrap_err();
        assert!(
            error.contains(message),
            "hidden {hidden} regenerate: {error}"
        );
        fs::rename(&aside, &path).unwrap();
    }
    // Without a completion, a missing iteration 0 still refuses.
    let completion_path = directory.join("completion.json");
    let completion_bytes = fs::read(&completion_path).unwrap();
    fs::remove_file(&completion_path).unwrap();
    let first = receipt_path_v1(&directory, 0);
    let aside = first.with_file_name("complete.hidden");
    fs::rename(&first, &aside).unwrap();
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(error.contains("not a contiguous prefix"), "{error}");
    fs::rename(&aside, &first).unwrap();
    let audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(audit["completion_verified"], false);
    fs::write(&completion_path, &completion_bytes).unwrap();

    let completion: Value = serde_json::from_slice(&completion_bytes).unwrap();
    let mut alterations: Vec<(&str, Value, &str)> = Vec::new();
    let mut altered = completion.clone();
    altered["trajectory_archive"]["chain"] = json!("0".repeat(64));
    alterations.push(("chain head", altered, "trajectory archive record"));
    let mut altered = completion.clone();
    altered["trajectory_archive"]["retained_iterations"] = json!([0]);
    alterations.push(("retained", altered, "trajectory archive record"));
    let mut altered = completion.clone();
    altered["trajectory_archive"]["chain_genesis"] = json!("1".repeat(64));
    alterations.push(("genesis", altered, "trajectory archive record"));
    let mut altered = completion.clone();
    altered["iterations"][1]["sha256"] = json!("1".repeat(64));
    alterations.push(("receipt pin", altered, "receipt pins differ"));
    let mut altered = completion.clone();
    let pins = altered["iterations"].as_array_mut().unwrap();
    pins.swap(1, 2);
    alterations.push(("pin order", altered, "receipt pins differ"));
    let mut altered = completion.clone();
    altered["completed_iterations"] = json!(3);
    alterations.push(("count", altered, "complete plan"));
    for (label, altered, message) in alterations {
        write_json_v1(&completion_path, &altered);
        let error = verify_trajectory_archive_v1(&directory).unwrap_err();
        assert!(error.contains(message), "{label}: {error}");
        let error =
            regenerate_trajectories_v1(&directory, 0, 0, &scratch(label), true).unwrap_err();
        assert!(error.contains(message), "{label} regenerate: {error}");
    }
    fs::write(&completion_path, &completion_bytes).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review finding 2: the audits open what they rely on. A same-length
/// change to the final checkpoint, a retry ledger, the collecting checkpoint
/// of an update that resolves only by regeneration, or a retained trajectory
/// file fails the mode that needs it, where 65f1c83f compared digest fields.
#[test]
fn audits_verify_the_stored_checkpoints_ledgers_and_trajectories_they_rely_on() {
    let (root, mut config) = archive_config_v1("audit-artifacts");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, None).unwrap();
    let audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert!(audit["verified_retry_ledgers"].as_u64().unwrap() > 0);
    let scratch = |name: &str| root.join(format!("scratch-{name}"));
    let receipt = |index: usize| iteration_receipt_v1(&result, index);

    // The final checkpoint: both modes.
    let last = member_pin_v1(&parse_pin(&receipt(3), "update").unwrap(), "checkpoint");
    let original = flip_middle_byte_v1(&last.path);
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(error.contains("final checkpoint"), "{error}");
    let error = regenerate_trajectories_v1(&directory, 0, 0, &scratch("final"), true).unwrap_err();
    assert!(error.contains("final checkpoint"), "{error}");
    fs::write(&last.path, &original).unwrap();

    // A retry ledger: both modes.
    let collection = parse_pin(&receipt(1), "collection").unwrap();
    let ledger = member_pin_v1(&collection, "non_natural_ledger");
    let original = flip_middle_byte_v1(&ledger.path);
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(error.contains("retry ledger"), "{error}");
    let error = regenerate_trajectories_v1(&directory, 1, 1, &scratch("ledger"), true).unwrap_err();
    assert!(error.contains("retry ledger"), "{error}");
    fs::write(&ledger.path, &original).unwrap();

    // Update 1 resolves only by regeneration, from update 0's checkpoint.
    let collecting = member_pin_v1(&parse_pin(&receipt(0), "update").unwrap(), "checkpoint");
    let original = flip_middle_byte_v1(&collecting.path);
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(
        error.contains("iteration 0: the output checkpoint"),
        "{error}"
    );
    fs::write(&collecting.path, &original).unwrap();

    // A retained trajectory: regeneration checks the stored original too.
    let trajectory = committed_trajectories_v1(&receipt(0))[1].clone();
    let original = flip_middle_byte_v1(&trajectory.path);
    let error =
        regenerate_trajectories_v1(&directory, 0, 0, &scratch("trajectory"), true).unwrap_err();
    assert!(
        error.contains("stored trajectory 1 differs from its pin"),
        "{error}"
    );
    assert!(verify_trajectory_archive_v1(&directory)
        .unwrap_err()
        .contains("hash differs"));
    fs::write(&trajectory.path, &original).unwrap();

    verify_trajectory_archive_v1(&directory).unwrap();
    let matched = regenerate_trajectories_v1(&directory, 0, 1, &scratch("clean"), false).unwrap();
    assert_eq!(matched["matched"], true);
}

/// Review finding 3: a non-default archive pins the running executable's
/// SHA-256 in run.json; a resume, a regeneration and (round 2) a
/// verification under another executable (the same sources built
/// differently) are refused, a non-default plan without the pin is refused
/// by both audits, and a default full run, which pins none, is never
/// regenerated.
#[test]
fn regeneration_and_resume_require_the_runs_exact_executable() {
    let (root, mut config) = archive_config_v1("executable");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    run_native_expanded_training_v1(&config, Some(1)).unwrap();
    let running = running_executable_sha256_v1().unwrap();
    assert!(running.len() == 64 && running.bytes().all(|b| b.is_ascii_hexdigit()));
    let plan = read_json(&directory.join("run.json"), SMALL_CAP).unwrap();
    assert_eq!(plan["executable_sha256"], running);

    let other_build = "ab".repeat(32);
    set_executable_sha256_for_test_v1(Some(other_build.clone()));
    let error =
        regenerate_trajectories_v1(&directory, 0, 0, &root.join("other-build"), true).unwrap_err();
    assert!(error.contains("pinned executable"), "{error}");
    assert!(error.contains(&other_build), "{error}");
    assert!(!root.join("other-build").exists());
    let error = run_native_expanded_training_v1(&config, Some(1)).unwrap_err();
    assert!(error.contains("one pinned executable"), "{error}");
    assert!(!directory.join("iterations/000001").exists());
    let verified = verify_trajectory_archive_v1(&directory);
    set_executable_sha256_for_test_v1(None);
    let error = verified.unwrap_err();
    assert!(error.contains("pinned executable"), "{error}");
    assert!(error.contains(&other_build), "{error}");

    let matched =
        regenerate_trajectories_v1(&directory, 0, 0, &root.join("same-build"), false).unwrap();
    assert_eq!(matched["executable_sha256"], running);
    let audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(audit["executable_sha256"], running);

    // A non-default plan without its executable pin: both audits refuse,
    // and the success report never stands in a value.
    let plan_path = directory.join("run.json");
    let plan_bytes = fs::read(&plan_path).unwrap();
    let mut unpinned = plan.clone();
    unpinned
        .as_object_mut()
        .unwrap()
        .remove("executable_sha256");
    write_json_v1(&plan_path, &unpinned);
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(error.contains("records none"), "{error}");
    let error =
        regenerate_trajectories_v1(&directory, 0, 0, &root.join("unpinned"), true).unwrap_err();
    assert!(error.contains("records none"), "{error}");
    fs::write(&plan_path, &plan_bytes).unwrap();

    let mut full = config.clone();
    full.trajectory_archive = TrajectoryArchiveV1::default();
    full.output_directory = root.join("full");
    run_native_expanded_training_v1(&full, Some(1)).unwrap();
    let error = regenerate_trajectories_v1(
        &full.output_directory,
        0,
        0,
        &root.join("full-scratch"),
        true,
    )
    .unwrap_err();
    assert!(error.contains("records none"), "{error}");
}

/// Review finding 4: before the first deletion of an iteration's prune,
/// every namespace holding something its receipt names is synced (a
/// directory flush on Windows, on NTFS or ReFS on a local fixed volume
/// only): the attempt's collect/ and update/ directories (round 2), the
/// attempt, the receipt directory, the iterations directory and the run
/// root, on a fresh commit and on the resume that finishes a prune. This
/// exercises the order in code; a process test cannot show survival across
/// power loss.
#[test]
fn a_prune_syncs_its_receipt_directory_first_on_commit_and_on_resume() {
    let (_root, mut config) = archive_config_v1("durable-prune");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    arm_fail_before_prune_for_test_v1(1);
    let error = run_native_expanded_training_v1(&config, None).unwrap_err();
    assert_eq!(error, "failpoint: before prune");
    record_prune_events_for_test_v1();
    let resumed = run_native_expanded_training_v1(&config, None);
    let events = take_prune_events_for_test_v1();
    assert_eq!(resumed.unwrap()["complete"], true);
    let receipt_directory = |index: usize| directory.join("iterations").join(format!("{index:06}"));
    let deletion_of = |event: &String, index: usize| {
        event
            .strip_prefix("delete ")
            .is_some_and(|path| Path::new(path).starts_with(receipt_directory(index)))
    };
    // Update 1 is pruned by the resume, update 2 by its own commit.
    let mut window_start = 0;
    for index in [1usize, 2] {
        let deletions: Vec<usize> = events
            .iter()
            .enumerate()
            .filter(|(_, event)| deletion_of(event, index))
            .map(|(position, _)| position)
            .collect();
        assert_eq!(deletions.len(), 2, "update {index}: {events:?}");
        let attempt = receipt_directory(index).join("attempt-000000");
        let window = &events[window_start..deletions[0]];
        for required in [
            attempt.join("collect"),
            attempt.join("update"),
            attempt.clone(),
            receipt_directory(index),
            directory.join("iterations"),
            directory.clone(),
        ] {
            assert!(
                window.iter().any(|event| event
                    .strip_prefix("sync ")
                    .is_some_and(|path| Path::new(path) == required)),
                "update {index}: no sync of {} before its first deletion in {events:?}",
                required.display()
            );
        }
        window_start = deletions[1] + 1;
    }
    // Retained updates 0 and 3 delete nothing.
    assert!(!events.iter().any(|event| event
        .strip_prefix("delete ")
        .is_some_and(|path| Path::new(path).starts_with(receipt_directory(3)))));
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review finding 5, protection: a protected episode's trajectory file in an
/// unsampled update survives the prune, the audit counts and requires it, a
/// resume requires it, and its update still regenerates. A protection list
/// that names no scheduled episode is refused.
#[test]
fn a_protected_episode_survives_the_prune_and_stays_hash_resolving() {
    let (root, mut config) = archive_config_v1("protected");
    let protected = "protected-archive-1-0".to_owned();
    config.trajectory_archive = TrajectoryArchiveV1::Light {
        sample_interval: 2,
        sample_seed: 11,
        protected_episodes: BTreeSet::from([protected.clone()]),
        previous_iteration: None,
    };
    config.validate_v1().unwrap();
    assert_eq!(
        serde_json::to_value(&config).unwrap()["trajectory_archive"],
        json!({"mode":"light","sample_interval":2,"sample_seed":11,
            "protected_episodes":[protected]})
    );
    let mut unknown = config.clone();
    unknown.trajectory_archive = TrajectoryArchiveV1::Light {
        sample_interval: 2,
        sample_seed: 11,
        protected_episodes: BTreeSet::from(["not-scheduled".to_owned()]),
        previous_iteration: None,
    };
    assert!(unknown
        .validate_v1()
        .unwrap_err()
        .contains("must name scheduled episodes"));

    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, None).unwrap();
    let update_1 = committed_trajectories_v1(&iteration_receipt_v1(&result, 1));
    assert!(update_1[0].path.exists(), "the protected file survives");
    assert!(!update_1[1].path.exists(), "the unprotected file is pruned");
    for index in [0, 2, 3] {
        for trajectory in committed_trajectories_v1(&iteration_receipt_v1(&result, index)) {
            assert_eq!(trajectory.path.exists(), RETAINED_V1.contains(&index));
        }
    }
    let audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(audit["protected_trajectory_files"], 1);
    assert_eq!(audit["verified_trajectory_files"], 5);
    assert_eq!(audit["resolve_by_regeneration"], json!([1, 2]));

    let original = fs::read(&update_1[0].path).unwrap();
    fs::remove_file(&update_1[0].path).unwrap();
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(
        error.contains("protected trajectory file is missing"),
        "{error}"
    );
    let error = run_native_expanded_training_v1(&config, None).unwrap_err();
    assert!(
        error.contains("protected trajectory file is missing"),
        "{error}"
    );
    fs::write(&update_1[0].path, &original).unwrap();

    let regenerated =
        regenerate_trajectories_v1(&directory, 1, 1, &root.join("regenerate"), false).unwrap();
    assert_eq!(regenerated["matched"], true);
    assert_eq!(
        regenerated["iterations"][0]["stored_trajectories_verified"],
        1
    );
    let resumed = run_native_expanded_training_v1(&config, None).unwrap();
    assert_eq!(resumed["trajectory_archive"], result["trajectory_archive"]);
    assert!(update_1[0].path.exists());
}

/// Review finding 5, readers: the writer holds the run lock exclusively for
/// its whole run, prunes included, and both audits take it shared. An audit
/// started while the writer runs (here, right after a prune) is refused, and
/// a writer cannot start while an audit holds the lock, so it prunes nothing.
#[test]
fn the_run_lock_keeps_audits_and_a_live_prune_apart() {
    let (root, mut config) = archive_config_v1("reader-lock");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let observed_in_hook = observed.clone();
    let hook_directory = directory.clone();
    let hook_scratch = root.join("live-scratch");
    AFTER_ITERATION_COMMIT_FOR_TEST_V1.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move |iteration, _| {
            if iteration == 1 {
                let mut observed = observed_in_hook.borrow_mut();
                observed.push(match verify_trajectory_archive_v1(&hook_directory) {
                    Ok(_) => "verified".to_owned(),
                    Err(error) => error,
                });
                observed.push(
                    match regenerate_trajectories_v1(&hook_directory, 0, 0, &hook_scratch, true) {
                        Ok(_) => "regenerated".to_owned(),
                        Err(error) => error,
                    },
                );
            }
        }));
    });
    let result = run_native_expanded_training_v1(&config, None);
    AFTER_ITERATION_COMMIT_FOR_TEST_V1.with(|slot| *slot.borrow_mut() = None);
    assert_eq!(result.unwrap()["complete"], true);
    let observed = observed.borrow().clone();
    assert_eq!(observed.len(), 2, "{observed:?}");
    for error in &observed {
        assert!(error.contains("has an active writer"), "{observed:?}");
    }
    assert!(!root.join("live-scratch").exists());
    verify_trajectory_archive_v1(&directory).unwrap();

    let mut paused = config.clone();
    paused.output_directory = root.join("paused");
    run_native_expanded_training_v1(&paused, Some(1)).unwrap();
    let before = files_under_v1(&paused.output_directory);
    let reader = File::open(paused.output_directory.join("run.lock")).unwrap();
    reader.try_lock_shared().unwrap();
    let error = run_native_expanded_training_v1(&paused, None).unwrap_err();
    assert!(error.contains("archive reader"), "{error}");
    // Audits share the lock with each other.
    verify_trajectory_archive_v1(&paused.output_directory).unwrap();
    assert_eq!(files_under_v1(&paused.output_directory), before);
    drop(reader);
    let resumed = run_native_expanded_training_v1(&paused, None).unwrap();
    assert_eq!(resumed["complete"], true);
}

/// Review finding 6: the byte count binds into the chain link, so a count
/// edited after a partial prune (when it can no longer be measured) is
/// refused by the resume and the audit, where 65f1c83f copied it unchecked.
#[test]
fn an_edited_byte_count_after_a_partial_prune_is_refused() {
    let (_root, mut config) = archive_config_v1("byte-count");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    arm_fail_during_prune_for_test_v1(1);
    let error = run_native_expanded_training_v1(&config, None).unwrap_err();
    assert_eq!(error, "failpoint: during prune");
    let path = receipt_path_v1(&directory, 1);
    let original = fs::read(&path).unwrap();
    let mut receipt: Value = serde_json::from_slice(&original).unwrap();
    let bytes = receipt["trajectory_archive"]["trajectory_bytes"]
        .as_u64()
        .unwrap();
    for edited in [bytes + 1, bytes - 1] {
        receipt["trajectory_archive"]["trajectory_bytes"] = json!(edited);
        write_json_v1(&path, &receipt);
        let error = run_native_expanded_training_v1(&config, None).unwrap_err();
        assert!(
            error.contains("record or chain differs"),
            "{edited}: {error}"
        );
        let error = verify_trajectory_archive_v1(&directory).unwrap_err();
        assert!(
            error.contains("record or chain differs"),
            "{edited}: {error}"
        );
    }
    // Less than the file still present cannot hold either.
    receipt["trajectory_archive"]["trajectory_bytes"] = json!(1);
    write_json_v1(&path, &receipt);
    let error = run_native_expanded_training_v1(&config, None).unwrap_err();
    assert!(error.contains("less than its present files"), "{error}");
    fs::write(&path, &original).unwrap();
    let resumed = run_native_expanded_training_v1(&config, None).unwrap();
    assert_eq!(resumed["complete"], true);
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review finding 7: a non-default archive that starts from a trained
/// checkpoint must pin the receipt it continues, and that receipt must be its
/// run's last committed iteration, read while no writer holds that run: an
/// older matching checkpoint and receipt pair does not qualify.
#[test]
fn a_switch_into_light_requires_its_parents_last_receipt() {
    let (root, mut parent) = archive_config_v1("switch-parent");
    parent.trajectory_archive = light_v1(2, 11);
    let paused = run_native_expanded_training_v1(&parent, Some(2)).unwrap();
    let directory = parent.output_directory.clone();
    let continuation_of = |name: &str,
                           source: ExpandedModelSourceV1,
                           previous: Option<PinnedFileV1>|
     -> NativeExpandedTrainingRunV1 {
        let mut config = parent.clone();
        config.initial_source = source;
        config.iterations = parent.iterations[2..]
            .iter()
            .cloned()
            .map(|mut planned| {
                planned.episodes[1].opponent = ExpandedOpponentAssignmentV1::Initial;
                planned
            })
            .collect();
        config.output_directory = root.join(name);
        config.trajectory_archive = TrajectoryArchiveV1::Light {
            sample_interval: 2,
            sample_seed: 11,
            protected_episodes: BTreeSet::new(),
            previous_iteration: previous,
        };
        config.validate_v1().unwrap();
        config
    };
    let last_source: ExpandedModelSourceV1 =
        serde_json::from_value(paused["source"].clone()).unwrap();

    // No zero-genesis restart from a trained checkpoint.
    let unlinked = continuation_of("unlinked", last_source.clone(), None);
    let error = run_native_expanded_training_v1(&unlinked, None).unwrap_err();
    assert!(error.contains("must pin the receipt"), "{error}");
    assert!(!unlinked.output_directory.join("iterations/000000").exists());

    // An older checkpoint with its own receipt is not the last one.
    let first_receipt = pin(&receipt_path_v1(&directory, 0)).unwrap();
    let older_source = ExpandedModelSourceV1 {
        checkpoint: Some(member_pin_v1(
            &parse_pin(&read_pin(&first_receipt).unwrap(), "update").unwrap(),
            "checkpoint",
        )),
        ..parent.initial_source.clone()
    };
    let stale = continuation_of("stale", older_source, Some(first_receipt));
    let error = run_native_expanded_training_v1(&stale, None).unwrap_err();
    assert!(
        error.contains("not its run's last committed iteration"),
        "{error}"
    );
    assert!(!stale.output_directory.join("iterations/000000").exists());

    // The parent's last receipt, while its writer runs: refused.
    let last_receipt = pin(&receipt_path_v1(&directory, 1)).unwrap();
    let linked = continuation_of("linked", last_source, Some(last_receipt));
    let writer = File::open(directory.join("run.lock")).unwrap();
    writer.try_lock().unwrap();
    let error = run_native_expanded_training_v1(&linked, None).unwrap_err();
    assert!(error.contains("has an active writer"), "{error}");
    drop(writer);
    // And once it is not: the continuation runs and its audit passes.
    let result = run_native_expanded_training_v1(&linked, None).unwrap();
    assert_eq!(result["complete"], true);
    assert_eq!(result["actual_identity"]["adam_step"], 4);
    verify_trajectory_archive_v1(&linked.output_directory).unwrap();
}

/// Review finding 8: regeneration scratch must resolve outside the run after
/// parent components and links are resolved: a path that reaches the run
/// through `..` or through a junction (a symbolic link on Unix) is refused
/// before anything is created, where 65f1c83f compared the path lexically.
#[test]
fn regeneration_scratch_must_resolve_outside_the_run() {
    let (root, mut config) = archive_config_v1("scratch");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    run_native_expanded_training_v1(&config, Some(1)).unwrap();
    let run_name = directory.file_name().unwrap();

    let elsewhere = root.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let through_parent = elsewhere.join("..").join(run_name).join("dotdot-scratch");
    let error = regenerate_trajectories_v1(&directory, 0, 0, &through_parent, true).unwrap_err();
    assert!(error.contains("fresh absolute scratch"), "{error}");
    assert!(!directory.join("dotdot-scratch").exists());

    let link = root.join("link-to-run");
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&directory)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&directory, &link).unwrap();
    let through_link = link.join("linked-scratch");
    let error = regenerate_trajectories_v1(&directory, 0, 0, &through_link, true).unwrap_err();
    assert!(error.contains("fresh absolute scratch"), "{error}");
    assert!(!directory.join("linked-scratch").exists());
    #[cfg(windows)]
    fs::remove_dir(link).unwrap();
    #[cfg(unix)]
    fs::remove_file(link).unwrap();

    let outside = elsewhere.join("scratch");
    let matched = regenerate_trajectories_v1(&directory, 0, 0, &outside, false).unwrap();
    assert_eq!(matched["matched"], true);
}

/// Review round 2, finding H2: verification opens every pinned input and
/// every committed output checkpoint. A one-byte change to an output
/// checkpoint that no pruned update collects from (update 2's, with updates
/// 0 and 3 retained) fails it, and so does a missing fixed opponent's
/// checkpoint; regeneration refuses both as unresolvable. Regeneration also
/// opens the fresh retry ledger it compares.
#[test]
fn verification_opens_every_pinned_input_and_checkpoint() {
    let (root, mut config) = archive_config_v1("every-input");
    config.trajectory_archive = light_v1(2, 11);
    // A fixed opponent: update 0's output checkpoint of a first run, copied.
    let mut first = config.clone();
    first.output_directory = root.join("first");
    let first_result = run_native_expanded_training_v1(&first, Some(1)).unwrap();
    let frozen = member_pin_v1(
        &parse_pin(&iteration_receipt_v1(&first_result, 0), "update").unwrap(),
        "checkpoint",
    );
    let frozen_path = root.join("frozen").join(frozen.path.file_name().unwrap());
    fs::create_dir_all(frozen_path.parent().unwrap()).unwrap();
    fs::copy(&frozen.path, &frozen_path).unwrap();
    config.opponents = vec![NamedExpandedOpponentV1 {
        id: "frozen".into(),
        source: ExpandedModelSourceV1 {
            checkpoint: Some(PinnedFileV1 {
                path: frozen_path.clone(),
                sha256: frozen.sha256.clone(),
            }),
            ..config.initial_source.clone()
        },
    }];
    for planned in &mut config.iterations[2..] {
        planned.episodes[1].opponent = ExpandedOpponentAssignmentV1::Fixed {
            id: "frozen".into(),
        };
    }
    config.validate_v1().unwrap();
    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, None).unwrap();
    let audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(audit["verified_checkpoints"], 4);
    assert!(audit["verified_inputs"].as_u64().unwrap() >= 2);
    assert_eq!(audit["resolve_by_regeneration"], json!([1, 2]));
    let scratch = |name: &str| root.join(format!("scratch-{name}"));

    // Update 2's output checkpoint: update 3 is retained, so no pruned
    // update collects from it.
    let output_2 = member_pin_v1(
        &parse_pin(&iteration_receipt_v1(&result, 2), "update").unwrap(),
        "checkpoint",
    );
    let original = flip_middle_byte_v1(&output_2.path);
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(
        error.contains("iteration 2: the output checkpoint"),
        "{error}"
    );
    let error = regenerate_trajectories_v1(&directory, 3, 3, &scratch("output"), true).unwrap_err();
    assert!(error.contains("unresolvable"), "{error}");
    fs::write(&output_2.path, &original).unwrap();

    // The fixed opponent's checkpoint.
    let aside = frozen_path.with_extension("aside");
    fs::rename(&frozen_path, &aside).unwrap();
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(
        error.contains("run input") && error.contains("frozen"),
        "{error}"
    );
    let error =
        regenerate_trajectories_v1(&directory, 2, 2, &scratch("opponent"), true).unwrap_err();
    assert!(error.contains("unresolvable"), "{error}");
    fs::rename(&aside, &frozen_path).unwrap();

    // Regeneration opens the fresh retry ledger it compares.
    set_after_regenerated_collection_for_test_v1(Some(Box::new(|collect: &Path| {
        let collection = read_json(&collect.join("collection.json"), SMALL_CAP).unwrap();
        let ledger = parse_pin(&collection, "non_natural_ledger").unwrap();
        flip_middle_byte_v1(&ledger.path);
    })));
    let regenerated = regenerate_trajectories_v1(&directory, 1, 1, &scratch("ledger"), true);
    set_after_regenerated_collection_for_test_v1(None);
    let error = regenerated.unwrap_err();
    assert!(
        error.contains("regenerated retry ledger differs from its pin"),
        "{error}"
    );
    verify_trajectory_archive_v1(&directory).unwrap();
    let matched = regenerate_trajectories_v1(&directory, 1, 2, &scratch("clean"), false).unwrap();
    assert_eq!(matched["matched"], true);
}

/// Review round 2: both audits check every committed iteration's schedule
/// digest against the plan, so a changed scheduled seed in run.json is
/// refused even though every receipt is untouched.
#[test]
fn audits_refuse_a_changed_schedule_seed() {
    let (root, mut config) = archive_config_v1("schedule");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    run_native_expanded_training_v1(&config, None).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
    let plan_path = directory.join("run.json");
    let plan_bytes = fs::read(&plan_path).unwrap();
    let mut plan: Value = serde_json::from_slice(&plan_bytes).unwrap();
    let seed = &mut plan["config"]["iterations"][1]["episodes"][0]["episode"]["seed"];
    *seed = json!(seed.as_u64().unwrap() + 1);
    write_json_v1(&plan_path, &plan);
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(
        error.contains("schedule differs from the run plan"),
        "{error}"
    );
    let error = regenerate_trajectories_v1(&directory, 0, 0, &root.join("s"), true).unwrap_err();
    assert!(
        error.contains("schedule differs from the run plan"),
        "{error}"
    );
    fs::write(&plan_path, &plan_bytes).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// The light configs that continue the run `parent` (paused somewhere after
/// iteration `from`) from iteration `from`'s output, pinning its receipt.
fn continuation_from_v1(
    parent: &NativeExpandedTrainingRunV1,
    from: usize,
    output_directory: PathBuf,
) -> NativeExpandedTrainingRunV1 {
    let receipt = pin(&receipt_path_v1(&parent.output_directory, from)).unwrap();
    let mut config = parent.clone();
    config.initial_source = ExpandedModelSourceV1 {
        checkpoint: Some(member_pin_v1(
            &parse_pin(&read_pin(&receipt).unwrap(), "update").unwrap(),
            "checkpoint",
        )),
        ..parent.initial_source.clone()
    };
    config.iterations = parent.iterations[from + 1..]
        .iter()
        .cloned()
        .map(|mut planned| {
            planned.episodes[1].opponent = ExpandedOpponentAssignmentV1::Initial;
            planned
        })
        .collect();
    config.output_directory = output_directory;
    config.trajectory_archive = TrajectoryArchiveV1::Light {
        sample_interval: 2,
        sample_seed: 11,
        protected_episodes: BTreeSet::new(),
        previous_iteration: Some(receipt),
    };
    config.validate_v1().unwrap();
    config
}

/// Review round 2, finding M7: for an incomplete parent the continued
/// receipt must end the parent's contiguous receipt prefix, so with receipt 1
/// missing neither receipt 0 nor receipt 2 qualifies; and the parent is read
/// only under its shared lock, so with its writer active a changed receipt is
/// never opened.
#[test]
fn a_switch_requires_the_last_receipt_of_a_contiguous_parent_prefix() {
    let (root, mut parent) = archive_config_v1("prefix-parent");
    parent.trajectory_archive = light_v1(2, 11);
    let directory = parent.output_directory.clone();
    run_native_expanded_training_v1(&parent, Some(3)).unwrap();
    let from_first = continuation_from_v1(&parent, 0, root.join("from-first"));
    let from_last = continuation_from_v1(&parent, 2, root.join("from-last"));
    let hidden = receipt_path_v1(&directory, 1);
    let aside = hidden.with_file_name("complete.hidden");
    fs::rename(&hidden, &aside).unwrap();
    for (label, config) in [("first", &from_first), ("last", &from_last)] {
        let error = run_native_expanded_training_v1(config, None).unwrap_err();
        assert!(
            error.contains("not a contiguous prefix"),
            "{label}: {error}"
        );
        assert!(
            !config.output_directory.join("run.json").exists(),
            "{label}"
        );
    }
    fs::rename(&aside, &hidden).unwrap();

    let last_path = receipt_path_v1(&directory, 2);
    let original = flip_middle_byte_v1(&last_path);
    let writer = File::open(directory.join("run.lock")).unwrap();
    writer.try_lock().unwrap();
    let locked = run_native_expanded_training_v1(&from_last, None);
    drop(writer);
    let error = locked.unwrap_err();
    assert!(error.contains("has an active writer"), "{error}");
    let error = run_native_expanded_training_v1(&from_last, None).unwrap_err();
    assert!(error.contains("does not open against its pin"), "{error}");
    fs::write(&last_path, &original).unwrap();
    let result = run_native_expanded_training_v1(&from_last, None).unwrap();
    assert_eq!(result["complete"], true);
    verify_trajectory_archive_v1(&from_last.output_directory).unwrap();
}

/// Review round 2: a new continuation checks the receipt it continues before
/// its plan is published, so a refused continuation leaves no run.json and a
/// corrected retry at the same destination starts.
#[test]
fn a_refused_continuation_publishes_no_plan_and_a_corrected_retry_starts() {
    let (root, mut parent) = archive_config_v1("stranded");
    parent.trajectory_archive = light_v1(2, 11);
    run_native_expanded_training_v1(&parent, Some(2)).unwrap();
    let mut continuation = continuation_from_v1(&parent, 1, root.join("continuation"));
    let corrected = continuation.trajectory_archive.clone();
    continuation.trajectory_archive = TrajectoryArchiveV1::Light {
        sample_interval: 2,
        sample_seed: 11,
        protected_episodes: BTreeSet::new(),
        previous_iteration: Some(pin(&receipt_path_v1(&parent.output_directory, 0)).unwrap()),
    };
    let error = run_native_expanded_training_v1(&continuation, None).unwrap_err();
    assert!(
        error.contains("does not match the start checkpoint"),
        "{error}"
    );
    assert!(!continuation.output_directory.join("run.json").exists());
    continuation.trajectory_archive = corrected;
    let result = run_native_expanded_training_v1(&continuation, None).unwrap();
    assert_eq!(result["complete"], true);
    assert_eq!(result["actual_identity"]["adam_step"], 4);
    verify_trajectory_archive_v1(&continuation.output_directory).unwrap();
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
    eprintln!("{publications} publications");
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
            // The crash plan's two errors (durable_publication_v1): the
            // planned publication's and the one after it.
            assert!(
                error.contains("crash at the planned publication")
                    || error.contains("crash: the process is gone"),
                "{case}: {error}"
            );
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

/// Review round 3, H2 (transitive pins): both audits load every source the
/// run reads, as writer recovery does, so a file that only a pinned file
/// names is read and checked: the fresh import's parameter file, and for a
/// converted run its conversion record and its base import's parameter file.
/// 3a11a154 hashed only the import descriptor and passed all three. The
/// run writes v1 JSON checkpoints, the form the converter reads.
#[test]
fn verification_follows_every_file_its_sources_load() {
    let (root, mut config) = archive_config_v1("transitive");
    config.trajectory_archive = light_v1(2, 11);
    config.record_format = crate::expanded_deck_training_v1::CheckpointRecordFormatV1::V1;
    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, None).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
    let descriptor = read_json(&config.initial_source.play_import.path, SMALL_CAP).unwrap();
    let parameters = PathBuf::from(descriptor["parameters"]["path"].as_str().unwrap());
    let original = flip_middle_byte_v1(&parameters);
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(error.contains("initial source does not load"), "{error}");
    assert!(
        regenerate_trajectories_v1(&directory, 1, 1, &root.join("scratch-parameters"), true)
            .is_err()
    );
    fs::write(&parameters, &original).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();

    // A converted run (default full) of update 0's checkpoint: its import
    // names the conversion record and the base import, which names the same
    // parameter file.
    let base = ExpandedModelSourceV1 {
        checkpoint: Some(member_pin_v1(
            &parse_pin(&iteration_receipt_v1(&result, 0), "update").unwrap(),
            "checkpoint",
        )),
        ..config.initial_source.clone()
    };
    let base_path = root.join("base-source.json");
    fs::write(&base_path, serde_json::to_vec(&base).unwrap()).unwrap();
    let outputs = crate::expanded_deck_training_v1::no_state_digest_v1::convert_no_state_digest_v1(
        &base_path,
        &root.join("conversion"),
    )
    .unwrap();
    let mut converted = config.clone();
    converted.initial_source = serde_json::from_value(read_pin(&outputs.source).unwrap()).unwrap();
    converted.trajectory_archive = TrajectoryArchiveV1::default();
    converted.max_non_natural_episode_fraction = 0.0;
    converted.iterations.truncate(2);
    converted.output_directory = root.join("converted");
    converted.validate_v1().unwrap();
    run_native_expanded_training_v1(&converted, None).unwrap();
    verify_trajectory_archive_v1(&converted.output_directory).unwrap();
    for changed in [&outputs.conversion.path, &parameters] {
        let original = flip_middle_byte_v1(changed);
        let error = verify_trajectory_archive_v1(&converted.output_directory).unwrap_err();
        assert!(
            error.contains("initial source does not load"),
            "{}: {error}",
            changed.display()
        );
        fs::write(changed, &original).unwrap();
    }
    verify_trajectory_archive_v1(&converted.output_directory).unwrap();
}

/// Review round 3: an audit in a process that holds verified bytes with
/// resident reads on still reads and checks every file on disk. The mode is
/// a process switch that only turns on, so the check runs in a child
/// process (`resident_audit_child_v1`).
#[test]
fn a_same_process_audit_reads_the_bytes_on_disk() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "native_expanded_training_run_v1::tests::trajectory_archive_tests::resident_audit_child_v1",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(RESIDENT_READS_CHILD_ENV_V1, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "child failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The child of `a_same_process_audit_reads_the_bytes_on_disk`: a light run
/// with resident reads, after which this process holds verified bytes for an
/// output checkpoint, an update receipt and the fresh import's parameter
/// file, then a one-bit change (same length) to each in turn. Both audits in
/// this process refuse each change, where 3a11a154 took the held bytes for
/// the file and passed. The audits hash the checkpoint and the receipt
/// themselves, with no cache; the parameter file (review round 4, the NIT)
/// no audit pin check names, so only the start's load reads it, through the
/// process's pinned readers: with the strict-reads guard removed that load
/// takes the held bytes and both audits pass the change. Skipped unless the
/// parent set its environment variable.
#[test]
#[ignore = "run by a_same_process_audit_reads_the_bytes_on_disk in a child process"]
fn resident_audit_child_v1() {
    if std::env::var(RESIDENT_READS_CHILD_ENV_V1).as_deref() != Ok("1") {
        return;
    }
    let (root, mut config) = archive_config_v1("resident-audit");
    config.trajectory_archive = light_v1(2, 11);
    config.verified_reads = VerifiedReadsV1::Resident;
    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, None).unwrap();
    let cache = verified_bytes_cache_v1::global_v1();
    assert!(cache.resident_v1());
    verify_trajectory_archive_v1(&directory).unwrap();
    let held = |path: &Path, sha256: &str| cache.held_v1(path, sha256).is_some();
    let updates: Vec<PinnedFileV1> = (0..4)
        .map(|index| parse_pin(&iteration_receipt_v1(&result, index), "update").unwrap())
        .collect();
    let checkpoint = updates
        .iter()
        .map(|update| member_pin_v1(update, "checkpoint"))
        .rev()
        .find(|checkpoint| held(&checkpoint.path, &checkpoint.sha256))
        .expect("this process holds an output checkpoint's bytes");
    let update = updates
        .iter()
        .rev()
        .find(|update| held(&update.path, &update.sha256))
        .expect("this process holds an update receipt's bytes")
        .clone();
    // The parameter file the play import descriptor pins. Its verified bytes
    // are recorded again here, as any read of it during training records
    // them, so this process surely holds them however its memo evicted.
    let descriptor = read_json(&config.initial_source.play_import.path, SMALL_CAP).unwrap();
    let parameters = PinnedFileV1 {
        path: PathBuf::from(descriptor["parameters"]["path"].as_str().unwrap()),
        sha256: descriptor["parameters"]["sha256"]
            .as_str()
            .unwrap()
            .to_owned(),
    };
    let bytes = fs::read(&parameters.path).unwrap();
    assert_eq!(digest(&bytes), parameters.sha256);
    cache.record_verified_v1(&parameters.path, &parameters.sha256, &bytes);
    // Regeneration may first meet the parameter change in a collection's
    // load, so only its refusal is required there.
    for (label, pin, message, regenerate_message) in [
        (
            "checkpoint",
            &checkpoint,
            "checkpoint differs from its pin",
            "checkpoint differs from its pin",
        ),
        ("update", &update, "hash differs", "hash differs"),
        (
            "parameters",
            &parameters,
            "initial source does not load",
            "",
        ),
    ] {
        assert!(held(&pin.path, &pin.sha256), "{label}");
        let original = flip_middle_byte_v1(&pin.path);
        let error = match verify_trajectory_archive_v1(&directory) {
            Ok(audit) => panic!("verification must refuse the changed {label}: {audit}"),
            Err(error) => error,
        };
        assert!(error.contains(message), "{label}: {error}");
        let scratch = root.join(format!("scratch-{label}"));
        let error = match regenerate_trajectories_v1(&directory, 0, 3, &scratch, true) {
            Ok(record) => panic!("regeneration must refuse the changed {label}: {record}"),
            Err(error) => error,
        };
        assert!(
            error.contains(regenerate_message),
            "{label} regenerate: {error}"
        );
        fs::write(&pin.path, &original).unwrap();
    }
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review round 3: verification checks the evidence writer recovery checks.
/// An iteration receipt's own retry ledger pin must be its collection's (a
/// partial run, so no completion pins the receipt), and the plan's learning
/// rate must be the one every checkpoint binds. 3a11a154 passed each of
/// these. (Round 3's E and SQ1 cases are gone: under the lead's ruling V1
/// the audits refuse those runs up front, `audits_refuse_an_e_run_up_front`
/// and `audits_refuse_an_sq1_run_up_front`.)
#[test]
fn verification_checks_the_evidence_writer_recovery_checks() {
    let (_root, mut config) = archive_config_v1("recorded-evidence");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    run_native_expanded_training_v1(&config, Some(2)).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();

    let receipt_path = receipt_path_v1(&directory, 1);
    let receipt_bytes = fs::read(&receipt_path).unwrap();
    let mut receipt: Value = serde_json::from_slice(&receipt_bytes).unwrap();
    let ledger = parse_pin(&receipt, "non_natural_ledger").unwrap();
    receipt["non_natural_ledger"]["sha256"] = json!("1".repeat(64));
    write_json_v1(&receipt_path, &receipt);
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(
        error.contains("retry ledger differs from its collection's"),
        "{error}"
    );
    assert!(ledger.path.exists());
    fs::write(&receipt_path, &receipt_bytes).unwrap();

    let plan_path = directory.join("run.json");
    let plan_bytes = fs::read(&plan_path).unwrap();
    let mut plan: Value = serde_json::from_slice(&plan_bytes).unwrap();
    plan["config"]["learning_rate"] = json!(config.learning_rate * 2.0);
    write_json_v1(&plan_path, &plan);
    let error = verify_trajectory_archive_v1(&directory).unwrap_err();
    assert!(
        error.contains("iteration 0") && error.contains("optimizer settings differ"),
        "{error}"
    );
    fs::write(&plan_path, &plan_bytes).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review round 3: verification of a default full run requires the build
/// pins its plan records (commit, tracked tree and driver); the executable
/// stays optional, since a default full run records none, and a default full
/// plan that names one is refused. 3a11a154 checked no build pin for a
/// default full run.
#[test]
fn default_full_verification_requires_the_runs_pinned_build() {
    let (_root, config) = archive_config_v1("full-build");
    assert!(config.trajectory_archive.is_default_full());
    let directory = config.output_directory.clone();
    run_native_expanded_training_v1(&config, Some(1)).unwrap();
    let audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(audit["executable_sha256"], Value::Null);
    let plan_path = directory.join("run.json");
    let plan_bytes = fs::read(&plan_path).unwrap();
    let plan: Value = serde_json::from_slice(&plan_bytes).unwrap();
    for (member, changed, message) in [
        ("git_commit", json!("0".repeat(40)), "pinned build"),
        ("tracked_tree_sha256", json!("1".repeat(64)), "pinned build"),
        (
            "implementation_sha256",
            json!("2".repeat(64)),
            "pinned build",
        ),
        (
            "executable_sha256",
            json!("3".repeat(64)),
            "pins no executable",
        ),
    ] {
        let mut altered = plan.clone();
        altered[member] = changed;
        write_json_v1(&plan_path, &altered);
        let error = verify_trajectory_archive_v1(&directory).unwrap_err();
        assert!(error.contains(message), "{member}: {error}");
    }
    fs::write(&plan_path, &plan_bytes).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review round 3: regeneration accepts, and so deletes, only fresh files at
/// their own slots in its scratch collect directory. A regenerated
/// collection receipt that names the retained original of a slot (whose
/// digest is the committed one), or the committed retry ledger, is refused,
/// and the original survives; 3a11a154 accepted it and deleted the
/// original.
#[test]
fn regeneration_deletes_only_its_own_scratch_files() {
    let (root, mut config) = archive_config_v1("scratch-slots");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, None).unwrap();
    let receipt = iteration_receipt_v1(&result, 0);
    let original = committed_trajectories_v1(&receipt)[0].clone();
    let ledger = member_pin_v1(
        &parse_pin(&receipt, "collection").unwrap(),
        "non_natural_ledger",
    );
    for (label, member, named, message) in [
        (
            "trajectory",
            "/trajectories/0/path",
            original.path.clone(),
            "regenerated trajectory 0 does not name its slot",
        ),
        (
            "ledger",
            "/non_natural_ledger/path",
            ledger.path.clone(),
            "retry ledger does not name its slot",
        ),
    ] {
        set_after_regenerated_collection_for_test_v1(Some(Box::new(move |collect: &Path| {
            let path = collect.join("collection.json");
            let mut collection = read_json(&path, SMALL_CAP).unwrap();
            *collection.pointer_mut(member).unwrap() = json!(named);
            write_json_v1(&path, &collection);
        })));
        let scratch = root.join(format!("scratch-{label}"));
        let regenerated = regenerate_trajectories_v1(&directory, 0, 0, &scratch, false);
        set_after_regenerated_collection_for_test_v1(None);
        let error = regenerated.unwrap_err();
        assert!(error.contains(message), "{label}: {error}");
        assert!(original.path.exists(), "{label}");
        assert!(ledger.path.exists(), "{label}");
    }
    verify_trajectory_archive_v1(&directory).unwrap();
    let matched =
        regenerate_trajectories_v1(&directory, 0, 0, &root.join("scratch-clean"), false).unwrap();
    assert_eq!(matched["matched"], true);
}

/// A deny ACE for the current user on a directory (Windows), so reading the
/// metadata of anything under it fails (access denied), removed again when
/// the guard drops. Some accounts are not stopped by it (the hosted CI
/// runner's elevated account read the metadata anyway); there `new_v1`
/// removes the ACE again and returns `None`, naming the reason.
#[cfg(windows)]
struct DeniedDirectoryV1 {
    directory: PathBuf,
    user: String,
}

#[cfg(windows)]
impl DeniedDirectoryV1 {
    fn new_v1(directory: &Path) -> Option<Self> {
        let name = std::env::var("USERNAME").unwrap();
        let user = match std::env::var("USERDOMAIN") {
            Ok(domain) => format!("{domain}\\{name}"),
            Err(_) => name,
        };
        let output = std::process::Command::new("icacls")
            .arg(directory)
            .args(["/deny", &format!("{user}:(OI)(CI)(F)")])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let denied = Self {
            directory: directory.to_path_buf(),
            user,
        };
        if fs::metadata(directory.join("complete.json")).is_ok() {
            eprintln!(
                "real deny-ACE leg skipped: after `icacls /deny {}:(OI)(CI)(F)` on {}, the \
                 metadata of complete.json is still readable, so this environment does not \
                 enforce the ACE (an elevated or backup-privileged account); the ACE is removed \
                 and the induced-fault leg covers the behaviour",
                denied.user,
                directory.display()
            );
            return None;
        }
        Some(denied)
    }
}

#[cfg(windows)]
impl Drop for DeniedDirectoryV1 {
    fn drop(&mut self) {
        let _ = std::process::Command::new("icacls")
            .arg(&self.directory)
            .args(["/remove:d", &self.user])
            .output();
    }
}

/// Review round 3, M7's tail: a metadata error other than NotFound is an
/// error, never an absent file. With a later receipt directory of an
/// incomplete parent unreadable, an earlier receipt does not count as the
/// parent's last (a continuation from it is refused before its plan is
/// published) and verification of the parent is refused rather than reading
/// a shorter prefix; an unreadable completion is refused too. Induced faults
/// on every platform, and on Windows a real deny ACE as well. 3a11a154 took
/// each unreadable file for a missing one.
#[test]
fn an_unreadable_receipt_is_an_error_not_an_absence() {
    let (root, mut parent) = archive_config_v1("unreadable");
    parent.trajectory_archive = light_v1(2, 11);
    let directory = parent.output_directory.clone();
    run_native_expanded_training_v1(&parent, Some(3)).unwrap();
    let from_middle = continuation_from_v1(&parent, 1, root.join("from-middle"));
    let later = directory.join("iterations").join("000002");
    set_unreadable_for_test_v1(vec![later.clone()]);
    let continued = run_native_expanded_training_v1(&from_middle, None);
    let verified = verify_trajectory_archive_v1(&directory);
    set_unreadable_for_test_v1(Vec::new());
    for (label, outcome) in [("continuation", continued), ("verification", verified)] {
        let error = outcome.unwrap_err();
        assert!(
            error.contains("cannot read the metadata") && error.contains("000002"),
            "{label}: {error}"
        );
    }
    assert!(!from_middle.output_directory.join("run.json").exists());
    // An attribute may not sit on an `if` expression, so the block keeps it.
    #[cfg(windows)]
    {
        if let Some(denied) = DeniedDirectoryV1::new_v1(&later) {
            let continued = run_native_expanded_training_v1(&from_middle, None);
            let verified = verify_trajectory_archive_v1(&directory);
            drop(denied);
            for (label, outcome) in [("continuation", continued), ("verification", verified)] {
                let error = outcome.unwrap_err();
                assert!(
                    error.contains("cannot read the metadata"),
                    "{label}: {error}"
                );
            }
            assert!(!from_middle.output_directory.join("run.json").exists());
            eprintln!("real deny-ACE leg ran: both refused the unreadable receipt directory");
        }
    }
    verify_trajectory_archive_v1(&directory).unwrap();

    run_native_expanded_training_v1(&parent, None).unwrap();
    set_unreadable_for_test_v1(vec![directory.join("completion.json")]);
    let verified = verify_trajectory_archive_v1(&directory);
    set_unreadable_for_test_v1(Vec::new());
    let error = verified.unwrap_err();
    assert!(error.contains("cannot read the metadata"), "{error}");
    assert_eq!(
        verify_trajectory_archive_v1(&directory).unwrap()["completion_verified"],
        true
    );
}

/// Review round 3 (the NIT): a new light run from a trained checkpoint that
/// names no receipt is refused before its plan is published, so adding the
/// receipt at the same destination starts the run instead of meeting the
/// in-place-switch check. 3a11a154 published run.json first.
#[test]
fn a_refused_trained_start_publishes_no_plan_and_a_corrected_retry_starts() {
    let (root, mut parent) = archive_config_v1("unpinned-start");
    parent.trajectory_archive = light_v1(2, 11);
    run_native_expanded_training_v1(&parent, Some(2)).unwrap();
    let mut continuation = continuation_from_v1(&parent, 1, root.join("continuation"));
    let corrected = continuation.trajectory_archive.clone();
    continuation.trajectory_archive = light_v1(2, 11);
    let error = run_native_expanded_training_v1(&continuation, None).unwrap_err();
    assert!(error.contains("must pin the receipt"), "{error}");
    assert!(!continuation.output_directory.join("run.json").exists());
    continuation.trajectory_archive = corrected;
    let result = run_native_expanded_training_v1(&continuation, None).unwrap();
    assert_eq!(result["complete"], true);
    verify_trajectory_archive_v1(&continuation.output_directory).unwrap();
}

/// Review round 4, the lead's ruling V1: both audits refuse the run at
/// `directory`, of a class a light archive does not admit, by name and
/// before any audit work, so neither writes anything to `scratch`.
fn assert_audits_refuse_the_run_class_v1(directory: &Path, scratch: &Path, class: &str) {
    for (label, outcome) in [
        ("verification", verify_trajectory_archive_v1(directory)),
        (
            "regeneration",
            regenerate_trajectories_v1(directory, 0, 0, scratch, true),
        ),
    ] {
        let error = match outcome {
            Ok(record) => panic!("{label} must refuse a run with {class}: {record}"),
            Err(error) => error,
        };
        assert!(
            error.starts_with(
                "the trajectory archive audits accept only the run classes a light archive \
                 admits"
            ) && error.ends_with(&format!("this run uses {class}")),
            "{class} {label}: {error}"
        );
    }
    assert!(!scratch.exists(), "{class}");
}

/// An ordinary default full run whose plan is then rewritten to use one more
/// run class (`add`), as a run of that class records it in its plan. The
/// audits read the class from the plan alone; the run itself verifies first.
fn ordinary_run_with_class_v1(
    label: &str,
    add: impl FnOnce(&mut NativeExpandedTrainingRunV1),
) -> (crate::test_temp_dir_v1::TempTestDir, PathBuf) {
    let (root, config) = archive_config_v1(label);
    let directory = config.output_directory.clone();
    run_native_expanded_training_v1(&config, Some(1)).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
    let mut classed = config.clone();
    add(&mut classed);
    let plan_path = directory.join("run.json");
    let mut plan = read_json(&plan_path, SMALL_CAP).unwrap();
    plan["config"] = serde_json::to_value(&classed).unwrap();
    write_json_v1(&plan_path, &plan);
    (root, directory)
}

/// Review round 4, ruling V1, E: a default full E run. 6970c068 verified
/// it, comparing the teacher options its packets record without loading the
/// teacher (blocking 1), and took a `valid` count changed in both receipt
/// copies (blocking 2).
#[test]
fn audits_refuse_an_e_run_up_front() {
    let (root, config) = e_supported_run_config_v1("scope-e");
    run_native_expanded_training_v1(&config, None).unwrap();
    assert_audits_refuse_the_run_class_v1(&config.output_directory, &root.join("scratch"), "E");
}

/// Review round 4, ruling V1, SQ1: a default full SQ1 run. 6970c068
/// verified it and took an `available` count changed in both receipt copies
/// (blocking 2).
#[test]
fn audits_refuse_an_sq1_run_up_front() {
    let (root, config) = soft_q_run_config_v1("scope-sq1", SoftQArmV1::Treatment, 1);
    run_native_expanded_training_v1(&config, None).unwrap();
    assert_audits_refuse_the_run_class_v1(&config.output_directory, &root.join("scratch"), "SQ1");
}

/// Review round 4, ruling V1, search targets: 6970c068 never opened a
/// search-target run's bank specification or census (blocking 1).
#[test]
fn audits_refuse_a_search_target_run_up_front() {
    let (_options_root, options) = search_targets_run_config_v1("scope-search-options");
    let (root, directory) = ordinary_run_with_class_v1("scope-search", |config| {
        config.search_targets = options.search_targets.clone();
    });
    assert_audits_refuse_the_run_class_v1(&directory, &root.join("scratch"), "search targets");
}

/// Review round 4, ruling V1, EX1/W5: 6970c068 never opened an EX1 run's
/// per-episode files (blocking 1) or compared its update's receipt pin with
/// the checkpoint's (blocking 2).
#[test]
fn audits_refuse_an_ex1_w5_run_up_front() {
    let (root, directory) = ordinary_run_with_class_v1("scope-ex1", |config| {
        config.ex1 = Some(Ex1RunOptionsV1 {
            run: "w5/scope-test".into(),
            update_offset: 0,
            coefficient: 1.0,
            cap: crate::expanded_deck_training_v1::search_targets_v1::SearchTargetCapV1::Ratio {
                kappa: 2.0,
            },
            w5: Some(W5RunOptionsV1 {
                budget: 1_500,
                key_memo_mib: 512,
            }),
        });
    });
    assert_audits_refuse_the_run_class_v1(&directory, &root.join("scratch"), "EX1/W5");
}

/// Review round 4, ruling V1, encoder-refusal voids.
#[test]
fn audits_refuse_an_encoder_refusal_void_run_up_front() {
    let (root, directory) = ordinary_run_with_class_v1("scope-voids", |config| {
        config.encoder_refusal_voids = Some(EncoderRefusalVoidsV1 {
            eligible_kinds: vec!["UnsupportedVisibleObservation".into()],
            max_voided_slots_per_update: 1,
            max_retry_affected_slots_per_update: 1,
            max_run_void_fraction: 0.4,
            min_run_slots_for_fraction: 4,
        });
    });
    assert_audits_refuse_the_run_class_v1(
        &directory,
        &root.join("scratch"),
        "encoder-refusal voids",
    );
}

/// Review round 4, blocking 3: verification lists a pruned update as
/// resolvable by regeneration only while regeneration's own prerequisite
/// holds, the attempt's saved collection command, and that command's output
/// directory binds: with the saved command of a pruned iteration deleted,
/// verification is refused; with its output directory changed, both audits
/// are. 6970c068 listed the first as resolvable and regenerated the second.
#[test]
fn a_pruned_update_resolves_by_regeneration_only_with_its_saved_command() {
    let (root, mut config) = archive_config_v1("saved-command");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, None).unwrap();
    let audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(audit["resolve_by_regeneration"], json!([1, 2]));
    let collection = parse_pin(&iteration_receipt_v1(&result, 1), "collection").unwrap();
    let saved = collection
        .path
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("collect-command.json");
    let saved_bytes = fs::read(&saved).unwrap();

    fs::remove_file(&saved).unwrap();
    let error = verify_trajectory_archive_v1(&directory)
        .expect_err("verification must refuse a pruned update whose saved command is missing");
    assert!(
        error.starts_with("iteration 1: ")
            && error.contains("cannot resolve by regeneration")
            && error.contains("is missing"),
        "{error}"
    );
    let error = regenerate_trajectories_v1(&directory, 1, 1, &root.join("scratch-missing"), true)
        .expect_err("regeneration needs the saved command");
    assert!(error.contains("saved collection command"), "{error}");
    fs::write(&saved, &saved_bytes).unwrap();

    let mut moved: Value = serde_json::from_slice(&saved_bytes).unwrap();
    moved["output_directory"] = json!(root.join("elsewhere").join("collect"));
    write_json_v1(&saved, &moved);
    let error = regenerate_trajectories_v1(&directory, 1, 1, &root.join("scratch-moved"), true)
        .expect_err("regeneration must refuse a saved command with another output directory");
    assert!(
        error.starts_with("iteration 1: ") && error.contains("saved collection command differs"),
        "{error}"
    );
    let error = verify_trajectory_archive_v1(&directory)
        .expect_err("verification must refuse a saved command with another output directory");
    assert!(
        error.starts_with("iteration 1: ") && error.contains("saved collection command differs"),
        "{error}"
    );
    fs::write(&saved, &saved_bytes).unwrap();
    let audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(audit["resolve_by_regeneration"], json!([1, 2]));
    let matched =
        regenerate_trajectories_v1(&directory, 1, 1, &root.join("scratch-restored"), false)
            .unwrap();
    assert_eq!(matched["matched"], true);
}

/// A light continuation of a two-iteration light parent from the parent's
/// last receipt, stopped before its own first receipt: its plan is
/// published, its start checked, and nothing has committed, so verification
/// reports a valid empty prefix. Returns the parent, the continuation's run
/// directory and its plan bytes.
fn stopped_continuation_v1(
    label: &str,
) -> (
    crate::test_temp_dir_v1::TempTestDir,
    NativeExpandedTrainingRunV1,
    PathBuf,
    Vec<u8>,
) {
    let (root, mut parent) = archive_config_v1(label);
    parent.trajectory_archive = light_v1(2, 11);
    run_native_expanded_training_v1(&parent, Some(2)).unwrap();
    let continuation = continuation_from_v1(&parent, 1, root.join("continuation"));
    let directory = continuation.output_directory.clone();
    arm_fail_before_complete_for_test_v1(0);
    let error = run_native_expanded_training_v1(&continuation, None).unwrap_err();
    assert!(error.contains("failpoint: before complete.json"), "{error}");
    assert!(!receipt_path_v1(&directory, 0).exists());
    assert_eq!(
        verify_trajectory_archive_v1(&directory).unwrap()["committed_iterations"],
        0
    );
    let plan_bytes = fs::read(directory.join("run.json")).unwrap();
    (root, parent, directory, plan_bytes)
}

/// Both audits refuse the run at `directory` with an error containing
/// `message`.
fn assert_audits_refuse_v1(directory: &Path, scratch: &Path, message: &str) {
    for (label, outcome) in [
        ("verification", verify_trajectory_archive_v1(directory)),
        (
            "regeneration",
            regenerate_trajectories_v1(directory, 0, 0, scratch, true),
        ),
    ] {
        let error = match outcome {
            Ok(record) => panic!("{label} must refuse ({message}): {record}"),
            Err(error) => error,
        };
        assert!(error.contains(message), "{label}: {error}");
    }
}

/// Review round 4, blocking 4, the writer's trained-start rule: both audits
/// load the start and apply the rule with no iteration committed. A light
/// continuation stopped before its first receipt, with `previous_iteration`
/// removed from both copies in its plan, starts from a trained checkpoint
/// and names no receipt; both audits refuse it, as the writer does.
/// 6970c068 reported a valid empty prefix.
#[test]
fn the_audits_refuse_a_trained_start_that_names_no_receipt() {
    let (root, _parent, directory, plan_bytes) = stopped_continuation_v1("unpinned-audit");
    let plan_path = directory.join("run.json");
    let mut plan: Value = serde_json::from_slice(&plan_bytes).unwrap();
    for archive in ["/config/trajectory_archive", "/trajectory_archive"] {
        plan.pointer_mut(archive)
            .and_then(Value::as_object_mut)
            .unwrap()
            .remove("previous_iteration")
            .unwrap();
    }
    write_json_v1(&plan_path, &plan);
    assert_audits_refuse_v1(&directory, &root.join("scratch"), "must pin the receipt");
    fs::write(&plan_path, &plan_bytes).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review round 4, blocking 4, the complete identity: the receipt a
/// continuation names must output exactly the loaded start, every member of
/// its identity, as the writer requires. With the continued receipt's output
/// identity changed in a member other than the checkpoint digest, state and
/// step, and the receipt re-pinned in both copies in the plan, both audits
/// refuse the stopped continuation. 6970c068 compared the checkpoint digest
/// only (the state and step too once an iteration commits) and reported a
/// valid empty prefix.
#[test]
fn the_audits_compare_the_complete_start_identity_with_the_continued_receipt() {
    let (root, parent, directory, plan_bytes) = stopped_continuation_v1("identity-audit");
    let plan_path = directory.join("run.json");
    let receipt_path = receipt_path_v1(&parent.output_directory, 1);
    let receipt_bytes = fs::read(&receipt_path).unwrap();
    let mut receipt: Value = serde_json::from_slice(&receipt_bytes).unwrap();
    assert_ne!(
        receipt["output_identity"]["feature_registry_version"],
        "altered"
    );
    receipt["output_identity"]["feature_registry_version"] = json!("altered");
    write_json_v1(&receipt_path, &receipt);
    let repinned = json!(pin(&receipt_path).unwrap());
    let mut plan: Value = serde_json::from_slice(&plan_bytes).unwrap();
    plan["config"]["trajectory_archive"]["previous_iteration"] = repinned.clone();
    plan["trajectory_archive"]["previous_iteration"] = repinned;
    write_json_v1(&plan_path, &plan);
    assert_audits_refuse_v1(
        &directory,
        &root.join("scratch"),
        "does not match the start checkpoint",
    );
    fs::write(&receipt_path, &receipt_bytes).unwrap();
    fs::write(&plan_path, &plan_bytes).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review round 4, blocking 5: `completion_verified` certifies the whole
/// completion: it must be exactly the one writer recovery rebuilds from the
/// receipts. Changing only `strength_claim` to true is refused by both
/// audits, as writer recovery refuses it. 6970c068 compared selected fields
/// and certified it.
#[test]
fn a_completion_must_be_the_one_writer_recovery_rebuilds() {
    let (root, mut config) = archive_config_v1("completion-claim");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    run_native_expanded_training_v1(&config, None).unwrap();
    assert_eq!(
        verify_trajectory_archive_v1(&directory).unwrap()["completion_verified"],
        true
    );
    let path = directory.join("completion.json");
    let bytes = fs::read(&path).unwrap();
    let mut completion: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(completion["strength_claim"], false);
    completion["strength_claim"] = json!(true);
    write_json_v1(&path, &completion);
    let error = verify_trajectory_archive_v1(&directory)
        .expect_err("verification must refuse a completion that claims strength");
    assert!(
        error.contains("differs from the one writer recovery rebuilds"),
        "{error}"
    );
    let error = regenerate_trajectories_v1(&directory, 0, 0, &root.join("scratch"), true)
        .expect_err("regeneration must refuse a completion that claims strength");
    assert!(
        error.contains("differs from the one writer recovery rebuilds"),
        "{error}"
    );
    let error = run_native_expanded_training_v1(&config, None).unwrap_err();
    assert!(error.contains("saved run completion differs"), "{error}");
    fs::write(&path, &bytes).unwrap();
    assert_eq!(
        verify_trajectory_archive_v1(&directory).unwrap()["completion_verified"],
        true
    );
}

/// The collection pin of iteration `index` in the run result `result`, and
/// the saved collection command beside its collect directory.
fn collection_and_saved_command_v1(result: &Value, index: usize) -> (PinnedFileV1, PathBuf) {
    let collection = parse_pin(&iteration_receipt_v1(result, index), "collection").unwrap();
    let saved = collection
        .path
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("collect-command.json");
    (collection, saved)
}

/// Review round 5 (the r5 reviewer's interim note): verification checks a
/// retained update's saved collection command too, not only a pruned
/// update's. With retained iteration 0's command deleted, verification is
/// refused. 724b5ac5 checked only a pruned update's command and passed.
#[test]
fn verification_checks_a_retained_updates_saved_collection_command() {
    let (_root, mut config) = archive_config_v1("retained-command");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, Some(2)).unwrap();
    let audit = verify_trajectory_archive_v1(&directory).unwrap();
    assert_eq!(audit["retained_iterations"], json!([0]));
    let (_, saved) = collection_and_saved_command_v1(&result, 0);
    let saved_bytes = fs::read(&saved).unwrap();
    fs::remove_file(&saved).unwrap();
    let error = verify_trajectory_archive_v1(&directory)
        .expect_err("verification must refuse a retained update whose saved command is missing");
    assert!(
        error.starts_with("iteration 0: ") && error.contains("is missing"),
        "{error}"
    );
    fs::write(&saved, &saved_bytes).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review round 5: both audits compare a saved collection command with the
/// exact bytes the writer publishes, not only as a JSON value. Retained
/// iteration 0's command rewritten with the same value in other bytes
/// (pretty printed) is refused by regeneration and verification. 724b5ac5
/// compared JSON values in regeneration and did not check a retained command
/// in verification, so both passed.
#[test]
fn both_audits_compare_a_saved_collection_command_byte_for_byte() {
    let (root, mut config) = archive_config_v1("command-bytes");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, Some(2)).unwrap();
    let (_, saved) = collection_and_saved_command_v1(&result, 0);
    let saved_bytes = fs::read(&saved).unwrap();
    let value: Value = serde_json::from_slice(&saved_bytes).unwrap();
    let pretty = serde_json::to_vec_pretty(&value).unwrap();
    assert_ne!(pretty, saved_bytes);
    fs::write(&saved, &pretty).unwrap();
    for (label, outcome) in [
        (
            "regeneration",
            regenerate_trajectories_v1(&directory, 0, 0, &root.join("scratch"), true),
        ),
        ("verification", verify_trajectory_archive_v1(&directory)),
    ] {
        let error = match outcome {
            Ok(record) => panic!("{label} must refuse a saved command in other bytes: {record}"),
            Err(error) => error,
        };
        assert!(
            error.starts_with("iteration 0: ")
                && error.contains("saved collection command differs"),
            "{label}: {error}"
        );
    }
    fs::write(&saved, &saved_bytes).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review round 5: verification checks a default full run's saved collection
/// commands too, the record of every collection the run ran (regeneration
/// refuses a default full run, which keeps every trajectory). With iteration
/// 0's command naming another output directory, verification is refused.
/// 724b5ac5 checked no saved command of a default full run.
#[test]
fn verification_checks_a_default_full_runs_saved_collection_commands() {
    let (_root, config) = archive_config_v1("full-command");
    assert!(config.trajectory_archive.is_default_full());
    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, Some(1)).unwrap();
    let (_, saved) = collection_and_saved_command_v1(&result, 0);
    let saved_bytes = fs::read(&saved).unwrap();
    let mut moved: Value = serde_json::from_slice(&saved_bytes).unwrap();
    moved["output_directory"] = json!(directory.join("elsewhere").join("collect"));
    write_json_v1(&saved, &moved);
    let error = verify_trajectory_archive_v1(&directory).expect_err(
        "verification must refuse a default full run's saved command with another output directory",
    );
    assert!(
        error.starts_with("iteration 0: ") && error.contains("saved collection command differs"),
        "{error}"
    );
    fs::write(&saved, &saved_bytes).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review round 5: the collect directory a saved command was written for is
/// established by the plan and the iteration's index, not by the receipt
/// alone. Receipt 0 of a partial run (so no completion pins it) re-pointed
/// at an identical copy of its collection outside its iteration's attempts,
/// with a command saved beside the copy for the copy's directory, is refused
/// by both audits. 724b5ac5 took the receipt's word for the directory.
#[test]
fn a_committed_collection_must_lie_in_one_of_its_iterations_own_attempts() {
    let (root, mut config) = archive_config_v1("collection-attempt");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, Some(2)).unwrap();
    let (collection, saved) = collection_and_saved_command_v1(&result, 0);
    let relocated = directory.join("relocated").join("attempt-000000");
    fs::create_dir_all(relocated.join("collect")).unwrap();
    let copy = relocated.join("collect").join("collection.json");
    fs::copy(&collection.path, &copy).unwrap();
    let mut command: Value = serde_json::from_slice(&fs::read(&saved).unwrap()).unwrap();
    command["output_directory"] = json!(relocated.join("collect"));
    write_json_v1(&relocated.join("collect-command.json"), &command);
    let receipt_path = receipt_path_v1(&directory, 0);
    let receipt_bytes = fs::read(&receipt_path).unwrap();
    let mut receipt: Value = serde_json::from_slice(&receipt_bytes).unwrap();
    receipt["collection"] = json!({"path": copy, "sha256": collection.sha256});
    write_json_v1(&receipt_path, &receipt);
    for (label, outcome) in [
        ("verification", verify_trajectory_archive_v1(&directory)),
        (
            "regeneration",
            regenerate_trajectories_v1(&directory, 0, 0, &root.join("scratch"), true),
        ),
    ] {
        let error = match outcome {
            Ok(record) => panic!("{label} must refuse a collection outside its attempts: {record}"),
            Err(error) => error,
        };
        assert!(
            error.starts_with("iteration 0: ")
                && error.contains("does not lie in one of its iteration's own attempts"),
            "{label}: {error}"
        );
    }
    fs::write(&receipt_path, &receipt_bytes).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// `bytes`, a JSON object (a collection or a v1 JSON checkpoint), with the
/// member `member` added first and every other byte as it was.
fn with_member_v1(bytes: &[u8], member: &str) -> Vec<u8> {
    assert_eq!(bytes.first(), Some(&b'{'), "a JSON object");
    let mut changed =
        format!("{{\"{member}\":{{\"continuation\":\"added by the test\"}},").into_bytes();
    changed.extend_from_slice(&bytes[1..]);
    changed
}

/// The SHA-256 of the file at `path`, for a file of any size (`pin` caps a
/// receipt at 16 MiB, and a v1 JSON checkpoint is larger).
fn file_sha256_v1(path: &Path) -> String {
    digest(&fs::read(path).unwrap())
}

/// Replaces every occurrence of `old` in the file at `path` with `new`.
fn replace_in_file_v1(path: &Path, old: &str, new: &str) {
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains(old), "{}", path.display());
    fs::write(path, text.replace(old, new)).unwrap();
}

/// The error of an audit that must refuse, labelled for the assertion.
fn refused_v1(label: &str, outcome: Result<Value, String>) -> String {
    match outcome {
        Ok(record) => panic!("{label} must refuse: {record}"),
        Err(error) => error,
    }
}

/// Review round 6, blocking 1 (the lead's ruling: an accepted run's records
/// and checkpoints carry no member of an excluded run class anywhere).
/// Iteration 0's collection given an `ex1` section, then a `search_targets`
/// one, and re-pinned in its receipt (a partial run, so no completion pins
/// the receipt), is refused by both audits. 3b3920bf checked no class member
/// of a collection beyond the void records, and both audits passed.
#[test]
fn audits_refuse_a_run_class_member_in_a_collection() {
    let (root, mut config) = archive_config_v1("class-collection");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, Some(2)).unwrap();
    let (collection, _) = collection_and_saved_command_v1(&result, 0);
    let receipt_path = receipt_path_v1(&directory, 0);
    let collection_bytes = fs::read(&collection.path).unwrap();
    let receipt_bytes = fs::read(&receipt_path).unwrap();
    for (member, class) in [("ex1", "EX1/W5"), ("search_targets", "search targets")] {
        fs::write(&collection.path, with_member_v1(&collection_bytes, member)).unwrap();
        let repinned = pin(&collection.path).unwrap().sha256;
        replace_in_file_v1(&receipt_path, &collection.sha256, &repinned);
        let scratch = root.join(format!("scratch-{member}"));
        for (label, outcome) in [
            ("verification", verify_trajectory_archive_v1(&directory)),
            (
                "regeneration",
                regenerate_trajectories_v1(&directory, 0, 0, &scratch, true),
            ),
        ] {
            let error = refused_v1(&format!("{label} of a collection with `{member}`"), outcome);
            assert!(
                error.contains(&format!(
                    "the collection records the {class} run class (`{member}`)"
                )),
                "{label}: {error}"
            );
        }
        fs::write(&collection.path, &collection_bytes).unwrap();
        fs::write(&receipt_path, &receipt_bytes).unwrap();
    }
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review round 6, blocking 1: iteration 0's output checkpoint, written as v1
/// JSON here, given each excluded class's checkpoint member in turn
/// (`e_supported`, `soft_q`, `search_targets`, `ex1`) and re-pinned in its
/// update receipt and iteration receipt (a partial run), is refused by both
/// audits. 3b3920bf checked no class member of a checkpoint (neither
/// `validate_update` nor the restore refuses one), and both audits passed.
#[test]
fn audits_refuse_a_run_class_member_in_an_output_checkpoint() {
    let (root, mut config) = archive_config_v1("class-checkpoint");
    config.trajectory_archive = light_v1(2, 11);
    config.record_format = crate::expanded_deck_training_v1::CheckpointRecordFormatV1::V1;
    let directory = config.output_directory.clone();
    run_native_expanded_training_v1(&config, Some(1)).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
    let receipt_path = receipt_path_v1(&directory, 0);
    let update = parse_pin(&read_json(&receipt_path, SMALL_CAP).unwrap(), "update").unwrap();
    let checkpoint = member_pin_v1(&update, "checkpoint");
    let checkpoint_bytes = fs::read(&checkpoint.path).unwrap();
    let update_bytes = fs::read(&update.path).unwrap();
    let receipt_bytes = fs::read(&receipt_path).unwrap();
    for (member, class) in [
        ("e_supported", "E"),
        ("soft_q", "SQ1"),
        ("search_targets", "search targets"),
        ("ex1", "EX1/W5"),
    ] {
        fs::write(&checkpoint.path, with_member_v1(&checkpoint_bytes, member)).unwrap();
        let checkpoint_sha256 = file_sha256_v1(&checkpoint.path);
        replace_in_file_v1(&update.path, &checkpoint.sha256, &checkpoint_sha256);
        let update_sha256 = pin(&update.path).unwrap().sha256;
        replace_in_file_v1(&receipt_path, &update.sha256, &update_sha256);
        replace_in_file_v1(&receipt_path, &checkpoint.sha256, &checkpoint_sha256);
        let scratch = root.join(format!("scratch-{member}"));
        for (label, outcome) in [
            ("verification", verify_trajectory_archive_v1(&directory)),
            (
                "regeneration",
                regenerate_trajectories_v1(&directory, 0, 0, &scratch, true),
            ),
        ] {
            let error = refused_v1(&format!("{label} of a checkpoint with `{member}`"), outcome);
            assert!(
                error.starts_with("iteration 0: ")
                    && error.contains(&format!(
                        "the output checkpoint records the {class} run class (`{member}`)"
                    )),
                "{label}: {error}"
            );
        }
        fs::write(&checkpoint.path, &checkpoint_bytes).unwrap();
        fs::write(&update.path, &update_bytes).unwrap();
        fs::write(&receipt_path, &receipt_bytes).unwrap();
    }
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review round 6, blocking 1: a run's start checkpoint must record no class
/// member either. A default full run started from a copy of another run's
/// output checkpoint given a `soft_q` section (the writer publishes the plan,
/// then refuses the first update, which would continue an SQ1 checkpoint) is
/// refused by verification before the start loads. 3b3920bf loaded that
/// start, found no committed iteration and passed.
#[test]
fn verification_refuses_a_run_class_member_in_the_start_checkpoint() {
    let (root, mut config) = archive_config_v1("class-start");
    config.record_format = crate::expanded_deck_training_v1::CheckpointRecordFormatV1::V1;
    let result = run_native_expanded_training_v1(&config, Some(1)).unwrap();
    let update = parse_pin(&iteration_receipt_v1(&result, 0), "update").unwrap();
    let checkpoint = member_pin_v1(&update, "checkpoint");
    let start = root.join("start-checkpoint.json");
    fs::write(
        &start,
        with_member_v1(&fs::read(&checkpoint.path).unwrap(), "soft_q"),
    )
    .unwrap();
    let mut continued = config.clone();
    continued.initial_source = ExpandedModelSourceV1 {
        checkpoint: Some(PinnedFileV1 {
            sha256: file_sha256_v1(&start),
            path: start.clone(),
        }),
        ..config.initial_source.clone()
    };
    continued.iterations = config.iterations[1..2].to_vec();
    continued.output_directory = root.join("continued");
    assert!(continued.trajectory_archive.is_default_full());
    let _ = run_native_expanded_training_v1(&continued, Some(1));
    assert!(continued.output_directory.join("run.json").exists());
    let error = refused_v1(
        "verification of a start checkpoint with `soft_q`",
        verify_trajectory_archive_v1(&continued.output_directory),
    );
    assert!(
        error.contains("the start checkpoint records the SQ1 run class (`soft_q`)"),
        "{error}"
    );
}

/// Review round 6, blocking 2: both audits require run.json whole, equal to
/// the plan the writer builds for its config and start, as writer recovery
/// does on resume. An added top-level claim (`strength_claim`), a changed
/// execution copy (`device`) and a changed worker record
/// (`collection_workers_requested`) are each refused by both audits.
/// 3b3920bf read selected members of the plan only, and both audits passed
/// all three.
#[test]
fn audits_require_the_run_plan_whole() {
    let (root, mut config) = archive_config_v1("whole-plan");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    run_native_expanded_training_v1(&config, Some(2)).unwrap();
    let plan_path = directory.join("run.json");
    let plan_bytes = fs::read(&plan_path).unwrap();
    let plan: Value = serde_json::from_slice(&plan_bytes).unwrap();
    assert_eq!(plan["device"], "cpu");
    assert_eq!(plan["collection_workers_requested"], 2);
    assert!(plan.get("strength_claim").is_none());
    for (index, (member, changed)) in [
        ("strength_claim", json!(true)),
        ("device", json!("cuda")),
        ("collection_workers_requested", json!(7)),
    ]
    .into_iter()
    .enumerate()
    {
        let mut altered = plan.clone();
        altered[member] = changed;
        write_json_v1(&plan_path, &altered);
        let scratch = root.join(format!("scratch-{index}"));
        for (label, outcome) in [
            ("verification", verify_trajectory_archive_v1(&directory)),
            (
                "regeneration",
                regenerate_trajectories_v1(&directory, 0, 0, &scratch, true),
            ),
        ] {
            let error = refused_v1(
                &format!("{label} of a plan with `{member}` changed"),
                outcome,
            );
            assert!(
                error.contains("the run plan differs from the one the writer builds"),
                "{label}, {member}: {error}"
            );
        }
    }
    fs::write(&plan_path, &plan_bytes).unwrap();
    verify_trajectory_archive_v1(&directory).unwrap();
}

/// Review round 6, NIT (the lead preferred the check to a stated range
/// scope): regenerating a subrange checks every committed iteration's saved
/// collection command and attempt layout, as verification does, not only
/// the range's. With retained iteration 0's command removed, regenerating
/// iteration 1 alone is refused. 3b3920bf checked only iteration 1's command
/// and passed.
#[test]
fn subrange_regeneration_checks_every_committed_iterations_saved_command() {
    let (root, mut config) = archive_config_v1("subrange-command");
    config.trajectory_archive = light_v1(2, 11);
    let directory = config.output_directory.clone();
    let result = run_native_expanded_training_v1(&config, Some(2)).unwrap();
    let (_, saved) = collection_and_saved_command_v1(&result, 0);
    let saved_bytes = fs::read(&saved).unwrap();
    fs::remove_file(&saved).unwrap();
    let error = refused_v1(
        "regenerating iteration 1 with iteration 0's saved command removed",
        regenerate_trajectories_v1(&directory, 1, 1, &root.join("scratch"), true),
    );
    assert!(
        error.starts_with("iteration 0: ") && error.contains("is missing"),
        "{error}"
    );
    fs::write(&saved, &saved_bytes).unwrap();
    regenerate_trajectories_v1(&directory, 1, 1, &root.join("scratch-restored"), true).unwrap();
}
