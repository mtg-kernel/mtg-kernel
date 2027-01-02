//! #1161: crash-recovery ordering gaps in the training driver, found by the
//! #1153 audit. Each test passes with the fix and fails on main (cd16d8dbb):
//! the crash states are scratch kill points on real one- and two-update
//! stores, and resume proofs come from a real records repository.

use super::*;
use crate::cube_draft_v1::{basic_land_ids, GameCaps, GameEnd};
use crate::cube_pilot_adapter_v1::D9DecodingMode;
use crate::cube_pod_runner_v1::watchdog_game_end;
use crate::cube_seat_v1::{AttemptOutcome, AttemptSpec, HandRule};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const MARKER: &str = "runner-active.json";
const MANIFEST: &str =
    "LANES/lead/reviews/cube-briefs-20261122/decl-20261124/d0/SHAKEDOWN-MANIFEST.md";

/// A fresh scratch directory, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "i1161-{tag}-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Every entry under `dir` with its bytes. The run lock is empty, and is
/// not read (Windows refuses reads of a held lock).
fn tree(dir: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    let mut found = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            let name = path
                .strip_prefix(dir)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let kind = fs::symlink_metadata(&path).unwrap().file_type();
            if kind.is_symlink() {
                // A link (a junction on Windows) is recorded, never followed.
                found.insert(name, Some(b"<link>".to_vec()));
            } else if kind.is_dir() {
                found.insert(name, None);
                stack.push(path);
            } else if fs::metadata(&path).unwrap().len() == 0 {
                found.insert(name, Some(Vec::new()));
            } else {
                found.insert(name, Some(fs::read(&path).unwrap()));
            }
        }
    }
    found
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_tree(&path, &target);
        } else if fs::metadata(&path).unwrap().len() == 0 {
            fs::write(&target, b"").unwrap();
        } else {
            fs::copy(&path, &target).unwrap();
        }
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

fn pin() -> PilotPin {
    PilotPin {
        checkpoint_sha256: "11".repeat(32),
        after_state_sha256: "22".repeat(32),
        card_database_sha256: "33".repeat(32),
        table_sha256: "44".repeat(32),
        training_math: "portable-math-v1".to_owned(),
        source_binary_sha256: "55".repeat(32),
        decoding: "uniform-index-splitmix64-v1".to_owned(),
    }
}

/// A builder run `test/b1` of `updates` updates under `policy`.
fn config(root: &Path, updates: u64, policy: HostLossPolicy) -> RunConfig {
    let mut config = RunConfig::shakedown(root, "b1", Segment::BuilderOnly);
    config.update_range = [0, updates];
    config.label = "test".to_owned();
    config.namespace = "test".to_owned();
    config.pilot.initial = PilotSelection::Checkpoint { pin: pin() };
    config.pilot_configs = vec![D9PilotConfig::for_compiled_kernel(
        pin(),
        D9DecodingMode::SampleTemp1Wide,
        0.0,
    )];
    config.host_loss_policy = policy;
    config
}

/// The same run under L3 host-loss recovery.
fn l3(root: &Path, updates: u64) -> RunConfig {
    config(root, updates, HostLossPolicy::ReplayInterruptedBatch)
}

struct Natural;

impl GamePilot for Natural {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, spec: &AttemptSpec<'_>, _caps: &GameCaps) -> AttemptOutcome {
        let key = spec.decks[0]
            .card_ids()
            .into_iter()
            .fold(spec.action_seed, |key, id| {
                key.rotate_left(11)
                    .wrapping_mul(0x9e37_79b9)
                    .wrapping_add(u64::from(id))
            });
        AttemptOutcome {
            decisions: 3,
            physical_decisions: Some(4),
            policy_steps: Some(5),
            end: GameEnd::Natural {
                winner_seat: Some(spec.seats[((key ^ (key >> 32)) % 2) as usize]),
                reason: "fixture".to_owned(),
            },
            last_action_source: None,
            first_player_seat: None,
            last_acting_seat: None,
            pilot_sample: None,
        }
    }
}

/// The first attempt it plays expires on the watchdog; the rest are natural.
#[derive(Default)]
struct WatchdogOnce(AtomicBool);

impl GamePilot for WatchdogOnce {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        if !self.0.swap(true, Ordering::SeqCst) {
            return AttemptOutcome {
                decisions: 0,
                physical_decisions: Some(0),
                policy_steps: Some(0),
                end: watchdog_game_end(),
                last_action_source: None,
                first_player_seat: None,
                last_acting_seat: None,
                pilot_sample: None,
            };
        }
        Natural.play(spec, caps)
    }
}

struct Provider<P>(Arc<P>);

impl<P: GamePilot + Sync + 'static> PilotProvider for Provider<P> {
    fn load_checkpoint(
        &self,
        _pin: &PilotPin,
        _config: &D9PilotConfig,
    ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError> {
        Ok(self.0.clone())
    }
}

fn natural() -> Provider<Natural> {
    Provider(Arc::new(Natural))
}

/// Opens `config` and publishes updates until `next` (exclusive) with `pilot`.
fn publish(config: RunConfig, pilot: &dyn PilotProvider, next: u64) -> TrainingDriver {
    let cube = pool();
    let mut driver = TrainingDriver::open(config, rows(), 1234).unwrap();
    for update in driver.next_update()..next {
        assert_eq!(
            driver.run_next_update(&cube, pilot),
            Ok(RunOutcome::Published { update })
        );
    }
    driver
}

/// A host loss in batch `update` before its commit: the published copy is
/// gone, the batch is pending with partial rows, and the marker survives.
fn interrupt(root: &Path, update: u64) {
    let published = root.join("updates").join(update_name(update));
    if published.exists() {
        fs::remove_dir_all(published).unwrap();
    }
    fs::create_dir_all(
        root.join("pending")
            .join(update_name(update))
            .join("partial"),
    )
    .unwrap();
    fs::write(root.join(MARKER), b"null\n").unwrap();
}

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
        ])
        // Nothing runs in the background: on Linux a commit starts git's
        // auto-maintenance detached, and it keeps writing in the repository.
        .args([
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

fn append_entry(manifest: &mut String, seq: u64, kind: &str, mut fields: Value) {
    use std::fmt::Write as _;
    fields["seq"] = seq.into();
    fields["kind"] = kind.into();
    fields["time_et"] = "2026-11-25 12:00 ET".into();
    fields["prefix_sha256"] = sha256_hex(manifest.as_bytes()).into();
    fields["files"] = serde_json::json!({});
    writeln!(
        manifest,
        "## Entry {seq}: {kind}  \n\n``` json \n{}\n```\t\n",
        serde_json::to_string_pretty(&fields).unwrap()
    )
    .unwrap();
}

/// A records repository with an append-only shakedown manifest: entry 1, then
/// resume entries of `test/b1`, each added by its own commit on the lead
/// branch.
struct Records {
    repo: PathBuf,
    manifest: PathBuf,
    bytes: String,
    entries: u64,
}

impl Records {
    fn new(dir: &Path) -> Self {
        let repo = dir.join("records");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "lead"]);
        let manifest = repo.join(MANIFEST);
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        let mut records = Self {
            repo,
            manifest,
            bytes: "# Shakedown manifest\n\n".to_owned(),
            entries: 0,
        };
        records.commit("d0_signed", serde_json::json!({"lead_branch": "lead"}));
        records
    }

    fn commit(&mut self, kind: &str, fields: Value) -> u64 {
        self.entries += 1;
        append_entry(&mut self.bytes, self.entries, kind, fields);
        fs::write(&self.manifest, &self.bytes).unwrap();
        git(&self.repo, &["add", "--", MANIFEST]);
        git(&self.repo, &["commit", "-qm", kind]);
        self.entries
    }

    /// Appends a resume entry for `batch` and returns its seq.
    fn append(&mut self, batch: u64) -> u64 {
        self.commit(
            "resume",
            serde_json::json!({
                "run_id": "test/b1",
                "host_loss_evidence": "fixture host boot record",
                "last_published_update": batch.saturating_sub(1),
                "resume_batch": batch,
            }),
        )
    }

    /// The proof of entry `seq`, pinned to the manifest as it is now.
    fn proof(&self, seq: u64) -> ResumeAuthorization {
        ResumeAuthorization {
            manifest: self.manifest.clone(),
            manifest_sha256: sha256_hex(self.bytes.as_bytes()),
            entry_seq: seq,
            records_repository: self.repo.clone(),
        }
    }
}

fn with_proof(mut config: RunConfig, proof: &ResumeAuthorization) -> RunConfig {
    config.resume = Some(proof.clone());
    config
}

/// Opens `config`, which must be refused, and asserts nothing under `root`
/// changed.
fn refused(root: &Path, config: RunConfig) -> TrainingDriverError {
    let before = tree(root);
    let error = TrainingDriver::open(config, rows(), 1234)
        .err()
        .expect("the open is refused");
    assert_eq!(tree(root), before, "a refused open changed the store");
    error
}

fn tripwire_stop(batch_index: u64) -> StopRecord {
    StopRecord {
        schema: STOP_SCHEMA.to_owned(),
        kind: "tripwire".to_owned(),
        run: "b1".to_owned(),
        batch_index,
        pod: None,
        pairing: None,
        game: None,
        decks: None,
        attempts: Vec::new(),
        hang: None,
        first_watchdog_pod: None,
        first_watchdog_game: None,
        second_watchdog_pod: None,
        second_watchdog_game: None,
        firing: Some(TripwireFiring::immediate(TripwireRule::Hang)),
        process_death: None,
        error: None,
        batch: Vec::new(),
    }
}

/// Adds `name` with `bytes` to the batch directory `batch` and its commit.
fn commit_file(batch: &Path, name: &str, bytes: &[u8]) {
    fs::write(batch.join(name), bytes).unwrap();
    let mut commit: CommitManifest = read_json(&batch.join("commit.json")).unwrap();
    commit.files.insert(name.to_owned(), sha256_hex(bytes));
    fs::write(batch.join("commit.json"), json_bytes(&commit).unwrap()).unwrap();
}

/// Finding 1: under L3, a relaunch without proof after the runner committed
/// a tripwire stop (before the rename, and after it but before the ledger
/// copy) is refused before recovery renames the batch, restores an index or
/// writes the ledger. Both the pending and the published evidence stay.
#[test]
fn l3_committed_stop_is_refused_before_any_recovery() {
    let scratch = Scratch::new("stop");
    let reference = scratch.join("reference");
    drop(publish(l3(&reference, 2), &natural(), 2));
    let mut records = Records::new(&scratch.0);
    let seq = records.append(1);
    let proof = records.proof(seq);
    for renamed in [false, true] {
        let root = scratch.join(if renamed { "published" } else { "pending" });
        copy_tree(&reference, &root);
        let batch = root.join("pending/update-0001");
        fs::create_dir_all(root.join("pending")).unwrap();
        fs::rename(root.join("updates/update-0001"), &batch).unwrap();
        commit_file(&batch, "stop.json", &json_bytes(&tripwire_stop(1)).unwrap());
        if renamed {
            fs::rename(&batch, root.join("updates/update-0001")).unwrap();
        }
        fs::write(root.join(MARKER), b"null\n").unwrap();
        assert_eq!(
            refused(&root, l3(&root, 2)),
            TrainingDriverError::StoppedWithoutResolution,
            "renamed={renamed}"
        );
        assert!(!root.join("stops").exists(), "renamed={renamed}");
        // A resume entry never reopens it either, and changes nothing.
        let error = refused(&root, with_proof(l3(&root, 2), &proof));
        assert!(error.to_string().contains("holds a stop record"), "{error}");
    }
}

