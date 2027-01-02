#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{CARD_DEFS, KERNEL_CARDDB_HASH};
use mtg_kernel::cube_draft_build_v1::card_index::{CardIndexV1, CubeTableSourceV1};
use mtg_kernel::cube_draft_build_v1::model::{
    training::fixture::{CAPPED_MEAN, DETERMINISTIC_HALT_MEAN, DROP_MEAN, UNLIMITED_MEAN},
    ModelCardRowsV1, ModelV1,
};
use mtg_kernel::cube_draft_v1::{basic_land_ids, game_seed, CubePool, GameCaps, GameEnd};
use mtg_kernel::cube_pilot_adapter_v1::{D9DecodingMode, D9PilotConfig};
use mtg_kernel::cube_pod_runner_v1::{
    attempt_seeds, pod_play_seed, watchdog_game_end, ATTEMPT_PROCESS_DEATH,
};
use mtg_kernel::cube_read_plan_v1::sha256_hex;
use mtg_kernel::cube_seat_v1::{AttemptOutcome, AttemptSpec, GamePilot, HandRule};
use mtg_kernel::cube_training_driver_v1::fixtures::{
    assert_snapshot_parameter_digests, run_two_action_part3, two_action_dropped_mean,
};
#[cfg(feature = "m5-driver-fixtures")]
use mtg_kernel::cube_training_driver_v1::PilotSchedule;
use mtg_kernel::cube_training_driver_v1::{
    check_stop_ledger, load_checkpoint_read_only_v1, prune_checkpoint, tripwire_games_for_test,
    CensusBaselineFiles, CensusBaselinePin, LineageSegment, OpenIntent, PilotPin, PilotProvider,
    PilotSelection, PilotSwitch, ResumeAuthorization, RunConfig, RunOutcome, Segment,
    TrainingDriver, TrainingDriverError, TripwireMode,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let sequence = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../target/cube-d6-tests")
            .join(format!("{label}-{}-{sequence}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create test root");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Shared validation-only fixture. The closure owns its temporary directory.
pub(super) fn hand_validation_fixture() -> (
    serde_json::Value,
    impl Fn(&[u8], Option<&str>) -> serde_json::Value,
) {
    use serde_json::{json, Value};
    use std::process::Command;
    let root = TempTestDir::new("hand-profile");
    let land = mtg_kernel::card_def::card_id_by_name("Island").unwrap();
    let lists = ["one", "two"].map(|label| {
        json!({
            "label": label, "mainboard": vec![land; 40], "sideboard": []
        })
    });
    let iterations = ["a", "b"].map(|id| {
        json!({"episodes": [{
            "opponent":{"kind":"current"},
            "episode": {
                "id":id, "seed":3, "starting_player":0, "learner_seat":1,
                "registered":lists, "selected":lists, "postboard":false,
                "max_physical_decisions":16384, "max_policy_steps":32768,
                "max_stack_objects":128, "deck_format":"limited40-v1", "opening":"london-v1",
                "priority_windows":["engine-windows-v1","engine-windows-v1"],
                "mulligan_modes":["learned","learned"], "flat_v9":true,
                "cube_flat_action_contract":true, "hand_knowledge_by_name_v2":true
            }
        }]})
    });
    let contract: Value = serde_json::from_str(include_str!(
        "../../../data/flat_policy_v9/feature_contract_v9.json"
    ))
    .unwrap();
    let doc = json!({
        "schema":"mtg-kernel-native-expanded-training-run/cube-hand-v2",
        "cube_hand_profile":"cube-hand/v2", "hand_knowledge_by_name_v2":true,
        "opponents":[], "iterations":iterations, "learning_rate":0.0001, "value_coefficient":0.5,
        "collection_workers":2, "preparation_workers":2,
        "training_math":"portable-math-v1", "record_envelope":"zstd1",
        "trajectory_format":"binary_v1", "max_trajectory_batch_mebibytes":4096,
        "max_prepared_tensor_mebibytes":4096,
        "max_non_natural_episode_fraction":0.0625,
        "encoder_refusal_voids":{
            "eligible_kinds":["Action(UnsupportedLegalAction)", "UnsupportedVisibleObservation"],
            "max_voided_slots_per_update":1, "max_retry_affected_slots_per_update":2,
            "max_run_void_fraction":0.005, "min_run_slots_for_fraction":2000
        },
        "loss_selection":{"kind":"gae_advantage_value_v1", "gamma":1.0, "lambda":0.9, "entropy_coefficient":0.0},
        "output_directory":root.join("never-created"),
        "initial_source":{
            "play_import":{"path":root.join("never-opened"),"sha256":"0".repeat(64)},
            "feature_transfer":{"expected_feature_contract_digest":contract["feature_contract_digest"],
                                "expected_feature_encoding_digest":contract["feature_encoding_digest"]},
            "checkpoint":null
        }
    });
    let validate_bytes = move |bytes: &[u8], error: Option<&str>| {
        let path = root.join("config.json");
        fs::write(&path, bytes).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_native_expanded_training_run_v1"))
            .arg("--validate-config")
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            error.is_none(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!root.join("never-created").exists());
        assert!(!root.join("never-opened").exists());
        if let Some(expected) = error {
            assert!(String::from_utf8_lossy(&output.stderr).contains(expected));
            assert!(output.stdout.is_empty());
            return Value::Null;
        }
        let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(receipt["config_sha256"], sha256_hex(bytes));
        assert_eq!(receipt["episode_count"], 2);
        assert_eq!(receipt["iterations"], 2);
        assert_eq!(receipt["native_execution"], false);
        assert_eq!(receipt["model_loaded"], false);
        assert_eq!(
            receipt["validation_scope"],
            "config-shape-and-registered-cards-only"
        );
        if receipt["schema"] == "phase1-native-expanded-config-validation/v1" {
            let expected = json!({
                "schema":"phase1-native-expanded-config-validation/v1",
                "config_sha256":sha256_hex(bytes), "iterations":2, "episode_count":2,
                "collection_workers":2,"preparation_workers":2, "runtime":receipt["runtime"],
                "validation_scope":"config-shape-and-registered-cards-only",
                "native_execution":false,"model_loaded":false
            });
            assert_eq!(output.stdout.as_slice(), format!("{expected}\n").as_bytes());
        }
        receipt
    };
    (doc, validate_bytes)
}

/// Exercise the trainer CLI itself. A mixed schedule must fail in the
/// validation-only path even when its malformed row is in a later iteration.
#[test]
fn issue1342_native_validation_requires_the_profile_before_play() {
    use serde_json::{json, Value};
    let (doc, validate_bytes) = hand_validation_fixture();
    let validate = |config: &Value| validate_bytes(&serde_json::to_vec(config).unwrap(), None);
    let checked = validate(&doc);
    assert_eq!(
        checked["schema"],
        "phase1-native-expanded-config-validation/cube-hand-v2"
    );
    let typed = |receipt: &Value| {
        let profile = &receipt["cube_hand"];
        assert_eq!(profile["cube_hand_profile"], "cube-hand/v2");
        assert_eq!(profile["hand_knowledge_by_name_v2"], true);
        assert_eq!(profile.as_object().unwrap().len(), 5);
        assert_eq!(profile["eternal_fixtures"], true);
        assert!(profile.get("card_semantics").unwrap().is_null());
        let hash = profile["run_config_sha256"].as_str().unwrap();
        assert_eq!(hash.len(), 64);
        assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));
        hash.to_string()
    };
    // Reverse the field order and add whitespace. The raw SHA changes,
    // while the run plan and the typed validation digest stay identical.
    let fields = doc
        .as_object()
        .unwrap()
        .iter()
        .rev()
        .map(|(k, v)| format!("  {k:?}: {v}"))
        .collect::<Vec<_>>();
    let pretty = format!("{{\n{}\n}}\n", fields.join(",\n"));
    let again = validate_bytes(pretty.as_bytes(), None);
    assert_ne!(checked["config_sha256"], again["config_sha256"]);
    assert_eq!(typed(&checked), typed(&again));
    let mut changed = doc.clone();
    changed["iterations"][0]["episodes"][0]["episode"]["seed"] = json!(4);
    assert_ne!(typed(&checked), typed(&validate(&changed)));

    let refuse = |config: &Value| {
        validate_bytes(
            &serde_json::to_vec(config).unwrap(),
            Some("Cube hand profile"),
        );
    };
    let mut mixed = doc.clone();
    for index in [1, 0] {
        mixed["iterations"][index]["episodes"][0]["episode"]
            .as_object_mut()
            .unwrap()
            .remove("hand_knowledge_by_name_v2");
        refuse(&mixed);
    }
    let mut stripped = doc;
    stripped
        .as_object_mut()
        .unwrap()
        .remove("cube_hand_profile");
    refuse(&stripped);

    mixed["schema"] = json!("mtg-kernel-native-expanded-training-run/v1");
    for key in ["cube_hand_profile", "hand_knowledge_by_name_v2"] {
        mixed.as_object_mut().unwrap().remove(key);
    }
    let legacy = validate(&mixed);
    assert_eq!(
        legacy["schema"],
        "phase1-native-expanded-config-validation/v1"
    );
    assert!(legacy.get("cube_hand").is_none());
}

fn pool() -> CubePool {
    CubePool::from_json_texts(
        include_str!("../../../data/cube_v1/mtgo_vintage_cube_20261007.json"),
        include_str!("../../../data/cube_v1/mtgo_vintage_cube_20261007_gaps.json"),
        Some(r#"{"cards": []}"#),
    )
    .expect("cube pool")
}

fn model_rows() -> Arc<ModelCardRowsV1> {
    let mut ids = pool().ids().to_vec();
    ids.extend(basic_land_ids().expect("basic ids"));
    ids.sort_unstable();
    ids.dedup();
    let len = ids.len();
    Arc::new(
        ModelCardRowsV1::with_registry_basics_v1(ids, 1, vec![0.0; len], 1, vec![0.0; len])
            .expect("fixture card rows"),
    )
}

struct FixturePilot<P>(Arc<P>);

impl<P: GamePilot + Sync + 'static> PilotProvider for FixturePilot<P> {
    fn load_checkpoint(
        &self,
        pin: &PilotPin,
        config: &D9PilotConfig,
    ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError> {
        // The driver passes the config of the pin it loads (lead ruling 2).
        assert_eq!(&config.pin, pin);
        Ok(self.0.clone())
    }
}

struct NaturalPilot;

impl GamePilot for NaturalPilot {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, spec: &AttemptSpec<'_>, _caps: &GameCaps) -> AttemptOutcome {
        let deck_key = spec.decks[0]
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
                winner_seat: Some(spec.seats[((deck_key ^ (deck_key >> 32)) % 2) as usize]),
                reason: "fixture".to_owned(),
            },
            last_action_source: None,
            first_player_seat: None,
            last_acting_seat: None,
            pilot_sample: None,
        }
    }
}

struct UniformFixture<P>(Arc<P>);

impl<P: GamePilot + Sync + 'static> PilotProvider for UniformFixture<P> {
    fn uniform_pilot(&self) -> Arc<dyn GamePilot + Sync> {
        self.0.clone()
    }

    fn load_checkpoint(
        &self,
        _pin: &PilotPin,
        _config: &D9PilotConfig,
    ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError> {
        unreachable!("these runs use the uniform pilot")
    }
}

fn uniform_config(root: &Path, fill_pod_tails: bool) -> RunConfig {
    let mut config = RunConfig::shakedown(root, "b1", Segment::BuilderOnly);
    config.update_range = [0, 1];
    config.workers = 2;
    config.fill_pod_tails = fill_pod_tails;
    config
}

fn uniform_action_seed(pod: u64, group: usize) -> u64 {
    let seed = pod_play_seed("shakedown-pods", "b1", pod).unwrap();
    attempt_seeds(game_seed(seed, group), 0).2
}

#[test]
fn paired_pods_fill_a_vacant_slot_and_publish_identical_bytes() {
    struct TailPilot {
        first_blocked: AtomicBool,
        second_started: Mutex<bool>,
        ready: Condvar,
        active: AtomicUsize,
    }

    impl GamePilot for TailPilot {
        fn hand_rule(&self) -> HandRule {
            HandRule::Legacy
        }

        fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
            assert!(self.active.fetch_add(1, Ordering::SeqCst) < 2);
            if spec.action_seed == uniform_action_seed(1, 0) {
                *self.second_started.lock().unwrap() = true;
                self.ready.notify_all();
            }
            if spec.action_seed == uniform_action_seed(0, 27)
                && !self.first_blocked.swap(true, Ordering::SeqCst)
            {
                let (started, _) = self
                    .ready
                    .wait_timeout_while(
                        self.second_started.lock().unwrap(),
                        Duration::from_secs(10),
                        |started| !*started,
                    )
                    .unwrap();
                assert!(*started, "the second pod did not fill the vacant slot");
            }
            let outcome = NaturalPilot.play(spec, caps);
            self.active.fetch_sub(1, Ordering::SeqCst);
            outcome
        }
    }

    let temp = TempTestDir::new("paired-pod-output");
    let serial = temp.join("serial");
    let paired = temp.join("paired");
    let cube = pool();
    let rows = model_rows();
    let mut baseline =
        TrainingDriver::open(uniform_config(&serial, false), rows.clone(), 1234).unwrap();
    let mut candidate = TrainingDriver::open(uniform_config(&paired, true), rows, 1234).unwrap();
    let pilot = UniformFixture(Arc::new(TailPilot {
        first_blocked: AtomicBool::new(false),
        second_started: Mutex::new(false),
        ready: Condvar::new(),
        active: AtomicUsize::new(0),
    }));
    assert_eq!(
        baseline.run_next_update(&cube, &UniformFixture(Arc::new(NaturalPilot))),
        Ok(RunOutcome::Published { update: 0 })
    );
    assert_eq!(
        candidate.run_next_update(&cube, &pilot),
        Ok(RunOutcome::Published { update: 0 })
    );
    assert!(pilot.0.first_blocked.load(Ordering::SeqCst));
    assert_eq!(
        directory_bytes(&serial.join("updates/update-0000")),
        directory_bytes(&paired.join("updates/update-0000"))
    );
}

#[test]
fn paired_pods_preserve_the_retry_exhaustion_record() {
    let temp = TempTestDir::new("paired-pod-retry-stop");
    let serial = temp.join("serial");
    let paired = temp.join("paired");
    for (root, fill) in [(&serial, false), (&paired, true)] {
        let mut driver =
            TrainingDriver::open(uniform_config(root, fill), model_rows(), 1234).unwrap();
        assert_eq!(
            driver.run_next_update(&pool(), &UniformFixture(Arc::new(AlwaysHaltPilot))),
            Ok(RunOutcome::Stopped {
                update: 0,
                kind: "retry_exhausted".to_owned(),
            })
        );
        assert!(!root.join("updates/update-0000").exists());
    }
    let stop = "stops/stop-0000.json";
    assert_eq!(
        fs::read(serial.join(stop)).unwrap(),
        fs::read(paired.join(stop)).unwrap()
    );
}

#[test]
fn paired_pods_keep_the_prefix_for_a_death_in_the_second_pod() {
    struct SecondPodDeath(u64);

    impl GamePilot for SecondPodDeath {
        fn hand_rule(&self) -> HandRule {
            HandRule::Legacy
        }

        fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
            if spec.action_seed == self.0 {
                return AttemptOutcome {
                    decisions: 0,
                    physical_decisions: None,
                    policy_steps: None,
                    end: GameEnd::SessionError {
                        code: ATTEMPT_PROCESS_DEATH.to_owned(),
                        message: "injected exit".to_owned(),
                    },
                    last_action_source: None,
                    first_player_seat: None,
                    last_acting_seat: None,
                    pilot_sample: None,
                };
            }
            NaturalPilot.play(spec, caps)
        }
    }

    let temp = TempTestDir::new("paired-pod-death");
    let root = temp.join("b1");
    let mut driver = TrainingDriver::open(uniform_config(&root, true), model_rows(), 1234).unwrap();
    let pilot = UniformFixture(Arc::new(SecondPodDeath(uniform_action_seed(1, 0))));
    assert_eq!(
        driver.run_next_update(&pool(), &pilot),
        Ok(RunOutcome::Stopped {
            update: 0,
            kind: "process_death".to_owned(),
        })
    );
    assert!(!root.join("updates/update-0000").exists());
    let stop = read_value(&root.join("stops/stop-0000.json"));
    let batch = stop["batch"].as_array().unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0]["pod_index"], 0);
}

#[test]
fn paired_pods_rerun_a_watchdog_void_before_publishing() {
    let temp = TempTestDir::new("paired-pod-watchdog");
    let root = temp.join("b1");
    let plain = temp.join("plain");
    let cube = pool();
    let mut driver = TrainingDriver::open(uniform_config(&root, true), model_rows(), 1234).unwrap();
    let mut control =
        TrainingDriver::open(uniform_config(&plain, false), model_rows(), 1234).unwrap();
    let pilot = UniformFixture(Arc::new(FirstWatchdogPilot {
        fired: AtomicBool::new(false),
    }));
    assert_eq!(
        driver.run_next_update(&cube, &pilot),
        Ok(RunOutcome::Published { update: 0 })
    );
    assert_eq!(
        control.run_next_update(&cube, &UniformFixture(Arc::new(NaturalPilot))),
        Ok(RunOutcome::Published { update: 0 })
    );
    let void = fs::read(root.join("watchdog/update-0000.json")).unwrap();
    let record: serde_json::Value = serde_json::from_slice(&void).unwrap();
    assert_eq!(record["kind"], "watchdog_void");
    assert_eq!(record["first_watchdog_pod"], 0);
    let update = "updates/update-0000";
    assert_eq!(
        fs::read(root.join(update).join("execution-0.json")).unwrap(),
        void
    );
    assert!(!root.join(update).join("partial").exists());
    for name in ["pods.json", "checkpoint.json"] {
        assert_eq!(
            fs::read(root.join(update).join(name)).unwrap(),
            fs::read(plain.join(update).join(name)).unwrap()
        );
    }
}

struct AlwaysHaltPilot;

impl GamePilot for AlwaysHaltPilot {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, _spec: &AttemptSpec<'_>, _caps: &GameCaps) -> AttemptOutcome {
        AttemptOutcome {
            decisions: 1,
            physical_decisions: Some(1),
            policy_steps: Some(1),
            end: GameEnd::DecisionCap,
            last_action_source: None,
            first_player_seat: None,
            last_acting_seat: None,
            pilot_sample: None,
        }
    }
}

struct FirstWatchdogPilot {
    fired: AtomicBool,
}

impl GamePilot for FirstWatchdogPilot {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        if !self.fired.swap(true, Ordering::SeqCst) {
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
        NaturalPilot.play(spec, caps)
    }
}

struct RepeatWatchdogPilot {
    calls: AtomicUsize,
    second_call: usize,
}

impl GamePilot for RepeatWatchdogPilot {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call == 0 || call == self.second_call {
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
        NaturalPilot.play(spec, caps)
    }
}

struct StraddlingTripwirePilot {
    halt_action_seeds: Vec<u64>,
    watchdog_action_seed: u64,
    watchdog: FirstWatchdogPilot,
}

impl GamePilot for StraddlingTripwirePilot {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        if spec.action_seed == self.watchdog_action_seed {
            return self.watchdog.play(spec, caps);
        }
        if self.halt_action_seeds.contains(&spec.action_seed) {
            return AlwaysHaltPilot.play(spec, caps);
        }
        NaturalPilot.play(spec, caps)
    }
}

fn config(root: &Path, run: &str, segment: Segment, updates: u64) -> RunConfig {
    let mut config = RunConfig::shakedown(root, run, segment);
    config.update_range = [0, updates];
    config.label = "test".to_owned();
    config.namespace = "test".to_owned();
    config.pilot.initial = PilotSelection::Checkpoint { pin: pilot_pin() };
    config.pilot_configs = vec![pilot_config()];
    config
}

/// The M3 release `D9PilotConfig` of [`pilot_pin`] (lead ruling 2).
fn pilot_config() -> D9PilotConfig {
    D9PilotConfig::for_compiled_kernel(pilot_pin(), D9DecodingMode::SampleTemp1Wide, 0.0)
}

