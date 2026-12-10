//! M5 PR5 driver tests: K2's continuation of a completed K1 (D11.5 item 3;
//! PR5 rulings Q4). Nothing is copied or reset: the model, every Adam moment
//! and step counter, `head_updates`, the league and the lineage carry over
//! unchanged; only the pilot changes, and `run.json` records `continues`.

use super::*;
use crate::cube_draft_v1::{basic_land_ids, GameCaps};
use crate::cube_pilot_adapter_v1::D9DecodingMode;
use crate::cube_seat_v1::{AttemptOutcome, AttemptSpec};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("m5pr5-driver-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn pool() -> CubePool {
    CubePool::from_json_texts(
        include_str!("../../data/cube_v1/mtgo_vintage_cube_20261007.json"),
        include_str!("../../data/cube_v1/mtgo_vintage_cube_20261007_gaps.json"),
        Some(r#"{"cards": []}"#),
    )
    .unwrap()
}

fn rows() -> Arc<ModelCardRowsV1> {
    let mut ids = pool().ids().to_vec();
    ids.extend(basic_land_ids().unwrap());
    ids.sort_unstable();
    ids.dedup();
    let len = ids.len();
    Arc::new(
        ModelCardRowsV1::with_registry_basics_v1(ids, 1, vec![0.0; len], 1, vec![0.0; len])
            .unwrap(),
    )
}

fn pin(byte: &str) -> PilotPin {
    PilotPin {
        checkpoint_sha256: byte.repeat(32),
        after_state_sha256: "22".repeat(32),
        card_database_sha256: "33".repeat(32),
        table_sha256: "44".repeat(32),
        training_math: "portable-math-v1".to_owned(),
        source_binary_sha256: "55".repeat(32),
        decoding: "uniform-index-splitmix64-v1".to_owned(),
    }
}

/// P1 and the gate, as two checkpoint pins.
fn p1() -> PilotPin {
    pin("11")
}

fn gate() -> PilotPin {
    pin("99")
}

fn segment(root: &Path, run: &str, segment: Segment, updates: u64, pilot: PilotPin) -> RunConfig {
    let mut config = RunConfig::shakedown(root, run, segment);
    config.update_range = [0, updates];
    config.label = "test".to_owned();
    config.namespace = "test".to_owned();
    config.train_sets = segment.train_sets();
    config.pilot.initial = PilotSelection::Checkpoint { pin: pilot.clone() };
    config.pilot_configs = vec![D9PilotConfig::for_compiled_kernel(
        pilot,
        D9DecodingMode::SampleTemp1Wide,
        0.0,
    )];
    config
}

/// A natural pilot that records every pin it is loaded for.
struct Natural;

impl GamePilot for Natural {
    fn play(&self, spec: &AttemptSpec<'_>, _: &GameCaps) -> AttemptOutcome {
        AttemptOutcome {
            decisions: 3,
            physical_decisions: Some(3),
            policy_steps: Some(3),
            end: GameEnd::Natural {
                winner_seat: Some(spec.seats[(spec.episode % 2) as usize]),
                reason: "fixture".to_owned(),
            },
            last_action_source: None,
            first_player_seat: None,
            last_acting_seat: None,
            pilot_sample: None,
        }
    }
}

#[derive(Default)]
struct Provider(Mutex<Vec<PilotPin>>);

impl PilotProvider for Provider {
    fn load_checkpoint(
        &self,
        pin: &PilotPin,
        _: &D9PilotConfig,
    ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError> {
        self.0.lock().unwrap().push(pin.clone());
        Ok(Arc::new(Natural))
    }
}

fn run(driver: &mut TrainingDriver, provider: &Provider, updates: u64) {
    let cube = pool();
    for _ in 0..updates {
        let update = driver.next_update();
        assert_eq!(
            driver.run_next_update(&cube, provider),
            Ok(RunOutcome::Published { update })
        );
    }
}

/// Every file under `dir`, by relative path, with its bytes; the held run lock
/// is skipped (Windows refuses reads of it).
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|name| name != "runner.lock") {
                let name = path
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                found.insert(name, fs::read(&path).unwrap());
            }
        }
    }
    found
}