/// Finding 2: a valid committed update beside a truncated league mirror and
/// an interrupted next batch. The resume is refused before its receipt is
/// published or the interrupted batch is deleted, and once the mirror is
/// repaired the same entry resumes the run.
#[test]
fn a_refused_resume_keeps_its_proof_and_its_pending_batch() {
    let scratch = Scratch::new("plan");
    let reference = scratch.join("reference");
    let expected = publish(l3(&reference, 2), &natural(), 2)
        .checkpoint_state_sha256()
        .to_owned();
    let mut records = Records::new(&scratch.0);
    let seq = records.append(1);
    let proof = records.proof(seq);

    // A league mirror: update 0 stages a League-pinned snapshot, and its
    // mirror under league/ lost its second half.
    let root = scratch.join("mirror");
    copy_tree(&reference, &root);
    interrupt(&root, 1);
    let update = root.join("updates/update-0000");
    let mut snapshot: Checkpoint = read_json(&update.join("checkpoint.json")).unwrap();
    snapshot.pin_reasons.push(CheckpointPinReason::League);
    snapshot.refresh_pin().unwrap();
    let bytes = json_bytes(&snapshot).unwrap();
    commit_file(&update, "league.json", &bytes);
    let mirror = root.join(league_entry(&root, &snapshot).unwrap().path);
    fs::write(&mirror, &bytes[..bytes.len() / 2]).unwrap();
    let error = refused(&root, with_proof(l3(&root, 2), &proof));
    assert!(
        matches!(&error, TrainingDriverError::Damaged(message) if message.contains("league mirror")),
        "{error:?}"
    );
    assert!(root.join("pending/update-0001/partial").is_dir());
    assert!(!root.join("resumes").exists());
    fs::remove_file(&mirror).unwrap();
    let mut resumed = TrainingDriver::open(with_proof(l3(&root, 2), &proof), rows(), 1234)
        .expect("the same entry resumes once the mirror is repaired");
    assert_eq!(fs::read(&mirror).unwrap(), bytes);
    assert_eq!(
        resumed.run_next_update(&pool(), &natural()),
        Ok(RunOutcome::Published { update: 1 })
    );
    assert_eq!(resumed.checkpoint_state_sha256(), expected);
    drop(resumed);

    // An active snapshot: the head's league entry (the builder's initial
    // snapshot) is truncated. A batch would load it after the receipt.
    let root = scratch.join("active");
    copy_tree(&reference, &root);
    interrupt(&root, 1);
    let head: Checkpoint = read_json(&root.join("updates/update-0000/checkpoint.json")).unwrap();
    let active = root.join(&head.league[0].path);
    let bytes = fs::read(&active).unwrap();
    fs::write(&active, &bytes[..bytes.len() / 2]).unwrap();
    let error = refused(&root, with_proof(l3(&root, 2), &proof));
    assert!(
        matches!(error, TrainingDriverError::Damaged(_)),
        "{error:?}"
    );
    assert!(root.join("pending/update-0001/partial").is_dir());
    fs::write(&active, bytes).unwrap();
    let mut resumed = TrainingDriver::open(with_proof(l3(&root, 2), &proof), rows(), 1234)
        .expect("the same entry resumes once the snapshot is repaired");
    assert_eq!(
        resumed.run_next_update(&pool(), &natural()),
        Ok(RunOutcome::Published { update: 1 })
    );
    assert_eq!(resumed.checkpoint_state_sha256(), expected);
}

/// Finding 3, first state: the runner published entry 3's receipt and
/// stopped before replacing the marker. The older entry 2 is refused against
/// that durable receipt, without writes; a newer entry still resumes.
#[test]
fn a_receipt_published_before_the_marker_is_never_rolled_back() {
    let scratch = Scratch::new("receipt");
    let state = scratch.join("state");
    drop(publish(l3(&state, 2), &natural(), 1));
    interrupt(&state, 1);
    let mut records = Records::new(&scratch.0);
    let older = records.append(1);
    let used = records.append(1);
    let older = records.proof(older);
    // The exact receipt entry 3 publishes, then the crash before the marker.
    let copy = scratch.join("copy");
    copy_tree(&state, &copy);
    drop(
        TrainingDriver::open(with_proof(l3(&copy, 2), &records.proof(used)), rows(), 1234).unwrap(),
    );
    let receipt = "resumes/entry-00000000000000000003.json";
    fs::create_dir_all(state.join("resumes")).unwrap();
    fs::copy(copy.join(receipt), state.join(receipt)).unwrap();
    assert_eq!(fs::read(state.join(MARKER)).unwrap(), b"null\n");

    let error = refused(&state, with_proof(l3(&state, 2), &older));
    assert!(
        matches!(&error, TrainingDriverError::ProofMismatch(message) if message.contains("new entry")),
        "{error:?}"
    );
    let newer = records.append(1);
    let resumed = TrainingDriver::open(
        with_proof(l3(&state, 2), &records.proof(newer)),
        rows(),
        1234,
    )
    .expect("an entry after the latest receipt resumes");
    assert_eq!(resumed.next_update(), 1);
}

/// Finding 3, second state: after a resume, a clean close and a clean
/// reopen leave a null marker, and a later interruption must still check the
/// entry against the latest durable receipt.
#[test]
fn a_null_marker_after_a_clean_close_never_rolls_back_the_history() {
    let scratch = Scratch::new("null-marker");
    let root = scratch.join("b1");
    drop(publish(l3(&root, 3), &natural(), 1));
    interrupt(&root, 1);
    // Entry 2 (for batch 2) predates entry 3, which resumes batch 1.
    let mut records = Records::new(&scratch.0);
    let stale = records.append(2);
    let used = records.append(1);
    drop(publish(
        with_proof(l3(&root, 3), &records.proof(used)),
        &natural(),
        2,
    ));
    assert!(
        !root.join(MARKER).exists(),
        "a clean close removes the marker"
    );
    drop(TrainingDriver::open(l3(&root, 3), rows(), 1234).unwrap());
    // The reopened runner's null marker survives a host loss in batch 2.
    interrupt(&root, 2);

    let error = refused(&root, with_proof(l3(&root, 3), &records.proof(stale)));
    assert!(
        matches!(&error, TrainingDriverError::ProofMismatch(message) if message.contains("new entry")),
        "{error:?}"
    );
    let fresh = records.append(2);
    let resumed = TrainingDriver::open(
        with_proof(l3(&root, 3), &records.proof(fresh)),
        rows(),
        1234,
    )
    .expect("an entry after the latest receipt resumes");
    assert_eq!(resumed.next_update(), 2);
}

/// Finding 4: a new directory's entry is synced in its parent before
/// anything inside it is relied on: a fresh segment directory (and its missing
/// lineage directory, through the run root's whole parent chain, outermost
/// first), the stop ledger and the first watchdog record. The log is the
/// helper's own record of its calls, so the order is checked the same way on
/// every platform.
#[test]
fn new_store_directories_are_durable_in_their_parents() {
    let scratch = Scratch::new("durable");
    let lineage = scratch.join("lineage");
    let root = lineage.join("b1");
    let abandon = || config(&root, 2, HostLossPolicy::AbandonTouchedBatch);
    sync_log::take();
    let mut driver = TrainingDriver::open(abandon(), rows(), 1234).unwrap();
    let synced = sync_log::take();
    // The lock's directory, then every ancestor (scratch, then lineage last).
    let mut expected = vec![root.clone()];
    expected.extend(parent_chain(&root));
    assert!(expected.ends_with(&[scratch.0.clone(), lineage.clone()]));
    assert_eq!(
        synced.get(..expected.len()),
        Some(&expected[..]),
        "{synced:?}"
    );

    // The first watchdog record creates watchdog/.
    assert_eq!(
        driver.run_next_update(&pool(), &Provider(Arc::new(WatchdogOnce::default()))),
        Ok(RunOutcome::Published { update: 0 })
    );
    assert!(root.join("watchdog/update-0000.json").is_file());
    let synced = sync_log::take();
    assert!(synced.contains(&root), "{synced:?}");
    drop(driver);

    // The stop ledger, through the publication helper every record shares.
    sync_log::take();
    ledger_stop(&root, &tripwire_stop(1)).unwrap();
    assert_eq!(sync_log::take(), vec![root.clone()]);
}

/// Finding 5: a v3 stop record carries no host-dependent text; the full
/// diagnostic, which quotes a local path here, is the unhashed sidecar
/// stop-NNNN.error.txt, written after the record. The ledger never reads the
/// sidecar and never requires it. D8 (v2) keeps its record bytes (residual).
#[test]
fn a_v3_stop_keeps_host_dependent_diagnostics_out_of_the_record() {
    for v3 in [true, false] {
        let scratch = Scratch::new("diagnostic");
        let root = scratch.join("b1");
        let mut config = config(&root, 1, HostLossPolicy::AbandonTouchedBatch);
        if v3 {
            config.interfaces = M4_INTERFACES_VERSION_V3.to_owned();
            config.pod_record_version = PodRecordVersion::V3;
        }
        let mut driver = TrainingDriver::open(config.clone(), rows(), 1234).unwrap();
        // Conflicting void evidence: publishing the first watchdog record
        // fails with an error that quotes the record's local path.
        fs::create_dir(root.join("watchdog")).unwrap();
        fs::write(root.join("watchdog/update-0000.json"), b"conflicting").unwrap();
        let error = driver
            .run_next_update(&pool(), &Provider(Arc::new(WatchdogOnce::default())))
            .unwrap_err();
        drop(driver);
        let diagnostic = error.to_string();
        let local = scratch.0.file_name().unwrap().to_str().unwrap();
        assert!(diagnostic.contains(local), "{diagnostic}");
        let record = root.join("stops/stop-0000.json");
        let sidecar = root.join("stops/stop-0000.error.txt");
        let bytes = fs::read(&record).unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["kind"], "invalid");
        if v3 {
            assert_eq!(value["error"], "invalid training configuration");
            assert!(!String::from_utf8_lossy(&bytes).contains(local));
            assert_eq!(
                fs::read_to_string(&sidecar).unwrap(),
                format!("{diagnostic}\n")
            );
        } else {
            assert_eq!(value["error"], diagnostic.as_str());
            assert!(!sidecar.exists());
        }
        // With the sidecar present, and then without it, the ledger holds
        // exactly the record and refuses the same way.
        for present in [true, false] {
            if !present && sidecar.exists() {
                fs::remove_file(&sidecar).unwrap();
            }
            assert_eq!(stop_paths(&root).unwrap(), vec![record.clone()]);
            assert_eq!(
                TrainingDriver::open(config.clone(), rows(), 1234).err(),
                Some(TrainingDriverError::StoppedWithoutResolution),
                "v3={v3} present={present}"
            );
        }
        fs::write(root.join("stops/stop-0000.resolution.json"), b"{}\n").unwrap();
        assert_eq!(
            TrainingDriver::open(config, rows(), 1234).err(),
            Some(TrainingDriverError::StoppedRequiresRestart)
        );
    }
}

