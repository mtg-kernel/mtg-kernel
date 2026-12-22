//! M5 PR5 driver tests: K2's continuation of a completed K1 (D11.5 item 3;
//! PR5 rulings Q4). Nothing is copied or reset: the model, every Adam moment
//! and step counter, `head_updates`, the league and the lineage carry over
//! unchanged; only the pilot changes, and `run.json` records `continues`.

use super::*;
use crate::cube_draft_v1::{basic_land_ids, GameCaps};
use crate::cube_pilot_adapter_v1::D9DecodingMode;
use crate::cube_seat_v1::{AttemptOutcome, AttemptSpec, HandRule};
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
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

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

/// Round 4 (finding 2): `config` as a fresh, proof-free preparation, the only
/// open that starts a continuation.
fn fresh(mut config: RunConfig) -> RunConfig {
    config.open_intent = OpenIntent::PrepareFresh;
    config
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
    let mut driver = TrainingDriver::start_continuation(&previous, fresh(k2(&scratch))).unwrap();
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
    let Err(error) = TrainingDriver::open_existing_pick_phase(reopen.clone(), rows()) else {
        panic!("a plain reopen of a continuation is refused");
    };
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
    drop(TrainingDriver::start_continuation(&previous, fresh(k2(&scratch))).unwrap());
    let root = scratch.0.join("k2");
    fs::remove_file(root.join("run.json")).unwrap();
    fs::remove_file(root.join("initial/checkpoint.json")).unwrap();
    let before = tree(&root);
    let Err(error) = TrainingDriver::open_existing_pick_phase(k2(&scratch), rows()) else {
        panic!("a journal alone opens no continuation");
    };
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
        assert!(TrainingDriver::start_continuation(&previous, fresh(config)).is_err());
        assert!(!scratch.0.join("k2").exists());
    }
    // A builder segment is no pick phase to continue.
    let mut builder = segment(&scratch.0.join("b1"), "b1", Segment::BuilderOnly, 1, p1());
    builder.open_intent = OpenIntent::ReadCompletedBuilder;
    let builder = TrainingDriver::open(builder, rows(), 1234).unwrap();
    assert!(TrainingDriver::start_continuation(&builder, fresh(k2(&scratch))).is_err());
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
    let Err(error) = TrainingDriver::start_continuation(&previous, fresh(k2(&scratch))) else {
        panic!("the start is refused");
    };
    assert!(
        matches!(
            error.error(),
            TrainingDriverError::Damaged(_) | TrainingDriverError::Invalid(_)
        ),
        "the refusal is typed damage or invalid"
    );
    assert!(
        matches!(&error, ContinuationError::Predecessor { run, .. } if run == "k1"),
        "the refusal is K1's, its final endpoint's"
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
    let mut driver = TrainingDriver::start_continuation(&previous, fresh(config.clone())).unwrap();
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
    let Err(error) = TrainingDriver::open_continuation(&previous, resumed.clone()) else {
        panic!("the reopen is refused");
    };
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

#[test]
fn pr5_r4_a_continuation_starts_only_fresh_and_proof_free() {
    // Round 4 (finding 2): only a fresh, proof-free preparation starts a
    // continuation. K2's journal alone stands (its checkpoint 0 re-sealed
    // without the lineage it inherited): every start refuses before any write
    // (a run open, a preparation of an existing store, a preparation with a
    // resume proof), and the full comparison refuses that journal.
    let scratch = Scratch::new("fresh");
    lineage(&scratch, 1, 1);
    let previous = completed_k1(&scratch, 1);
    drop(TrainingDriver::start_continuation(&previous, fresh(k2(&scratch))).unwrap());
    let root = scratch.0.join("k2");
    fs::remove_file(root.join("run.json")).unwrap();
    fs::remove_file(root.join("initial/checkpoint.json")).unwrap();
    let journal = root.join("pick-boundary.json");
    let mut record: BoundaryRecord = read_json(&journal).unwrap();
    assert!(!record.checkpoint.lineage.is_empty(), "K1 left a lineage");
    record.checkpoint.lineage.clear();
    record.checkpoint.refresh_pin().unwrap();
    fs::write(&journal, json_bytes(&record).unwrap()).unwrap();
    let mut proved = fresh(k2(&scratch));
    proved.resume = Some(resume_proof(&scratch.0, "test/k2", 0));
    let before = tree(&root);
    for (what, config, says) in [
        ("a run open", k2(&scratch), "fresh, proof-free"),
        (
            "a preparation of an existing store",
            fresh(k2(&scratch)),
            "fresh segment directory",
        ),
        (
            "a preparation with a resume proof",
            proved,
            "fresh, proof-free",
        ),
    ] {
        let Err(error) = TrainingDriver::start_continuation(&previous, config) else {
            panic!("the start is refused");
        };
        assert!(error.to_string().contains(says), "{what}: its refusal");
        assert!(tree(&root) == before, "{what}: the store is unchanged");
    }
    let Err(error) = TrainingDriver::open_continuation(&previous, k2(&scratch)) else {
        panic!("the re-sealed journal is refused");
    };
    assert!(
        matches!(
            error,
            ContinuationError::Own(TrainingDriverError::Damaged(_))
        ) && error.to_string().contains("committed endpoint"),
        "the journal differs from K1's committed endpoint, K2's own damage"
    );
    assert!(tree(&root) == before, "the store is unchanged");
}

#[test]
fn pr5_r4_a_builder_naming_a_predecessor_ends_the_roster_check() {
    // Round 4 (finding 4): B1's run.json given K1's boundary (naming B1
    // itself) is refused as damage, never followed, so the roster check of a
    // continuation ends.
    let scratch = Scratch::new("bounded");
    lineage(&scratch, 1, 1);
    let previous = completed_k1(&scratch, 1);
    let k1: RunConfig = read_json(&scratch.0.join("k1/run.json")).unwrap();
    assert!(k1.boundary.is_some(), "K1 names its builder");
    let b1_path = scratch.0.join("b1/run.json");
    let mut b1: RunConfig = read_json(&b1_path).unwrap();
    b1.boundary = k1.boundary.clone();
    fs::write(&b1_path, json_bytes(&b1).unwrap()).unwrap();
    let Err(error) = TrainingDriver::planned_continuation_files(&previous, &k2(&scratch)) else {
        panic!("the continuation's roster check refuses");
    };
    assert!(
        matches!(
            &error,
            ContinuationError::Predecessor { run, error: TrainingDriverError::Damaged(_) }
                if run == "b1"
        ) && error.to_string().contains("a builder inherits nothing"),
        "the builder's boundary is B1's damage"
    );
    assert!(!scratch.0.join("k2").exists());
}

#[test]
fn pr5_r4_each_predecessor_failure_names_the_run_it_read() {
    // Round 4 (finding 1): a continuation's failures name the run they read:
    // K1's stop records, final endpoint and its own snapshots are K1's, an
    // origin snapshot in B1's store is B1's; K2's own copy is K2's. Each
    // change comes after K1 is opened (as after a plan), and each start is
    // refused before K2 is written.
    let damage_snapshot = |path: PathBuf| {
        let mut bytes = fs::read(&path).unwrap();
        bytes.insert(1, b' ');
        fs::write(&path, bytes).unwrap();
    };
    type Damage = Box<dyn Fn(&Path, &str)>;
    let cases: Vec<(&str, Damage, &str)> = vec![
        (
            "K1's stop ledger holds an unresolved stop",
            Box::new(|root: &Path, _: &str| {
                fs::create_dir_all(root.join("k1/stops")).unwrap();
                fs::write(root.join("k1/stops/stop-0000.json"), b"{}").unwrap();
            }),
            "k1",
        ),
        (
            "K1's final checkpoint truncated",
            Box::new(|root: &Path, _: &str| {
                let path = root.join("k1/updates/update-0000/checkpoint.json");
                let bytes = fs::read(&path).unwrap();
                fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
            }),
            "k1",
        ),
        (
            "B1's committed snapshot damaged",
            Box::new(move |root: &Path, snapshot: &str| {
                damage_snapshot(root.join("b1").join(snapshot))
            }),
            "b1",
        ),
        (
            "K1's copy of B1's snapshot damaged",
            Box::new(move |root: &Path, snapshot: &str| {
                damage_snapshot(root.join("k1").join(snapshot))
            }),
            "k1",
        ),
    ];
    for (what, damage, run) in &cases {
        let scratch = Scratch::new("attributed");
        lineage(&scratch, 1, 1);
        let previous = completed_k1(&scratch, 1);
        damage(&scratch.0, &previous.league[0].path);
        let Err(error) = TrainingDriver::start_continuation(&previous, fresh(k2(&scratch))) else {
            panic!("the start is refused");
        };
        assert!(
            matches!(&error, ContinuationError::Predecessor { run: failed, .. } if failed == run),
            "{what}: the start names the run it read"
        );
        assert!(!scratch.0.join("k2").exists(), "{what}: nothing is written");
    }
    // K2's own copy of an inherited snapshot: K2's own damage on its reopen.
    let scratch = Scratch::new("own");
    lineage(&scratch, 1, 1);
    let previous = completed_k1(&scratch, 1);
    drop(TrainingDriver::start_continuation(&previous, fresh(k2(&scratch))).unwrap());
    let copy = scratch.0.join("k2").join(&previous.league[0].path);
    let mut bytes = fs::read(&copy).unwrap();
    bytes.insert(1, b' ');
    fs::write(&copy, bytes).unwrap();
    let before = tree(&scratch.0.join("k2"));
    let Err(error) = TrainingDriver::open_continuation(&previous, k2(&scratch)) else {
        panic!("the reopen is refused");
    };
    assert!(
        matches!(
            error,
            ContinuationError::Own(TrainingDriverError::Damaged(_))
        ),
        "K2's own copy is K2's damage"
    );
    assert!(
        tree(&scratch.0.join("k2")) == before,
        "the store is unchanged"
    );
}

#[test]
fn pr5_r4_a_proof_backed_reopen_names_k1s_failure() {
    // Round 4 (finding 1): a K2 reopen recovering an L3 host loss under its
    // signed resume entry, with K1's final checkpoint lost after K1 was
    // opened: the refusal is K1's, before recovery writes anything; the
    // interrupted batch stays pending.
    let scratch = Scratch::new("proof-k1");
    lineage(&scratch, 1, 1);
    let previous = completed_k1(&scratch, 1);
    let provider = Provider::default();
    let mut config = k2(&scratch);
    config.update_range = [0, 2];
    config.host_loss_policy = HostLossPolicy::ReplayInterruptedBatch;
    let mut driver = TrainingDriver::start_continuation(&previous, fresh(config.clone())).unwrap();
    run(&mut driver, &provider, 1);
    drop(driver);
    let root = scratch.0.join("k2");
    fs::create_dir_all(root.join("pending/update-0001/partial")).unwrap();
    fs::write(root.join("runner-active.json"), b"null\n").unwrap();
    let mut resumed = config;
    resumed.resume = Some(resume_proof(&scratch.0, "test/k2", 1));
    fs::remove_file(scratch.0.join("k1/updates/update-0000/checkpoint.json")).unwrap();
    let before = tree(&root);
    let Err(error) = TrainingDriver::open_continuation(&previous, resumed) else {
        panic!("the reopen is refused");
    };
    assert!(
        matches!(&error, ContinuationError::Predecessor { run, .. } if run == "k1"),
        "the refusal is K1's"
    );
    assert!(tree(&root) == before, "nothing is written");
    assert!(
        root.join("pending/update-0001/partial").exists(),
        "the batch stays pending"
    );
}

#[test]
fn pr5_r5_a_distinct_non_m5_chain_is_walked_without_recursion() {
    // Round 5 (finding 3): a modest chain of distinct non-M5 continuations
    // (b1, k1, then c2 to c6, each continuing the one before) is walked
    // iteratively: its roster stands; a damaged inherited copy in c3's store
    // names c3, and nothing is written.
    let scratch = Scratch::new("chain");
    lineage(&scratch, 1, 1);
    let provider = Provider::default();
    let mut previous = completed_k1(&scratch, 1);
    for name in ["c2", "c3", "c4", "c5", "c6"] {
        let config = segment(&scratch.0.join(name), name, Segment::PickPhase, 1, gate());
        let mut driver =
            TrainingDriver::start_continuation(&previous, fresh(config.clone())).unwrap();
        run(&mut driver, &provider, 1);
        drop(driver);
        let mut completed = config;
        completed.open_intent = OpenIntent::ReadCompletedBuilder;
        previous = TrainingDriver::open_continuation(&previous, completed).unwrap();
    }
    let next = fresh(segment(
        &scratch.0.join("c7"),
        "c7",
        Segment::PickPhase,
        1,
        gate(),
    ));
    TrainingDriver::planned_continuation_files(&previous, &next)
        .expect("the distinct chain's roster stands");
    // A repeated identity: c2's run.json continuing c4, already on the chain
    // walked from c6, is refused as c2's damage.
    let c2 = scratch.0.join("c2/run.json");
    let intact = fs::read(&c2).unwrap();
    let mut looped: RunConfig = read_json(&c2).unwrap();
    looped.continues.as_mut().expect("c2 continues k1").run = "c4".to_owned();
    fs::write(&c2, json_bytes(&looped).unwrap()).unwrap();
    let Err(error) = TrainingDriver::planned_continuation_files(&previous, &next) else {
        panic!("the repeated identity is refused");
    };
    assert!(
        matches!(
            &error,
            ContinuationError::Predecessor { run, error: TrainingDriverError::Damaged(_) } if run == "c2"
        ) && error.to_string().contains("already on its roster's chain"),
        "the repeated identity names c2"
    );
    fs::write(&c2, intact).unwrap();
    let copy = scratch.0.join("c3").join(&previous.league[0].path);
    let mut bytes = fs::read(&copy).unwrap();
    bytes.insert(1, b' ');
    fs::write(&copy, bytes).unwrap();
    let Err(error) = TrainingDriver::start_continuation(&previous, next) else {
        panic!("the damaged copy is refused");
    };
    assert!(
        matches!(
            &error,
            ContinuationError::Predecessor { run, error: TrainingDriverError::Damaged(_) } if run == "c3"
        ) && error
            .to_string()
            .contains("differs from its producing run's bytes"),
        "the damaged copy names c3"
    );
    assert!(!scratch.0.join("c7").exists(), "nothing is written");
}