/// B1 (one update) and K1 (`k1_updates` planned, `k1_played` played) under P1.
fn lineage(scratch: &Scratch, k1_updates: u64, k1_played: u64) -> Provider {
    let provider = Provider::default();
    let mut builder = TrainingDriver::open(
        segment(&scratch.0.join("b1"), "b1", Segment::BuilderOnly, 1, p1()),
        rows(),
        1234,
    )
    .unwrap();
    run(&mut builder, &provider, 1);
    let mut picks = TrainingDriver::start_pick_phase(
        &builder,
        segment(
            &scratch.0.join("k1"),
            "k1",
            Segment::PickPhase,
            k1_updates,
            p1(),
        ),
    )
    .unwrap();
    run(&mut picks, &provider, k1_played);
    provider
}

/// K1 opened read-only as K2's predecessor.
fn completed_k1(scratch: &Scratch, updates: u64) -> TrainingDriver {
    let mut config = segment(
        &scratch.0.join("k1"),
        "k1",
        Segment::PickPhase,
        updates,
        p1(),
    );
    config.open_intent = OpenIntent::ReadCompletedBuilder;
    TrainingDriver::open_existing_pick_phase(config, rows()).unwrap()
}

fn k2(scratch: &Scratch) -> RunConfig {
    segment(&scratch.0.join("k2"), "k2", Segment::PickPhase, 1, gate())
}

#[test]
fn pr5_k2_carries_k1s_final_state_unchanged_and_plays_the_gate() {
    let scratch = Scratch::new("carry");
    let played = lineage(&scratch, 2, 2);
    assert!(played.0.lock().unwrap().iter().all(|pin| *pin == p1()));
    let k1_before = tree(&scratch.0.join("k1"));
    let previous = completed_k1(&scratch, 2);
    let k1_final: Checkpoint =
        read_json(&scratch.0.join("k1/updates/update-0001/checkpoint.json")).unwrap();
    let planned = TrainingDriver::planned_continuation_files(&previous, &k2(&scratch)).unwrap();
    let provider = Provider::default();
    let mut driver = TrainingDriver::start_continuation(&previous, k2(&scratch)).unwrap();
    // The read-only predecessor is untouched.
    drop(previous);
    assert!(
        tree(&scratch.0.join("k1")) == k1_before,
        "the tree is unchanged"
    );
    // Every planned file is published byte for byte.
    for (path, bytes) in &planned {
        assert_eq!(
            &fs::read(scratch.0.join("k2").join(path)).unwrap(),
            bytes,
            "{path}"
        );
    }
    // Checkpoint 0 carries K1's final model, Adam state, head counts, league and
    // lineage, unchanged.
    let start: Checkpoint = read_json(&scratch.0.join("k2/initial/checkpoint.json")).unwrap();
    assert_eq!(
        json_bytes(&start.model).unwrap(),
        json_bytes(&k1_final.model).unwrap()
    );
    assert_eq!(start.head_updates, k1_final.head_updates);
    assert_eq!(start.league, k1_final.league);
    assert_eq!(start.lineage, k1_final.lineage);
    assert_eq!(start.boundary, None);
    // run.json names the gate as its pilot, with no switch, and records the
    // continuation of K1's final state.
    let saved: RunConfig = read_json(&scratch.0.join("k2/run.json")).unwrap();
    assert_eq!(
        saved.pilot,
        PilotSchedule {
            initial: PilotSelection::Checkpoint { pin: gate() },
            switch: None,
        }
    );
    assert_eq!(saved.boundary, None);
    assert_eq!(
        saved.continues,
        Some(Continuation {
            run: "k1".to_owned(),
            final_state_sha256: k1_final.state_sha256.clone(),
        })
    );
    // K2's first update plays only the gate, and K1's state goes on from there.
    run(&mut driver, &provider, 1);
    assert!(!provider.0.lock().unwrap().is_empty());
    assert!(provider.0.lock().unwrap().iter().all(|pin| *pin == gate()));
    let receipt: UpdateReceipt =
        read_json(&scratch.0.join("k2/updates/update-0000/update.json")).unwrap();
    assert_eq!(receipt.before_state_sha256, start.state_sha256);
    assert_eq!(receipt.pilot.pin, Some(gate().checkpoint_sha256));
    drop(driver);
    // Round 3 (Q4 for every K2 open): a plain reopen of the continuation is
    // refused before any write; it reopens only on its checked predecessor.
    let mut reopen = k2(&scratch);
    reopen.update_range = [0, 1];
    let before = tree(&scratch.0.join("k2"));
    let error = TrainingDriver::open_existing_pick_phase(reopen.clone(), rows())
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("checked predecessor"),
        "a plain reopen of a continuation is refused"
    );
    assert!(
        tree(&scratch.0.join("k2")) == before,
        "the store is unchanged"
    );
    let previous = completed_k1(&scratch, 2);
    TrainingDriver::open_continuation(&previous, reopen).unwrap();
}