fn pilot_pin() -> PilotPin {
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

fn directory_bytes(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn visit(root: &Path, directory: &Path, output: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        let mut entries: Vec<_> = fs::read_dir(directory)
            .expect("read directory")
            .map(|entry| entry.expect("directory entry").path())
            .collect();
        entries.sort();
        for path in entries {
            let key = path
                .strip_prefix(root)
                .expect("relative path")
                .to_path_buf();
            if path.is_dir() {
                output.insert(key, None);
                visit(root, &path, output);
            } else {
                // The empty run lock cannot be read while held on Windows.
                let bytes = if fs::metadata(&path).expect("file metadata").len() == 0 {
                    Vec::new()
                } else {
                    fs::read(&path).expect("read file")
                };
                output.insert(key, Some(bytes));
            }
        }
    }
    let mut output = BTreeMap::new();
    visit(root, root, &mut output);
    output
}

#[test]
fn two_action_part3_uses_real_replay_cap_and_stop() {
    let temp = TempTestDir::new("two-action");
    let cube = pool();
    let report = run_two_action_part3(&temp.join("half"), &cube, false).expect("part 3");
    assert_eq!(report.published_batches, 63);
    assert_eq!(report.stopped_batches, 1);
    assert!((report.published_mean - CAPPED_MEAN).abs() < 1e-12);
    assert_ne!(report.published_mean, UNLIMITED_MEAN);
    assert!((two_action_dropped_mean() - DROP_MEAN).abs() < 1e-12);
    assert_eq!(
        check_stop_ledger(&temp.join("half")),
        Err(TrainingDriverError::StoppedWithoutResolution)
    );

    let deterministic =
        run_two_action_part3(&temp.join("always"), &cube, true).expect("deterministic halt");
    assert_eq!(deterministic.published_batches, 3);
    assert_eq!(deterministic.stopped_batches, 1);
    assert!((deterministic.published_mean - DETERMINISTIC_HALT_MEAN).abs() < 1e-12);
    for root in [temp.join("half"), temp.join("always")] {
        assert!(!root.join("updates").exists());
        let stop: serde_json::Value = serde_json::from_slice(
            &fs::read(root.join("stops/stop-0000.json")).expect("fixture stop"),
        )
        .expect("fixture stop JSON");
        assert_eq!(stop["kind"], "retry_exhausted");
        assert_eq!(stop["attempts"].as_array().expect("attempts").len(), 4);
    }
}

#[test]
fn a_pick_phase_preparation_writes_nothing_into_its_builder() {
    // Round 20 finding 1: the completed builder is opened read-only as the
    // pick phase's predecessor. No runner marker appears in it while it is
    // open, so a crash there cannot leave one, and its store is byte-for-byte
    // unchanged after the pick phase starts.
    let temp = TempTestDir::new("read-only-builder");
    let cube = pool();
    let b1 = temp.join("b1");
    let mut builder = TrainingDriver::open(
        config(&b1, "b1", Segment::BuilderOnly, 1),
        model_rows(),
        1234,
    )
    .expect("open builder");
    assert_eq!(
        builder.run_next_update(&cube, &FixturePilot(Arc::new(NaturalPilot))),
        Ok(RunOutcome::Published { update: 0 })
    );
    drop(builder);
    let before = directory_bytes(&b1);
    let mut read_only = config(&b1, "b1", Segment::BuilderOnly, 1);
    read_only.open_intent = OpenIntent::ReadCompletedBuilder;
    let builder =
        TrainingDriver::open(read_only, model_rows(), 1234).expect("open builder read-only");
    assert!(!b1.join("runner-active.json").exists());
    let picks = TrainingDriver::start_pick_phase(
        &builder,
        config(&temp.join("k1"), "k1", Segment::PickPhase, 1),
    )
    .expect("start pick phase");
    assert!(!b1.join("runner-active.json").exists());
    drop(picks);
    drop(builder);
    assert_eq!(directory_bytes(&b1), before);
}

#[test]
fn head_updates_and_optimizer_state_cross_the_segment_boundary() {
    let temp = TempTestDir::new("boundary");
    let cube = pool();
    let mut builder = TrainingDriver::open(
        config(&temp.join("b1"), "b1", Segment::BuilderOnly, 1),
        model_rows(),
        1234,
    )
    .expect("open builder");
    assert_eq!(
        builder.run_next_update(&cube, &FixturePilot(Arc::new(NaturalPilot))),
        Ok(RunOutcome::Published { update: 0 })
    );
    let heads = builder.head_updates();
    assert_eq!(heads.pick, 0);
    assert_eq!(heads.value, 0);
    assert_eq!(
        (heads.count, heads.pointer, heads.type_set, heads.split),
        (1, 1, 1, 1)
    );
    let builder_state = builder.checkpoint().expect("builder checkpoint");

    let mut picks = TrainingDriver::start_pick_phase(
        &builder,
        config(&temp.join("k1"), "k1", Segment::PickPhase, 1),
    )
    .expect("start pick phase");
    let initial = picks.checkpoint().expect("pick checkpoint");
    assert_eq!(initial.head_updates, heads);
    assert_eq!(initial.model.build, builder_state.model.build);
    assert_eq!(
        initial.model.value.parameters,
        builder_state.model.value.parameters
    );
    use mtg_kernel::cube_draft_build_v1::model::ParameterSetV1;
    let rows = model_rows();
    let layout =
        ModelV1::initialise_v1(rows.rows(), rows.table_width(), rows.dense_width(), 1234).unwrap();
    let ranges = |set| {
        let mut offset = 0;
        layout
            .layout()
            .iter()
            .filter(|spec| spec.set == set)
            .map(|spec| {
                let start = offset;
                offset += spec.element_count();
                (spec.name.as_str(), start..offset)
            })
            .collect::<BTreeMap<_, _>>()
    };
    let build_ranges = ranges(ParameterSetV1::Build);
    let pick_ranges = ranges(ParameterSetV1::Pick);
    for (name, range) in pick_ranges {
        let pick_bits = &initial.model.pick.parameters[range.clone()];
        if let Some(trunk_suffix) = name.strip_prefix("pick_trunk.") {
            let source_range = build_ranges[format!("build_trunk.{trunk_suffix}").as_str()].clone();
            assert_eq!(
                pick_bits, &builder_state.model.build.parameters[source_range],
                "{name}"
            );
        } else {
            assert_eq!(
                pick_bits, &builder_state.model.pick.parameters[range],
                "{name}"
            );
        }
    }
    assert!(builder_state
        .model
        .build
        .first_moment
        .iter()
        .any(|&value| value != 0));
    for state in [&initial.model.pick, &initial.model.value] {
        assert_eq!(state.adam_step, 0);
        assert!(state.first_moment.iter().all(|&value| value == 0));
        assert!(state.second_moment.iter().all(|&value| value == 0));
    }
    assert_eq!(initial.model.build.adam_step, 1);
    assert_eq!(initial.league, builder_state.league);
    for entry in &initial.league {
        assert_eq!(
            fs::read(temp.join("k1").join(&entry.path)).unwrap(),
            fs::read(temp.join("b1").join(&entry.path)).unwrap()
        );
    }

    assert_eq!(
        picks.run_next_update(&cube, &FixturePilot(Arc::new(NaturalPilot))),
        Ok(RunOutcome::Published { update: 0 })
    );
    let heads = picks.head_updates();
    assert_eq!((heads.pick, heads.value), (1, 1));
    assert_eq!(
        (heads.count, heads.pointer, heads.type_set, heads.split),
        (2, 2, 2, 2)
    );
    let receipt = read_value(&temp.join("k1/updates/update-0000/update.json"));
    let statistics = &receipt["optimizer"]["statistics"];
    assert_eq!(statistics["value_target"]["count"], 4032);
    assert_eq!(statistics["value_prediction"]["count"], 4032);
    assert_eq!(statistics["pick_advantage"]["count"], 4032);
    assert_eq!(statistics["entropy"]["pick"]["count"], 4032);
    assert!(receipt["optimizer"]["gradient_norms"]["value"].is_number());
    let final_state = picks.checkpoint().expect("final checkpoint");
    assert_eq!(final_state.model.build.adam_step, 2);
    assert_eq!(final_state.model.pick.adam_step, 1);
    assert_eq!(final_state.model.value.adam_step, 1);

    let checkpoint_path = temp.join("k1/updates/update-0000/checkpoint.json");
    let json = fs::read_to_string(checkpoint_path).expect("checkpoint json");
    let head_position = json.rfind("\"head_updates\"").expect("last header key");
    assert!(head_position > json.rfind("\"state_sha256\"").expect("state hash"));
    let tail = &json[head_position..];
    let keys = ["pick", "value", "count", "pointer", "type_set", "split"];
    let positions = keys.map(|key| tail.find(&format!("\"{key}\"")).expect("head key"));
    assert!(positions.windows(2).all(|window| window[0] < window[1]));
}

/// M5 PR4: the host `prune_checkpoint` checks the pruned update with, explicitly
/// (PR2 round 14 advisory); these fixtures' sidecars never name it.
const PRUNE_HOST: &str = "prune-host";

#[test]
fn pinned_league_snapshot_cannot_be_pruned() {
    let temp = TempTestDir::new("pinned");
    let driver = TrainingDriver::open(
        config(&temp.join("b1"), "b1", Segment::BuilderOnly, 1),
        model_rows(),
        1234,
    )
    .expect("open");
    let snapshot = temp.join("b1").join(&driver.league()[0].path);
    assert_eq!(
        prune_checkpoint(&snapshot, PRUNE_HOST),
        Err(TrainingDriverError::PinnedCheckpoint)
    );
    assert!(snapshot.exists());
}

#[cfg(feature = "m5-driver-fixtures")]
#[test]
fn uniform_pilot_lineage_is_refused_outside_shakedown() {
    let temp = TempTestDir::new("lineage");
    let mut config = config(&temp.join("m5"), "b2", Segment::PickPhase, 1);
    config.label = "training".to_owned();
    config.namespace = "m5-train".to_owned();
    config.unbound_m5_fixture = true;
    config.pilot = PilotSchedule {
        initial: PilotSelection::Checkpoint { pin: pilot_pin() },
        switch: None,
    };
    let lineage = vec![LineageSegment {
        segment: Segment::BuilderOnly,
        run: "b1".to_owned(),
        pilots: vec![mtg_kernel::cube_pod_runner_v1::PilotKind::Uniform],
    }];
    let error = TrainingDriver::open_with_lineage(config, model_rows(), 1234, lineage)
        .err()
        .expect("uniform lineage must fail");
    assert!(error.to_string().contains("uniform-pilot lineage"));
}

#[cfg(feature = "m5-driver-fixtures")]
#[test]
fn missing_gate_pin_pauses_before_touching_a_batch() {
    let temp = TempTestDir::new("gate");
    let mut config = config(&temp.join("k2"), "k2", Segment::BuilderOnly, 1);
    config.label = "training".to_owned();
    config.namespace = "m5-train".to_owned();
    config.unbound_m5_fixture = true;
    config.pilot = PilotSchedule {
        initial: PilotSelection::Checkpoint { pin: pilot_pin() },
        switch: Some(PilotSwitch {
            update: 0,
            gate: None,
        }),
    };
    let mut driver = TrainingDriver::open(config.clone(), model_rows(), 1234).expect("open");
    assert_eq!(
        driver.run_next_update(&pool(), &FixturePilot(Arc::new(NaturalPilot))),
        Ok(RunOutcome::Paused { update: 0 })
    );
    assert!(!temp.join("k2/pending/update-0000").exists());
    assert!(temp.join("k2/updates").exists());
    assert_eq!(driver.next_update(), 0);

    let run_path = temp.join("k2/run.json");
    let old = fs::read(&run_path).unwrap();
    let old_link = temp.join("k2/old-run.json");
    fs::hard_link(&run_path, &old_link).unwrap();
    driver.set_gate_pin(pilot_pin()).expect("pin gate");
    assert_eq!(fs::read(&old_link).unwrap(), old);
    assert_ne!(fs::read(&run_path).unwrap(), old);
    // Kill after the immutable pin was published but before replacing run.json.
    drop(driver);
    fs::write(&run_path, &old).unwrap();
    config.pilot.switch.as_mut().unwrap().gate = Some(pilot_pin());
    let mut driver = TrainingDriver::open(config.clone(), model_rows(), 1234).unwrap();
    assert_eq!(
        read_value(&run_path)["pilot"]["switch"]["gate"]["checkpoint_sha256"],
        pilot_pin().checkpoint_sha256
    );
    assert_eq!(
        driver.run_next_update(&pool(), &FixturePilot(Arc::new(NaturalPilot))),
        Ok(RunOutcome::Published { update: 0 })
    );
    drop(driver);
    let mut resume_only = config.clone();
    resume_only.root = temp.join("resume-only");
    resume_only.pilot.switch.as_mut().unwrap().gate = None;
    TrainingDriver::open(resume_only.clone(), model_rows(), 1234).unwrap();
    resume_only.pilot.switch.as_mut().unwrap().gate = Some(pilot_pin());
    TrainingDriver::open(resume_only.clone(), model_rows(), 1234).unwrap();
    assert_eq!(
        read_value(&resume_only.root.join("run.json"))["pilot"]["switch"]["gate"]
            ["checkpoint_sha256"],
        pilot_pin().checkpoint_sha256
    );
    let mut wrong = pilot_pin();
    wrong.checkpoint_sha256 = "99".repeat(32);
    config.pilot.switch.as_mut().unwrap().gate = Some(wrong);
    let error = TrainingDriver::open(config, model_rows(), 1234)
        .err()
        .unwrap();
    assert!(error.to_string().contains("fixed gate pin"));
}

#[test]
fn cap_stop_publishes_nothing_and_resume_refuses_without_resolution() {
    let temp = TempTestDir::new("stop");
    let root = temp.join("b1");
    let mut driver = TrainingDriver::open(
        config(&root, "b1", Segment::BuilderOnly, 1),
        model_rows(),
        1234,
    )
    .expect("open");
    assert_eq!(
        driver.run_next_update(&pool(), &FixturePilot(Arc::new(AlwaysHaltPilot))),
        Ok(RunOutcome::Stopped {
            update: 0,
            kind: "retry_exhausted".to_owned(),
        })
    );
    assert!(!root.join("updates/update-0000").exists());
    assert!(root.join("stops/stop-0000.json").exists());
    assert!(!root.join("pending/update-0000").exists());
    drop(driver);
    let stopped = directory_bytes(&root);
    let error = TrainingDriver::open(
        config(&root, "b1", Segment::BuilderOnly, 1),
        model_rows(),
        1234,
    )
    .err()
    .expect("stopped run must refuse resume");
    assert_eq!(error, TrainingDriverError::StoppedWithoutResolution);
    assert_eq!(directory_bytes(&root), stopped);
    fs::write(root.join("stops/stop-0000.resolution.json"), b"{}").expect("fixture resolution");
    assert_eq!(
        check_stop_ledger(&root),
        Err(TrainingDriverError::StoppedRequiresRestart)
    );
}

#[test]
fn kill_recovery_matches_uninterrupted_run_with_straddling_tripwire() {
    let temp = TempTestDir::new("resume");
    let cube = pool();
    let pod_seed = pod_play_seed("test", "b1", 0).expect("pod seed");
    use mtg_kernel::cube_training_driver_v1::PODS_PER_UPDATE;
    let halt_action_seeds: Vec<_> = (0..4)
        .map(|group| attempt_seeds(game_seed(pod_seed, group), 0).2)
        .collect();
    let watchdog_seed = pod_play_seed("test", "b1", PODS_PER_UPDATE).unwrap();
    let new_pilot = || {
        FixturePilot(Arc::new(StraddlingTripwirePilot {
            halt_action_seeds: halt_action_seeds.clone(),
            watchdog_action_seed: attempt_seeds(game_seed(watchdog_seed, 0), 0).2,
            watchdog: FirstWatchdogPilot {
                fired: AtomicBool::new(false),
            },
        }))
    };
    let pilot = new_pilot();
    let bytes = serde_json::to_vec(&serde_json::json!({
        "games": 2000, "completed": 1999, "halted": 1,
        "stop_kinds": [{"stop_kind": "driver_decision_cap", "games": 1}],
        "cards": [], "order_errors": [], "stop_kind_mismatches": []
    }))
    .unwrap();
    let (baseline, files) = baseline_fixture(&temp, "census-b", &bytes);
    let bind = |config: &mut RunConfig| {
        config.pins.binary = Some(baseline.build_sha256.clone());
        config.pins.fence_record = Some(baseline.fence_sha256.clone());
        config.tripwire = TripwireMode::Full {
            baseline: baseline.clone(),
        };
        config.tripwire_files = Some(files.clone());
    };

    let uninterrupted_root = temp.join("direct");
    let mut direct_config = config(&uninterrupted_root, "b1", Segment::BuilderOnly, 2);
    bind(&mut direct_config);
    let mut direct = TrainingDriver::open(direct_config, model_rows(), 1234).expect("direct");
    assert_eq!(
        direct.run_next_update(&cube, &pilot),
        Ok(RunOutcome::Published { update: 0 })
    );
    assert_eq!(
        direct.run_next_update(&cube, &pilot),
        Ok(RunOutcome::Stopped {
            update: 1,
            kind: "tripwire".to_owned(),
        })
    );

    let pilot = new_pilot();
    let resumed_root = temp.join("resumed");
    let mut resumed_config = config(&resumed_root, "b1", Segment::BuilderOnly, 2);
    bind(&mut resumed_config);
    let mut resumed =
        TrainingDriver::open(resumed_config.clone(), model_rows(), 1234).expect("resumed");
    assert_eq!(
        resumed.run_next_update(&cube, &pilot),
        Ok(RunOutcome::Published { update: 0 })
    );
    drop(resumed);
    fs::rename(
        resumed_root.join("updates/update-0000"),
        resumed_root.join("pending/update-0000"),
    )
    .expect("simulate committed pending update");

    resumed_config.resume = Some(manifest_resume(&temp.join("manifest.md"), "b1", 1));
    let mut resumed =
        TrainingDriver::open(resumed_config, model_rows(), 1234).expect("recover committed update");
    assert_eq!(resumed.next_update(), 1);
    assert_eq!(
        resumed.run_next_update(&cube, &pilot),
        Ok(RunOutcome::Stopped {
            update: 1,
            kind: "tripwire".to_owned(),
        })
    );
    assert_eq!(
        tripwire_games_for_test(&resumed_root).expect("games"),
        2_240
    );
    let stop: serde_json::Value = serde_json::from_slice(
        &fs::read(resumed_root.join("stops/stop-0000.json")).expect("window stop"),
    )
    .expect("window stop JSON");
    assert_eq!(stop["firing"]["denominator"], 2_240);
    assert_eq!(stop["batch_index"], 1);
    assert!(stop.get("update").is_none());
    let checkpoint = read_value(&resumed_root.join("updates/update-0001/checkpoint.json"));
    assert_eq!(checkpoint["update"], 2);
    assert!(checkpoint.get("batch_index").is_none());
    assert_eq!(stop["first_watchdog_pod"], PODS_PER_UPDATE);
    assert_eq!(stop["first_watchdog_game"], 0);
    let receipt = read_value(&resumed_root.join("updates/update-0000/update.json"));
    assert!(
        receipt["optimizer"]["gradient_norms"]["build"]
            .as_f64()
            .unwrap()
            > 0.0
    );
    assert_eq!(
        receipt["optimizer"]["statistics"]["build_advantage"]["count"],
        192
    );
    assert_eq!(
        receipt["optimizer"]["statistics"]["entropy"]["count"]["count"],
        192
    );
    assert!(
        receipt["game_statistics"]["halts_by_stop_kind_and_attempt"]["driver_decision_cap"]["0"]
            .as_u64()
            .unwrap()
            >= 5
    );
    let bands = receipt["game_statistics"]["cap_hits_by_stop_kind_and_basics_band"]
        ["driver_decision_cap"]
        .as_object()
        .unwrap();
    let cap_hits_by_deck: u64 = bands.values().map(|value| value.as_u64().unwrap()).sum();
    assert_eq!(
        cap_hits_by_deck,
        2 * receipt["game_statistics"]["halts_by_stop_kind_and_attempt"]["driver_decision_cap"]
            ["0"]
            .as_u64()
            .unwrap()
    );
    assert!(receipt["game_statistics"]["replays"].as_u64().unwrap() >= 5);
    assert_eq!(receipt["checkpoint_number"], 1);
    assert_eq!(
        read_value(&resumed_root.join("updates/update-0000/commit.json"))["batch_index"],
        0
    );
    assert!(stop["firing"]["games"].as_u64().unwrap() >= 5);
    drop(direct);
    drop(resumed);
    assert_eq!(
        directory_bytes(&uninterrupted_root),
        resumed_artifacts(&resumed_root)
    );

    let update_dir = resumed_root.join("updates/update-0001");
    let mut exact_stop = fs::read(update_dir.join("stop.json")).unwrap();
    let ledger = resumed_root.join("stops/stop-0000.json");
    assert_eq!(fs::read(&ledger).unwrap(), exact_stop);
    // Valid JSON with different whitespace must be copied byte for byte.
    exact_stop.extend_from_slice(b"  \n");
    rewrite_committed_file(&update_dir, "stop.json", &exact_stop);
    fs::write(&ledger, b"{").expect("simulate a torn ledger copy");
    let error = TrainingDriver::open(
        config(&resumed_root, "b1", Segment::BuilderOnly, 2),
        model_rows(),
        1234,
    )
    .err()
    .expect("recovery restores the stop then refuses");
    assert_eq!(error, TrainingDriverError::StoppedWithoutResolution);
    assert_eq!(fs::read(ledger).unwrap(), exact_stop);
}

#[test]
fn worker_count_does_not_change_pods_or_checkpoint() {
    let temp = TempTestDir::new("workers");
    let cube = pool();
    let one_root = temp.join("one");
    let twelve_root = temp.join("twelve");
    let mut one_config = config(&one_root, "b1", Segment::BuilderOnly, 1);
    one_config.workers = 1;
    let mut one = TrainingDriver::open(one_config, model_rows(), 1234).expect("one worker");
    assert_eq!(
        one.run_next_update(&cube, &FixturePilot(Arc::new(NaturalPilot))),
        Ok(RunOutcome::Published { update: 0 })
    );
    let mut twelve_config = config(&twelve_root, "b1", Segment::BuilderOnly, 1);
    twelve_config.workers = 12;
    let mut twelve =
        TrainingDriver::open(twelve_config, model_rows(), 1234).expect("twelve workers");
    assert_eq!(
        twelve.run_next_update(&cube, &FixturePilot(Arc::new(NaturalPilot))),
        Ok(RunOutcome::Published { update: 0 })
    );
    for name in ["pods.json", "checkpoint.json"] {
        assert_eq!(
            fs::read(one_root.join("updates/update-0000").join(name)).expect("one output"),
            fs::read(twelve_root.join("updates/update-0000").join(name)).expect("twelve output"),
            "{name} differs by worker count"
        );
    }
}

#[test]
fn first_watchdog_expiry_reruns_the_same_batch_once() {
    let temp = TempTestDir::new("watchdog");
    let cube = pool();
    let rerun_root = temp.join("rerun");
    let direct_root = temp.join("direct");
    let pilot = FixturePilot(Arc::new(FirstWatchdogPilot {
        fired: AtomicBool::new(false),
    }));
    let mut rerun = TrainingDriver::open(
        config(&rerun_root, "b1", Segment::BuilderOnly, 1),
        model_rows(),
        1234,
    )
    .expect("rerun driver");
    assert_eq!(
        rerun.run_next_update(&cube, &pilot),
        Ok(RunOutcome::Published { update: 0 })
    );
    assert!(pilot.0.fired.load(Ordering::SeqCst));
    assert!(!rerun_root.join("stops").exists());

    let mut direct = TrainingDriver::open(
        config(&direct_root, "b1", Segment::BuilderOnly, 1),
        model_rows(),
        1234,
    )
    .expect("direct driver");
    assert_eq!(
        direct.run_next_update(&cube, &FixturePilot(Arc::new(NaturalPilot))),
        Ok(RunOutcome::Published { update: 0 })
    );
    let update = "updates/update-0000";
    for name in ["pods.json", "checkpoint.json"] {
        assert_eq!(
            fs::read(rerun_root.join(update).join(name)).unwrap(),
            fs::read(direct_root.join(update).join(name)).unwrap()
        );
    }
    let void = fs::read(rerun_root.join("watchdog/update-0000.json")).unwrap();
    let copied = fs::read(rerun_root.join(update).join("execution-0.json")).unwrap();
    assert_eq!(copied, void);
    let record: serde_json::Value = serde_json::from_slice(&void).unwrap();
    assert_eq!(record["kind"], "watchdog_void");
    assert_eq!(record["attempts"][0]["stop_kind"], "terminal:watchdog");
    let receipt = read_value(&rerun_root.join(update).join("update.json"));
    assert_eq!(receipt["execution"], 1);
    assert_eq!(receipt["void_execution_sha256"], sha256_hex(&void));
    let commit = read_value(&rerun_root.join(update).join("commit.json"));
    assert_eq!(commit["files"]["execution-0.json"], sha256_hex(&void));
    assert!(!rerun_root.join(update).join("partial").exists());

    let interrupted = temp.join("interrupted");
    let config = config(&interrupted, "b1", Segment::BuilderOnly, 1);
    drop(TrainingDriver::open(config.clone(), model_rows(), 1234).unwrap());
    fs::create_dir_all(interrupted.join("watchdog")).unwrap();
    let partial = interrupted.join("pending/update-0000/partial");
    fs::create_dir_all(&partial).unwrap();
    let pod = &record["batch"][0];
    fs::write(
        partial.join("pod-0000.json"),
        serde_json::to_vec(pod).unwrap(),
    )
    .unwrap();
    fs::write(partial.join("pod-0001.json"), b"{").unwrap();
    fs::write(interrupted.join("watchdog/update-0000.json"), &void).unwrap();
    let before = directory_bytes(&interrupted);
    assert_eq!(
        TrainingDriver::open(config, model_rows(), 1234).err(),
        Some(TrainingDriverError::StoppedWithoutResolution)
    );
    let stop = read_value(&interrupted.join("stops/stop-0000.json"));
    assert_eq!(stop["kind"], "process_death");
    assert_eq!(stop["batch_index"], 0);
    assert!(stop["process_death"]["last_committed_batch"].is_null());
    assert_eq!(stop["first_watchdog_pod"], 0);
    assert_eq!(stop["first_watchdog_game"], 0);
    assert_eq!(stop["batch"], serde_json::json!([pod]));
    let mut after = directory_bytes(&interrupted);
    after.retain(|path, _| !path.starts_with("stops"));
    assert_eq!(after, before);
    assert_eq!(
        fs::read(interrupted.join("watchdog/update-0000.json")).unwrap(),
        void
    );
}

#[test]
fn repeat_watchdog_on_same_game_number_in_another_pod_is_not_a_hang() {
    let temp = TempTestDir::new("watchdog-two-pods");
    let root = temp.join("b1");
    let pilot = FixturePilot(Arc::new(RepeatWatchdogPilot {
        calls: AtomicUsize::new(0),
        second_call: 71,
    }));
    let mut driver = TrainingDriver::open(
        config(&root, "b1", Segment::BuilderOnly, 1),
        model_rows(),
        1234,
    )
    .expect("driver");
    assert_eq!(
        driver.run_next_update(&pool(), &pilot),
        Ok(RunOutcome::Stopped {
            update: 0,
            kind: "watchdog_stop".to_owned(),
        })
    );
    let stop: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("stops/stop-0000.json")).expect("stop record"))
            .expect("stop json");
    assert_eq!(stop["hang"], false);
    assert_eq!(stop["first_watchdog_pod"], 0);
    assert_eq!(stop["second_watchdog_pod"], 1);
    assert_eq!(stop["first_watchdog_game"], 0);
    assert_eq!(stop["second_watchdog_game"], 0);
}

