//! M5 PR4 driver tests: `prune_checkpoint` checks the update it prunes with the
//! run's host explicitly (PR2 round 14 advisory), instead of relying on an
//! earlier open.

use super::*;
use crate::cube_draft_v1::{basic_land_ids, GameCaps};
use crate::cube_pilot_adapter_v1::D9DecodingMode;
use crate::cube_seat_v1::{AttemptOutcome, AttemptSpec, HandRule, PilotSampleCounts};

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("m5pr4-driver-{tag}-{}-{n}", std::process::id()));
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

/// A sampled natural pilot: every attempt reports its 3 decisions as null-sourced.
struct Sampled;

impl GamePilot for Sampled {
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
            pilot_sample: Some(PilotSampleCounts {
                decisions: 3,
                chosen_null: 3,
                offered_decisions_null: 3,
                offered_actions_null: 3,
                ..PilotSampleCounts::default()
            }),
        }
    }
}

struct Provider;

impl PilotProvider for Provider {
    fn load_checkpoint(
        &self,
        _: &PilotPin,
        _: &D9PilotConfig,
    ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError> {
        Ok(Arc::new(Sampled))
    }
}

#[test]
fn prune_checkpoint_scans_the_published_sidecar_with_the_hosts_it_is_given() {
    let scratch = Scratch::new("prune");
    let root = scratch.0.join("b1");
    let mut config = RunConfig::shakedown(&root, "b1", Segment::BuilderOnly);
    config.update_range = [0, 2];
    config.label = "test".to_owned();
    config.namespace = "test".to_owned();
    config.pilot.initial = PilotSelection::Checkpoint { pin: pin() };
    config.pilot_configs = vec![D9PilotConfig::for_compiled_kernel(
        pin(),
        D9DecodingMode::SampleTemp1Wide,
        0.0,
    )];
    config.pilot_sample_denom = 1;
    let cube = pool();
    let mut driver = TrainingDriver::open(config, rows(), 1234).unwrap();
    for update in 0..2 {
        assert_eq!(
            driver.run_next_update(&cube, &Provider),
            Ok(RunOutcome::Published { update })
        );
    }
    drop(driver);
    let old = root.join("updates/update-0000/checkpoint.json");
    let sidecar = fs::read_to_string(root.join("updates/update-0000/pilot_path.json")).unwrap();
    // A host name the committed sidecar contains (here a key of its schema) is
    // refused: the prune checks the update itself, with the host it is given.
    assert!(sidecar.contains("chosen"));
    let error = prune_checkpoint(&old, "chosen").unwrap_err().to_string();
    assert!(error.contains("pilot_path.json"), "{error}");
    assert!(old.exists());
    // An empty host is refused: the check is never skipped.
    assert!(prune_checkpoint(&old, " ").is_err());
    assert!(old.exists());
    // The run's own host, absent from every hashed byte, prunes.
    prune_checkpoint(&old, "host-a").unwrap();
    assert!(!old.exists());
    assert!(old.with_file_name("checkpoint.pruned").exists());
}