#[test]
fn pr5_r3_a_journal_only_continuation_opens_only_on_its_checked_predecessor() {
    // Round 3: K2 staged its journal and copies but published neither its
    // checkpoint 0 nor its run.json (a crash in between). A plain open is
    // refused before any write; the checked open publishes both, as planned.
    let scratch = Scratch::new("journal");
    lineage(&scratch, 1, 1);
    let previous = completed_k1(&scratch, 1);
    let planned = TrainingDriver::planned_continuation_files(&previous, &k2(&scratch)).unwrap();
    drop(TrainingDriver::start_continuation(&previous, k2(&scratch)).unwrap());
    let root = scratch.0.join("k2");
    fs::remove_file(root.join("run.json")).unwrap();
    fs::remove_file(root.join("initial/checkpoint.json")).unwrap();
    let before = tree(&root);
    let error = TrainingDriver::open_existing_pick_phase(k2(&scratch), rows())
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("checked predecessor"),
        "a journal alone opens no continuation"
    );
    assert!(tree(&root) == before, "the store is unchanged");
    drop(TrainingDriver::open_continuation(&previous, k2(&scratch)).unwrap());
    for (path, bytes) in &planned {
        assert!(
            fs::read(root.join(path)).unwrap() == *bytes,
            "each planned file is published as planned"
        );
    }
}

#[test]
fn pr5_k2_needs_a_completed_pick_phase_and_writes_nothing_when_refused() {
    let scratch = Scratch::new("refuse");
    lineage(&scratch, 2, 1);
    // An interrupted K1 (one of two updates) cannot be opened as completed.
    let mut config = segment(&scratch.0.join("k1"), "k1", Segment::PickPhase, 2, p1());
    config.open_intent = OpenIntent::ReadCompletedBuilder;
    assert!(TrainingDriver::open_existing_pick_phase(config, rows()).is_err());
    assert!(!scratch.0.join("k2").exists());

    let scratch = Scratch::new("refuse-2");
    lineage(&scratch, 1, 1);
    let previous = completed_k1(&scratch, 1);
    // A builder boundary on a continuation, another namespace, or the same run
    // id: refused before anything is written.
    let mut with_boundary = k2(&scratch);
    with_boundary.boundary = Some(PickBoundary {
        builder_run: "b1".to_owned(),
        builder_final_state_sha256: "ab".repeat(32),
    });
    let mut other_namespace = k2(&scratch);
    other_namespace.namespace = "other".to_owned();
    let mut same_run = k2(&scratch);
    same_run.run = "k1".to_owned();
    for config in [with_boundary, other_namespace, same_run] {
        assert!(TrainingDriver::planned_continuation_files(&previous, &config).is_err());
        assert!(TrainingDriver::start_continuation(&previous, config).is_err());
        assert!(!scratch.0.join("k2").exists());
    }
    // A builder segment is no pick phase to continue.
    let mut builder = segment(&scratch.0.join("b1"), "b1", Segment::BuilderOnly, 1, p1());
    builder.open_intent = OpenIntent::ReadCompletedBuilder;
    let builder = TrainingDriver::open(builder, rows(), 1234).unwrap();
    assert!(TrainingDriver::start_continuation(&builder, k2(&scratch)).is_err());
    assert!(!scratch.0.join("k2").exists());
}

#[test]
fn pr5_k2_refuses_a_predecessor_whose_final_checkpoint_differs() {
    let scratch = Scratch::new("differs");
    lineage(&scratch, 1, 1);
    let previous = completed_k1(&scratch, 1);
    // K1's final published checkpoint no longer matches the state it carries.
    let path = scratch.0.join("k1/updates/update-0000/checkpoint.json");
    let mut published: Checkpoint = read_json(&path).unwrap();
    published.head_updates.pick += 1;
    fs::write(&path, json_bytes(&published).unwrap()).unwrap();
    let error = TrainingDriver::start_continuation(&previous, k2(&scratch))
        .err()
        .unwrap();
    assert!(
        matches!(
            error,
            TrainingDriverError::Damaged(_) | TrainingDriverError::Invalid(_)
        ),
        "the refusal is typed damage or invalid"
    );
    assert!(!scratch.0.join("k2").exists());
}