fn manifest_git(repo: &Path, args: &[&str]) -> String {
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
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn append_manifest_entry(
    manifest: &mut String,
    seq: u64,
    kind: &str,
    mut fields: serde_json::Value,
) {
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

fn append_resume(manifest: &mut String, seq: u64, run: &str, next: u64) {
    let run_id = if run.contains('/') {
        run.to_owned()
    } else {
        format!("test/{run}")
    };
    append_manifest_entry(
        manifest,
        seq,
        "resume",
        serde_json::json!({
            "run_id": run_id,
            "host_loss_evidence": "fixture host boot record",
            "last_published_update": next.saturating_sub(1),
            "resume_batch": next,
        }),
    );
}

const MANIFEST_REPO_PATH: &str =
    "LANES/lead/reviews/cube-briefs-20261122/decl-20261124/d0/SHAKEDOWN-MANIFEST.md";

fn manifest_resume(manifest: &Path, run: &str, next: u64) -> ResumeAuthorization {
    manifest_resume_at(manifest, run, next, MANIFEST_REPO_PATH)
}

fn manifest_resume_at(manifest: &Path, run: &str, next: u64, name: &str) -> ResumeAuthorization {
    let repo = manifest.with_extension(format!(
        "repo-{}",
        TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&repo).unwrap();
    manifest_git(&repo, &["init", "-q", "-b", "lead"]);
    let manifest = repo.join(name);
    fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    let mut bytes = "# Shakedown manifest\n\n".to_owned();
    append_manifest_entry(
        &mut bytes,
        1,
        "d0_signed",
        serde_json::json!({"lead_branch": "lead"}),
    );
    fs::write(&manifest, &bytes).unwrap();
    manifest_git(&repo, &["add", "--", name]);
    manifest_git(&repo, &["commit", "-qm", "Pin D0"]);
    append_resume(&mut bytes, 2, run, next);
    fs::write(&manifest, &bytes).unwrap();
    manifest_git(&repo, &["add", "--", name]);
    manifest_git(&repo, &["commit", "-qm", "Record host loss"]);
    ResumeAuthorization {
        manifest,
        manifest_sha256: sha256_hex(bytes.as_bytes()),
        entry_seq: 2,
        records_repository: repo,
    }
}

fn exit_after_one_update(root: &Path) {
    let name = "host_loss_resume_with_pinned_manifest_is_bit_identical";
    let test = module_path!().split_once("::").map_or_else(
        || name.to_owned(),
        |(_, module)| format!("{module}::{name}"),
    );
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &test])
        .env("D6_TEST_UNRECORDED_EXIT_ROOT", root)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(86), "{output:?}");
}

#[test]
fn unrecorded_exit_ledgers_one_process_death_without_recovering_batch_state() {
    let temp = TempTestDir::new("process-death");
    for staged in [false, true] {
        let root = temp.join(if staged { "staged" } else { "published" });
        exit_after_one_update(&root);
        assert!(root.join("runner-active.json").exists());
        if staged {
            fs::rename(
                root.join("updates/update-0000"),
                root.join("pending/update-0000"),
            )
            .unwrap();
        }
        let before = directory_bytes(&root);
        let config = config(&root, "b1", Segment::BuilderOnly, 2);
        let mut wrong_run = config.clone();
        wrong_run.run = "other".to_owned();
        let error = TrainingDriver::open(wrong_run, model_rows(), 1234)
            .err()
            .unwrap();
        assert!(error
            .to_string()
            .contains("differs from the interrupted run"));
        assert_eq!(directory_bytes(&root), before);
        let since_epoch_ms = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64
        };
        let earliest_found = since_epoch_ms();
        assert_eq!(
            TrainingDriver::open(config.clone(), model_rows(), 1234).err(),
            Some(TrainingDriverError::StoppedWithoutResolution)
        );
        let after = directory_bytes(&root);
        let mut remaining = after.clone();
        assert_eq!(remaining.remove(Path::new("stops")), Some(None));
        let raw = remaining
            .remove(Path::new("stops/stop-0000.json"))
            .flatten()
            .unwrap();
        assert_eq!(remaining, before);
        let stop: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(stop["schema"], "mtg-kernel-cube-training-stop/v1");
        assert_eq!(stop["kind"], "process_death");
        assert_eq!(stop["run"], "b1");
        assert_eq!(stop["batch_index"], 1);
        assert_eq!(stop["process_death"]["last_committed_batch"], 0);
        let found = stop["process_death"]["found_unix_ms"].as_u64().unwrap();
        assert!((earliest_found..=since_epoch_ms()).contains(&found));
        assert_eq!(
            stop["firing"],
            serde_json::json!({
                "window": null,
                "rule": {"target": "process_death"},
                "games": 1,
                "denominator": 0,
                "observed_rate_bits": null,
            })
        );
        assert_eq!(
            tripwire_games_for_test(&root),
            Ok(if staged { 0 } else { 1_120 })
        );
        assert_eq!(
            TrainingDriver::open(config.clone(), model_rows(), 1234).err(),
            Some(TrainingDriverError::StoppedWithoutResolution)
        );
        assert_eq!(directory_bytes(&root), after);
        fs::write(root.join("stops/stop-0000.resolution.json"), b"{}").unwrap();
        let resolved = directory_bytes(&root);
        assert_eq!(
            TrainingDriver::open(config, model_rows(), 1234).err(),
            Some(TrainingDriverError::StoppedRequiresRestart)
        );
        assert_eq!(directory_bytes(&root), resolved);
    }
}

#[test]
fn live_runner_lock_prevents_a_process_death_record() {
    let temp = TempTestDir::new("live-runner");
    let root = temp.join("b1");
    let config = config(&root, "b1", Segment::BuilderOnly, 1);
    let driver = TrainingDriver::open(config.clone(), model_rows(), 1234).unwrap();
    let before = directory_bytes(&root);
    let error = TrainingDriver::open(config.clone(), model_rows(), 1234)
        .err()
        .unwrap();
    assert_eq!(error, TrainingDriverError::RunAlreadyActive);
    assert_eq!(directory_bytes(&root), before);
    drop(driver);
    assert!(TrainingDriver::open(config, model_rows(), 1234).is_ok());
}

#[test]
fn missing_runner_lock_refuses_an_interrupted_run_without_writes() {
    let temp = TempTestDir::new("missing-runner-lock");
    let root = temp.join("b1");
    exit_after_one_update(&root);
    fs::remove_file(root.join("runner.lock")).unwrap();
    let before = directory_bytes(&root);
    let error = TrainingDriver::open(
        config(&root, "b1", Segment::BuilderOnly, 2),
        model_rows(),
        1234,
    )
    .err()
    .unwrap();
    assert!(error.to_string().contains("without runner.lock"));
    assert_eq!(directory_bytes(&root), before);
}

#[test]
fn invalid_host_loss_proof_refuses_without_writes() {
    let temp = TempTestDir::new("resume-refusal");
    let root = temp.join("b1");
    exit_after_one_update(&root);
    assert!(root.join("runner-active.json").exists());
    assert!(root.join("updates/update-0000/commit.json").exists());
    assert!(!root.join("pending/update-0001").exists());
    let before = directory_bytes(&root);
    let config = config(&root, "b1", Segment::BuilderOnly, 2);
    let refuse = |config: RunConfig| {
        let error = TrainingDriver::open(config, model_rows(), 1234)
            .err()
            .unwrap();
        assert_eq!(directory_bytes(&root), before);
        error
    };
    let mut unauthorized = config.clone();
    let mut bad_hash = manifest_resume(&temp.join("wrong-hash.md"), "b1", 1);
    bad_hash.manifest_sha256 = "11".repeat(32);
    unauthorized.resume = Some(bad_hash);
    assert!(refuse(unauthorized.clone()).to_string().contains("sha256"));
    for (run, batch) in [("wrong-run", 1), ("b1", 0)] {
        unauthorized.resume = Some(manifest_resume(&temp.join("wrong-entry.md"), run, batch));
        assert!(refuse(unauthorized.clone())
            .to_string()
            .contains("run or next untouched batch"));
    }
}

#[test]
fn malformed_manifest_entries_never_authorize_resume() {
    let temp = TempTestDir::new("malformed-manifest");
    let root = temp.join("b1");
    exit_after_one_update(&root);
    let before = directory_bytes(&root);
    let proof = manifest_resume(&temp.join("manifest.md"), "b1", 1);
    let valid = fs::read_to_string(&proof.manifest).unwrap();
    let resume_start = valid.find("## Entry 2: resume").unwrap();
    let bad_prefix = valid.replace(
        &sha256_hex(&valid.as_bytes()[..resume_start]),
        &"0".repeat(64),
    );
    let malformed = [
        valid.replace("## Entry 2: resume", "Resume is authorized in prose"),
        valid.replace("## Entry 2: resume", "## Entry 3: resume"),
        valid.replace("## Entry 2: resume", "## Entry 1: resume"),
        valid.replace("## Entry 2: resume", "## Entry: resume"),
        valid.replace("## Entry 2: resume", "## Entry 2: restart"),
        bad_prefix,
        valid.replace("\"seq\": 2", "\"seq\": 999, \"seq\": 2"),
        valid.replace("\"seq\": 2", "\"extra\": NaN, \"seq\": 2"),
        valid.clone() + "```json\n{}\n```\n",
        valid.clone() + "## Entry 3: stop\n\n```json\n{\n```\n",
    ];
    for bytes in malformed {
        let mut proof = proof.clone();
        proof.manifest_sha256 = sha256_hex(bytes.as_bytes());
        fs::write(&proof.manifest, &bytes).unwrap();
        let mut config = config(&root, "b1", Segment::BuilderOnly, 2);
        config.resume = Some(proof);
        let error = TrainingDriver::open(config, model_rows(), 1234)
            .err()
            .unwrap();
        assert!(
            error.to_string().contains("manifest") || error.to_string().contains("EOF"),
            "{error}"
        );
        assert_eq!(directory_bytes(&root), before);
    }
}

#[test]
fn resume_commit_must_add_the_entry_on_the_lead_branch() {
    let temp = TempTestDir::new("resume-branch");
    let root = temp.join("b1");
    exit_after_one_update(&root);
    let before = directory_bytes(&root);
    let mut proof = manifest_resume(&temp.join("manifest.md"), "b1", 1);
    let repo = proof.records_repository.clone();
    let refuse = |proof, message| {
        let mut config = config(&root, "b1", Segment::BuilderOnly, 2);
        config.resume = Some(proof);
        let error = TrainingDriver::open(config, model_rows(), 1234)
            .err()
            .unwrap();
        assert!(error.to_string().contains(message), "{error}");
        assert_eq!(directory_bytes(&root), before);
    };

    manifest_git(&repo, &["checkout", "-qb", "other"]);
    let mut bytes = fs::read_to_string(&proof.manifest).unwrap();
    append_resume(&mut bytes, 3, "b1", 1);
    fs::write(&proof.manifest, &bytes).unwrap();
    manifest_git(&repo, &["add", "--", "."]);
    manifest_git(&repo, &["commit", "-qm", "Side branch resume"]);
    proof.entry_seq = 3;
    proof.manifest_sha256 = sha256_hex(bytes.as_bytes());
    refuse(proof.clone(), "first-parent history");

    manifest_git(&repo, &["checkout", "-q", "lead"]);
    manifest_git(&repo, &["merge", "--no-ff", "--no-edit", "other"]);
    refuse(proof, "non-merge commit");
}

#[test]
fn resume_refuses_an_edit_to_an_existing_entry_merged_into_lead() {
    let temp = TempTestDir::new("resume-merged-edit");
    let root = temp.join("b1");
    exit_after_one_update(&root);
    let before = directory_bytes(&root);
    let proof = manifest_resume(&temp.join("manifest.md"), "b1", 1);
    let repo = &proof.records_repository;
    let original = fs::read_to_string(&proof.manifest).unwrap();
    let edited = original.replace("fixture host boot record", "other host boot record");
    assert_ne!(original, edited);

    manifest_git(repo, &["checkout", "-qb", "other"]);
    fs::write(&proof.manifest, &edited).unwrap();
    manifest_git(repo, &["add", "--", MANIFEST_REPO_PATH]);
    manifest_git(repo, &["commit", "-qm", "Edit the recorded host loss"]);
    manifest_git(repo, &["checkout", "-q", "lead"]);
    manifest_git(repo, &["merge", "--no-ff", "--no-edit", "other"]);

    let config = config(&root, "b1", Segment::BuilderOnly, 2);
    for (bytes, reason) in [
        (original, "append-only violation"),
        (edited, "resume entry bytes differ"),
    ] {
        fs::write(&proof.manifest, &bytes).unwrap();
        let mut proof = proof.clone();
        proof.manifest_sha256 = sha256_hex(bytes.as_bytes());
        let mut proposed = config.clone();
        proposed.resume = Some(proof);
        let error = TrainingDriver::open(proposed, model_rows(), 1234)
            .err()
            .unwrap();
        assert!(error.to_string().contains(reason), "{error}");
        assert_eq!(directory_bytes(&root), before);
    }
}

#[test]
fn resume_refuses_a_commit_on_a_differently_named_branch() {
    let temp = TempTestDir::new("resume-other-branch-name");
    let root = temp.join("b1");
    exit_after_one_update(&root);
    let before = directory_bytes(&root);
    let proof = manifest_resume(&temp.join("manifest.md"), "b1", 1);
    // Keep the exact pinned bytes and commit, but remove the branch entry 1 names.
    manifest_git(&proof.records_repository, &["branch", "-m", "other"]);
    let mut config = config(&root, "b1", Segment::BuilderOnly, 2);
    config.resume = Some(proof);
    let error = TrainingDriver::open(config, model_rows(), 1234)
        .err()
        .unwrap();
    assert!(
        error
            .to_string()
            .contains("entry 1 lead_branch was not found"),
        "{error}"
    );
    assert_eq!(directory_bytes(&root), before);
}