/// Finding 6: an execution-0 void record that lost only its final newline
/// still parses, but would change `void_execution_sha256` and the replay
/// copy. The resume refuses it before its receipt; the canonical record
/// replays the batch byte for byte.
#[test]
fn a_void_record_must_be_canonical_for_a_replay() {
    let scratch = Scratch::new("void");
    let reference = scratch.join("reference");
    let mut driver = publish(l3(&reference, 2), &natural(), 1);
    assert_eq!(
        driver.run_next_update(&pool(), &Provider(Arc::new(WatchdogOnce::default()))),
        Ok(RunOutcome::Published { update: 1 })
    );
    drop(driver);
    let void = fs::read(reference.join("watchdog/update-0001.json")).unwrap();
    let receipt: Value = serde_json::from_slice(
        &fs::read(reference.join("updates/update-0001/update.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(receipt["execution"], 1);
    assert_eq!(receipt["void_execution_sha256"], sha256_hex(&void).as_str());
    let mut records = Records::new(&scratch.0);
    let seq = records.append(1);
    let proof = records.proof(seq);

    let root = scratch.join("truncated");
    copy_tree(&reference, &root);
    interrupt(&root, 1);
    fs::write(
        root.join("watchdog/update-0001.json"),
        &void[..void.len() - 1],
    )
    .unwrap();
    let error = refused(&root, with_proof(l3(&root, 2), &proof));
    assert!(
        matches!(&error, TrainingDriverError::Damaged(message) if message.contains("canonical")),
        "{error:?}"
    );

    let root = scratch.join("canonical");
    copy_tree(&reference, &root);
    interrupt(&root, 1);
    let mut resumed = TrainingDriver::open(with_proof(l3(&root, 2), &proof), rows(), 1234)
        .expect("a canonical void record replays");
    assert_eq!(
        resumed.run_next_update(&pool(), &natural()),
        Ok(RunOutcome::Published { update: 1 })
    );
    drop(resumed);
    assert_eq!(
        tree(&root.join("updates/update-0001")),
        tree(&reference.join("updates/update-0001"))
    );
}

// ---- Round 2 (review of 19e0a2010) ----

/// The run root's ancestors, outermost first, as open syncs them.
fn parent_chain(root: &Path) -> Vec<PathBuf> {
    let mut chain: Vec<PathBuf> = root.ancestors().skip(1).map(Path::to_path_buf).collect();
    chain.reverse();
    chain
}

/// Stages a League-pinned snapshot in published update `update` (pinned by
/// its commit) and returns its mirror path and bytes; the mirror is not
/// written.
fn stage_league_snapshot(root: &Path, update: u64) -> (PathBuf, Vec<u8>) {
    let batch = root.join("updates").join(update_name(update));
    let mut snapshot: Checkpoint = read_json(&batch.join("checkpoint.json")).unwrap();
    snapshot.pin_reasons.push(CheckpointPinReason::League);
    snapshot.refresh_pin().unwrap();
    let bytes = json_bytes(&snapshot).unwrap();
    commit_file(&batch, "league.json", &bytes);
    (
        root.join(league_entry(root, &snapshot).unwrap().path),
        bytes,
    )
}

/// Natural games whose pilot reports pilot-path sample counts.
struct Sampled;

impl GamePilot for Sampled {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        let mut counts = crate::cube_seat_v1::PilotSampleCounts::default();
        let card = spec.decks[0].card_ids()[0];
        counts.decisions = 2;
        counts.offered_decisions_by_card.insert(card, 2);
        counts.offered_actions_by_card.insert(card, 3);
        counts.chosen_by_card.insert(card, 1);
        AttemptOutcome {
            pilot_sample: Some(counts),
            ..Natural.play(spec, caps)
        }
    }
}

/// The first attempt it plays ends with `end`; the rest are natural.
struct HaltOnce(AtomicBool, GameEnd);

impl GamePilot for HaltOnce {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        if !self.0.swap(true, Ordering::SeqCst) {
            return halted_outcome(&self.1);
        }
        Natural.play(spec, caps)
    }
}

/// Every attempt ends with its end.
struct AlwaysHalt(GameEnd);

impl GamePilot for AlwaysHalt {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, _spec: &AttemptSpec<'_>, _caps: &GameCaps) -> AttemptOutcome {
        halted_outcome(&self.0)
    }
}

fn halted_outcome(end: &GameEnd) -> AttemptOutcome {
    AttemptOutcome {
        decisions: 0,
        physical_decisions: None,
        policy_steps: None,
        end: end.clone(),
        last_action_source: None,
        first_player_seat: None,
        last_acting_seat: None,
        pilot_sample: None,
    }
}

fn v3(mut config: RunConfig) -> RunConfig {
    config.interfaces = M4_INTERFACES_VERSION_V3.to_owned();
    config.pod_record_version = PodRecordVersion::V3;
    config
}