// ---------------------------------------------------------------------------
// PR5 round 2 (Astra on c8283fb3e, finding 3): a proof-backed reopen.

/// The shakedown records manifest's path in its repository (D0.18's).
const MANIFEST: &str =
    "LANES/lead/reviews/cube-briefs-20261122/decl-20261124/d0/SHAKEDOWN-MANIFEST.md";

fn git(repo: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "user.name=Fixture Lead",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
            "-c",
            "maintenance.auto=false",
            "-c",
            "maintenance.autoDetach=false",
            "-c",
            "gc.auto=0",
            "-c",
            "gc.autoDetach=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// A records repository on the lead branch whose manifest holds entry 1 and
/// one resume entry of `run_id` for `batch`, each committed; returns its proof.
fn resume_proof(dir: &Path, run_id: &str, batch: u64) -> ResumeAuthorization {
    let repo = dir.join("records");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "lead"]);
    let manifest = repo.join(MANIFEST);
    fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    let mut bytes = "# Shakedown manifest\n\n".to_owned();
    for (seq, kind, mut fields) in [
        (1, "d0_signed", serde_json::json!({"lead_branch": "lead"})),
        (
            2,
            "resume",
            serde_json::json!({"run_id": run_id, "host_loss_evidence": "fixture host boot record",
                "last_published_update": batch.saturating_sub(1), "resume_batch": batch}),
        ),
    ] {
        fields["seq"] = seq.into();
        fields["kind"] = kind.into();
        fields["time_et"] = "2026-11-25 12:00 ET".into();
        fields["prefix_sha256"] = sha256_hex(bytes.as_bytes()).into();
        fields["files"] = serde_json::json!({});
        bytes.push_str(&format!(
            "## Entry {seq}: {kind}  \n\n``` json \n{}\n```\t\n",
            serde_json::to_string_pretty(&fields).unwrap()
        ));
        fs::write(&manifest, &bytes).unwrap();
        git(&repo, &["add", "--", MANIFEST]);
        git(&repo, &["commit", "-qm", kind]);
    }
    ResumeAuthorization {
        manifest,
        manifest_sha256: sha256_hex(bytes.as_bytes()),
        entry_seq: 2,
        records_repository: repo,
    }
}

#[test]
fn pr5_r2_a_proof_backed_k2_reopen_checks_its_k1_first() {
    // Round 2 item 3: a K2 reopen recovering an L3 host loss (an interrupted
    // batch 1, with its signed resume entry) stands on the checked K1 and on
    // what K2 persisted from it before recovery writes anything: a damaged copy
    // of an inherited snapshot is refused with the store unchanged; intact, the
    // interrupted batch is replayed.
    let scratch = Scratch::new("proof");
    lineage(&scratch, 1, 1);
    let previous = completed_k1(&scratch, 1);
    let provider = Provider::default();
    let mut config = k2(&scratch);
    config.update_range = [0, 2];
    config.host_loss_policy = HostLossPolicy::ReplayInterruptedBatch;
    let mut driver = TrainingDriver::start_continuation(&previous, config.clone()).unwrap();
    run(&mut driver, &provider, 1);
    drop(driver);
    // The host loss: batch 1 pending with partial rows, the marker surviving.
    let root = scratch.0.join("k2");
    fs::create_dir_all(root.join("pending/update-0001/partial")).unwrap();
    fs::write(root.join("runner-active.json"), b"null\n").unwrap();
    let mut resumed = config.clone();
    resumed.resume = Some(resume_proof(&scratch.0, "test/k2", 1));
    // B1's checkpoint-0 snapshot, which K2 inherits through K1.
    let inherited = root.join(&previous.league[0].path);
    let intact = fs::read(&inherited).unwrap();
    let mut damaged = intact.clone();
    damaged.insert(1, b' ');
    fs::write(&inherited, &damaged).unwrap();
    let before = tree(&root);
    let error = TrainingDriver::open_continuation(&previous, resumed.clone())
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("inherited league snapshot"),
        "the refusal names the inherited league snapshot"
    );
    assert!(tree(&root) == before, "the tree is unchanged");
    assert!(root.join("pending/update-0001/partial").exists());
    fs::write(&inherited, &intact).unwrap();
    let mut driver = TrainingDriver::open_continuation(&previous, resumed).unwrap();
    assert_eq!(driver.next_update(), 1);
    run(&mut driver, &provider, 1);
    assert!(provider.0.lock().unwrap().iter().all(|pin| *pin == gate()));
}