#[test]
fn manifest_history_refuses_non_append_commits_even_if_tip_restores_bytes() {
    #[derive(Debug)]
    enum Probe {
        Rewrite,
        Remove,
        Rename,
        CrLf,
        Truncate,
    }

    let temp = TempTestDir::new("resume-history");
    let root = temp.join("b1");
    exit_after_one_update(&root);
    let before = directory_bytes(&root);
    let config = config(&root, "b1", Segment::BuilderOnly, 2);

    for probe in [
        Probe::Rewrite,
        Probe::Remove,
        Probe::Rename,
        Probe::CrLf,
        Probe::Truncate,
    ] {
        let proof = manifest_resume(&temp.join("manifest.md"), "b1", 1);
        let repo = &proof.records_repository;
        let original = fs::read_to_string(&proof.manifest).unwrap();
        let expected = match probe {
            Probe::Rewrite => {
                fs::write(
                    &proof.manifest,
                    original.replace("# Shakedown", "# Changed"),
                )
                .unwrap();
                "rewrote or truncated"
            }
            Probe::Remove => {
                fs::remove_file(&proof.manifest).unwrap();
                "removed or renamed"
            }
            Probe::Rename => {
                manifest_git(repo, &["mv", "--", MANIFEST_REPO_PATH, "moved-manifest.md"]);
                "removed or renamed"
            }
            Probe::CrLf => {
                fs::write(&proof.manifest, original.replace('\n', "\r\n")).unwrap();
                "rewrote or truncated"
            }
            Probe::Truncate => {
                fs::write(&proof.manifest, original.strip_suffix('\n').unwrap()).unwrap();
                "rewrote or truncated"
            }
        };
        manifest_git(repo, &["add", "-A", "--", "."]);
        manifest_git(repo, &["commit", "-qm", "Change prior manifest"]);
        fs::write(&proof.manifest, original).unwrap();
        manifest_git(repo, &["add", "--", MANIFEST_REPO_PATH]);
        manifest_git(repo, &["commit", "-qm", "Restore original manifest bytes"]);
        let mut proposed = config.clone();
        proposed.resume = Some(proof);
        let error = TrainingDriver::open(proposed, model_rows(), 1234)
            .err()
            .unwrap();
        let message = error.to_string();
        assert!(
            message.contains("append-only violation") && message.contains(expected),
            "{probe:?}: {error}"
        );
        assert_eq!(directory_bytes(&root), before, "{probe:?}");
    }
}

#[test]
fn resume_refuses_a_committed_manifest_at_another_repository_path() {
    let temp = TempTestDir::new("resume-wrong-path");
    let root = temp.join("b1");
    exit_after_one_update(&root);
    let before = directory_bytes(&root);
    let mut request = config(&root, "b1", Segment::BuilderOnly, 2);
    request.resume = Some(manifest_resume_at(
        &temp.join("manifest.md"),
        "b1",
        1,
        "other/SHAKEDOWN-MANIFEST.md",
    ));
    let error = TrainingDriver::open(request, model_rows(), 1234)
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("fixed repository path"),
        "{error}"
    );
    assert_eq!(directory_bytes(&root), before);
}

#[test]
fn a_clean_exit_does_not_make_a_used_resume_entry_reusable() {
    let temp = TempTestDir::new("resume-once");
    let root = temp.join("b1");
    exit_after_one_update(&root);
    let mut request = config(&root, "b1", Segment::BuilderOnly, 2);
    request.resume = Some(manifest_resume(&temp.join("manifest.md"), "b1", 1));
    let driver = TrainingDriver::open(request.clone(), model_rows(), 1234).unwrap();
    assert_eq!(driver.next_update(), 1);
    drop(driver);
    assert!(!root.join("runner-active.json").exists());

    // A subsequent exit before dispatching the same untouched batch.
    fs::write(root.join("runner-active.json"), b"null\n").unwrap();
    let before = directory_bytes(&root);
    let error = TrainingDriver::open(request, model_rows(), 1234)
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("resume entry was already used"),
        "{error}"
    );
    assert_eq!(directory_bytes(&root), before);
}

fn resumed_artifacts(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    assert_eq!(
        read_value(&root.join("resumes/entry-00000000000000000002.json"))["batch_index"],
        1
    );
    let mut artifacts = directory_bytes(root);
    artifacts.retain(|path, _| !path.starts_with("resumes"));
    artifacts
}

#[test]
fn host_loss_resume_with_pinned_manifest_is_bit_identical() {
    let pilot = FixturePilot(Arc::new(NaturalPilot));
    let cube = pool();
    if let Some(root) = std::env::var_os("D6_TEST_UNRECORDED_EXIT_ROOT") {
        let config = config(Path::new(&root), "b1", Segment::BuilderOnly, 2);
        let mut driver = TrainingDriver::open(config, model_rows(), 1234).unwrap();
        assert_eq!(
            driver.run_next_update(&cube, &pilot),
            Ok(RunOutcome::Published { update: 0 })
        );
        // Exit without running the driver's destructors, as on host loss.
        std::process::exit(86);
    }

    let temp = TempTestDir::new("pinned-manifest");
    let direct_root = temp.join("direct");
    let direct = config(&direct_root, "b1", Segment::BuilderOnly, 2);
    let mut direct = TrainingDriver::open(direct, model_rows(), 1234).unwrap();
    for update in 0..2 {
        assert_eq!(
            direct.run_next_update(&cube, &pilot),
            Ok(RunOutcome::Published { update })
        );
    }
    drop(direct);

    let resumed_root = temp.join("resumed");
    exit_after_one_update(&resumed_root);
    let mut resumed = config(&resumed_root, "b1", Segment::BuilderOnly, 2);
    let proof = manifest_resume(&temp.join("SHAKEDOWN-MANIFEST.md"), "b1", 1);
    let pinned = fs::read_to_string(&proof.manifest).unwrap();
    let mut bytes = pinned.clone();
    append_manifest_entry(&mut bytes, 3, "read_set", serde_json::json!({}));
    fs::write(&proof.manifest, &bytes).unwrap();
    manifest_git(&proof.records_repository, &["add", "--", "."]);
    manifest_git(
        &proof.records_repository,
        &["commit", "-qm", "Record the read set"],
    );
    fs::write(&proof.manifest, pinned).unwrap();
    resumed.resume = Some(proof);
    let mut resumed = TrainingDriver::open(resumed, model_rows(), 1234).unwrap();
    assert_eq!(resumed.next_update(), 1);
    assert_eq!(
        resumed.run_next_update(&cube, &pilot),
        Ok(RunOutcome::Published { update: 1 })
    );
    drop(resumed);
    assert_eq!(
        resumed_artifacts(&resumed_root),
        directory_bytes(&direct_root)
    );
}

#[test]
fn resume_never_replays_a_touched_batch() {
    let temp = TempTestDir::new("abandoned");
    let root = temp.join("b1");
    let mut config = config(&root, "b1", Segment::BuilderOnly, 1);
    drop(TrainingDriver::open(config.clone(), model_rows(), 1234).unwrap());
    fs::create_dir_all(root.join("pending/update-0000")).unwrap();
    fs::write(root.join("pending/update-0000/commit.json"), b"{").unwrap();
    let before = directory_bytes(&root);

    config.resume = Some(manifest_resume(&temp.join("manifest.md"), "b1", 0));
    let error = TrainingDriver::open(config, model_rows(), 1234)
        .err()
        .unwrap();
    assert!(error.to_string().contains("batch that was touched"));
    assert_eq!(directory_bytes(&root), before);
}

#[test]
fn read_only_loader_checks_checkpoint_and_card_pins() {
    let temp = TempTestDir::new("read-only");
    let root = temp.join("b1");
    let mut ids = basic_land_ids().unwrap().to_vec();
    ids.sort_unstable();
    let database = format!("{KERNEL_CARDDB_HASH:016x}");
    let cards: Vec<_> = ids
        .iter()
        .map(|&id| {
            serde_json::json!({
                "card_id": id, "name": CARD_DEFS[usize::from(id)].name, "vector": [1]
            })
        })
        .collect();
    let table_data = serde_json::to_vec(&serde_json::json!({
        "schema": "card_semantics_table/v1", "kernel_carddb_hash": database,
        "vector_width": 1, "card_count": cards.len(),
        "vocabulary": [{"index": 0, "token": "land"}], "cards": cards
    }))
    .unwrap();
    let table_pin = sha256_hex(&table_data);
    let table = CubeTableSourceV1::from_bytes_v1(&table_data, &table_pin)
        .unwrap()
        .bind_v1(&CardIndexV1::from_ids(ids.clone()).unwrap())
        .unwrap();
    let rows = Arc::new(
        ModelCardRowsV1::with_registry_basics_v1(
            ids.clone(),
            table.vector_width(),
            table.scaled_rows().to_vec(),
            table.dense_columns().len(),
            table.dense_rows().to_vec(),
        )
        .unwrap(),
    );
    let initial =
        ModelV1::initialise_v1(rows.rows(), rows.table_width(), rows.dense_width(), 1234).unwrap();
    let mut loaded_config = config(&root, "b1", Segment::BuilderOnly, 1);
    loaded_config.pins.card_index = Some(table.index_pin().to_owned());
    loaded_config.pins.cube_table = Some(table_pin);
    loaded_config.metadata.card_database_sha256 = database;
    let driver = TrainingDriver::open(loaded_config, rows.clone(), 1234).unwrap();
    let path = root.join("initial/checkpoint.json");
    let before = directory_bytes(&root);
    let (checkpoint, model, loaded_rows) = load_checkpoint_read_only_v1(&path, &table).unwrap();
    assert_eq!(
        checkpoint.state_sha256,
        driver.checkpoint().unwrap().state_sha256
    );
    assert_eq!(model.parameter_sha256(), initial.parameter_sha256());
    assert_eq!(loaded_rows.ids(), &ids);
    for row in 0..rows.rows() {
        assert_eq!(loaded_rows.scaled_row(row), rows.scaled_row(row));
        assert_eq!(loaded_rows.dense_row(row), rows.dense_row(row));
    }
    assert_eq!(directory_bytes(&root), before);

    for field in ["card index pin", "cube table pin", "card database pin"] {
        let mut mismatch = config(&temp.join(field), "b1", Segment::BuilderOnly, 1);
        mismatch.pins.card_index = Some(table.index_pin().to_owned());
        mismatch.pins.cube_table = Some(table.file_sha256().to_owned());
        mismatch.metadata.card_database_sha256 = format!("{KERNEL_CARDDB_HASH:016x}");
        match field {
            "card index pin" => mismatch.pins.card_index = Some("00".repeat(32)),
            "cube table pin" => mismatch.pins.cube_table = Some("00".repeat(32)),
            _ => mismatch.metadata.card_database_sha256 = "0".repeat(16),
        }
        let checkpoint_path = mismatch.root.join("initial/checkpoint.json");
        TrainingDriver::open(mismatch, rows.clone(), 1234).unwrap();
        let error = load_checkpoint_read_only_v1(&checkpoint_path, &table).unwrap_err();
        assert!(error.to_string().contains(field), "{field}: {error}");
    }
    let original: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let zero = serde_json::json!("00".repeat(32));
    for (pointer, replacement, error) in [
        ("/schema", serde_json::json!("wrong"), "schema or state"),
        ("/state_sha256", zero.clone(), "schema or state"),
        (
            "/model/build/parameters/0",
            serde_json::json!(123),
            "schema or state",
        ),
        ("/parameter_layout_sha256", zero.clone(), "schema or state"),
        ("/card_index_sha256", zero.clone(), "schema or state"),
        ("/cube_table_sha256", zero, "schema or state"),
        (
            "/card_database_sha256",
            serde_json::json!("0000000000000000"),
            "schema or state",
        ),
        (
            "/card_index_sha256",
            serde_json::Value::Null,
            "schema or state",
        ),
    ] {
        let mut tampered = original.clone();
        *tampered.pointer_mut(pointer).unwrap() = replacement;
        let path = temp.join("tampered.json");
        let bytes = serde_json::to_vec(&tampered).unwrap();
        fs::write(&path, &bytes).unwrap();
        let failure = load_checkpoint_read_only_v1(&path, &table).unwrap_err();
        assert!(failure.to_string().contains(error), "{pointer}: {failure}");
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn same_game_watchdog_repeat_fires_in_q9() {
    let temp = TempTestDir::new("hang");
    let root = temp.join("b1");
    let pilot = FixturePilot(Arc::new(RepeatWatchdogPilot {
        calls: AtomicUsize::new(0),
        second_call: 1,
    }));
    let mut driver = TrainingDriver::open(
        config(&root, "b1", Segment::BuilderOnly, 1),
        model_rows(),
        1234,
    )
    .unwrap();
    assert_eq!(
        driver.run_next_update(&pool(), &pilot),
        Ok(RunOutcome::Stopped {
            update: 0,
            kind: "watchdog_stop".into(),
        })
    );
    assert!(!root.join("updates/update-0000").exists());
    let stop: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("stops/stop-0000.json")).unwrap()).unwrap();
    assert_eq!(stop["hang"], true);
    assert_eq!(stop["firing"]["rule"]["target"], "hang");
    assert_eq!(stop["firing"]["games"], 1);
}

fn baseline_fixture(
    temp: &TempTestDir,
    run: &str,
    bytes: &[u8],
) -> (CensusBaselinePin, CensusBaselineFiles) {
    let files = CensusBaselineFiles {
        summary: temp.join("summary.json"),
        manifest: temp.join("census-manifest.json"),
        authorization: temp.join("authorization.md"),
    };
    let authorization = b"Synthetic signed authorization";
    let manifest = serde_json::json!({
        "run": run,
        "summary_sha256": sha256_hex(bytes),
        "build_sha256": "22".repeat(32),
        "fence_sha256": "33".repeat(32),
        "authorization_sha256": sha256_hex(authorization),
    });
    let manifest = serde_json::to_vec(&manifest).unwrap();
    fs::write(&files.summary, bytes).unwrap();
    fs::write(&files.manifest, &manifest).unwrap();
    fs::write(&files.authorization, authorization).unwrap();
    (
        CensusBaselinePin {
            run: run.into(),
            summary_sha256: sha256_hex(bytes),
            manifest_sha256: sha256_hex(&manifest),
            build_sha256: "22".repeat(32),
            fence_sha256: "33".repeat(32),
            authorization_sha256: sha256_hex(authorization),
        },
        files,
    )
}

#[test]
fn only_a_matching_pinned_census_summary_enables_full_mode() {
    let temp = TempTestDir::new("baseline");
    let bytes = br#"{"games":1,"completed":1,"halted":0,"stop_kinds":[],"cards":[],"order_errors":[],"stop_kind_mismatches":[]}"#;
    let (baseline, files) = baseline_fixture(&temp, "census-b-r2", bytes);
    let make_config = |root: &Path| {
        let mut config = config(root, "b1", Segment::BuilderOnly, 1);
        config.pins.binary = Some(baseline.build_sha256.clone());
        config.pins.fence_record = Some(baseline.fence_sha256.clone());
        config.tripwire = TripwireMode::Full {
            baseline: baseline.clone(),
        };
        config.tripwire_files = Some(files.clone());
        config
    };

    for (name, binary_matches) in [("wrong-build", false), ("wrong-fence", true)] {
        let root = temp.join(name);
        let mut config = make_config(&root);
        if binary_matches {
            config.pins.fence_record = None;
        } else {
            config.pins.binary = None;
        }
        TrainingDriver::open(config, model_rows(), 1234).unwrap();
        let run: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("run.json")).unwrap()).unwrap();
        assert_eq!(run["tripwire"], serde_json::json!({"mode":"q9"}));
    }
    let root = temp.join("full");
    TrainingDriver::open(make_config(&root), model_rows(), 1234).unwrap();
    let run: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("run.json")).unwrap()).unwrap();
    assert_eq!(
        run["tripwire"]["baseline"]["summary_sha256"],
        baseline.summary_sha256
    );
    let q9_root = temp.join("q9-stays-q9");
    let mut q9 = make_config(&q9_root);
    q9.tripwire = TripwireMode::Q9;
    q9.tripwire_files = None;
    TrainingDriver::open(q9, model_rows(), 1234).unwrap();
    let error = TrainingDriver::open(make_config(&q9_root), model_rows(), 1234)
        .err()
        .unwrap();
    assert!(error
        .to_string()
        .contains("resume changed a run pin, plan or tripwire mode"));

    for (path, artifact) in [
        (&files.manifest, "manifest"),
        (&files.authorization, "authorization"),
    ] {
        let original = fs::read(path).unwrap();
        fs::write(path, b"changed bytes").unwrap();
        let refusal_root = temp.join(artifact);
        let error = TrainingDriver::open(make_config(&refusal_root), model_rows(), 1234)
            .err()
            .unwrap();
        assert!(error.to_string().contains(&format!("{artifact} digest")));
        assert!(!refusal_root.exists());
        fs::write(path, original).unwrap();
    }

    let mut inconsistent = read_value(&files.manifest);
    inconsistent["summary_sha256"] = "55".repeat(32).into();
    let inconsistent = serde_json::to_vec(&inconsistent).unwrap();
    fs::write(&files.manifest, &inconsistent).unwrap();
    let mut requested = make_config(&temp.join("unbound-summary"));
    if let TripwireMode::Full { baseline } = &mut requested.tripwire {
        baseline.manifest_sha256 = sha256_hex(&inconsistent);
    }
    let error = TrainingDriver::open(requested, model_rows(), 1234)
        .err()
        .unwrap();
    assert!(error.to_string().contains("does not bind the summary"));

    fs::write(&files.summary, b"changed bytes").unwrap();
    let error = TrainingDriver::open(make_config(&root), model_rows(), 1234)
        .err()
        .unwrap();
    assert!(error.to_string().contains("summary digest"));
}

fn read_value(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn pick_phase_requires_a_boundary_and_recovers_interrupted_start() {
    let temp = TempTestDir::new("boundary-recovery");
    let root = temp.join("k1");
    let picks = config(&root, "k1", Segment::PickPhase, 1);
    let before = TrainingDriver::open(picks.clone(), model_rows(), 1234)
        .err()
        .unwrap();
    assert!(before
        .to_string()
        .contains("requires a staged builder boundary"));
    assert!(!root.join("run.json").exists());

    let mut builder = TrainingDriver::open(
        config(&temp.join("b1"), "b1", Segment::BuilderOnly, 1),
        model_rows(),
        1234,
    )
    .unwrap();
    let pilot = FixturePilot(Arc::new(NaturalPilot));
    assert_eq!(
        builder.run_next_update(&pool(), &pilot),
        Ok(RunOutcome::Published { update: 0 })
    );
    let expected_builder = builder.checkpoint().unwrap();
    let ready = TrainingDriver::start_pick_phase(&builder, picks.clone()).unwrap();
    let expected = directory_bytes(&root);
    let first = ready.checkpoint().unwrap();
    let source = first.boundary.unwrap();
    assert_eq!(source.builder_run, "b1");
    assert_eq!(
        source.builder_final_state_sha256,
        expected_builder.state_sha256
    );
    drop(ready);

    // The journal was published, but neither destination had been installed.
    fs::remove_file(root.join("initial/checkpoint.json")).unwrap();
    fs::remove_file(root.join("run.json")).unwrap();
    let restored = TrainingDriver::open(picks, model_rows(), 9999).unwrap();
    assert_eq!(
        restored.checkpoint().unwrap().state_sha256,
        first.state_sha256
    );
    assert_eq!(directory_bytes(&root), expected);
}

#[test]
fn checkpoint_hash_covers_heads_lineage_league_and_pin_reasons() {
    let temp = TempTestDir::new("header-tamper");
    let root = temp.join("b1");
    let config = config(&root, "b1", Segment::BuilderOnly, 1);
    TrainingDriver::open_with_lineage(
        config.clone(),
        model_rows(),
        1234,
        vec![LineageSegment {
            segment: Segment::BuilderOnly,
            run: "parent".into(),
            pilots: vec![mtg_kernel::cube_pod_runner_v1::PilotKind::Checkpoint],
        }],
    )
    .unwrap();
    let path = root.join("initial/checkpoint.json");
    let original = read_value(&path);
    for (field, replacement) in [
        ("/head_updates/pick", serde_json::json!(42)),
        ("/lineage", serde_json::json!([])),
        ("/league", serde_json::json!([])),
        ("/pin_reasons", serde_json::json!([])),
    ] {
        let mut modified = original.clone();
        *modified.pointer_mut(field).unwrap() = replacement;
        fs::write(&path, serde_json::to_vec(&modified).unwrap()).unwrap();
        let error = TrainingDriver::open(config.clone(), model_rows(), 1234)
            .err()
            .unwrap();
        assert!(
            error.to_string().contains("schema or state digest"),
            "{field}: {error}"
        );
        let error = prune_checkpoint(&path, PRUNE_HOST).unwrap_err();
        assert!(
            error.to_string().contains("schema or state digest"),
            "{field}: {error}"
        );
    }
}

#[test]
fn stack_cap_and_liveness_are_in_the_run_record_and_stack_cap_reaches_pods() {
    use mtg_kernel::cube_b_census_v1::A2_CAPS;
    let temp = TempTestDir::new("stack-cap");
    let root = temp.join("b1");
    let mut driver = TrainingDriver::open(
        config(&root, "b1", Segment::BuilderOnly, 1),
        model_rows(),
        1234,
    )
    .unwrap();
    let run = read_value(&root.join("run.json"));
    assert_eq!(
        run["caps"]["max_stack_objects"],
        serde_json::json!(A2_CAPS.max_stack_objects)
    );
    assert_eq!(
        run["liveness"],
        mtg_kernel::cube_worker_liveness_v1::LIVENESS
    );
    let expected = A2_CAPS.max_stack_objects;
    struct CapPilot(Option<u32>);
    impl GamePilot for CapPilot {
        fn hand_rule(&self) -> HandRule {
            HandRule::Legacy
        }

        fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
            assert_eq!(caps.max_stack_objects, self.0);
            AlwaysHaltPilot.play(spec, caps)
        }
    }
    let result = driver
        .run_next_update(&pool(), &FixturePilot(Arc::new(CapPilot(expected))))
        .unwrap();
    assert_eq!(
        result,
        RunOutcome::Stopped {
            update: 0,
            kind: "retry_exhausted".into()
        }
    );
    let stop = read_value(&root.join("stops/stop-0000.json"));
    assert_eq!(
        stop["batch"][0]["caps"]["max_stack_objects"],
        serde_json::json!(expected)
    );
}