fn gunzip(path: &Path) -> String {
    let mut text = String::new();
    flate2::read::GzDecoder::new(File::open(path).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    text
}

/// Every file under `dir` whose text contains `needle`.
fn files_containing(dir: &Path, needle: &str) -> Vec<String> {
    tree(dir)
        .into_iter()
        .filter_map(|(name, bytes)| {
            let bytes = bytes?;
            let text = if name.ends_with("pods.json") {
                gunzip(&dir.join(&name))
            } else {
                String::from_utf8_lossy(&bytes).into_owned()
            };
            text.contains(needle).then_some(name)
        })
        .collect()
}

/// Round 2 finding 1: a truncated gate pin beside an interrupted batch is
/// refused by the plan, before the receipt is published or the batch is
/// discarded; the same entry resumes once the pin is repaired.
#[test]
fn a_truncated_gate_pin_is_refused_before_the_receipt() {
    let scratch = Scratch::new("gate");
    let root = scratch.join("b1");
    let gated = |root: &Path| {
        let mut config = l3(root, 2);
        config.pilot.switch = Some(PilotSwitch {
            update: 0,
            gate: Some(pin()),
        });
        config
    };
    drop(publish(gated(&root), &natural(), 1));
    interrupt(&root, 1);
    let gate_path = root.join("gate-pin.json");
    let gate = fs::read(&gate_path).unwrap();
    fs::write(&gate_path, &gate[..gate.len() / 2]).unwrap();
    let mut records = Records::new(&scratch.0);
    let seq = records.append(1);
    let proof = records.proof(seq);
    let error = refused(&root, with_proof(gated(&root), &proof));
    assert!(
        matches!(error, TrainingDriverError::Damaged(_)),
        "{error:?}"
    );
    assert!(root.join("pending/update-0001/partial").is_dir());
    assert!(!root.join("resumes").exists());
    fs::write(&gate_path, &gate).unwrap();
    let mut resumed = TrainingDriver::open(with_proof(gated(&root), &proof), rows(), 1234)
        .expect("the same entry resumes once the gate pin is repaired");
    assert_eq!(
        resumed.run_next_update(&pool(), &natural()),
        Ok(RunOutcome::Published { update: 1 })
    );
}

/// Round 2 finding 1: a sampled run's pilot-path mirror. A readable stale one
/// is still replaced by recovery; an unreadable one refuses in the plan,
/// before the receipt, and the same entry resumes once it is removed.
#[test]
fn pilot_path_mirrors_are_planned_before_the_receipt() {
    let scratch = Scratch::new("pilot-mirror");
    let sampled = |root: &Path| {
        let mut config = l3(root, 2);
        config.pilot_sample_denom = 16;
        config
    };
    let reference = scratch.join("reference");
    drop(publish(
        sampled(&reference),
        &Provider(Arc::new(Sampled)),
        1,
    ));
    let committed = fs::read(reference.join("updates/update-0000/pilot_path.json")).unwrap();
    let mirror = |root: &Path| root.join("pilot_path/update-0000.json");
    assert_eq!(fs::read(mirror(&reference)).unwrap(), committed);

    // Readable but stale: a clean reopen replaces it.
    let root = scratch.join("stale");
    copy_tree(&reference, &root);
    fs::write(mirror(&root), b"{\"stale\":true}\n").unwrap();
    drop(TrainingDriver::open(sampled(&root), rows(), 1234).unwrap());
    assert_eq!(fs::read(mirror(&root)).unwrap(), committed);

    // Unreadable (a directory in its place), beside an interrupted batch.
    let root = scratch.join("unreadable");
    copy_tree(&reference, &root);
    interrupt(&root, 1);
    fs::remove_file(mirror(&root)).unwrap();
    fs::create_dir(mirror(&root)).unwrap();
    let mut records = Records::new(&scratch.0);
    let seq = records.append(1);
    let proof = records.proof(seq);
    refused(&root, with_proof(sampled(&root), &proof));
    assert!(root.join("pending/update-0001/partial").is_dir());
    assert!(!root.join("resumes").exists());
    fs::remove_dir(mirror(&root)).unwrap();
    drop(
        TrainingDriver::open(with_proof(sampled(&root), &proof), rows(), 1234)
            .expect("the same entry resumes once the mirror is removed"),
    );
    assert_eq!(fs::read(mirror(&root)).unwrap(), committed);
}

/// Round 2 finding 2: a clean reopen without proof (no marker, no pending
/// batch) runs the same plan before its first repair. An earlier committed
/// league mirror is missing and a later one is truncated: nothing is restored
/// before the refusal, under L3 and D8 alike.
#[test]
fn a_clean_reopen_plans_every_repair_before_the_first() {
    for policy in [
        HostLossPolicy::ReplayInterruptedBatch,
        HostLossPolicy::AbandonTouchedBatch,
    ] {
        let scratch = Scratch::new("clean-reopen");
        let root = scratch.join("b1");
        drop(publish(config(&root, 2, policy), &natural(), 2));
        let first = stage_league_snapshot(&root, 0);
        let second = stage_league_snapshot(&root, 1);
        fs::write(&second.0, &second.1[..second.1.len() / 2]).unwrap();
        let error = refused(&root, config(&root, 2, policy));
        assert!(
            matches!(&error, TrainingDriverError::Damaged(message) if message.contains("league mirror")),
            "{policy:?}: {error:?}"
        );
        assert!(!first.0.exists(), "{policy:?}");
        fs::remove_file(&second.0).unwrap();
        drop(TrainingDriver::open(config(&root, 2, policy), rows(), 1234).unwrap());
        for (mirror, bytes) in [first, second] {
            assert_eq!(fs::read(mirror).unwrap(), bytes, "{policy:?}");
        }
    }
}

/// Round 2 finding 3: durable receipts are validated before the already-used
/// decision. A truncated receipt, or one that names another entry, is damage
/// even when its own entry is supplied; an unexpected entry in resumes/ is
/// damage; the publisher's staging debris is ignored.
#[test]
fn damaged_receipts_are_damage_not_a_used_entry() {
    let scratch = Scratch::new("receipt-damage");
    let state = scratch.join("state");
    drop(publish(l3(&state, 2), &natural(), 1));
    interrupt(&state, 1);
    let mut records = Records::new(&scratch.0);
    let second = records.append(1);
    let third = records.append(1);
    // The exact receipts entries 2 and 3 publish.
    let receipt = |seq: u64| {
        let copy = scratch.join(&format!("copy-{seq}"));
        copy_tree(&state, &copy);
        drop(
            TrainingDriver::open(with_proof(l3(&copy, 2), &records.proof(seq)), rows(), 1234)
                .unwrap(),
        );
        fs::read(copy.join(format!("resumes/entry-{seq:020}.json"))).unwrap()
    };
    let second_receipt = receipt(second);
    let third_receipt = receipt(third);
    let name = format!("resumes/entry-{second:020}.json");
    for (case, bytes) in [
        (
            "truncated",
            second_receipt[..second_receipt.len() / 2].to_vec(),
        ),
        ("another entry", third_receipt.clone()),
    ] {
        let root = scratch.join(case);
        copy_tree(&state, &root);
        fs::create_dir_all(root.join("resumes")).unwrap();
        fs::write(root.join(&name), &bytes).unwrap();
        let error = refused(&root, with_proof(l3(&root, 2), &records.proof(second)));
        assert!(
            matches!(error, TrainingDriverError::Damaged(_)),
            "{case}: {error:?}"
        );
    }
    let root = scratch.join("unexpected");
    copy_tree(&state, &root);
    fs::create_dir_all(root.join("resumes")).unwrap();
    fs::write(root.join("resumes/notes.txt"), b"lead notes\n").unwrap();
    let error = refused(&root, with_proof(l3(&root, 2), &records.proof(third)));
    assert!(
        matches!(error, TrainingDriverError::Damaged(_)),
        "{error:?}"
    );
    // Staging debris of a receipt is the publisher's own: ignored.
    fs::remove_file(root.join("resumes/notes.txt")).unwrap();
    fs::write(
        root.join(format!("resumes/.entry-{second:020}.json.tmp-1-2")),
        &second_receipt[..3],
    )
    .unwrap();
    drop(
        TrainingDriver::open(
            with_proof(l3(&root, 2), &records.proof(second)),
            rows(),
            1234,
        )
        .expect("staging debris is ignored"),
    );
}

/// Round 2 finding 4: an existing directory is no proof that its entry is
/// durable (a stop after it was created and before its parent was synced, or
/// a failed sync). Every open syncs the run root's parent chain, and every
/// write syncs the chain from its directory up to the run root, new or not.
#[test]
fn existing_directories_are_synced_again_before_they_are_relied_on() {
    let scratch = Scratch::new("resync");
    let root = scratch.join("b1");
    let chain = parent_chain(&root);
    let abandon = || config(&root, 1, HostLossPolicy::AbandonTouchedBatch);
    drop(TrainingDriver::open(abandon(), rows(), 1234).unwrap());
    sync_log::take();
    drop(TrainingDriver::open(abandon(), rows(), 1234).unwrap());
    let synced = sync_log::take();
    assert_eq!(synced.get(..chain.len()), Some(&chain[..]), "{synced:?}");
    // stops/ exists, but its entry in the run root was never synced.
    fs::create_dir(root.join("stops")).unwrap();
    sync_log::take();
    ledger_stop(&root, &tripwire_stop(0)).unwrap();
    assert_eq!(sync_log::take(), vec![root.clone()]);
}

/// Round 2 finding 5: in v3 no hashed record carries free diagnostic text.
/// A panic whose message holds a local path, and a session error carrying an
/// OS error message with one, reach neither the published pods, nor
/// update.json's stop kinds, nor a stop record that embeds the batch; their
/// full ends are in the unhashed diagnostics sidecar. A live tripwire and one
/// rebuilt from disk read the same kinds and counts. D8 (v2) records keep the
/// text.
#[test]
fn a_v3_panic_message_stays_out_of_hashed_records() {
    for version_three in [true, false] {
        let scratch = Scratch::new("panic");
        let local = scratch.0.file_name().unwrap().to_str().unwrap().to_owned();
        let secret = scratch.join("secret").display().to_string();
        let ends = [
            GameEnd::Panic {
                message: format!("failed to read {secret}"),
            },
            GameEnd::SessionError {
                code: "io".to_owned(),
                message: format!("No such file or directory (os error 2): {secret}"),
            },
        ];
        let make = |root: &Path| {
            let config = config(root, 1, HostLossPolicy::AbandonTouchedBatch);
            if version_three {
                v3(config)
            } else {
                config
            }
        };
        for (index, end) in ends.iter().enumerate() {
            // A completed batch whose first attempt halted with `end`.
            let root = scratch.join(&format!("completed-{index}"));
            let pilot = Provider(Arc::new(HaltOnce(AtomicBool::new(false), end.clone())));
            let driver = publish(make(&root), &pilot, 1);
            let live = format!("{:?}", driver.tripwire);
            drop(driver);
            let rebuilt = rebuild_tripwire(
                &root,
                None,
                read_json::<RunConfig>(&root.join("run.json"))
                    .unwrap()
                    .tripwire_window_games,
                None,
            )
            .unwrap();
            assert_eq!(format!("{rebuilt:?}"), live, "{index}");
            let hashed = files_containing(&root.join("updates"), &local);
            if version_three {
                assert!(hashed.is_empty(), "{index}: {hashed:?}");
                assert!(!live.contains(&local), "{index}: {live}");
                assert_eq!(
                    files_containing(&root.join("diagnostics"), &local).len(),
                    1,
                    "{index}"
                );
            } else {
                // D8 keeps the text in its pods and in update.json's stop kinds.
                assert_eq!(
                    hashed,
                    ["update-0000/pods.json", "update-0000/update.json"],
                    "{index}"
                );
            }
            // A stopped batch: every attempt of a game halts with `end`.
            let root = scratch.join(&format!("stopped-{index}"));
            let mut driver = TrainingDriver::open(make(&root), rows(), 1234).unwrap();
            let outcome = driver
                .run_next_update(&pool(), &Provider(Arc::new(AlwaysHalt(end.clone()))))
                .unwrap();
            assert!(matches!(outcome, RunOutcome::Stopped { .. }), "{outcome:?}");
            drop(driver);
            let hashed = files_containing(&root.join("stops"), &local);
            if version_three {
                assert!(hashed.is_empty(), "{index}: {hashed:?}");
                assert!(!files_containing(&root.join("diagnostics"), &local).is_empty());
            } else {
                assert_eq!(hashed, ["stop-0000.json"], "{index}");
            }
        }
    }
}

/// Round 2 finding 6: one stops/ listing. A v3 ledger holds only exact
/// names, and an orphan or misnamed sidecar or any other entry is damage,
/// while staging debris is accepted; a D8 (v2) ledger keeps today's filter.
#[test]
fn a_v3_stop_ledger_accepts_only_exact_names() {
    for version_three in [true, false] {
        let scratch = Scratch::new("ledger-names");
        let root = scratch.join("b1");
        let make = || {
            let config = config(&root, 1, HostLossPolicy::AbandonTouchedBatch);
            if version_three {
                v3(config)
            } else {
                config
            }
        };
        let mut driver = TrainingDriver::open(make(), rows(), 1234).unwrap();
        fs::create_dir(root.join("watchdog")).unwrap();
        fs::write(root.join("watchdog/update-0000.json"), b"conflicting").unwrap();
        driver
            .run_next_update(&pool(), &Provider(Arc::new(WatchdogOnce::default())))
            .unwrap_err();
        drop(driver);
        let stops = root.join("stops");
        for stray in ["stop-0005.error.txt", "stop-0000.err.txt", "notes.md"] {
            fs::write(stops.join(stray), b"x").unwrap();
            let error = refused(&root, make());
            if version_three {
                assert!(
                    matches!(error, TrainingDriverError::Damaged(_)),
                    "{stray}: {error:?}"
                );
            } else {
                assert_eq!(
                    error,
                    TrainingDriverError::StoppedWithoutResolution,
                    "{stray}"
                );
            }
            fs::remove_file(stops.join(stray)).unwrap();
        }
        fs::write(stops.join(".stop-0001.json.tmp-1-2"), b"x").unwrap();
        fs::write(stops.join(".replace-1-2"), b"x").unwrap();
        assert_eq!(
            stop_paths(&root).unwrap(),
            vec![stops.join("stop-0000.json")]
        );
        assert_eq!(
            TrainingDriver::open(make(), rows(), 1234).err(),
            Some(TrainingDriverError::StoppedWithoutResolution)
        );
    }
}

// ---- Round 3 (review of 0470504cc) ----

/// A directory link: a junction on Windows (no privilege needed), a symlink
/// elsewhere.
fn link_directory(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let native = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(native(link))
            .arg(native(target))
            .output()
            .unwrap();
        assert!(status.status.success(), "{status:?}");
    }
}

fn unlink_directory(link: &Path) {
    #[cfg(unix)]
    fs::remove_file(link).unwrap();
    #[cfg(windows)]
    fs::remove_dir(link).unwrap();
}

/// A two-update L3 store with update 0 published and batch 1 interrupted,
/// and a proof for batch 1.
fn interrupted_store(scratch: &Scratch, name: &str) -> (PathBuf, ResumeAuthorization) {
    let root = scratch.join(name);
    drop(publish(l3(&root, 2), &natural(), 1));
    interrupt(&root, 1);
    let mut records = Records::new(&scratch.join(&format!("{name}-records")));
    let seq = records.append(1);
    (root, records.proof(seq))
}

/// Round 3 finding 1: a destination's occupancy comes from link metadata, so
/// a dangling link at a league mirror's name is occupied, not absent; and a
/// publication parent that is a link fails the publisher's own parent check.
/// Both refuse in the plan, before the receipt, and the same entry resumes
/// once the link is gone.
#[test]
fn an_occupied_or_linked_destination_is_refused_before_the_receipt() {
    let scratch = Scratch::new("occupancy");
    // A dangling link at the mirror's name.
    let (root, proof) = interrupted_store(&scratch, "dangling");
    let (mirror, bytes) = stage_league_snapshot(&root, 0);
    let gone = scratch.join("gone");
    fs::create_dir(&gone).unwrap();
    link_directory(&mirror, &gone);
    fs::remove_dir(&gone).unwrap();
    refused(&root, with_proof(l3(&root, 2), &proof));
    assert!(root.join("pending/update-0001/partial").is_dir());
    assert!(!root.join("resumes").exists());
    unlink_directory(&mirror);
    drop(
        TrainingDriver::open(with_proof(l3(&root, 2), &proof), rows(), 1234)
            .expect("the same entry resumes once the link is removed"),
    );
    assert_eq!(fs::read(&mirror).unwrap(), bytes);

    // league/ itself is a link to a real directory.
    let (root, proof) = interrupted_store(&scratch, "linked-parent");
    stage_league_snapshot(&root, 0);
    let league = root.join("league");
    let real = root.join("league-real");
    fs::rename(&league, &real).unwrap();
    link_directory(&league, &real);
    refused(&root, with_proof(l3(&root, 2), &proof));
    assert!(root.join("pending/update-0001/partial").is_dir());
    assert!(!root.join("resumes").exists());
    unlink_directory(&league);
    fs::rename(&real, &league).unwrap();
    drop(
        TrainingDriver::open(with_proof(l3(&root, 2), &proof), rows(), 1234)
            .expect("the same entry resumes once league/ is a directory again"),
    );
}

