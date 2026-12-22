//! Part 3 of #1342 (eternal fixtures): what is played by the old hand rule
//! keeps its bytes.

use super::m5_a3_tests::dump_tree;
use super::m5_tests::{
    aa_plan, pool, supervise, verification, write_set, FixturePilot, JournalWorker, Scratch, M5,
};
use super::*;
use crate::cube_draft_v1::GameCaps;
use crate::cube_pod_runner_v1::{
    run_training_pod_with_options, training_roles_with_older, uniform_training_chairs,
    TrainingPodConfig, TrainingPodOptions,
};
use crate::cube_seat_v1::{AttemptOutcome, AttemptSpec};
use crate::cube_training_driver_v1::{stop_paths, RunConfig, Segment};

/// Plays like [`FixturePilot`], but halts every attempt whose action seed is a
/// multiple of 8, so some games of a training pod need a second attempt.
struct HaltsBySeed;

impl GamePilot for HaltsBySeed {
    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        let mut pilot = FixturePilot::natural();
        if spec.action_seed % 8 == 0 {
            pilot.halt_episodes.insert(spec.episode);
        }
        pilot.play(spec, caps)
    }
}

/// The digests of this test and the next were calculated apart from this
/// crate, from the record format, the seeds and the scripted outcomes. They
/// hold for the card ids of this registry.
#[test]
fn issue1342_old_rule_training_records_keep_their_bytes() {
    let pool = pool();
    let config = TrainingPodConfig::uniform_a2(PodUse::Test, "test", "v1", 0, 2);
    for (record_version, digest) in [
        (
            PodRecordVersion::V2,
            "4b2fb315689582c8d74ae6f42c53f2095178facd82c6ef3450d6158cbcba3bb9",
        ),
        (
            PodRecordVersion::V3,
            "98742fc6466639e0589113a6e3a18c675a063af3ee4b9684b0d0abc30808e566",
        ),
    ] {
        let mut chairs = uniform_training_chairs(training_roles_with_older([6, 7]).unwrap());
        let options = TrainingPodOptions {
            record_version,
            ..TrainingPodOptions::default()
        };
        let pod = run_training_pod_with_options(
            &pool,
            &config,
            &mut chairs,
            &HaltsBySeed,
            &options,
            None,
        )
        .unwrap();
        assert_eq!(pod.record.halts.len(), 11);
        let line = pod.record.to_json_line();
        assert_eq!(sha256_hex(line.as_bytes()), digest, "{record_version:?}");
    }
}

#[test]
fn issue1342_old_rule_read_records_keep_their_bytes() {
    let pool = pool();
    for (record_version, digest) in [
        (
            PodRecordVersion::V2,
            "87b6cbed1b23811a765d01dfde66a0a36e027c8125c37866bccf0915ad2c2b2b",
        ),
        (
            PodRecordVersion::V3,
            "61199e5e05ac0d8586742e10039e6298f362f8845df92952af7b23c5408589ae",
        ),
    ] {
        let options = ReadPlanRunOptions {
            execution: 0,
            workers: 2,
            host: "test-host",
            watchdog_override: None,
            journal: None,
            record_version,
            pilot_sample_denom: 0,
        };
        let pod = execute_read_plan_v1(
            &pool,
            &aa_plan(0, 0),
            &UniformSeatFactory,
            &FixturePilot::natural(),
            &options,
        )
        .unwrap();
        let text = to_canonical_pretty_json(&pod.record).unwrap();
        assert_eq!(sha256_hex(text.as_bytes()), digest, "{record_version:?}");
    }
}

/// `text` with every measured time set to 0.
fn timeless(text: &str) -> String {
    let parts: Vec<&str> = text
        .split("\"elapsed_ms\":")
        .map(|part| part.trim_start_matches(|c: char| c.is_ascii_digit()))
        .collect();
    parts.join("\"elapsed_ms\":0")
}

/// A v3 set leaves the files that the conformance cases recorded: played in
/// process, under supervision, and with a worker that dies after three games.
#[test]
fn issue1342_old_rule_sets_keep_their_files() {
    const CASES: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/cube_v1/m5_conformance_cases.json"
    );
    let cases: Value = serde_json::from_str(&fs::read_to_string(CASES).unwrap()).unwrap();
    let recorded = |tree: &str| -> BTreeMap<String, String> {
        let files = cases["trees"][tree]["files"].as_object().unwrap();
        let in_exec = files.iter().filter_map(|(path, text)| {
            let (_, name) = path.split_once("/exec-0/")?;
            let blob = text["blob"].as_str().map(|digest| &cases["blobs"][digest]);
            let text = blob.unwrap_or(text).as_str().unwrap();
            Some((name.to_owned(), text.to_owned()))
        });
        in_exec.collect()
    };
    let (pool, pilot) = (pool(), FixturePilot::natural());
    for (supervised, dies_after, tree) in [
        (false, None, "plan_published"),
        (true, None, "plan_published"),
        (true, Some(3), "plan_died"),
    ] {
        let scratch = Scratch::new("hand-rule-set");
        let set_dir = scratch.0.join("test/v1/fixed");
        write_set(&set_dir, &[aa_plan(0, 0)]);
        if supervised {
            let worker = JournalWorker {
                pool: &pool,
                pilot: &pilot,
                die_after: dies_after.map(|games| (0, games)).into_iter().collect(),
                drop_sidecar: None,
            };
            supervise(&set_dir, &pool, &worker, None).unwrap();
        } else {
            run_plan_set_execution_with_options(
                &pool,
                &set_dir,
                0,
                &UniformSeatFactory,
                &pilot,
                &verification(),
                1,
                None,
                M5,
            )
            .unwrap();
        }
        let written: BTreeMap<String, String> = dump_tree(&set_dir.join("exec-0"))["files"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, text)| (name.clone(), timeless(text.as_str().unwrap())))
            .collect();
        let recorded = recorded(tree);
        assert_eq!(recorded.len(), 4, "{tree}");
        let names: BTreeSet<&String> = recorded.keys().chain(written.keys()).collect();
        for name in names {
            assert!(
                written.get(name) == recorded.get(name),
                "{name} of {tree} differs, supervised: {supervised}"
            );
        }
    }
}

/// An input or a saved run that asks for v4 records is refused like one that
/// asks for any other unknown version.
#[test]
fn issue1342_v4_is_an_unknown_version_to_every_reader() {
    const UNKNOWN: &str = "unknown variant `v4`, expected `v2` or `v3`";
    let error = serde_json::from_value::<PodRecordVersion>(Value::from("v4")).unwrap_err();
    assert_eq!(error.to_string(), UNKNOWN);

    let scratch = Scratch::new("hand-rule-saved-run");
    let config = RunConfig::shakedown(&scratch.0, "b1", Segment::BuilderOnly);
    let mut saved = serde_json::to_value(&config).unwrap();
    saved["pod_record_version"] = Value::from("v4");
    fs::write(scratch.0.join("run.json"), saved.to_string()).unwrap();
    fs::create_dir(scratch.0.join("stops")).unwrap();
    let error = stop_paths(&scratch.0).unwrap_err().to_string();
    assert!(error.contains(UNKNOWN), "{error}");
}