#[test]
fn checkpoint_sixteen_is_pinned_at_creation_and_recovered_after_copy_loss() {
    let temp = TempTestDir::new("league-sixteen");
    let root = temp.join("b1");
    let config = config(&root, "b1", Segment::BuilderOnly, 17);
    let mut driver = TrainingDriver::open(config.clone(), model_rows(), 1234).unwrap();
    let pilot = FixturePilot(Arc::new(NaturalPilot));
    let cube = pool();
    let initial_snapshot = root.join(&driver.league()[0].path);
    let moved = initial_snapshot.with_extension("test-cache");
    for update in 0..16 {
        // After the first validated load, a second update must use the cached model.
        if update == 1 {
            fs::rename(&initial_snapshot, &moved).unwrap();
        }
        let result = driver.run_next_update(&cube, &pilot);
        if update == 1 {
            fs::rename(&moved, &initial_snapshot).unwrap();
        }
        assert_eq!(result, Ok(RunOutcome::Published { update }));
    }
    assert_snapshot_parameter_digests(&driver);
    assert_eq!(
        driver
            .league()
            .iter()
            .map(|entry| entry.update)
            .collect::<Vec<_>>(),
        [0, 16]
    );
    let snapshot_pin = driver.league()[1].pin.clone();
    let snapshot = root.join(&driver.league()[1].path);
    let snapshot_bytes = fs::read(&snapshot).unwrap();
    let staged = root.join("updates/update-0015/league.json");
    assert_eq!(fs::read(staged).unwrap(), snapshot_bytes);
    assert_eq!(
        read_value(&snapshot)["pin_reasons"],
        serde_json::json!(["league"])
    );
    assert_eq!(
        prune_checkpoint(&snapshot, PRUNE_HOST),
        Err(TrainingDriverError::PinnedCheckpoint)
    );
    let commit = read_value(&root.join("updates/update-0015/commit.json"));
    assert_eq!(commit["files"]["league.json"], sha256_hex(&snapshot_bytes));

    // Restore the content-addressed copy and resume after pruning a historical checkpoint.
    drop(driver);
    fs::remove_file(&snapshot).unwrap();
    let old = root.join("updates/update-0000/checkpoint.json");
    prune_checkpoint(&old, PRUNE_HOST).unwrap();
    assert!(!old.exists());
    assert!(old.with_file_name("checkpoint.pruned").exists());

    let mut reopened = TrainingDriver::open(config, model_rows(), 1234).unwrap();
    assert_eq!(fs::read(&snapshot).unwrap(), snapshot_bytes);
    assert_eq!(reopened.next_update(), 16);
    assert_eq!(
        reopened.run_next_update(&cube, &pilot),
        Ok(RunOutcome::Published { update: 16 })
    );
    assert_snapshot_parameter_digests(&reopened);
    let update = root.join("updates/update-0016");
    let receipt = read_value(&update.join("update.json"));
    assert!(receipt["league_entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|pin| pin == &snapshot_pin));
    let pods: Vec<serde_json::Value> = serde_json::from_reader(flate2::read::GzDecoder::new(
        fs::File::open(update.join("pods.json")).unwrap(),
    ))
    .unwrap();
    assert!(pods
        .iter()
        .flat_map(|pod| pod["decks"].as_array().unwrap())
        .any(|deck| deck["builder"]["pin"] == snapshot_pin));
}

#[test]
fn publication_io_failure_ledgers_the_batch_and_refuses_resume() {
    struct BlockingPilot {
        path: PathBuf,
        fail_rename: bool,
    }
    impl GamePilot for BlockingPilot {
        fn hand_rule(&self) -> HandRule {
            HandRule::Legacy
        }

        fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
            fs::create_dir_all(&self.path).unwrap();
            if self.fail_rename {
                fs::write(self.path.join("blocker"), b"blocks publication").unwrap();
            }
            NaturalPilot.play(spec, caps)
        }
    }

    for fail_rename in [false, true] {
        let temp = TempTestDir::new("publication-io");
        let root = temp.join("b1");
        let config = config(&root, "b1", Segment::BuilderOnly, 1);
        let mut driver = TrainingDriver::open(config.clone(), model_rows(), 1234).unwrap();
        let published = root.join("updates/update-0000");
        let pending = root.join("pending/update-0000");
        let pilot = FixturePilot(Arc::new(BlockingPilot {
            path: if fail_rename {
                published.clone()
            } else {
                pending.join("checkpoint.json")
            },
            fail_rename,
        }));
        let result = driver.run_next_update(&pool(), &pilot);
        assert!(
            matches!(result, Err(TrainingDriverError::Io(_))),
            "fail_rename={fail_rename}: {result:?}"
        );
        let stop = read_value(&root.join("stops/stop-0000.json"));
        assert_eq!(stop["kind"], "io_error");
        assert_eq!(stop["batch_index"], 0);
        assert!(stop.get("update").is_none());
        assert_eq!(stop["batch"].as_array().unwrap().len(), 16);
        assert_eq!(pending.join("commit.json").exists(), fail_rename);
        assert!(!published.join("commit.json").exists());
        if fail_rename {
            fs::remove_file(published.join("blocker")).unwrap();
            fs::remove_dir(&published).unwrap();
        } else {
            assert!(!pending.exists());
        }
        drop(driver);
        assert_eq!(
            TrainingDriver::open(config, model_rows(), 1234).err(),
            Some(TrainingDriverError::StoppedWithoutResolution)
        );
        assert!(!pending.exists());
        assert_eq!(published.join("commit.json").exists(), fail_rename);
    }
}

#[test]
fn retry_exhausted_stop_survives_cleanup_io_failure_without_a_second_stop() {
    struct ReplacePendingOnFirstAttempt {
        pending: PathBuf,
        replaced: AtomicBool,
    }

    impl GamePilot for ReplacePendingOnFirstAttempt {
        fn hand_rule(&self) -> HandRule {
            HandRule::Legacy
        }

        fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
            if !self.replaced.swap(true, Ordering::SeqCst) {
                fs::rename(&self.pending, self.pending.with_extension("saved")).unwrap();
                fs::write(&self.pending, b"blocks directory cleanup").unwrap();
            }
            AlwaysHaltPilot.play(spec, caps)
        }
    }

    let temp = TempTestDir::new("cleanup-io-after-stop");
    let root = temp.join("b1");
    let config = config(&root, "b1", Segment::BuilderOnly, 1);
    let mut driver = TrainingDriver::open(config, model_rows(), 1234).unwrap();
    let pilot = FixturePilot(Arc::new(ReplacePendingOnFirstAttempt {
        pending: root.join("pending/update-0000"),
        replaced: AtomicBool::new(false),
    }));
    assert!(matches!(
        driver.run_next_update(&pool(), &pilot),
        Err(TrainingDriverError::Io(_))
    ));
    assert_eq!(fs::read_dir(root.join("stops")).unwrap().count(), 1);
    let stop = read_value(&root.join("stops/stop-0000.json"));
    assert_eq!(stop["kind"], "retry_exhausted");
    assert_eq!(stop["batch_index"], 0);
}

#[test]
fn non_io_publication_failure_records_its_kind_before_reopen() {
    let temp = TempTestDir::new("publication-invalid");
    let root = temp.join("b1");
    let config = config(&root, "b1", Segment::BuilderOnly, 1);
    let mut driver = TrainingDriver::open(config.clone(), model_rows(), 1234).unwrap();
    fs::create_dir(root.join("watchdog")).unwrap();
    let void_path = root.join("watchdog/update-0000.json");
    fs::write(&void_path, b"conflicting immutable void-execution evidence").unwrap();
    let pilot = FixturePilot(Arc::new(FirstWatchdogPilot {
        fired: AtomicBool::new(false),
    }));
    let error = driver.run_next_update(&pool(), &pilot).unwrap_err();
    assert!(
        matches!(&error, TrainingDriverError::Invalid(message) if message.contains("immutable file differs"))
    );

    let stop_path = root.join("stops/stop-0000.json");
    let stop = read_value(&stop_path);
    assert_eq!(stop["kind"], "invalid");
    assert_eq!(stop["batch_index"], 0);
    assert_eq!(stop["error"], error.to_string());
    assert_eq!(fs::read_dir(root.join("stops")).unwrap().count(), 1);
    drop(driver);
    assert_eq!(
        TrainingDriver::open(config, model_rows(), 1234).err(),
        Some(TrainingDriverError::StoppedWithoutResolution)
    );
    assert_eq!(read_value(&stop_path), stop);
    assert_eq!(fs::read_dir(root.join("stops")).unwrap().count(), 1);
}

#[test]
fn committed_tripwire_survives_rename_failure_without_a_second_stop() {
    let temp = TempTestDir::new("rename-io-after-tripwire");
    let root = temp.join("b1");
    let mut config = config(&root, "b1", Segment::BuilderOnly, 1);
    let summary = br#"{"games":1,"completed":1,"halted":0,"stop_kinds":[],"cards":[],"order_errors":[],"stop_kind_mismatches":[]}"#;
    let (baseline, files) = baseline_fixture(&temp, "census-b", summary);
    config.pins.binary = Some(baseline.build_sha256.clone());
    config.pins.fence_record = Some(baseline.fence_sha256.clone());
    config.tripwire = TripwireMode::Full { baseline };
    config.tripwire_files = Some(files);
    let mut driver = TrainingDriver::open(config.clone(), model_rows(), 1234).unwrap();
    let published = root.join("updates/update-0000");
    fs::create_dir(&published).unwrap();
    fs::write(published.join("blocker"), b"blocks publication").unwrap();

    let seed = pod_play_seed("test", "b1", 0).unwrap();
    let pilot = FixturePilot(Arc::new(StraddlingTripwirePilot {
        halt_action_seeds: (0..8)
            .map(|group| attempt_seeds(game_seed(seed, group), 0).2)
            .collect(),
        watchdog_action_seed: attempt_seeds(game_seed(seed, 8), 0).2,
        watchdog: FirstWatchdogPilot {
            fired: AtomicBool::new(false),
        },
    }));
    assert!(matches!(
        driver.run_next_update(&pool(), &pilot),
        Err(TrainingDriverError::Io(_))
    ));
    let staged_stop = root.join("pending/update-0000/stop.json");
    let bytes = fs::read(staged_stop).unwrap();
    let stop: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(stop["kind"], "tripwire");
    assert!(!root.join("stops").exists());
    fs::remove_file(published.join("blocker")).unwrap();
    fs::remove_dir(published).unwrap();
    drop(driver);
    assert_eq!(
        TrainingDriver::open(config, model_rows(), 1234).err(),
        Some(TrainingDriverError::StoppedWithoutResolution)
    );
    assert_eq!(fs::read_dir(root.join("stops")).unwrap().count(), 1);
    assert_eq!(fs::read(root.join("stops/stop-0000.json")).unwrap(), bytes);
}

#[test]
fn model_seat_error_abandons_the_batch_with_its_own_stop_kind() {
    let temp = TempTestDir::new("seat-error");
    let root = temp.join("b1");
    let config = config(&root, "b1", Segment::BuilderOnly, 1);
    let mut ids = basic_land_ids().unwrap().to_vec();
    ids.sort_unstable();
    let rows = Arc::new(
        ModelCardRowsV1::with_registry_basics_v1(ids, 1, vec![0.0; 5], 1, vec![0.0; 5]).unwrap(),
    );
    let mut driver = TrainingDriver::open(config.clone(), rows.clone(), 1234).unwrap();
    let error = driver
        .run_next_update(&pool(), &FixturePilot(Arc::new(NaturalPilot)))
        .unwrap_err();
    assert!(matches!(
        &error,
        TrainingDriverError::Pod(mtg_kernel::cube_pod_runner_v1::PodRunnerError::Seat(_))
    ));
    let stop_path = root.join("stops/stop-0000.json");
    let stop = read_value(&stop_path);
    assert_eq!(stop["kind"], "seat_error");
    assert_eq!(stop["error"], error.to_string());
    assert!(!root.join("updates/update-0000").exists());
    assert!(!root.join("pending/update-0000").exists());
    drop(driver);
    assert_eq!(
        TrainingDriver::open(config, rows, 1234).err(),
        Some(TrainingDriverError::StoppedWithoutResolution)
    );
    assert_eq!(read_value(&stop_path), stop);
}

#[test]
fn optimizer_failure_keeps_its_true_stop_kind() {
    use mtg_kernel::cube_training_driver_v1::Checkpoint;
    let temp = TempTestDir::new("failed-update");
    let root = temp.join("b1");
    let config = config(&root, "b1", Segment::BuilderOnly, 1);
    TrainingDriver::open(config.clone(), model_rows(), 1234).unwrap();
    let path = root.join("initial/checkpoint.json");
    let mut checkpoint: Checkpoint = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    checkpoint.model.build.adam_step = u64::MAX;
    checkpoint.state_sha256.clear();
    let mut canonical = b"mtg-kernel-cube-checkpoint-state/v1\0".to_vec();
    serde_json::to_writer(&mut canonical, &checkpoint).unwrap();
    checkpoint.state_sha256 = sha256_hex(&canonical);
    fs::write(&path, serde_json::to_vec(&checkpoint).unwrap()).unwrap();
    let mut driver = TrainingDriver::open(config.clone(), model_rows(), 1234).unwrap();
    assert!(matches!(
        driver.run_next_update(&pool(), &FixturePilot(Arc::new(NaturalPilot))),
        Err(TrainingDriverError::Update(_))
    ));
    let stop_path = root.join("stops/stop-0000.json");
    let stop = read_value(&stop_path);
    assert_eq!(stop["kind"], "update_failed");
    assert!(stop["error"]
        .as_str()
        .unwrap()
        .contains("Adam counter overflow"));
    assert!(!root.join("pending/update-0000").exists());
    drop(driver);
    assert_eq!(
        TrainingDriver::open(config, model_rows(), 1234)
            .err()
            .unwrap(),
        TrainingDriverError::StoppedWithoutResolution
    );
    assert_eq!(read_value(&stop_path), stop);
}

#[test]
fn shakedown_label_and_switch_are_validated() {
    let temp = TempTestDir::new("plan-label");
    let mut invalid_label = config(&temp.join("label"), "b1", Segment::BuilderOnly, 1);
    invalid_label.label = "shakedown".into();
    let error = TrainingDriver::open(invalid_label, model_rows(), 1234)
        .err()
        .unwrap();
    assert!(error.to_string().contains("shakedown label and namespace"));
    let mut invalid_switch = config(&temp.join("switch"), "b1", Segment::BuilderOnly, 2);
    invalid_switch.pilot.switch = Some(PilotSwitch {
        update: 1,
        gate: Some(pilot_pin()),
    });
    let error = TrainingDriver::open(invalid_switch, model_rows(), 1234)
        .err()
        .unwrap();
    assert!(error.to_string().contains("nonboundary pilot switch"));
}

#[test]
fn retry_exhaustion_after_a_watchdog_keeps_the_first_expiry() {
    struct WatchdogThenCap(AtomicBool);
    impl GamePilot for WatchdogThenCap {
        fn hand_rule(&self) -> HandRule {
            HandRule::Legacy
        }

        fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
            let mut outcome = AlwaysHaltPilot.play(spec, caps);
            if !self.0.swap(true, Ordering::SeqCst) {
                outcome.end = watchdog_game_end();
            }
            outcome
        }
    }
    let temp = TempTestDir::new("watchdog-then-cap");
    let root = temp.join("b1");
    let mut driver = TrainingDriver::open(
        config(&root, "b1", Segment::BuilderOnly, 1),
        model_rows(),
        1234,
    )
    .unwrap();
    let pilot = FixturePilot(Arc::new(WatchdogThenCap(AtomicBool::new(false))));
    assert_eq!(
        driver.run_next_update(&pool(), &pilot),
        Ok(RunOutcome::Stopped {
            update: 0,
            kind: "retry_exhausted".into(),
        })
    );
    let stop = read_value(&root.join("stops/stop-0000.json"));
    assert_eq!(stop["first_watchdog_pod"], 0);
    assert_eq!(stop["first_watchdog_game"], 0);
    let original = read_value(&root.join("watchdog/update-0000.json"));
    assert_eq!(original["attempts"][0]["stop_kind"], "terminal:watchdog");
    assert!(!root.join("updates/update-0000").exists());
}

fn rewrite_committed_file(update: &Path, name: &str, bytes: &[u8]) {
    let commit_path = update.join("commit.json");
    let mut commit = read_value(&commit_path);
    commit["files"][name] = serde_json::json!(sha256_hex(bytes));
    fs::write(update.join(name), bytes).unwrap();
    fs::write(commit_path, serde_json::to_vec(&commit).unwrap()).unwrap();
}

#[test]
fn resume_checks_receipt_binding_and_rejects_missing_game_fields() {
    use std::io::Write;
    let temp = TempTestDir::new("invalid-published");
    let root = temp.join("b1");
    let config = config(&root, "b1", Segment::BuilderOnly, 2);
    let mut driver = TrainingDriver::open(config.clone(), model_rows(), 1234).unwrap();
    let pilot = FixturePilot(Arc::new(NaturalPilot));
    assert_eq!(
        driver.run_next_update(&pool(), &pilot),
        Ok(RunOutcome::Published { update: 0 })
    );
    drop(driver);
    let update = root.join("updates/update-0000");
    let original_receipt = fs::read(update.join("update.json")).unwrap();
    let mut receipt = read_value(&update.join("update.json"));
    receipt["after_state_sha256"] = serde_json::json!("00".repeat(32));
    rewrite_committed_file(
        &update,
        "update.json",
        &serde_json::to_vec(&receipt).unwrap(),
    );
    let error = TrainingDriver::open(config.clone(), model_rows(), 1234)
        .err()
        .unwrap();
    assert!(error
        .to_string()
        .contains("differs from its published update receipt"));
    rewrite_committed_file(&update, "update.json", &original_receipt);

    let mut pods: Vec<serde_json::Value> = serde_json::from_reader(flate2::read::GzDecoder::new(
        fs::File::open(update.join("pods.json")).unwrap(),
    ))
    .unwrap();
    pods[0].as_object_mut().unwrap().remove("games");
    let mut bytes = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    bytes
        .write_all(&serde_json::to_vec(&pods).unwrap())
        .unwrap();
    rewrite_committed_file(&update, "pods.json", &bytes.finish().unwrap());
    let error = TrainingDriver::open(config, model_rows(), 1234)
        .err()
        .unwrap();
    assert!(error.to_string().contains("missing field") && error.to_string().contains("games"));
}