/// Round 3 finding 2: a new ledger name is resolved against the records on
/// disk and the planned copies. With only `stop-0001.json` in the ledger, for
/// another stop, D8's roll-forward of a committed stop (residual 1) takes the
/// free `stop-0002.json` and refuses as before, instead of refusing on the
/// occupied name after the batch was renamed.
#[test]
fn a_new_stop_never_targets_an_occupied_ledger_name() {
    let scratch = Scratch::new("ledger-gap");
    let root = scratch.join("b1");
    let d8 = |root: &Path| config(root, 2, HostLossPolicy::AbandonTouchedBatch);
    drop(publish(d8(&root), &natural(), 2));
    let batch = root.join("pending/update-0001");
    fs::create_dir_all(root.join("pending")).unwrap();
    fs::rename(root.join("updates/update-0001"), &batch).unwrap();
    let stop = json_bytes(&tripwire_stop(1)).unwrap();
    commit_file(&batch, "stop.json", &stop);
    fs::write(root.join(MARKER), b"null\n").unwrap();
    fs::create_dir_all(root.join("stops")).unwrap();
    let other = json_bytes(&tripwire_stop(7)).unwrap();
    fs::write(root.join("stops/stop-0001.json"), &other).unwrap();
    assert_eq!(
        TrainingDriver::open(d8(&root), rows(), 1234).err(),
        Some(TrainingDriverError::StoppedWithoutResolution)
    );
    assert_eq!(fs::read(root.join("stops/stop-0001.json")).unwrap(), other);
    assert_eq!(fs::read(root.join("stops/stop-0002.json")).unwrap(), stop);
    assert!(root.join("updates/update-0001/stop.json").is_file());
}

/// Round 3 finding 3: durable receipts are validated under the lock on every
/// branch. After a resume and a clean close, a truncated receipt refuses a
/// clean open, and an unneeded proof, before any repair or marker write.
#[test]
fn receipts_are_validated_on_every_open_branch() {
    let scratch = Scratch::new("receipt-branches");
    let (root, proof) = interrupted_store(&scratch, "b1");
    drop(publish(with_proof(l3(&root, 2), &proof), &natural(), 2));
    assert!(
        !root.join(MARKER).exists(),
        "a clean close removes the marker"
    );
    let receipt = root.join(format!("resumes/entry-{:020}.json", proof.entry_seq));
    let bytes = fs::read(&receipt).unwrap();
    fs::write(&receipt, &bytes[..bytes.len() / 2]).unwrap();
    let error = refused(&root, l3(&root, 2));
    assert!(
        matches!(error, TrainingDriverError::Damaged(_)),
        "{error:?}"
    );
    let error = refused(&root, with_proof(l3(&root, 2), &proof));
    assert!(
        matches!(error, TrainingDriverError::Damaged(_)),
        "{error:?}"
    );
}

/// Round 3 finding 4: a read-only open never writes. A completed gated
/// builder whose gate-pin.json is missing is refused when opened as a pick
/// phase's predecessor, instead of having the file published.
#[test]
fn a_read_only_open_never_writes() {
    let scratch = Scratch::new("read-only");
    let root = scratch.join("b1");
    let gated = |root: &Path| {
        let mut config = config(root, 1, HostLossPolicy::AbandonTouchedBatch);
        config.pilot.switch = Some(PilotSwitch {
            update: 0,
            gate: Some(pin()),
        });
        config
    };
    drop(publish(gated(&root), &natural(), 1));
    fs::remove_file(root.join("gate-pin.json")).unwrap();
    let mut read_only = gated(&root);
    read_only.open_intent = OpenIntent::ReadCompletedBuilder;
    let error = refused(&root, read_only);
    assert!(
        matches!(error, TrainingDriverError::Damaged(_)),
        "{error:?}"
    );
    assert!(!root.join("gate-pin.json").exists());
}

/// Round 3 finding 5: pod diagnostics are optional. With the diagnostics
/// directory of the batch blocked by a file, a v3 batch whose first attempt
/// panicked still publishes, its hashed records still reduced.
#[test]
fn a_failed_pod_diagnostic_never_changes_the_batch_outcome() {
    let scratch = Scratch::new("optional-diagnostics");
    let root = scratch.join("b1");
    let local = scratch.0.file_name().unwrap().to_str().unwrap().to_owned();
    let message = format!("failed to read {}", scratch.join("secret").display());
    let mut driver = TrainingDriver::open(
        v3(config(&root, 1, HostLossPolicy::AbandonTouchedBatch)),
        rows(),
        1234,
    )
    .unwrap();
    fs::create_dir_all(root.join("diagnostics")).unwrap();
    fs::write(root.join("diagnostics/update-0000"), b"blocks the sidecar").unwrap();
    let pilot = Provider(Arc::new(HaltOnce(
        AtomicBool::new(false),
        GameEnd::Panic { message },
    )));
    assert_eq!(
        driver.run_next_update(&pool(), &pilot),
        Ok(RunOutcome::Published { update: 0 })
    );
    drop(driver);
    assert!(!root.join("stops").exists());
    assert!(files_containing(&root.join("updates"), &local).is_empty());
}

/// A `stop-<not UTF-8>.json` name: invalid UTF-8 on Unix, an unpaired
/// surrogate on Windows.
fn non_utf8_stop_name() -> std::ffi::OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(b"stop-\xff.json").to_owned()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let mut wide: Vec<u16> = "stop-".encode_utf16().collect();
        wide.push(0xD800);
        wide.extend(".json".encode_utf16());
        std::ffi::OsString::from_wide(&wide)
    }
}

/// Round 3 finding 6: in v3 a stop record's name must be exactly the
/// writer's, so `stop-00000.json` is damage; a D8 ledger keeps its earlier
/// listing exactly, skipping a name that is not UTF-8 instead of rebuilding a
/// path from it, so an otherwise good reopen still opens.
#[test]
fn stop_names_round_trip_in_v3_and_d8_keeps_its_listing() {
    let scratch = Scratch::new("stop-names");
    let root = scratch.join("v3");
    let make = || v3(config(&root, 1, HostLossPolicy::AbandonTouchedBatch));
    let mut driver = TrainingDriver::open(make(), rows(), 1234).unwrap();
    fs::create_dir(root.join("watchdog")).unwrap();
    fs::write(root.join("watchdog/update-0000.json"), b"conflicting").unwrap();
    driver
        .run_next_update(&pool(), &Provider(Arc::new(WatchdogOnce::default())))
        .unwrap_err();
    drop(driver);
    let record = fs::read(root.join("stops/stop-0000.json")).unwrap();
    fs::write(root.join("stops/stop-00000.json"), &record).unwrap();
    let error = refused(&root, make());
    assert!(
        matches!(error, TrainingDriverError::Damaged(_)),
        "{error:?}"
    );

    let root = scratch.join("d8");
    drop(publish(
        config(&root, 2, HostLossPolicy::AbandonTouchedBatch),
        &natural(),
        1,
    ));
    fs::create_dir(root.join("stops")).unwrap();
    let stray = root.join("stops").join(non_utf8_stop_name());
    fs::write(&stray, b"{}").unwrap();
    assert!(stop_paths(&root).unwrap().is_empty());
    drop(
        TrainingDriver::open(
            config(&root, 2, HostLossPolicy::AbandonTouchedBatch),
            rows(),
            1234,
        )
        .expect("D8 skips a name that is not UTF-8, as before"),
    );
    assert!(stray.exists());
}

/// Round 3 finding 7: a stored head checkpoint whose own state digest is
/// wrong (its commit pins the changed bytes) is store damage, as round 1's
/// plan reported it, refused before the receipt.
#[test]
fn a_stored_checkpoint_that_fails_validation_is_damage() {
    let scratch = Scratch::new("checkpoint-damage");
    let (root, proof) = interrupted_store(&scratch, "b1");
    let update = root.join("updates/update-0000");
    let mut checkpoint: Value =
        serde_json::from_slice(&fs::read(update.join("checkpoint.json")).unwrap()).unwrap();
    checkpoint["state_sha256"] = Value::from("00".repeat(32));
    let mut bytes = serde_json::to_vec_pretty(&checkpoint).unwrap();
    bytes.push(b'\n');
    commit_file(&update, "checkpoint.json", &bytes);
    let error = refused(&root, with_proof(l3(&root, 2), &proof));
    assert!(
        matches!(&error, TrainingDriverError::Damaged(message) if message.contains("state digest")),
        "{error:?}"
    );
}

/// Round 3 (PR CI at 0470504cc): main's refusal order. As in the eternal
/// kill-recovery test, a published update's committed stop is rewritten with
/// extra whitespace and its ledger copy torn, and the run is reopened with a
/// plan that differs from the saved one. D8 rolls the stop forward (the
/// ledger copy restored byte for byte) and refuses on the stop before the
/// run-pin, plan and tripwire-mode comparison; L3 refuses on the stop,
/// read-only, also before that comparison.
#[test]
fn a_stopped_run_refuses_on_its_stop_before_the_plan_comparison() {
    for policy in [
        HostLossPolicy::AbandonTouchedBatch,
        HostLossPolicy::ReplayInterruptedBatch,
    ] {
        let scratch = Scratch::new("stop-order");
        let root = scratch.join("b1");
        drop(publish(config(&root, 2, policy), &natural(), 2));
        let mut stop = json_bytes(&tripwire_stop(1)).unwrap();
        stop.extend_from_slice(b"  \n");
        commit_file(&root.join("updates/update-0001"), "stop.json", &stop);
        fs::create_dir_all(root.join("stops")).unwrap();
        fs::write(root.join("stops/stop-0000.json"), b"{").unwrap();
        // A plan that differs from the saved one: three updates, not two.
        let changed = config(&root, 3, policy);
        assert_eq!(
            TrainingDriver::open(changed, rows(), 1234).err(),
            Some(TrainingDriverError::StoppedWithoutResolution),
            "{policy:?}"
        );
        let ledger = fs::read(root.join("stops/stop-0000.json")).unwrap();
        if policy == HostLossPolicy::AbandonTouchedBatch {
            assert_eq!(ledger, stop);
        } else {
            assert_eq!(ledger, b"{");
        }
    }
}

// ---- Round 4 (review of ddf84df52) ----

/// Round 4 item 5: durable receipts are validated in sorted name order, so
/// the first error is the same on every filesystem. `_stray` sorts before
/// `a-stray` by name; NTFS lists `a-stray` first (it orders names by their
/// upper case, and `A` sorts before `_`), and so does a directory listed in
/// creation order.
#[test]
fn receipts_are_validated_in_sorted_name_order() {
    let scratch = Scratch::new("receipt-order");
    let root = scratch.join("b1");
    let d8 = |root: &Path| config(root, 1, HostLossPolicy::AbandonTouchedBatch);
    drop(publish(d8(&root), &natural(), 1));
    fs::create_dir(root.join("resumes")).unwrap();
    for name in ["a-stray", "_stray"] {
        fs::write(root.join("resumes").join(name), b"{}").unwrap();
    }
    assert_eq!(
        refused(&root, d8(&root)),
        damaged("resumes/ holds an unexpected entry: _stray")
    );
}

/// Round 4 item 4: on `open_from_initial_checkpoint`, a stored initial
/// checkpoint whose own state digest is wrong is store damage, like every
/// other stored checkpoint, and nothing is written.
#[test]
fn a_stored_initial_checkpoint_that_fails_validation_is_damage() {
    let scratch = Scratch::new("initial-damage");
    let d8 = |root: &Path| config(root, 1, HostLossPolicy::AbandonTouchedBatch);
    let reference = scratch.join("reference");
    drop(TrainingDriver::open(d8(&reference), rows(), 1234).unwrap());
    let source: Checkpoint = read_json(&reference.join("initial/checkpoint.json")).unwrap();
    let root = scratch.join("b1");
    let open = || {
        TrainingDriver::open_from_initial_checkpoint(
            d8(&root),
            rows(),
            &source,
            &source.state_sha256,
        )
    };
    drop(open().unwrap());
    let path = root.join("initial/checkpoint.json");
    let mut stored: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    stored["state_sha256"] = Value::from("00".repeat(32));
    let mut bytes = serde_json::to_vec_pretty(&stored).unwrap();
    bytes.push(b'\n');
    fs::write(&path, bytes).unwrap();
    let before = tree(&root);
    let error = open().err().expect("the open is refused");
    assert!(
        matches!(&error, TrainingDriverError::Damaged(message) if message.contains("state digest")),
        "{error:?}"
    );
    assert_eq!(tree(&root), before);
}