#[cfg(feature = "m5-driver-fixtures")]
fn split_json_array_elements(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut elements = Vec::new();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut start = None;
    for (i, &b) in bytes.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => {
                if depth == 0 {
                    start = Some(i);
                }
                depth += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    if let Some(s) = start.take() {
                        elements.push(&text[s..=i]);
                    }
                }
            }
            _ => {}
        }
    }
    elements
}

#[test]
fn signed_shakedown_checkpoint_marks_match_a6_and_d0() {
    let b1 = RunConfig::shakedown(PathBuf::new(), "b1", Segment::BuilderOnly);
    let k1 = RunConfig::shakedown(PathBuf::new(), "k1", Segment::PickPhase);
    assert_eq!(b1.marks.dose_reads, [32, 64, 96, 128]);
    assert_eq!(b1.marks.owner_views, b1.marks.dose_reads);
    assert!(k1.marks.dose_reads.is_empty());
    assert_eq!(k1.marks.owner_views, [64, 128]);
}

#[test]
fn d8_pending_and_published_copies_reconcile_by_batch_number() {
    // Finding 3: D0/D8 stores keep their directory spellings. Conflicting pending
    // and published copies named update-1 are refused before any receipt.
    let temp = TempTestDir::new("d8-batch-number");
    let root = temp.join("b1");
    let pilot = FixturePilot(Arc::new(NaturalPilot));
    let mut driver = TrainingDriver::open(
        config(&root, "b1", Segment::BuilderOnly, 2),
        model_rows(),
        1234,
    )
    .unwrap();
    for update in 0..2 {
        assert_eq!(
            driver.run_next_update(&pool(), &pilot),
            Ok(RunOutcome::Published { update })
        );
    }
    drop(driver);
    fs::rename(
        root.join("updates/update-0001"),
        root.join("updates/update-1"),
    )
    .unwrap();
    let pending = root.join("pending/update-1");
    fs::create_dir_all(&pending).unwrap();
    for entry in fs::read_dir(root.join("updates/update-1")).unwrap() {
        let path = entry.unwrap().path();
        fs::copy(&path, pending.join(path.file_name().unwrap())).unwrap();
    }
    fs::write(pending.join("update.json"), b"{}\n").unwrap();
    let mut commit = read_value(&pending.join("commit.json"));
    commit["files"]["update.json"] = sha256_hex(b"{}\n").into();
    fs::write(
        pending.join("commit.json"),
        serde_json::to_vec_pretty(&commit).unwrap(),
    )
    .unwrap();
    fs::write(root.join("runner-active.json"), b"null\n").unwrap();
    let proof = manifest_resume(&temp.join("manifest.md"), "b1", 2);

    let before = directory_bytes(&root);
    let mut resume = config(&root, "b1", Segment::BuilderOnly, 2);
    resume.resume = Some(proof.clone());
    let error = TrainingDriver::open(resume, model_rows(), 1234)
        .err()
        .expect("conflicting copies of a batch are refused");
    assert!(error.to_string().contains("commits differ"), "{error}");
    assert_eq!(directory_bytes(&root), before);

    // Without the conflicting copy, the same proof still authorizes the resume.
    fs::remove_dir_all(&pending).unwrap();
    fs::rename(
        root.join("updates/update-1"),
        root.join("updates/update-0001"),
    )
    .unwrap();
    let mut retry = config(&root, "b1", Segment::BuilderOnly, 2);
    retry.resume = Some(proof);
    let resumed = TrainingDriver::open(retry, model_rows(), 1234).expect("retry");
    assert_eq!(resumed.next_update(), 2);
}

#[test]
fn d8_alias_and_same_name_copies_are_settled_before_any_receipt() {
    // Finding 3: equal commits under different spellings are aliases and are
    // refused before a receipt; the same name with an equal commit is reused.
    let temp = TempTestDir::new("d8-batch-alias");
    let root = temp.join("b1");
    let pilot = FixturePilot(Arc::new(NaturalPilot));
    let mut driver = TrainingDriver::open(
        config(&root, "b1", Segment::BuilderOnly, 2),
        model_rows(),
        1234,
    )
    .unwrap();
    for update in 0..2 {
        assert_eq!(
            driver.run_next_update(&pool(), &pilot),
            Ok(RunOutcome::Published { update })
        );
    }
    drop(driver);
    let copy_batch = |name: &str| {
        let pending = root.join("pending").join(name);
        fs::create_dir_all(&pending).unwrap();
        for entry in fs::read_dir(root.join("updates/update-0001")).unwrap() {
            let path = entry.unwrap().path();
            fs::copy(&path, pending.join(path.file_name().unwrap())).unwrap();
        }
        pending
    };
    fs::write(root.join("runner-active.json"), b"null\n").unwrap();
    let proof = manifest_resume(&temp.join("manifest.md"), "b1", 2);

    let alias = copy_batch("update-1");
    let before = directory_bytes(&root);
    let mut resume = config(&root, "b1", Segment::BuilderOnly, 2);
    resume.resume = Some(proof.clone());
    let error = TrainingDriver::open(resume, model_rows(), 1234)
        .err()
        .expect("an aliased copy of a batch is refused");
    assert!(error.to_string().contains("different names"), "{error}");
    assert_eq!(directory_bytes(&root), before);

    // The same name with an equal commit: recovery reuses the published copy, and
    // the same proof, still unspent, resumes.
    fs::remove_dir_all(&alias).unwrap();
    let same = copy_batch("update-0001");
    let published = fs::read(root.join("updates/update-0001/commit.json")).unwrap();
    let mut retry = config(&root, "b1", Segment::BuilderOnly, 2);
    retry.resume = Some(proof);
    let resumed = TrainingDriver::open(retry, model_rows(), 1234).expect("retry");
    assert_eq!(resumed.next_update(), 2);
    drop(resumed);
    assert!(!same.exists());
    assert_eq!(
        fs::read(root.join("updates/update-0001/commit.json")).unwrap(),
        published
    );
}

#[test]
fn d8_two_pending_copies_of_one_batch_are_refused_before_any_receipt() {
    // Finding 2: two pending spellings of the next batch, with no published copy,
    // are refused before a receipt; the same proof resumes once one is removed.
    let temp = TempTestDir::new("d8-pending-aliases");
    let root = temp.join("b1");
    let pilot = FixturePilot(Arc::new(NaturalPilot));
    let mut driver = TrainingDriver::open(
        config(&root, "b1", Segment::BuilderOnly, 3),
        model_rows(),
        1234,
    )
    .unwrap();
    for update in 0..3 {
        assert_eq!(
            driver.run_next_update(&pool(), &pilot),
            Ok(RunOutcome::Published { update })
        );
    }
    drop(driver);
    fs::create_dir_all(root.join("pending")).unwrap();
    fs::rename(
        root.join("updates/update-0002"),
        root.join("pending/update-0002"),
    )
    .unwrap();
    let alias = root.join("pending/update-2");
    fs::create_dir_all(&alias).unwrap();
    for entry in fs::read_dir(root.join("pending/update-0002")).unwrap() {
        let path = entry.unwrap().path();
        fs::copy(&path, alias.join(path.file_name().unwrap())).unwrap();
    }
    fs::write(root.join("runner-active.json"), b"null\n").unwrap();
    let proof = manifest_resume(&temp.join("manifest.md"), "b1", 3);

    let before = directory_bytes(&root);
    let mut resume = config(&root, "b1", Segment::BuilderOnly, 3);
    resume.resume = Some(proof.clone());
    let error = TrainingDriver::open(resume, model_rows(), 1234)
        .err()
        .expect("two pending copies of a batch are refused");
    assert!(error.to_string().contains("two pending copies"), "{error}");
    assert_eq!(directory_bytes(&root), before);

    fs::remove_dir_all(&alias).unwrap();
    let mut retry = config(&root, "b1", Segment::BuilderOnly, 3);
    retry.resume = Some(proof);
    let resumed = TrainingDriver::open(retry, model_rows(), 1234).expect("retry");
    assert_eq!(resumed.next_update(), 3);
}

/// M5 driver tests that open `m5-train` plans without a launcher binding. They
/// need the test-only `m5-driver-fixtures` feature (finding 7 of the PR2 review).
#[cfg(feature = "m5-driver-fixtures")]
mod m5_driver_fixtures {
    use super::*;

    #[test]
    fn m5_l3_host_loss_replays_interrupted_batch_with_exact_checkpoint_and_straddling_tripwire_parity(
    ) {
        use mtg_kernel::cube_pod_runner_v1::{PodRecordVersion, POD_RECORD_SCHEMA_V3};
        use mtg_kernel::cube_seat_v1::{PilotSampleCounts, M4_INTERFACES_VERSION_V3};
        use mtg_kernel::cube_training_driver_v1::HostLossPolicy;

        struct StraddlingPilot;
        impl GamePilot for StraddlingPilot {
            fn hand_rule(&self) -> HandRule {
                HandRule::Legacy
            }

            fn play(&self, spec: &AttemptSpec<'_>, _caps: &GameCaps) -> AttemptOutcome {
                let mut counts = PilotSampleCounts::default();
                let card = spec.decks[0].card_ids()[0];
                counts.decisions = 2;
                counts.offered_decisions_by_card.insert(card, 2);
                counts.offered_actions_by_card.insert(card, 3);
                counts.chosen_by_card.insert(card, 1);
                AttemptOutcome {
                    decisions: 2,
                    physical_decisions: Some(2),
                    policy_steps: Some(2),
                    end: GameEnd::Natural {
                        winner_seat: Some(spec.seats[(spec.action_seed % 2) as usize]),
                        reason: "m5-l3-fixture".to_owned(),
                    },
                    last_action_source: Some(card),
                    first_player_seat: Some(spec.seats[0]),
                    last_acting_seat: Some(spec.seats[(spec.action_seed % 2) as usize]),
                    pilot_sample: Some(counts),
                }
            }
        }

        let make_m5_cfg = |root: &Path| {
            let mut cfg = RunConfig::m5_unbound_fixture(
                root,
                "b1",
                Segment::BuilderOnly,
                2,
                PilotSchedule {
                    initial: PilotSelection::Checkpoint { pin: pilot_pin() },
                    switch: None,
                },
            );
            cfg.runtime_host = Some(M5_TEST_HOST.to_owned());
            cfg
        };

        let temp = TempTestDir::new("m5-l3-replay");
        let direct_root = temp.join("direct");
        let cube = pool();
        let pilot = FixturePilot(Arc::new(StraddlingPilot));

        // Uninterrupted reference execution across 2 updates (2,240 games, straddling the rolling window).
        let mut direct =
            TrainingDriver::open(make_m5_cfg(&direct_root), model_rows(), 1234).unwrap();
        for u in 0..2 {
            assert_eq!(
                direct.run_next_update(&cube, &pilot),
                Ok(RunOutcome::Published { update: u })
            );
        }
        let direct_sha = direct.checkpoint_state_sha256().to_owned();
        let direct_u1_ckpt =
            fs::read(direct_root.join("updates/update-0001/checkpoint.json")).unwrap();
        let direct_u1_pods = fs::read(direct_root.join("updates/update-0001/pods.json")).unwrap();
        let direct_u1_sample = fs::read(direct_root.join("pilot_path/update-0001.json")).unwrap();
        let direct_tripwire_games = tripwire_games_for_test(&direct_root).unwrap();
        assert_eq!(direct_tripwire_games, 2 * 16 * 70);
        drop(direct);

        // Simulate host loss mid-uncommitted update 1 (partial pods staged in pending/update-0001, no commit.json,
        // runner-active.json left behind).
        let replay_root = temp.join("replay");
        let mut interrupted =
            TrainingDriver::open(make_m5_cfg(&replay_root), model_rows(), 1234).unwrap();
        assert_eq!(
            interrupted.run_next_update(&cube, &pilot),
            Ok(RunOutcome::Published { update: 0 })
        );
        drop(interrupted);
        let pending_u1 = replay_root.join("pending/update-0001/partial");
        fs::create_dir_all(&pending_u1).unwrap();
        fs::write(pending_u1.join("pod-000016.json"), b"{\"partial\":true}").unwrap();
        fs::write(replay_root.join("runner-active.json"), b"null\n").unwrap();

        // R1 check: relaunching without a resume entry under L3 ReplayInterruptedBatch
        // must fail closed with ResumeAuthorizationRequired and write NO stops/ record,
        // leaving proof-backed recovery possible.
        let no_proof_cfg = make_m5_cfg(&replay_root);
        assert_eq!(
            TrainingDriver::open(no_proof_cfg, model_rows(), 1234).err(),
            Some(TrainingDriverError::ResumeAuthorizationRequired)
        );
        assert!(
            !replay_root.join("stops").exists()
                || fs::read_dir(replay_root.join("stops"))
                    .unwrap()
                    .next()
                    .is_none(),
            "unproven L3 relaunch must not write a permanent process_death stop"
        );

        // Verify D0 AbandonTouchedBatch would refuse this exact state, while M5 ReplayInterruptedBatch
        // recovers cleanly with a pinned host-loss resume entry.
        let mut resume_cfg = make_m5_cfg(&replay_root);
        assert_eq!(
            resume_cfg.host_loss_policy,
            HostLossPolicy::ReplayInterruptedBatch
        );
        assert_eq!(resume_cfg.pod_record_version, PodRecordVersion::V3);
        assert_eq!(resume_cfg.interfaces, M4_INTERFACES_VERSION_V3);
        assert!(!resume_cfg.fill_pod_tails);
        resume_cfg.resume = Some(m5_manifest_resume(
            &temp.join("m5-resume.md"),
            "m5-train/b1",
            1,
            M5_TEST_HOST,
        ));

        let mut resumed = TrainingDriver::open(resume_cfg, model_rows(), 1234).unwrap();
        assert_eq!(resumed.next_update(), 1);
        assert!(!replay_root.join("pending/update-0001").exists());
        assert_eq!(
            resumed.run_next_update(&cube, &pilot),
            Ok(RunOutcome::Published { update: 1 })
        );
        assert_eq!(resumed.checkpoint_state_sha256(), direct_sha);
        assert_eq!(
            fs::read(replay_root.join("updates/update-0001/checkpoint.json")).unwrap(),
            direct_u1_ckpt
        );
        assert_eq!(
            fs::read(replay_root.join("updates/update-0001/pods.json")).unwrap(),
            direct_u1_pods
        );
        assert_eq!(
            fs::read(replay_root.join("pilot_path/update-0001.json")).unwrap(),
            direct_u1_sample
        );
        assert_eq!(
            fs::read(replay_root.join("updates/update-0001/pilot_path.json")).unwrap(),
            direct_u1_sample
        );
        assert_eq!(
            tripwire_games_for_test(&replay_root).unwrap(),
            direct_tripwire_games
        );
        drop(resumed);

        // Check v3 schema: timing sidecar stays outside commit.json, while deterministic
        // pilot_path.json is pinned in commit.json and recovered idempotently if deleted.
        let commit = read_value(&replay_root.join("updates/update-0001/commit.json"));
        let commit_files = commit["files"].as_object().unwrap();
        assert!(!commit_files.contains_key("timing"));
        assert!(commit_files.contains_key("pilot_path.json"));
        assert!(replay_root
            .join("timing/update-0001/pod-000016.jsonl")
            .is_file());
        fs::remove_file(replay_root.join("pilot_path/update-0001.json")).unwrap();
        let reopened = TrainingDriver::open(make_m5_cfg(&replay_root), model_rows(), 1234).unwrap();
        drop(reopened);
        assert_eq!(
            fs::read(replay_root.join("pilot_path/update-0001.json")).unwrap(),
            direct_u1_sample
        );
        let mut pods_raw = String::new();
        std::io::Read::read_to_string(
            &mut flate2::read::GzDecoder::new(
                fs::File::open(replay_root.join("updates/update-0001/pods.json")).unwrap(),
            ),
            &mut pods_raw,
        )
        .unwrap();
        let raw_pods = split_json_array_elements(&pods_raw);
        assert_eq!(raw_pods.len(), 16);
        mtg_kernel::cube_pod_runner_v1::validate_pod_record_json(raw_pods[0]).unwrap();
        let pods: Vec<serde_json::Value> = serde_json::from_str(&pods_raw).unwrap();
        assert_eq!(pods[0]["schema"], POD_RECORD_SCHEMA_V3);
        assert_eq!(pods[0]["interfaces"], M4_INTERFACES_VERSION_V3);
        let a0 = &pods[0]["games"][0]["attempts"][0];
        assert!(a0["first_player_seat"].is_u64());
        assert!(a0["last_acting_seat"].is_u64());
        assert!(matches!(
            a0["last_acting_arm"].as_str(),
            Some("learning" | "older" | "fixture")
        ));

        // Idempotent reopen on clean recovered root changes no byte.
        let reopened = TrainingDriver::open(make_m5_cfg(&replay_root), model_rows(), 1234).unwrap();
        assert_eq!(reopened.checkpoint_state_sha256(), direct_sha);
    }

    #[test]
    fn m5_l3_host_loss_preserves_execution_zero_watchdog_and_enforces_hang_on_second_expiry() {
        struct AlwaysWatchdogPilot;
        impl GamePilot for AlwaysWatchdogPilot {
            fn hand_rule(&self) -> HandRule {
                HandRule::Legacy
            }

            fn play(&self, spec: &AttemptSpec<'_>, _caps: &GameCaps) -> AttemptOutcome {
                AttemptOutcome {
                    decisions: 1,
                    physical_decisions: None,
                    policy_steps: None,
                    end: watchdog_game_end(),
                    last_action_source: None,
                    first_player_seat: Some(spec.seats[0]),
                    last_acting_seat: None,
                    pilot_sample: None,
                }
            }
        }

        let temp = TempTestDir::new("m5-l3-watchdog-distinct");
        let root = temp.join("b1");
        let make_cfg = || {
            let mut cfg = RunConfig::m5_unbound_fixture(
                &root,
                "b1",
                Segment::BuilderOnly,
                1,
                PilotSchedule {
                    initial: PilotSelection::Checkpoint { pin: pilot_pin() },
                    switch: None,
                },
            );
            cfg.runtime_host = Some(M5_TEST_HOST.to_owned());
            cfg
        };
        let mut driver = TrainingDriver::open(make_cfg(), model_rows(), 1234).unwrap();
        drop(driver);

        // Simulate execution 0 already expired on watchdog (pod 0, game 0) and persisted
        // watchdog/update-0000.json, followed by a host loss mid-execution-1.
        fs::create_dir_all(root.join("watchdog")).unwrap();
        let void_record = serde_json::json!({
            "schema": "mtg-kernel-cube-stop/v1",
            "kind": "watchdog_void",
            "run": "b1",
            "batch_index": 0,
            "pod": 0,
            "pairing": 0,
            "game": 0,
            "decks": [0, 1],
            "attempts": [{"deal_seed": 1, "stop_kind": "terminal:watchdog", "last_action_source": null}],
            "hang": null,
            "first_watchdog_pod": 0,
            "first_watchdog_game": 0,
            "second_watchdog_pod": null,
            "second_watchdog_game": null,
            "firing": null,
            "process_death": null,
            "error": null,
            "batch": []
        });
        // #1161 finding 6: a replay accepts only the canonical writer's bytes
        // (pretty JSON of the record, then one newline), as the driver writes them.
        let void_record: mtg_kernel::cube_training_driver_v1::StopRecord =
            serde_json::from_value(void_record).unwrap();
        let mut void_bytes = serde_json::to_vec_pretty(&void_record).unwrap();
        void_bytes.push(b'\n');
        fs::write(root.join("watchdog/update-0000.json"), void_bytes).unwrap();
        fs::create_dir_all(root.join("pending/update-0000/partial")).unwrap();
        fs::write(root.join("runner-active.json"), b"null\n").unwrap();

        let mut resume_cfg = make_cfg();
        resume_cfg.resume = Some(m5_manifest_resume(
            &temp.join("wd-resume.md"),
            "m5-train/b1",
            0,
            M5_TEST_HOST,
        ));
        driver = TrainingDriver::open(resume_cfg, model_rows(), 1234).unwrap();
        let pilot = FixturePilot(Arc::new(AlwaysWatchdogPilot));
        // Must immediately trigger hang/watchdog_stop on execution 1 (NOT grant another watchdog retry!).
        assert_eq!(
            driver.run_next_update(&pool(), &pilot),
            Ok(RunOutcome::Stopped {
                update: 0,
                kind: "watchdog_stop".to_owned(),
            })
        );
        let stop = read_value(&root.join("stops/stop-0000.json"));
        assert_eq!(stop["hang"], true);
        assert_eq!(stop["first_watchdog_pod"], 0);
        assert_eq!(stop["first_watchdog_game"], 0);
        assert_eq!(stop["second_watchdog_pod"], 0);
        assert_eq!(stop["second_watchdog_game"], 0);
        assert_eq!(stop["firing"]["rule"]["target"], "hang");
        drop(driver);

        // Ledger precedence over the watchdog budget: a later host loss with a resume
        // entry never reopens the stopped batch. Nothing in the store changes, and the
        // execution-0 watchdog record and the ledgered stop stay as they are.
        fs::create_dir_all(root.join("pending/update-0000/partial")).unwrap();
        fs::write(root.join("runner-active.json"), b"null\n").unwrap();
        let before = directory_bytes(&root);
        let mut again = make_cfg();
        again.resume = Some(m5_manifest_resume(
            &temp.join("wd-resume-again.md"),
            "m5-train/b1",
            0,
            M5_TEST_HOST,
        ));
        let error = TrainingDriver::open(again, model_rows(), 1234)
            .err()
            .expect("a ledgered stop is never resumed");
        assert!(error.to_string().contains("holds a stop record"), "{error}");
        assert_eq!(directory_bytes(&root), before);
    }