/// Round 4 item 3: two D8 spellings of one batch (`update-0001` and
/// `update-1`) stage the same committed stop, and the ledger holds a torn
/// record. The first copy repairs the torn record; the second resolves to
/// that planned repair by batch and stop kind, so the ledger keeps one record
/// for the stop instead of gaining a duplicate.
#[test]
fn ledger_lookups_see_every_planned_ledger_write() {
    let scratch = Scratch::new("ledger-resolution");
    let root = scratch.join("b1");
    let d8 = |root: &Path| config(root, 2, HostLossPolicy::AbandonTouchedBatch);
    drop(publish(d8(&root), &natural(), 2));
    let batch = root.join("pending/update-0001");
    fs::create_dir_all(root.join("pending")).unwrap();
    fs::rename(root.join("updates/update-0001"), &batch).unwrap();
    let stop = json_bytes(&tripwire_stop(1)).unwrap();
    commit_file(&batch, "stop.json", &stop);
    copy_tree(&batch, &root.join("pending/update-1"));
    fs::write(root.join(MARKER), b"null\n").unwrap();
    fs::create_dir_all(root.join("stops")).unwrap();
    fs::write(root.join("stops/stop-0000.json"), b"{").unwrap();
    assert_eq!(
        TrainingDriver::open(d8(&root), rows(), 1234).err(),
        Some(TrainingDriverError::StoppedWithoutResolution)
    );
    let ledger: Vec<_> = fs::read_dir(root.join("stops"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(ledger, ["stop-0000.json"]);
    assert_eq!(fs::read(root.join("stops/stop-0000.json")).unwrap(), stop);
}

/// A directory link at `link` whose target no longer exists.
fn dangling_link(scratch: &Scratch, link: &Path, name: &str) {
    let target = scratch.join(name);
    fs::create_dir(&target).unwrap();
    link_directory(link, &target);
    fs::remove_dir(&target).unwrap();
}

/// The error names the link `name` (under the run root) as damage.
fn assert_link(error: &TrainingDriverError, name: &str) {
    assert!(
        matches!(error, TrainingDriverError::Damaged(message)
            if message.replace('\\', "/").ends_with(&format!("holds a link: {name}"))),
        "{error:?}"
    );
}

/// Round 4 item 1: a store holds no links, at any level. Each link is
/// refused as damage, named, before any receipt, discard, rename or other
/// write, and the same open succeeds once the link is gone: a dangling
/// marker beside an interrupted batch (finding 2), a dangling link at a
/// committed pending batch's rename destination (finding 3), a dangling
/// pilot_path/ (finding 4), and a link inside a published batch on a clean
/// reopen. A pilot_path/ that is a file, not a link, is refused by the
/// plan's parent check, also before the receipt.
#[test]
fn a_link_anywhere_in_a_store_is_damage() {
    let scratch = Scratch::new("links");

    // Finding 2: the marker is a dangling link.
    let (root, proof) = interrupted_store(&scratch, "marker");
    let marker = root.join(MARKER);
    fs::remove_file(&marker).unwrap();
    dangling_link(&scratch, &marker, "marker-target");
    assert_link(&refused(&root, with_proof(l3(&root, 2), &proof)), MARKER);
    assert!(!root.join("resumes").exists());
    unlink_directory(&marker);
    fs::write(&marker, b"null\n").unwrap();
    drop(
        TrainingDriver::open(with_proof(l3(&root, 2), &proof), rows(), 1234)
            .expect("the same entry resumes once the link is gone"),
    );

    // Finding 3: a committed pending batch's destination is a dangling link.
    let root = scratch.join("destination");
    drop(publish(l3(&root, 2), &natural(), 2));
    fs::create_dir_all(root.join("pending")).unwrap();
    let destination = root.join("updates/update-0001");
    fs::rename(&destination, root.join("pending/update-0001")).unwrap();
    fs::write(root.join(MARKER), b"null\n").unwrap();
    let mut records = Records::new(&scratch.join("destination-records"));
    let seq = records.append(2);
    let proof = records.proof(seq);
    dangling_link(&scratch, &destination, "destination-target");
    assert_link(
        &refused(&root, with_proof(l3(&root, 2), &proof)),
        "updates/update-0001",
    );
    assert!(!root.join("resumes").exists());
    unlink_directory(&destination);
    drop(
        TrainingDriver::open(with_proof(l3(&root, 2), &proof), rows(), 1234)
            .expect("the same entry resumes once the link is gone"),
    );
    assert!(destination.join("commit.json").is_file());

    // Finding 4: pilot_path/ is a dangling link, or a file, in a sampled run.
    let sampled = |root: &Path| {
        let mut config = l3(root, 2);
        config.pilot_sample_denom = 16;
        config
    };
    let reference = scratch.join("sampled");
    drop(publish(
        sampled(&reference),
        &Provider(Arc::new(Sampled)),
        1,
    ));
    let mut records = Records::new(&scratch.join("sampled-records"));
    let seq = records.append(1);
    let proof = records.proof(seq);
    for linked in [true, false] {
        let root = scratch.join(if linked { "pilot-link" } else { "pilot-file" });
        copy_tree(&reference, &root);
        interrupt(&root, 1);
        let mirrors = root.join("pilot_path");
        fs::remove_dir_all(&mirrors).unwrap();
        if linked {
            dangling_link(&scratch, &mirrors, "pilot-target");
            assert_link(
                &refused(&root, with_proof(sampled(&root), &proof)),
                "pilot_path",
            );
            unlink_directory(&mirrors);
        } else {
            fs::write(&mirrors, b"not a directory").unwrap();
            refused(&root, with_proof(sampled(&root), &proof));
            fs::remove_file(&mirrors).unwrap();
        }
        assert!(root.join("pending/update-0001/partial").is_dir());
        assert!(!root.join("resumes").exists());
        drop(
            TrainingDriver::open(with_proof(sampled(&root), &proof), rows(), 1234)
                .expect("the same entry resumes once pilot_path/ is gone"),
        );
        assert!(mirrors.join("update-0000.json").is_file());
    }

    // A link inside a published batch, on a clean reopen.
    let root = scratch.join("nested");
    let d8 = |root: &Path| config(root, 1, HostLossPolicy::AbandonTouchedBatch);
    drop(publish(d8(&root), &natural(), 1));
    let target = scratch.join("nested-target");
    fs::create_dir(&target).unwrap();
    let nested = root.join("updates/update-0000/extra");
    link_directory(&nested, &target);
    assert_link(&refused(&root, d8(&root)), "updates/update-0000/extra");
    unlink_directory(&nested);
    drop(TrainingDriver::open(d8(&root), rows(), 1234).expect("reopens once the link is gone"));
}

/// A pick-phase run `test/k1` of `updates` updates under `policy`.
fn pick_config(root: &Path, updates: u64, policy: HostLossPolicy) -> RunConfig {
    let mut config = config(root, updates, policy);
    config.run = "k1".to_owned();
    config.segment = Segment::PickPhase;
    config.train_sets = Segment::PickPhase.train_sets();
    config
}

/// Round 4 item 2 (finding 1): a prepared pick phase classifies its stop
/// first. Its last update's committed stop is rewritten with extra
/// whitespace and its ledger copy torn, and `open_existing_pick_phase`
/// reopens it with a changed update range. D8 rolls the stop forward (the
/// ledger copy restored byte for byte) and refuses on it; L3 refuses on it
/// read-only. Neither reaches the boundary journal's plan comparison.
#[test]
fn a_stopped_pick_phase_refuses_on_its_stop_before_the_plan_comparison() {
    for policy in [
        HostLossPolicy::AbandonTouchedBatch,
        HostLossPolicy::ReplayInterruptedBatch,
    ] {
        let scratch = Scratch::new("pick-stop");
        let builder = publish(config(&scratch.join("b1"), 1, policy), &natural(), 1);
        let root = scratch.join("k1");
        let mut picks =
            TrainingDriver::start_pick_phase(&builder, pick_config(&root, 2, policy)).unwrap();
        for update in 0..2 {
            assert_eq!(
                picks.run_next_update(&pool(), &natural()),
                Ok(RunOutcome::Published { update })
            );
        }
        drop(picks);
        drop(builder);
        let mut stop = json_bytes(&tripwire_stop(1)).unwrap();
        stop.extend_from_slice(b"  \n");
        commit_file(&root.join("updates/update-0001"), "stop.json", &stop);
        fs::create_dir_all(root.join("stops")).unwrap();
        fs::write(root.join("stops/stop-0000.json"), b"{").unwrap();
        // A plan that differs from the staged one: three updates, not two.
        assert_eq!(
            TrainingDriver::open_existing_pick_phase(pick_config(&root, 3, policy), rows()).err(),
            Some(TrainingDriverError::StoppedWithoutResolution),
            "{policy:?}"
        );
        let ledger = fs::read(root.join("stops/stop-0000.json")).unwrap();
        if policy == HostLossPolicy::AbandonTouchedBatch {
            assert_eq!(ledger, stop);
        } else {
            assert_eq!(ledger, b"{");
        }
    }
}

/// Round 4 item 2 (finding 5): a stop refuses before any repair it does not
/// need. A clean D8 store with a ledger-only stop and a missing league mirror
/// is refused with no write. With a committed stop outstanding in pending
/// batch 1 instead, D8 finishes batch 1's publication only (its rename and
/// its ledger copy) and refuses, and batch 0's missing mirror stays missing.
/// A committed pending batch whose stop is in the ledger (main's I/O stop
/// during publication) still has its publication finished before the
/// refusal, as on main.
#[test]
fn a_stop_refuses_before_any_unrelated_repair() {
    let scratch = Scratch::new("stop-first");
    let d8 = |root: &Path| config(root, 2, HostLossPolicy::AbandonTouchedBatch);
    let stage_pending = |root: &Path| {
        let batch = root.join("pending/update-0001");
        fs::create_dir_all(root.join("pending")).unwrap();
        fs::rename(root.join("updates/update-0001"), &batch).unwrap();
        batch
    };

    // Ledger-only: nothing is outstanding.
    let root = scratch.join("ledger-only");
    drop(publish(d8(&root), &natural(), 2));
    let (mirror, _) = stage_league_snapshot(&root, 0);
    assert!(!mirror.exists());
    fs::create_dir_all(root.join("stops")).unwrap();
    let ledgered = json_bytes(&tripwire_stop(2)).unwrap();
    fs::write(root.join("stops/stop-0000.json"), &ledgered).unwrap();
    assert_eq!(
        refused(&root, d8(&root)),
        TrainingDriverError::StoppedWithoutResolution
    );
    assert!(!mirror.exists());

    // A committed stop outstanding in pending batch 1.
    let root = scratch.join("outstanding");
    drop(publish(d8(&root), &natural(), 2));
    let (mirror, _) = stage_league_snapshot(&root, 0);
    let batch = stage_pending(&root);
    let stop = json_bytes(&tripwire_stop(1)).unwrap();
    commit_file(&batch, "stop.json", &stop);
    fs::write(root.join(MARKER), b"null\n").unwrap();
    assert_eq!(
        TrainingDriver::open(d8(&root), rows(), 1234).err(),
        Some(TrainingDriverError::StoppedWithoutResolution)
    );
    assert!(!batch.exists());
    assert!(root.join("updates/update-0001/stop.json").is_file());
    assert_eq!(fs::read(root.join("stops/stop-0000.json")).unwrap(), stop);
    assert!(!mirror.exists(), "batch 0's mirror is no part of batch 1");

    // A committed pending batch whose publication logged its stop.
    let root = scratch.join("ledgered");
    drop(publish(d8(&root), &natural(), 2));
    let batch = stage_pending(&root);
    let mut io_stop = tripwire_stop(1);
    io_stop.kind = "io_error".to_owned();
    io_stop.firing = None;
    fs::create_dir_all(root.join("stops")).unwrap();
    fs::write(
        root.join("stops/stop-0000.json"),
        json_bytes(&io_stop).unwrap(),
    )
    .unwrap();
    assert_eq!(
        TrainingDriver::open(d8(&root), rows(), 1234).err(),
        Some(TrainingDriverError::StoppedWithoutResolution)
    );
    assert!(!batch.exists());
    assert!(root.join("updates/update-0001/commit.json").is_file());
}

// ---- Round 5 (review of 66b841807) ----

/// Round 5 item 1: D8 never deletes an intact stopped batch. A valid pending
/// copy of batch 1 pins a stop, and the published copy has the same commit
/// but has lost its stop.json. Dropping the pending copy would lose the only
/// intact one, so both copies are kept and the open is refused as damage,
/// with nothing written.
#[test]
fn a_damaged_published_copy_never_replaces_its_pending_copy() {
    let scratch = Scratch::new("intact-stop");
    let root = scratch.join("b1");
    let d8 = |root: &Path| config(root, 2, HostLossPolicy::AbandonTouchedBatch);
    drop(publish(d8(&root), &natural(), 2));
    let published = root.join("updates/update-0001");
    commit_file(
        &published,
        "stop.json",
        &json_bytes(&tripwire_stop(1)).unwrap(),
    );
    let pending = root.join("pending/update-0001");
    copy_tree(&published, &pending);
    fs::remove_file(published.join("stop.json")).unwrap();
    fs::write(root.join(MARKER), b"null\n").unwrap();
    let error = refused(&root, d8(&root));
    assert!(
        matches!(&error, TrainingDriverError::Damaged(message) if message.contains("batch 1")),
        "{error:?}"
    );
    assert!(pending.join("stop.json").is_file());
}

/// Round 5 item 3: two published D8 spellings of batch 1 (`update-0001` and
/// `update-1`) commit stops of the same kind with different bytes, and the
/// ledger holds the first. The open is refused as damage before any repair:
/// the ledger record is not replaced, and both copies are kept.
#[test]
fn conflicting_committed_stop_copies_are_damage() {
    let scratch = Scratch::new("stop-aliases");
    let root = scratch.join("b1");
    let d8 = |root: &Path| config(root, 2, HostLossPolicy::AbandonTouchedBatch);
    drop(publish(d8(&root), &natural(), 2));
    let first = json_bytes(&tripwire_stop(1)).unwrap();
    let mut second = first.clone();
    second.extend_from_slice(b"  ");
    let spelling = root.join("updates/update-0001");
    commit_file(&spelling, "stop.json", &first);
    let alias = root.join("updates/update-1");
    copy_tree(&spelling, &alias);
    commit_file(&alias, "stop.json", &second);
    fs::create_dir_all(root.join("stops")).unwrap();
    fs::write(root.join("stops/stop-0000.json"), &first).unwrap();
    let error = refused(&root, d8(&root));
    assert!(
        matches!(&error, TrainingDriverError::Damaged(message) if message.contains("different")),
        "{error:?}"
    );
}

/// Round 5 item 2: no link is followed before the inventory.
/// - A run root that is a link is refused, and no lock is created through it.
/// - A runner.lock that is a dangling link is damage, and nothing is created
///   at its target.
/// - A prepared pick phase's journal that is a dangling link is damage, not
///   a read error; a missing journal is still refused as before, and the
///   journal is read under the lock once it is back.
/// - A completed builder's run.json that is a dangling link is damage to its
///   read-only preflight.
#[test]
fn no_link_is_followed_before_the_inventory() {
    let scratch = Scratch::new("bootstrap-links");
    let d8 = |root: &Path, updates: u64| config(root, updates, HostLossPolicy::AbandonTouchedBatch);

    // A linked run root.
    let real = scratch.join("real");
    fs::create_dir(&real).unwrap();
    let root = scratch.join("linked");
    link_directory(&root, &real);
    let error = TrainingDriver::open(d8(&root, 1), rows(), 1234)
        .err()
        .expect("a linked run root is refused");
    assert_eq!(error, damaged("the run root is a link"));
    assert!(
        fs::read_dir(&real).unwrap().next().is_none(),
        "nothing is created through the link"
    );
    unlink_directory(&root);

    // runner.lock is a dangling link.
    let root = scratch.join("lock");
    drop(publish(d8(&root, 1), &natural(), 1));
    let lock = root.join("runner.lock");
    fs::remove_file(&lock).unwrap();
    let target = scratch.join("lock-target");
    fs::create_dir(&target).unwrap();
    link_directory(&lock, &target);
    fs::remove_dir(&target).unwrap();
    assert_link(&refused(&root, d8(&root, 1)), "runner.lock");
    assert!(!target.exists(), "nothing is created at the link's target");

    // A prepared pick phase's journal is a dangling link, then missing.
    let builder = publish(d8(&scratch.join("b1"), 1), &natural(), 1);
    let pick = scratch.join("k1");
    let prepare = || pick_config(&pick, 1, HostLossPolicy::AbandonTouchedBatch);
    drop(TrainingDriver::start_pick_phase(&builder, prepare()).unwrap());
    drop(builder);
    let journal = pick.join("pick-boundary.json");
    let staged = fs::read(&journal).unwrap();
    fs::remove_file(&journal).unwrap();
    dangling_link(&scratch, &journal, "journal-target");
    let before = tree(&pick);
    let error = TrainingDriver::open_existing_pick_phase(prepare(), rows())
        .err()
        .expect("a linked journal is refused");
    assert_link(&error, "pick-boundary.json");
    assert_eq!(tree(&pick), before);
    unlink_directory(&journal);
    let error = TrainingDriver::open_existing_pick_phase(prepare(), rows())
        .err()
        .expect("a missing journal is refused");
    assert!(matches!(error, TrainingDriverError::Io(_)), "{error:?}");
    fs::write(&journal, staged).unwrap();
    drop(
        TrainingDriver::open_existing_pick_phase(prepare(), rows())
            .expect("the prepared pick phase reopens with its journal"),
    );

    // A completed builder's run.json is a dangling link.
    let root = scratch.join("b2");
    drop(publish(d8(&root, 1), &natural(), 1));
    let run = root.join("run.json");
    fs::remove_file(&run).unwrap();
    dangling_link(&scratch, &run, "run-target");
    let mut read_only = d8(&root, 1);
    read_only.open_intent = OpenIntent::ReadCompletedBuilder;
    assert_link(&refused(&root, read_only), "run.json");
}

/// Round 5 item 4: staging debris never fails a publication after the
/// receipt is durable. A resume finds no marker beside its interrupted
/// batch, and marker staging debris holds this process's staging names for
/// the next 4,096 sequence numbers (as debris left under a reused process id
/// would). The publisher skips each taken name, so the resume succeeds and
/// the debris is left as it was.
#[test]
fn staging_debris_never_fails_a_publication() {
    let scratch = Scratch::new("stage-debris");
    let (root, proof) = interrupted_store(&scratch, "b1");
    fs::remove_file(root.join(MARKER)).unwrap();
    let pid = std::process::id();
    let next = TEMP_FILE_SEQ.load(Ordering::Relaxed);
    let debris: Vec<PathBuf> = (next..next + 4096)
        .map(|seq| root.join(format!(".{MARKER}.tmp-{pid}-{seq}")))
        .collect();
    for path in &debris {
        fs::write(path, b"debris").unwrap();
    }
    let mut resumed = TrainingDriver::open(with_proof(l3(&root, 2), &proof), rows(), 1234)
        .expect("a taken staging name is skipped, not fatal");
    assert_eq!(
        resumed.run_next_update(&pool(), &natural()),
        Ok(RunOutcome::Published { update: 1 })
    );
    drop(resumed);
    assert!(debris
        .iter()
        .all(|path| fs::read(path).unwrap() == b"debris"));
}

// ---- Round 6 (review of 2081d5d3c) ----

/// Round 6 item 2: a linked run root is refused however it is spelled. With
/// a trailing separator or a terminal `.` the link check still sees the root
/// entry itself (on Linux such a lookup used to resolve the link and let the
/// lock be created inside its target), and nothing is created through it.
#[test]
fn a_linked_run_root_is_refused_however_it_is_spelled() {
    let scratch = Scratch::new("root-spelling");
    let real = scratch.join("real");
    fs::create_dir(&real).unwrap();
    let link = scratch.join("linked");
    link_directory(&link, &real);
    for spelled in [link.join(""), link.join(".")] {
        let error = TrainingDriver::open(
            config(&spelled, 1, HostLossPolicy::AbandonTouchedBatch),
            rows(),
            1234,
        )
        .err()
        .expect("a linked run root is refused");
        assert_eq!(
            error,
            damaged("the run root is a link"),
            "{}",
            spelled.display()
        );
        assert!(
            fs::read_dir(&real).unwrap().next().is_none(),
            "nothing is created through {}",
            spelled.display()
        );
    }
    unlink_directory(&link);
}

/// Round 6 item 3: in the stop scan and in duplicate validation, a missing
/// required file or invalid stored content is damage, not an I/O or
/// configuration error, and the open writes nothing. Three D8 stores:
/// - a published stop that does not parse (its commit pins those bytes);
/// - a valid pending stop beside a published copy of the same batch whose
///   commit.json is gone (the stop scan reads it);
/// - the same, with the published copy's stop.json gone too (duplicate
///   validation reads it).
#[test]
fn stored_damage_in_the_stop_scan_is_damage() {
    let scratch = Scratch::new("stop-damage");
    let d8 = |root: &Path| config(root, 2, HostLossPolicy::AbandonTouchedBatch);
    let stopped = |name: &str| {
        let root = scratch.join(name);
        drop(publish(d8(&root), &natural(), 2));
        root
    };

    let root = stopped("malformed");
    commit_file(&root.join("updates/update-0001"), "stop.json", b"{");
    let error = refused(&root, d8(&root));
    assert!(
        matches!(error, TrainingDriverError::Damaged(_)),
        "{error:?}"
    );

    for lost_stop in [false, true] {
        let root = stopped(if lost_stop { "no-copy" } else { "no-manifest" });
        let published = root.join("updates/update-0001");
        commit_file(
            &published,
            "stop.json",
            &json_bytes(&tripwire_stop(1)).unwrap(),
        );
        copy_tree(&published, &root.join("pending/update-0001"));
        fs::remove_file(published.join("commit.json")).unwrap();
        if lost_stop {
            fs::remove_file(published.join("stop.json")).unwrap();
        }
        let error = refused(&root, d8(&root));
        assert!(
            matches!(error, TrainingDriverError::Damaged(_)),
            "lost_stop={lost_stop}: {error:?}"
        );
        assert!(root.join("pending/update-0001/stop.json").is_file());
    }
}

// ---- Round 7 (review of 03ee16219) ----

/// Removes a directory when dropped, panicking or not.
#[cfg(windows)]
struct RemoveOnDrop(PathBuf);

#[cfg(windows)]
impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Round 7: a run root whose last component looks like a drive
/// (`<scratch>\runs\N:<name>`, with N the scratch's own drive) keeps its own
/// spelling. Rebuilding the root from its components used to turn it into
/// the drive-relative `N:<name>`, so the lock, and then a whole fresh store,
/// landed under that drive's current directory instead. Whatever the open
/// makes of the supplied root, it never touches that other place.
#[cfg(windows)]
#[test]
fn a_drive_like_root_component_never_redirects_the_store() {
    static ID: AtomicUsize = AtomicUsize::new(0);
    let scratch = Scratch::new("drive-component");
    let Some(drive) = scratch
        .0
        .to_string_lossy()
        .chars()
        .next()
        .filter(char::is_ascii_alphabetic)
    else {
        return;
    };
    let component = format!(
        "{drive}:i1161-r7-{}-{}",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed)
    );
    let elsewhere = std::path::absolute(&component).unwrap();
    assert!(!elsewhere.exists(), "{}", elsewhere.display());
    let _cleanup = RemoveOnDrop(elsewhere.clone());
    // Spelled textually: joining `component` would itself replace the path.
    let mut spelled = scratch.join("runs").into_os_string();
    spelled.push("\\");
    spelled.push(&component);
    let root = PathBuf::from(spelled);
    drop(TrainingDriver::open(
        config(&root, 1, HostLossPolicy::AbandonTouchedBatch),
        rows(),
        1234,
    ));
    assert!(
        !elsewhere.exists(),
        "the store was redirected to {}",
        elsewhere.display()
    );
}

// ---- Round 8 (review of febd4fdbb) ----

/// Round 8: Windows takes a verbatim root literally, so `\\?\<store>/.` is
/// not the store `\\?\<store>`. The open refuses it as invalid before any
/// I/O, instead of trimming it into the existing store, which is left
/// exactly as it was.
#[cfg(windows)]
#[test]
fn an_ambiguous_verbatim_root_is_refused_not_trimmed() {
    let scratch = Scratch::new("verbatim-root");
    let store = std::path::absolute(scratch.join("b1")).unwrap();
    let d8 = |root: &Path| config(root, 1, HostLossPolicy::AbandonTouchedBatch);
    drop(publish(d8(&store), &natural(), 1));
    let mut spelled = std::ffi::OsString::from(r"\\?\");
    spelled.push(store.as_os_str());
    spelled.push("/.");
    let error = refused(&store, d8(Path::new(&spelled)));
    assert!(
        matches!(&error, TrainingDriverError::Invalid(message) if message.contains("verbatim")),
        "{error:?}"
    );
}

// ---- Round 9 (review of e692bde00) ----

/// Round 9: a device root is checked as text. In `\\.\<drive>:/<rest>`,
/// Rust reads `\\.\<drive>:` as the prefix and the `/` as its root
/// separator, and Windows normalises a device path, so this spelling names
/// an existing store. The open refuses it as invalid before any I/O, and
/// the store is left exactly as it was.
#[cfg(windows)]
#[test]
fn a_device_root_with_a_slash_is_refused() {
    let scratch = Scratch::new("device-root");
    let store = std::path::absolute(scratch.join("b1")).unwrap();
    let d8 = |root: &Path| config(root, 1, HostLossPolicy::AbandonTouchedBatch);
    drop(publish(d8(&store), &natural(), 1));
    let text = store.to_string_lossy().into_owned();
    let Some((drive, rest)) = text.split_once(":\\") else {
        return;
    };
    let spelled = format!(r"\\.\{drive}:/{rest}");
    let error = refused(&store, d8(Path::new(&spelled)));
    assert!(
        matches!(&error, TrainingDriverError::Invalid(message) if message.contains("verbatim")),
        "{spelled}: {error:?}"
    );
}

// ---- #1342 ----

/// By-name pods can't be stored: a run with v4 records is refused before it
/// has a store, and a by-name pilot before its batch starts. By then the
/// pause note is gone, as before any other failure of the batch.
#[test]
fn issue1342_closed_training_refuses_by_name_play() {
    struct ByName;
    impl GamePilot for ByName {
        fn hand_rule(&self) -> HandRule {
            HandRule::ByNameV2
        }

        fn play(&self, _: &AttemptSpec<'_>, _: &GameCaps) -> AttemptOutcome {
            panic!("a refused pilot was asked to play")
        }

        fn prepare_attempt(&self) -> Option<AttemptOutcome> {
            panic!("a refused pilot was asked to get ready")
        }
    }
    let refusal =
        || TrainingDriverError::Pod(refuse_by_name_storage([HandRule::ByNameV2]).unwrap_err());
    let scratch = Scratch::new("by-name");
    let root = scratch.join("b1");
    let mut v4 = l3(&root, 1);
    v4.interfaces = PodRecordVersion::V4.interfaces_str().to_owned();
    v4.pod_record_version = PodRecordVersion::V4;
    assert_eq!(refused(&scratch.0, v4), refusal());

    let mut driver = TrainingDriver::open(l3(&root, 1), rows(), 1234).unwrap();
    let before = tree(&root);
    fs::write(root.join("pause.json"), b"{}\n").unwrap();
    let cube = pool();
    assert_eq!(
        driver.run_next_update(&cube, &Provider(Arc::new(ByName))),
        Err(refusal())
    );
    assert_eq!(tree(&root), before);
    // The same run goes on with a pilot of the old rule.
    assert_eq!(
        driver.run_next_update(&cube, &natural()),
        Ok(RunOutcome::Published { update: 0 })
    );
}

// ---- #1890 ----

/// `Natural` with the other seat winning every game.
struct Reversed;

impl GamePilot for Reversed {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        let mut outcome = Natural.play(spec, caps);
        if let GameEnd::Natural { winner_seat, .. } = &mut outcome.end {
            *winner_seat = spec
                .seats
                .into_iter()
                .find(|seat| Some(*seat) != *winner_seat);
        }
        outcome
    }
}

fn receipt(root: &Path, update: u64) -> UpdateReceipt {
    let batch = root.join("updates").join(update_name(update));
    read_json(&batch.join("update.json")).unwrap()
}

/// Two histories of one plan, two of its three updates published: the same
/// starting state, and first updates that end in different states. Each
/// reopens by itself.
fn two_histories(scratch: &Scratch, plan: impl Fn(&Path) -> RunConfig) -> [PathBuf; 2] {
    let roots = [scratch.join("first"), scratch.join("second")];
    drop(publish(plan(&roots[0]), &natural(), 2));
    drop(publish(plan(&roots[1]), &Provider(Arc::new(Reversed)), 2));
    for root in &roots {
        let reopened = TrainingDriver::open(plan(root), rows(), 1234).unwrap();
        assert_eq!(reopened.next_update(), 2);
        assert_eq!(
            receipt(root, 1).before_state_sha256,
            receipt(root, 0).after_state_sha256
        );
    }
    let [first, second] = [receipt(&roots[0], 0), receipt(&roots[1], 0)];
    assert_eq!(first.before_state_sha256, second.before_state_sha256);
    assert_ne!(first.after_state_sha256, second.after_state_sha256);
    roots
}

/// Replaces update 0 of `root` with the whole update 0 of `other`, whose
/// commit is valid by itself.
fn splice(root: &Path, other: &Path) {
    let update = root.join("updates/update-0000");
    fs::remove_dir_all(&update).unwrap();
    copy_tree(&other.join("updates/update-0000"), &update);
    assert!(read_commit(&update, 0, true, None).unwrap().is_some());
}

fn assert_two_histories(error: &TrainingDriverError) {
    assert!(
        matches!(error, TrainingDriverError::Damaged(message) if message.contains("updates 0 and 1 belong to different histories")),
        "{error:?}"
    );
}

/// Published updates of two histories are refused on a clean reopen without
/// writes, also when the earlier checkpoint was pruned. A matching history
/// with a pruned checkpoint still opens, and an older refusal still comes
/// first.
#[test]
fn issue1890_published_updates_of_two_histories_are_refused() {
    let scratch = Scratch::new("two-histories");
    let plan = |root: &Path| config(root, 3, HostLossPolicy::AbandonTouchedBatch);
    let [first, second] = two_histories(&scratch, plan);
    let root = scratch.join("spliced");
    copy_tree(&first, &root);
    splice(&root, &second);
    assert_two_histories(&refused(&root, plan(&root)));

    let checkpoint = second.join("updates/update-0000/checkpoint.json");
    prune_checkpoint(&checkpoint, "host-a").unwrap();
    let reopened = TrainingDriver::open(plan(&second), rows(), 1234).unwrap();
    assert_eq!(reopened.next_update(), 2);
    drop(reopened);
    splice(&root, &second);
    assert!(!root.join("updates/update-0000/checkpoint.json").exists());
    assert_two_histories(&refused(&root, plan(&root)));

    // With an active league snapshot missing too, that refusal is the one given.
    let head: Checkpoint = read_json(&root.join("updates/update-0001/checkpoint.json")).unwrap();
    fs::remove_file(root.join(&head.league[0].path)).unwrap();
    let error = refused(&root, plan(&root));
    assert!(
        matches!(&error, TrainingDriverError::Damaged(message) if message.contains("league snapshot is missing")),
        "{error:?}"
    );
}

/// A committed pending batch is compared as recovery would publish it. If it
/// does not follow the published update, the resume is refused before its
/// receipt, the rename and the removal of the interrupted batch. With the
/// matching update back in place, the same proof resumes the same store.
#[test]
fn issue1890_a_pending_commit_of_another_history_is_refused_before_recovery() {
    let scratch = Scratch::new("pending-history");
    let plan = |root: &Path| l3(root, 3);
    let [first, second] = two_histories(&scratch, plan);
    let root = scratch.join("spliced");
    copy_tree(&first, &root);
    interrupt(&root, 2);
    let pending = root.join("pending/update-0001");
    fs::rename(root.join("updates/update-0001"), &pending).unwrap();
    let mut records = Records::new(&scratch.0);
    let seq = records.append(2);
    let proof = records.proof(seq);

    splice(&root, &second);
    assert_two_histories(&refused(&root, with_proof(plan(&root), &proof)));
    assert!(pending.join("commit.json").is_file());
    assert!(root.join("pending/update-0002/partial").is_dir());
    assert!(!root.join("resumes").exists());

    splice(&root, &first);
    let resumed = TrainingDriver::open(with_proof(plan(&root), &proof), rows(), 1234)
        .expect("the same entry resumes the matching history");
    assert_eq!(resumed.next_update(), 2);
    assert!(root.join("updates/update-0001/commit.json").is_file());
    assert!(!root.join("pending/update-0002").exists());
}