    #[test]
    fn m5_v3_null_attribution_worker_parity_and_fill_pod_tails_ordered_stop() {
        use mtg_kernel::cube_seat_v1::PilotSampleCounts;

        // Pilot that exercises:
        // - attempt 0 halt with decisions == 0 (explicit null last_acting_seat & last_acting_arm)
        // - attempt 1 completed with non-null first_player_seat, last_acting_seat, last_acting_arm
        // - deterministic sampled offered/chosen counts across 1 vs 4 workers.
        struct ZeroDecisionThenNaturalPilot {
            attempt0_action_seed: u64,
        }
        impl GamePilot for ZeroDecisionThenNaturalPilot {
            fn hand_rule(&self) -> HandRule {
                HandRule::Legacy
            }

            fn play(&self, spec: &AttemptSpec<'_>, _caps: &GameCaps) -> AttemptOutcome {
                if spec.action_seed == self.attempt0_action_seed {
                    return AttemptOutcome {
                        decisions: 0,
                        physical_decisions: Some(0),
                        policy_steps: Some(0),
                        end: GameEnd::SessionError {
                            code: "reset_failed".to_owned(),
                            message: "zero-decision halt".to_owned(),
                        },
                        last_action_source: None,
                        first_player_seat: None,
                        last_acting_seat: None,
                        pilot_sample: None,
                    };
                }
                let card = spec.decks[0].card_ids()[0];
                let mut counts = PilotSampleCounts {
                    decisions: 4,
                    offered_decisions_null: 2,
                    offered_actions_null: 3,
                    chosen_null: 2,
                    ..PilotSampleCounts::default()
                };
                counts.offered_decisions_by_card.insert(card, 3);
                counts.offered_actions_by_card.insert(card, 5);
                counts.chosen_by_card.insert(card, 2);
                AttemptOutcome {
                    decisions: 4,
                    physical_decisions: Some(4),
                    policy_steps: Some(4),
                    end: GameEnd::Natural {
                        winner_seat: Some(spec.seats[1]),
                        reason: "natural".to_owned(),
                    },
                    last_action_source: Some(card),
                    first_player_seat: Some(spec.seats[0]),
                    last_acting_seat: Some(spec.seats[1]),
                    pilot_sample: Some(counts),
                }
            }
        }

        let temp = TempTestDir::new("m5-v3-worker-parity");
        let cube = pool();
        let pod0_play_seed =
            mtg_kernel::cube_pod_runner_v1::pod_play_seed("m5-train", "b1", 0).unwrap();
        let pod0_game0_seed = mtg_kernel::cube_draft_v1::game_seed(pod0_play_seed, 0);
        let attempt0_action_seed =
            mtg_kernel::cube_pod_runner_v1::attempt_seeds(pod0_game0_seed, 0).2;
        let pilot = FixturePilot(Arc::new(ZeroDecisionThenNaturalPilot {
            attempt0_action_seed,
        }));

        let run_with_workers = |name: &str, workers: usize| {
            let root = temp.join(name);
            let mut cfg = RunConfig::m5_unbound_fixture(
                &root,
                "b1",
                Segment::BuilderOnly,
                1,
                PilotSchedule {
                    initial: PilotSelection::Checkpoint { pin: pilot_pin() },
                    switch: None,
                },
            );
            cfg.workers = workers;
            cfg.pilot_sample_denom = 4;
            let mut driver = TrainingDriver::open(cfg, model_rows(), 1234).unwrap();
            assert_eq!(
                driver.run_next_update(&cube, &pilot),
                Ok(RunOutcome::Published { update: 0 })
            );
            (
                driver.checkpoint_state_sha256().to_owned(),
                fs::read(root.join("updates/update-0000/pods.json")).unwrap(),
                fs::read(root.join("pilot_path/update-0000.json")).unwrap(),
                root,
            )
        };

        let (sha1, pods1, sample1, root1) = run_with_workers("w1", 1);
        let (sha4, pods4, sample4, _root4) = run_with_workers("w4", 4);
        assert_eq!(sha1, sha4);
        assert_eq!(pods1, pods4);
        assert_eq!(sample1, sample4);

        let sample_doc = read_value(&root1.join("pilot_path/update-0000.json"));
        assert_eq!(sample_doc["sample_denom"], 4);
        assert_eq!(sample_doc["total_games"], 16 * 70);
        assert!(sample_doc["sampled_games"].as_u64().unwrap() > 0);
        let sampled_decisions = sample_doc["sampled_decisions"].as_u64().unwrap();
        assert!(sampled_decisions > 0);
        assert_eq!(sample_doc["sampled_refused_decisions"], 0);
        let chosen_card_sum: u64 = sample_doc["chosen_by_card"]
            .as_object()
            .unwrap()
            .values()
            .map(|v| v.as_u64().unwrap())
            .sum();
        let chosen_null = sample_doc["chosen_null"].as_u64().unwrap();
        assert_eq!(chosen_card_sum + chosen_null, sampled_decisions);

        // R3 check: an uninstrumented pilot that omits pilot_sample on a sampled
        // game with decisions > 0 must fail closed instead of silently reporting zeros.
        struct UninstrumentedPilot;
        impl GamePilot for UninstrumentedPilot {
            fn hand_rule(&self) -> HandRule {
                HandRule::Legacy
            }

            fn play(&self, spec: &AttemptSpec<'_>, _caps: &GameCaps) -> AttemptOutcome {
                AttemptOutcome {
                    decisions: 2,
                    physical_decisions: Some(2),
                    policy_steps: Some(2),
                    end: GameEnd::Natural {
                        winner_seat: Some(spec.seats[0]),
                        reason: "natural".to_owned(),
                    },
                    last_action_source: None,
                    first_player_seat: Some(spec.seats[0]),
                    last_acting_seat: Some(spec.seats[0]),
                    pilot_sample: None,
                }
            }
        }
        let uninst_root = temp.join("uninstrumented-r3");
        let mut uninst_cfg = RunConfig::m5_unbound_fixture(
            &uninst_root,
            "b1",
            Segment::BuilderOnly,
            1,
            PilotSchedule {
                initial: PilotSelection::Checkpoint { pin: pilot_pin() },
                switch: None,
            },
        );
        uninst_cfg.workers = 1;
        uninst_cfg.pilot_sample_denom = 1;
        let mut uninst_driver = TrainingDriver::open(uninst_cfg, model_rows(), 1234).unwrap();
        let uninst_pilot = FixturePilot(Arc::new(UninstrumentedPilot));
        let err = uninst_driver
            .run_next_update(&cube, &uninst_pilot)
            .expect_err("uninstrumented pilot on sampled game must fail closed");
        assert!(
            matches!(
                err,
                TrainingDriverError::Pod(
                    mtg_kernel::cube_pod_runner_v1::PodRunnerError::InvalidPlan(_)
                )
            ),
            "unexpected error: {err:?}"
        );
        drop(uninst_driver);

        // Verify at least one zero-decision halted attempt has explicit null last_acting_seat/arm.
        let mut pods_raw = String::new();
        std::io::Read::read_to_string(
            &mut flate2::read::GzDecoder::new(
                fs::File::open(root1.join("updates/update-0000/pods.json")).unwrap(),
            ),
            &mut pods_raw,
        )
        .unwrap();
        for raw_pod in split_json_array_elements(&pods_raw) {
            mtg_kernel::cube_pod_runner_v1::validate_pod_record_json(raw_pod).unwrap();
        }
        let pods: Vec<serde_json::Value> = serde_json::from_str(&pods_raw).unwrap();
        let mut saw_zero_decision_null = false;
        for pod in &pods {
            for g in pod["games"].as_array().unwrap() {
                for a in g["attempts"].as_array().unwrap() {
                    if a["decisions"].as_u64() == Some(0) {
                        assert!(a["last_acting_seat"].is_null());
                        assert!(a["last_acting_arm"].is_null());
                        saw_zero_decision_null = true;
                    }
                }
            }
        }
        assert!(
            saw_zero_decision_null,
            "expected zero-decision halt with explicit null attribution"
        );

        // Verify --fill-pod-tails ordered stop on Checkpoint pilot when pod 0 stops while pod 1 runs.
        struct Pod0RetryExhaustedPilot {
            pod0_stop_seed: u64,
        }
        impl GamePilot for Pod0RetryExhaustedPilot {
            fn hand_rule(&self) -> HandRule {
                HandRule::Legacy
            }

            fn play(&self, spec: &AttemptSpec<'_>, _caps: &GameCaps) -> AttemptOutcome {
                let sample = PilotSampleCounts {
                    decisions: 1,
                    offered_decisions_null: 1,
                    offered_actions_null: 1,
                    chosen_null: 1,
                    ..PilotSampleCounts::default()
                };
                if spec.episode == 0
                    && (0..=3u8).any(|k| {
                        mtg_kernel::cube_pod_runner_v1::attempt_seeds(self.pod0_stop_seed, k).2
                            == spec.action_seed
                    })
                {
                    return AttemptOutcome {
                        decisions: 1,
                        physical_decisions: Some(1),
                        policy_steps: Some(1),
                        end: GameEnd::DecisionCap,
                        last_action_source: None,
                        first_player_seat: Some(spec.seats[0]),
                        last_acting_seat: Some(spec.seats[0]),
                        pilot_sample: Some(sample),
                    };
                }
                AttemptOutcome {
                    decisions: 1,
                    physical_decisions: Some(1),
                    policy_steps: Some(1),
                    end: GameEnd::Natural {
                        winner_seat: Some(spec.seats[0]),
                        reason: "natural".to_owned(),
                    },
                    last_action_source: None,
                    first_player_seat: Some(spec.seats[0]),
                    last_acting_seat: Some(spec.seats[0]),
                    pilot_sample: Some(sample),
                }
            }
        }

        let pod0_play_seed =
            mtg_kernel::cube_pod_runner_v1::pod_play_seed("m5-train", "b1", 0).unwrap();
        let pod0_game0_seed = mtg_kernel::cube_draft_v1::game_seed(pod0_play_seed, 0);
        let stop_pilot = FixturePilot(Arc::new(Pod0RetryExhaustedPilot {
            pod0_stop_seed: pod0_game0_seed,
        }));

        let run_stop = |name: &str, fill_pod_tails: bool| {
            let root = temp.join(name);
            let mut cfg = RunConfig::m5_unbound_fixture(
                &root,
                "b1",
                Segment::BuilderOnly,
                1,
                PilotSchedule {
                    initial: PilotSelection::Checkpoint { pin: pilot_pin() },
                    switch: None,
                },
            );
            cfg.workers = 4;
            cfg.fill_pod_tails = fill_pod_tails;
            let mut driver = TrainingDriver::open(cfg, model_rows(), 1234).unwrap();
            let outcome = driver.run_next_update(&cube, &stop_pilot).unwrap();
            assert_eq!(
                outcome,
                RunOutcome::Stopped {
                    update: 0,
                    kind: "retry_exhausted".to_owned(),
                }
            );
            read_value(&root.join("stops/stop-0000.json"))
        };

        let stop_serial = run_stop("stop-serial", false);
        let stop_tailed = run_stop("stop-tailed", true);
        assert_eq!(stop_serial, stop_tailed);
        assert_eq!(stop_tailed["pod"], 0);
        assert_eq!(stop_tailed["game"], 0);
        assert_eq!(stop_tailed["batch"].as_array().unwrap().len(), 1);
    }

    const M5_MANIFEST_REPO_PATH: &str =
        "LANES/lead/reviews/cube-briefs-20261122/decl-20261124/d11/M5-MANIFEST.md";
    const M5_TEST_HOST: &str = "m5-test-host";

    /// A lead-branch `M5-MANIFEST.md` whose entry 2 resumes `run_id` at `next` on `host`.
    /// With `altered`, a later lead commit edits that entry's host.
    /// A lead-branch `M5-MANIFEST.md` whose entry 2 resumes `run_id` at `next`.
    /// The entry names no host and carries no free text (ruling 3, refinement 2)
    /// unless `extra` adds a field to test the refusal. With `altered`, a later
    /// lead commit edits the entry.
    fn m5_manifest_resume_with(
        manifest: &Path,
        run_id: &str,
        next: u64,
        extra: Option<(&str, &str)>,
        altered: bool,
    ) -> ResumeAuthorization {
        let repo = manifest.with_extension(format!(
            "repo-{}",
            TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&repo).unwrap();
        manifest_git(&repo, &["init", "-q", "-b", "lead"]);
        let manifest = repo.join(M5_MANIFEST_REPO_PATH);
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        // Refinement 3: canonical entries only, no prose (unless `prose` is set).
        let mut bytes = String::new();
        append_m5_entry(
            &mut bytes,
            1,
            "d11_signed",
            serde_json::json!({"lead_branch": "lead"}),
        );
        fs::write(&manifest, &bytes).unwrap();
        manifest_git(&repo, &["add", "--", M5_MANIFEST_REPO_PATH]);
        manifest_git(&repo, &["commit", "-qm", "Pin D11"]);
        append_m5_entry(&mut bytes, 2, "resume", {
            let mut entry = serde_json::json!({
                "run_id": if altered { "m5-train/b9-draft" } else { run_id },
                "last_published_update": next.saturating_sub(1),
                "resume_batch": next,
            });
            if let Some((key, value)) = extra {
                entry[key] = value.into();
            }
            entry
        });
        fs::write(&manifest, &bytes).unwrap();
        manifest_git(&repo, &["add", "--", M5_MANIFEST_REPO_PATH]);
        manifest_git(&repo, &["commit", "-qm", "Record host loss"]);
        if altered {
            bytes = bytes.replace("m5-train/b9-draft", run_id);
            fs::write(&manifest, &bytes).unwrap();
            manifest_git(&repo, &["add", "--", M5_MANIFEST_REPO_PATH]);
            manifest_git(&repo, &["commit", "-qm", "Edit the recorded evidence"]);
        }
        ResumeAuthorization {
            manifest,
            manifest_sha256: sha256_hex(bytes.as_bytes()),
            entry_seq: 2,
            records_repository: repo,
        }
    }

    /// `_runtime_host` is the host the resuming process runs on; the launcher checks
    /// it against the signed host sidecar, and it never enters the entry.
    /// One canonical M5 manifest entry: heading, blank line, and a fenced compact
    /// JSON block, as `verify_m5_manifest_bytes` requires.
    fn append_m5_entry(manifest: &mut String, seq: u64, kind: &str, mut fields: serde_json::Value) {
        fields["seq"] = seq.into();
        fields["kind"] = kind.into();
        fields["time_et"] = "2026-11-25 12:00 ET".into();
        fields["prefix_sha256"] = sha256_hex(manifest.as_bytes()).into();
        if fields.get("files").is_none() {
            fields["files"] = serde_json::json!({});
        }
        manifest.push_str(&format!(
            "## Entry {seq}: {kind}\n\n```json\n{fields}\n```\n"
        ));
    }

    fn m5_manifest_resume(
        manifest: &Path,
        run_id: &str,
        next: u64,
        _runtime_host: &str,
    ) -> ResumeAuthorization {
        m5_manifest_resume_with(manifest, run_id, next, None, false)
    }

    /// A learned-pilot fixture that reports sampled pilot-path counts.
    struct SampledPilot;

    impl GamePilot for SampledPilot {
        fn hand_rule(&self) -> HandRule {
            HandRule::Legacy
        }

        fn play(&self, spec: &AttemptSpec<'_>, _caps: &GameCaps) -> AttemptOutcome {
            let mut counts = mtg_kernel::cube_seat_v1::PilotSampleCounts::default();
            let card = spec.decks[0].card_ids()[0];
            counts.decisions = 2;
            counts.offered_decisions_by_card.insert(card, 2);
            counts.offered_actions_by_card.insert(card, 3);
            counts.chosen_by_card.insert(card, 1);
            AttemptOutcome {
                decisions: 2,
                physical_decisions: Some(2),
                policy_steps: Some(2),
                end: GameEnd::Natural {
                    winner_seat: Some(spec.seats[(spec.action_seed % 2) as usize]),
                    reason: "m5-l3-fixture".to_owned(),
                },
                last_action_source: Some(card),
                first_player_seat: Some(spec.seats[0]),
                last_acting_seat: Some(spec.seats[(spec.action_seed % 2) as usize]),
                pilot_sample: Some(counts),
            }
        }
    }

    fn m5_store_config(root: &Path, updates: u64) -> RunConfig {
        let mut cfg = RunConfig::m5_unbound_fixture(
            root,
            "b1",
            Segment::BuilderOnly,
            updates,
            PilotSchedule {
                initial: PilotSelection::Checkpoint { pin: pilot_pin() },
                switch: None,
            },
        );
        cfg.runtime_host = Some(M5_TEST_HOST.to_owned());
        cfg
    }

    fn m5_published_store(root: &Path, updates: u64) -> String {
        let pilot = FixturePilot(Arc::new(SampledPilot));
        let mut driver = TrainingDriver::open(m5_store_config(root, updates), model_rows(), 1234)
            .expect("open M5 store");
        for update in 0..updates {
            assert_eq!(
                driver.run_next_update(&pool(), &pilot),
                Ok(RunOutcome::Published { update })
            );
        }
        driver.checkpoint_state_sha256().to_owned()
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

    /// The committed store: updates, the index copies, league and ledger.
    fn store_bytes(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        let mut output = BTreeMap::new();
        for directory in ["updates", "pilot_path", "league", "stops", "watchdog"] {
            let path = root.join(directory);
            if path.exists() {
                for (key, value) in directory_bytes(&path) {
                    output.insert(Path::new(directory).join(key), value);
                }
            }
        }
        output
    }

    #[test]
    fn m5_l3_four_scratch_kill_points_recover_the_committed_update() {
        let temp = TempTestDir::new("m5-l3-kill-points");
        let reference = temp.join("reference");
        let reference_state = m5_published_store(&reference, 2);
        let expected = store_bytes(&reference);
        let expected_games = tripwire_games_for_test(&reference).unwrap();
        let pilot = FixturePilot(Arc::new(SampledPilot));
        // D11.9 item 1, on scratch copies: killed before commit.json, between
        // commit.json and the rename, between the rename and the index copies, and
        // after the copies.
        for (point, resume_batch) in [
            ("before-commit", 1),
            ("before-rename", 2),
            ("before-index-copies", 2),
            ("after-index-copies", 2),
        ] {
            let root = temp.join(point);
            copy_tree(&reference, &root);
            let published = root.join("updates/update-0001");
            let pending = root.join("pending/update-0001");
            if matches!(point, "before-commit" | "before-rename") {
                fs::create_dir_all(root.join("pending")).unwrap();
                fs::rename(&published, &pending).unwrap();
            }
            if point == "before-commit" {
                fs::remove_file(pending.join("commit.json")).unwrap();
            }
            if point != "after-index-copies" {
                fs::remove_file(root.join("pilot_path/update-0001.json")).unwrap();
            }
            fs::write(root.join("runner-active.json"), b"null\n").unwrap();

            // Without proof the relaunch fails closed and changes no byte of the run.
            let before = directory_bytes(&root);
            assert_eq!(
                TrainingDriver::open(m5_store_config(&root, 2), model_rows(), 1234).err(),
                Some(TrainingDriverError::ResumeAuthorizationRequired),
                "{point}"
            );
            assert_eq!(directory_bytes(&root), before, "{point}");

            let mut resume = m5_store_config(&root, 2);
            resume.resume = Some(m5_manifest_resume(
                &temp.join(&format!("{point}.md")),
                "m5-train/b1",
                resume_batch,
                M5_TEST_HOST,
            ));
            let mut resumed = TrainingDriver::open(resume, model_rows(), 1234).expect(point);
            if resume_batch == 1 {
                assert_eq!(
                    resumed.run_next_update(&pool(), &pilot),
                    Ok(RunOutcome::Published { update: 1 }),
                    "{point}"
                );
            }
            assert_eq!(resumed.next_update(), 2, "{point}");
            assert_eq!(
                resumed.checkpoint_state_sha256(),
                reference_state,
                "{point}"
            );
            drop(resumed);
            assert!(!pending.exists(), "{point}");
            assert_eq!(store_bytes(&root), expected, "{point}");
            assert_eq!(
                tripwire_games_for_test(&root).unwrap(),
                expected_games,
                "{point}"
            );
        }
    }

    #[test]
    fn m5_l3_refuses_to_replay_a_damaged_commit() {
        let temp = TempTestDir::new("m5-l3-damaged-commit");
        let root = temp.join("b1");
        m5_published_store(&root, 2);
        // The batch reached commit.json, but a committed file no longer matches it.
        fs::create_dir_all(root.join("pending")).unwrap();
        fs::rename(
            root.join("updates/update-0001"),
            root.join("pending/update-0001"),
        )
        .unwrap();
        fs::remove_file(root.join("pilot_path/update-0001.json")).unwrap();
        fs::write(root.join("pending/update-0001/update.json"), b"{}\n").unwrap();
        fs::write(root.join("runner-active.json"), b"null\n").unwrap();
        let before = directory_bytes(&root);
        let mut resume = m5_store_config(&root, 2);
        resume.resume = Some(m5_manifest_resume(
            &temp.join("damaged.md"),
            "m5-train/b1",
            1,
            M5_TEST_HOST,
        ));
        let error = TrainingDriver::open(resume, model_rows(), 1234)
            .err()
            .expect("a damaged commit is never replayed");
        assert!(error.to_string().contains("damaged commit.json"), "{error}");
        assert_eq!(directory_bytes(&root), before);
    }

    #[test]
    fn m5_sampled_commit_without_pilot_path_is_refused() {
        let temp = TempTestDir::new("m5-missing-sample");
        let root = temp.join("b1");
        let pilot = FixturePilot(Arc::new(SampledPilot));
        let mut driver =
            TrainingDriver::open(m5_store_config(&root, 2), model_rows(), 1234).unwrap();
        assert_eq!(
            driver.run_next_update(&pool(), &pilot),
            Ok(RunOutcome::Published { update: 0 })
        );
        drop(driver);
        // A commit that pins no pilot_path.json, consistent with its own files.
        let update = root.join("updates/update-0000");
        let mut commit = read_value(&update.join("commit.json"));
        commit["files"]
            .as_object_mut()
            .unwrap()
            .remove("pilot_path.json")
            .expect("sampled commit pins pilot_path.json");
        fs::write(
            update.join("commit.json"),
            serde_json::to_vec_pretty(&commit).unwrap(),
        )
        .unwrap();
        fs::remove_file(update.join("pilot_path.json")).unwrap();
        fs::remove_file(root.join("pilot_path/update-0000.json")).unwrap();
        let before = directory_bytes(&root);
        let error = TrainingDriver::open(m5_store_config(&root, 2), model_rows(), 1234)
            .err()
            .expect("a sampled commit must pin pilot_path.json");
        assert!(
            error.to_string().contains("lacks pilot_path.json"),
            "{error}"
        );
        assert_eq!(directory_bytes(&root), before);
    }

    #[test]
    fn m5_resume_entry_names_the_host_and_never_changes_run_json() {
        let temp = TempTestDir::new("m5-replacement-host");
        let root = temp.join("b1");
        let pilot = FixturePilot(Arc::new(SampledPilot));
        let mut driver =
            TrainingDriver::open(m5_store_config(&root, 2), model_rows(), 1234).unwrap();
        assert_eq!(
            driver.run_next_update(&pool(), &pilot),
            Ok(RunOutcome::Published { update: 0 })
        );
        drop(driver);
        let run_json = fs::read(root.join("run.json")).unwrap();
        assert!(read_value(&root.join("run.json")).get("host").is_none());
        fs::create_dir_all(root.join("pending/update-0001/partial")).unwrap();
        fs::write(root.join("runner-active.json"), b"null\n").unwrap();
        let before = directory_bytes(&root);

        // Ruling 3, refinements 1 and 2: an M5 resume entry names no host and
        // carries no host-naming text, so none reaches the manifest or receipt.
        for (name, extra) in [
            ("hosted.md", ("host", "replacement-host")),
            (
                "evidence.md",
                ("host_loss_evidence", "replacement-host rebooted"),
            ),
        ] {
            let mut hosted = m5_store_config(&root, 2);
            hosted.runtime_host = Some("replacement-host".to_owned());
            hosted.resume = Some(m5_manifest_resume_with(
                &temp.join(name),
                "m5-train/b1",
                1,
                Some(extra),
                false,
            ));
            let error = TrainingDriver::open(hosted, model_rows(), 1234)
                .err()
                .expect("an M5 resume entry carries no host text");
            assert!(
                error.to_string().contains("no host or host-naming text"),
                "{error}"
            );
            assert_eq!(directory_bytes(&root), before);
        }

        // An entry edited after its lead commit never authorizes.
        let mut altered = m5_store_config(&root, 2);
        altered.runtime_host = Some("replacement-host".to_owned());
        altered.resume = Some(m5_manifest_resume_with(
            &temp.join("altered.md"),
            "m5-train/b1",
            1,
            None,
            true,
        ));
        assert!(TrainingDriver::open(altered, model_rows(), 1234).is_err());
        assert_eq!(directory_bytes(&root), before);

        // A host-free entry resumes on the replacement host, which the launcher
        // authorizes through its signed sidecar; only the timing sidecar records it.
        let mut named = m5_store_config(&root, 2);
        named.runtime_host = Some("replacement-host".to_owned());
        let proof =
            m5_manifest_resume(&temp.join("named.md"), "m5-train/b1", 1, "replacement-host");
        let manifest_bytes = fs::read(&proof.manifest).unwrap();
        named.resume = Some(proof);
        let mut resumed = TrainingDriver::open(named, model_rows(), 1234).unwrap();
        assert_eq!(
            resumed.run_next_update(&pool(), &pilot),
            Ok(RunOutcome::Published { update: 1 })
        );
        drop(resumed);
        assert_eq!(fs::read(root.join("run.json")).unwrap(), run_json);
        let timing = fs::read_to_string(root.join("timing/update-0001/pod-000016.jsonl")).unwrap();
        assert!(!timing.is_empty());
        assert!(timing
            .lines()
            .all(|line| line.contains("\"host\":\"replacement-host\"")));
        assert!(!String::from_utf8_lossy(&manifest_bytes).contains("replacement-host"));
        for entry in fs::read_dir(root.join("resumes")).unwrap() {
            let receipt = fs::read(entry.unwrap().path()).unwrap();
            assert!(!String::from_utf8_lossy(&receipt).contains("replacement-host"));
        }
    }

    #[test]
    fn m5_full_baseline_mismatch_is_refused_not_downgraded() {
        let temp = TempTestDir::new("m5-full-baseline");
        let bytes = br#"{"games":1,"completed":1,"halted":0,"stop_kinds":[],"cards":[],"order_errors":[],"stop_kind_mismatches":[]}"#;
        let (baseline, files) = baseline_fixture(&temp, "census-b-r2", bytes);
        let root = temp.join("b1");
        let mut config = m5_store_config(&root, 1);
        // D8 would fall back to Q9 here, because the fence differs from the census's.
        config.pins.binary = Some(baseline.build_sha256.clone());
        config.pins.fence_record = Some("44".repeat(32));
        config.tripwire = TripwireMode::Full { baseline };
        config.tripwire_files = Some(files);
        let error = TrainingDriver::open(config, model_rows(), 1234)
            .err()
            .expect("M5 never downgrades a Full baseline to Q9");
        assert!(
            error.to_string().contains("census baseline differs"),
            "{error}"
        );
        assert!(!root.join("run.json").exists());
    }

    #[test]
    fn m5_run_json_never_records_a_host() {
        let temp = TempTestDir::new("m5-no-host");
        let mut config = m5_store_config(&temp.join("b1"), 1);
        config.host = Some(M5_TEST_HOST.to_owned());
        let error = TrainingDriver::open(config, model_rows(), 1234)
            .err()
            .expect("ruling 3 keeps the host out of run.json");
        assert!(
            error.to_string().contains("never records a host"),
            "{error}"
        );
    }

    #[test]
    fn smoke_weights_never_seed_an_m5_lineage() {
        let temp = TempTestDir::new("m4-smoke-lineage");
        let mut config = config(&temp.join("m5"), "b2", Segment::PickPhase, 1);
        config.label = "m5".to_owned();
        config.namespace = "m5-train".to_owned();
        config.unbound_m5_fixture = true;
        let lineage = vec![LineageSegment {
            segment: Segment::BuilderOnly,
            run: "smoke".to_owned(),
            pilots: vec![mtg_kernel::cube_pod_runner_v1::PilotKind::Uniform],
        }];
        let error = TrainingDriver::open_with_lineage(config, model_rows(), 1234, lineage)
            .err()
            .expect("an m4-smoke lineage must fail");
        assert!(error.to_string().contains("uniform-pilot lineage"));
        // The smoke itself is two uniform builder updates in its own namespace.
        let smoke = RunConfig::m4_smoke(temp.join("smoke"), "smoke");
        assert_eq!(smoke.namespace, "m4-smoke");
        assert_eq!(smoke.update_range, [0, 2]);
        let mut longer = smoke.clone();
        longer.update_range = [0, 3];
        assert!(TrainingDriver::open(longer, model_rows(), 1234)
            .err()
            .expect("the smoke plan is fixed")
            .to_string()
            .contains("two uniform builder updates"));
    }

    #[test]
    fn m5_refused_resume_keeps_its_entry_for_a_retry() {
        let temp = TempTestDir::new("m5-resume-retry");
        let root = temp.join("b1");
        m5_published_store(&root, 2);
        // The batch reached a self-consistent commit that omits pilot_path.json.
        let pending = root.join("pending/update-0001");
        fs::create_dir_all(root.join("pending")).unwrap();
        fs::rename(root.join("updates/update-0001"), &pending).unwrap();
        let commit_bytes = fs::read(pending.join("commit.json")).unwrap();
        let sample_bytes = fs::read(pending.join("pilot_path.json")).unwrap();
        let mut commit = read_value(&pending.join("commit.json"));
        commit["files"]
            .as_object_mut()
            .unwrap()
            .remove("pilot_path.json")
            .expect("sampled commit pins pilot_path.json");
        fs::write(
            pending.join("commit.json"),
            serde_json::to_vec_pretty(&commit).unwrap(),
        )
        .unwrap();
        fs::remove_file(pending.join("pilot_path.json")).unwrap();
        fs::remove_file(root.join("pilot_path/update-0001.json")).unwrap();
        fs::write(root.join("runner-active.json"), b"null\n").unwrap();
        let proof = m5_manifest_resume(&temp.join("retry.md"), "m5-train/b1", 2, M5_TEST_HOST);

        // Refused before any receipt, marker or index is written.
        let before = directory_bytes(&root);
        let mut resume = m5_store_config(&root, 2);
        resume.resume = Some(proof.clone());
        let error = TrainingDriver::open(resume, model_rows(), 1234)
            .err()
            .expect("a sampled commit must pin pilot_path.json");
        assert!(
            error.to_string().contains("lacks pilot_path.json"),
            "{error}"
        );
        assert_eq!(directory_bytes(&root), before);

        // Once the batch is repaired, the same proof still authorizes the resume.
        fs::write(pending.join("commit.json"), &commit_bytes).unwrap();
        fs::write(pending.join("pilot_path.json"), &sample_bytes).unwrap();
        let mut retry = m5_store_config(&root, 2);
        retry.resume = Some(proof);
        let resumed = TrainingDriver::open(retry, model_rows(), 1234).expect("retry");
        assert_eq!(resumed.next_update(), 2);
    }

    #[test]
    fn m5_plan_without_binding_is_refused() {
        let temp = TempTestDir::new("m5-unbound");
        let config = RunConfig::m5(
            temp.join("b1"),
            "b1",
            Segment::BuilderOnly,
            1,
            PilotSchedule {
                initial: PilotSelection::Checkpoint { pin: pilot_pin() },
                switch: None,
            },
        );
        let error = TrainingDriver::open(config, model_rows(), 1234)
            .err()
            .expect("a library caller cannot open an unbound M5 plan");
        assert!(error.to_string().contains("needs its binding"), "{error}");
        assert!(!temp.join("b1/run.json").exists());
    }

    #[test]
    fn m5_overlapping_pending_and_published_commits_never_spend_the_proof() {
        let temp = TempTestDir::new("m5-overlap");
        let root = temp.join("b1");
        m5_published_store(&root, 2);
        // A pending copy of published update 1 whose own commit is valid but differs.
        let published = root.join("updates/update-0001");
        let pending = root.join("pending/update-0001");
        copy_tree(&published, &pending);
        fs::write(pending.join("update.json"), b"{\"altered\":true}\n").unwrap();
        let mut commit = read_value(&pending.join("commit.json"));
        commit["files"]["update.json"] = sha256_hex(b"{\"altered\":true}\n").into();
        fs::write(
            pending.join("commit.json"),
            serde_json::to_vec_pretty(&commit).unwrap(),
        )
        .unwrap();
        fs::write(root.join("runner-active.json"), b"null\n").unwrap();
        let proof = m5_manifest_resume(&temp.join("overlap.md"), "m5-train/b1", 2, M5_TEST_HOST);

        let before = directory_bytes(&root);
        let mut resume = m5_store_config(&root, 2);
        resume.resume = Some(proof.clone());
        let error = TrainingDriver::open(resume, model_rows(), 1234)
            .err()
            .expect("conflicting copies of a batch are refused");
        assert!(error.to_string().contains("commits differ"), "{error}");
        assert_eq!(directory_bytes(&root), before);

        // Once the stray copy is removed, the same proof still authorizes the resume.
        fs::remove_dir_all(&pending).unwrap();
        let mut retry = m5_store_config(&root, 2);
        retry.resume = Some(proof);
        let resumed = TrainingDriver::open(retry, model_rows(), 1234).expect("retry");
        assert_eq!(resumed.next_update(), 2);
    }

    #[test]
    fn m5_noncanonical_batch_names_never_spend_the_proof() {
        let temp = TempTestDir::new("m5-batch-names");
        let root = temp.join("b1");
        m5_published_store(&root, 2);
        // update-1 is batch 1 too, beside the published update-0001.
        let stray = root.join("pending/update-1");
        copy_tree(&root.join("updates/update-0001"), &stray);
        fs::write(root.join("runner-active.json"), b"null\n").unwrap();
        let proof = m5_manifest_resume(&temp.join("names.md"), "m5-train/b1", 2, M5_TEST_HOST);

        let before = directory_bytes(&root);
        let mut resume = m5_store_config(&root, 2);
        resume.resume = Some(proof.clone());
        let error = TrainingDriver::open(resume, model_rows(), 1234)
            .err()
            .expect("a noncanonical batch name is refused");
        assert!(error.to_string().contains("canonical"), "{error}");
        assert_eq!(directory_bytes(&root), before);

        // Without the stray copy, the same proof still authorizes the resume.
        fs::remove_dir_all(&stray).unwrap();
        let mut retry = m5_store_config(&root, 2);
        retry.resume = Some(proof);
        let resumed = TrainingDriver::open(retry, model_rows(), 1234).expect("retry");
        assert_eq!(resumed.next_update(), 2);
    }

    #[test]
    fn m5_resume_receipts_on_two_hosts_are_byte_identical() {
        // Ruling 3: only the unhashed sidecar and the timing sidecar may differ
        // between hosts; the real resume receipts and the committed store match.
        let temp = TempTestDir::new("m5-two-host-receipts");
        let source = temp.join("source");
        let pilot = FixturePilot(Arc::new(SampledPilot));
        let mut driver =
            TrainingDriver::open(m5_store_config(&source, 2), model_rows(), 1234).unwrap();
        assert_eq!(
            driver.run_next_update(&pool(), &pilot),
            Ok(RunOutcome::Published { update: 0 })
        );
        drop(driver);
        fs::create_dir_all(source.join("pending/update-0001/partial")).unwrap();
        fs::write(source.join("runner-active.json"), b"null\n").unwrap();
        let proof = m5_manifest_resume(&temp.join("shared.md"), "m5-train/b1", 1, "either");
        let mut receipts = Vec::new();
        for host in ["host-a", "host-b"] {
            let root = temp.join(host);
            copy_tree(&source, &root);
            let mut config = m5_store_config(&root, 2);
            config.runtime_host = Some(host.to_owned());
            config.resume = Some(proof.clone());
            let mut resumed = TrainingDriver::open(config, model_rows(), 1234).unwrap();
            assert_eq!(
                resumed.run_next_update(&pool(), &pilot),
                Ok(RunOutcome::Published { update: 1 })
            );
            drop(resumed);
            let receipt = fs::read(root.join("resumes/entry-00000000000000000002.json")).unwrap();
            assert!(!String::from_utf8_lossy(&receipt).contains(host));
            receipts.push((
                sha256_hex(&receipt),
                store_bytes(&root),
                fs::read(root.join("run.json")).unwrap(),
            ));
        }
        assert_eq!(receipts[0], receipts[1]);
    }

    #[test]
    fn m5_resume_refuses_prose_or_a_host_filename_in_the_manifest() {
        // Refinement 3: the receipt digests host-free bytes by construction.
        let temp = TempTestDir::new("m5-canonical-manifest");
        let root = temp.join("b1");
        let pilot = FixturePilot(Arc::new(SampledPilot));
        let mut driver =
            TrainingDriver::open(m5_store_config(&root, 2), model_rows(), 1234).unwrap();
        assert_eq!(
            driver.run_next_update(&pool(), &pilot),
            Ok(RunOutcome::Published { update: 0 })
        );
        drop(driver);
        fs::create_dir_all(root.join("pending/update-0001/partial")).unwrap();
        fs::write(root.join("runner-active.json"), b"null\n").unwrap();
        let before = directory_bytes(&root);
        let proof = m5_manifest_resume(&temp.join("base.md"), "m5-train/b1", 1, M5_TEST_HOST);
        let canonical = fs::read_to_string(&proof.manifest).unwrap();
        // Prose after the last entry leaves every entry's prefix hash intact, so
        // only the canonical-bytes rule can refuse it (prose before an entry is
        // refused earlier, by that entry's prefix hash).
        for (name, bytes) in [
            ("prose", format!("{canonical}\n# Moved to node-a\n")),
            ("filename", {
                let mut bytes = canonical.clone();
                append_m5_entry(
                    &mut bytes,
                    3,
                    "resume",
                    serde_json::json!({"run_id":"m5-train/b1","last_published_update":0,
                        "resume_batch":1,"files":{"node-a-boot.txt":"aa".repeat(32)}}),
                );
                bytes
            }),
        ] {
            let path = temp.join(&format!("{name}-manifest.md"));
            fs::write(&path, &bytes).unwrap();
            let error =
                mtg_kernel::cube_training_driver_v1::verify_m5_manifest_bytes(bytes.as_bytes())
                    .expect_err("non-canonical M5 bytes are refused");
            assert!(
                error.to_string().contains("no prose") || error.to_string().contains("fixed roles"),
                "{name}: {error}"
            );
        }
        // Through the resume path itself: prose in the pinned manifest is refused
        // before any receipt.
        let mut prose = proof.clone();
        let text = format!("{canonical}\nNotes on node-a.\n");
        fs::write(&prose.manifest, &text).unwrap();
        prose.manifest_sha256 = sha256_hex(text.as_bytes());
        let mut resume = m5_store_config(&root, 2);
        resume.resume = Some(prose);
        let error = TrainingDriver::open(resume, model_rows(), 1234)
            .err()
            .expect("prose in the pinned manifest is refused");
        assert!(error.to_string().contains("no prose"), "{error}");
        assert_eq!(directory_bytes(&root), before);
    }
}
