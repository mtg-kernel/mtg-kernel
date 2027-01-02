//! M5 PR4 read-path tests (eternal fixtures, run locally): ruling 5's
//! crash-finalized pod at zero and after sampled games, the missing-sidecar
//! refusal, the read's Full-mode A2.5 window, #1161's reduced v3 ends with
//! their diagnostics, and the dose-m5 parity cases shared with the Python
//! validator.

use super::*;
use crate::cube_draft_v1::GameCaps;
use crate::cube_seat_v1::{AttemptOutcome, AttemptSpec, PilotSampleCounts};

const CUBE_LIST: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../data/cube_v1/mtgo_vintage_cube_20261007.json"
);
const GAP_RECORD: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../data/cube_v1/mtgo_vintage_cube_20261007_gaps.json"
);

pub(super) fn pool() -> CubePool {
    let cube = fs::read_to_string(CUBE_LIST).expect("cube list");
    let gaps = fs::read_to_string(GAP_RECORD).expect("gap record");
    CubePool::from_json_texts(&cube, &gaps, Some(r#"{"cards": []}"#)).expect("draftable pool")
}

pub(super) fn pin_hex(byte: u8) -> String {
    format!("{byte:02x}").repeat(32)
}

fn runtime_pins() -> RuntimePins {
    RuntimePins {
        binary: pin_hex(0x11),
        cube_list: pin_hex(0x22),
        fence_record: pin_hex(0x33),
        card_index: pin_hex(0x44),
        cube_table: pin_hex(0x55),
        pool_sha256: None,
        constants_sha256: None,
    }
}

const DECLARATION: &[u8] = b"m5 pr4 read fixture declaration\n";

pub(super) fn verification() -> RuntimeVerification {
    RuntimeVerification {
        pins: runtime_pins(),
        platform: "test-platform-v1".to_owned(),
        host: "test-host".to_owned(),
        declaration_bytes: DECLARATION.to_vec(),
        pinned_panel_sha256: None,
        shakedown_manifest: None,
        m5_binding: None,
    }
}

/// A test-namespace (a) mirror plan of 32 games on uniform builds, its pilot
/// a v3 checkpoint pilot (the records' pilot field is not checked here).
pub(super) fn aa_plan(unit: u64, mirror: u8) -> ReadPlanV1 {
    let (ns, run) = ("test", "v1");
    let parts = |role: &'static str| {
        seed(&[
            SeedPart::Str(ns),
            SeedPart::Str(role),
            SeedPart::Str(run),
            SeedPart::Int(unit),
        ])
        .unwrap()
    };
    let (d_seed, p_seed) = (parts("draft"), parts("pod"));
    let chairs: Vec<PlanChair> = (0..SEATS)
        .map(|c| PlanChair {
            chair: c as u8,
            role: if c % 2 == usize::from(mirror) {
                ChairRole::Learning
            } else {
                ChairRole::Fixture
            },
            picker: SeatRef::uniform(),
        })
        .collect();
    let mut decks = Vec::new();
    for c in 0..SEATS {
        for (build, row, builder) in [
            (0, DeckRow::Candidate, BuilderRef::uniform()),
            (1, DeckRow::Stated, BuilderRef::stated()),
        ] {
            decks.push(PlanDeck {
                deck: (2 * c + build) as u32,
                source: DeckSource::Build,
                chair: Some(c as u8),
                build: Some(build as u8),
                builder,
                cards: None,
                dealt: None,
                row,
            });
        }
    }
    let pairings = pod_pairings();
    let cross: Vec<usize> = pairings
        .iter()
        .enumerate()
        .filter_map(|(g, &(low, high))| ((low % 2) != (high % 2)).then_some(g))
        .collect();
    let mut games = Vec::new();
    for (k, &g) in cross.iter().enumerate() {
        let seats = pod_game_seats(p_seed, g).unwrap();
        for row in 0..2u32 {
            games.push(PlanGame {
                game: (2 * k) as u32 + row,
                group: k as u32,
                role: GameRole::Cross,
                pairing: Some(g as u8),
                decks: [2 * seats[0] as u32 + row, 2 * seats[1] as u32 + row],
                chairs: [Some(seats[0] as u8), Some(seats[1] as u8)],
                seat_rule: SeatRule::Schedule,
                game_seed: game_seed(p_seed, g),
                episode: g as u64,
            });
        }
    }
    let rt = runtime_pins();
    ReadPlanV1 {
        schema: READ_PLAN_SCHEMA.to_owned(),
        interfaces: crate::cube_seat_v1::M4_INTERFACES_VERSION.to_owned(),
        family: PlanFamily::Aa,
        pod_use: PodUse::Test,
        namespace: ns.to_owned(),
        run: run.to_owned(),
        unit,
        pod_index: 2 * unit + u64::from(mirror),
        mirror: Some(mirror),
        mirror_pods: Some([2 * unit, 2 * unit + 1]),
        rotation: None,
        mark: None,
        seeds: PodSeeds::for_read(d_seed, p_seed, None, ns, ns),
        pins: PodPins {
            binary: Some(rt.binary),
            cube_list: Some(rt.cube_list),
            fence_record: Some(rt.fence_record),
            card_index: Some(rt.card_index),
            cube_table: Some(rt.cube_table),
        },
        pilot: PilotInfo::uniform(),
        caps: PodCaps::read_a2(),
        seat_rule: SeatRule::Schedule,
        inputs: PlanInputs::default(),
        prep_sha256: None,
        chairs,
        pools: None,
        decks,
        games,
        paired_builds: Vec::new(),
    }
}

/// Writes a test (a) set of `plans` with its first execution entry.
pub(super) fn write_set(set_dir: &Path, plans: &[ReadPlanV1]) {
    fs::create_dir_all(set_dir.join("plans")).unwrap();
    let mut entries = Vec::new();
    for plan in plans {
        let text = to_canonical_pretty_json(plan).unwrap();
        let file = format!("plans/pod-{}.json", plan.pod_index);
        fs::write(set_dir.join(&file), text.as_bytes()).unwrap();
        entries.push(ManifestEntry::Pod(ManifestPodEntry {
            pod_index: plan.pod_index,
            file,
            sha256: sha256_hex(text.as_bytes()),
        }));
    }
    let manifest = SetManifest {
        schema: READ_PLAN_SCHEMA.to_owned(),
        kind: ManifestKind::Plans,
        family: "aa".to_owned(),
        namespace: "test".to_owned(),
        run: "v1".to_owned(),
        set: "fixed".to_owned(),
        interfaces: crate::cube_seat_v1::M4_INTERFACES_VERSION.to_owned(),
        declaration_sha256: sha256_hex(DECLARATION),
        look: None,
        units: [0, 1],
        reserved: None,
        pools_with: None,
        panel_sha256: None,
        prep_set: None,
        replaces: None,
        retired: Vec::new(),
        plan_set_sha256: compute_plan_set_sha256(&entries).unwrap(),
        plans: entries,
        executions: vec![ManifestExecutionEntry {
            execution: 0,
            reason: ExecutionReason::First,
            expired_games: Vec::new(),
            binary: pin_hex(0x11),
            platform: "test-platform-v1".to_owned(),
            claim_id: None,
        }],
    };
    fs::write(
        set_dir.join("manifest.json"),
        to_canonical_pretty_json(&manifest).unwrap(),
    )
    .unwrap();
}

/// A deterministic fixture pilot. Every game ends naturally after `3 +
/// episode` decisions, won by the episode's parity, except: `halt_episodes`
/// end on a terminal halt of reason `known` that names no source card (so a
/// window charges only their stop kind, never a card's count rule), and
/// `panic_episode` panics with a host path in its message. A sampled attempt
/// reports its decisions, each chosen from card 7.
pub(super) struct FixturePilot {
    pub(super) halt_episodes: BTreeSet<u64>,
    pub(super) panic_episode: Option<u64>,
    /// Round A2: this episode's games end on a watchdog expiry.
    pub(super) watchdog_episode: Option<u64>,
}

impl FixturePilot {
    pub(super) fn natural() -> Self {
        Self {
            halt_episodes: BTreeSet::new(),
            panic_episode: None,
            watchdog_episode: None,
        }
    }

    fn outcome(&self, spec: &AttemptSpec<'_>, sampled: bool) -> AttemptOutcome {
        let decisions = 3 + spec.episode;
        let halted = self.halt_episodes.contains(&spec.episode);
        let end = if self.watchdog_episode == Some(spec.episode) {
            crate::cube_pod_runner_v1::watchdog_game_end()
        } else if self.panic_episode == Some(spec.episode) {
            GameEnd::Panic {
                message: "panicked at C:\\Users\\runner\\src\\engine.rs:7".to_owned(),
            }
        } else if halted {
            GameEnd::Terminal {
                code: "halt".to_owned(),
                classification: "engine_halted".to_owned(),
                reason: "known".to_owned(),
            }
        } else {
            GameEnd::Natural {
                winner_seat: Some(spec.seats[(spec.episode % 2) as usize]),
                reason: "life".to_owned(),
            }
        };
        let sample = sampled.then(|| PilotSampleCounts {
            decisions,
            refused_decisions: 0,
            offered_decisions_null: 0,
            offered_actions_null: 0,
            chosen_null: 0,
            offered_decisions_by_card: BTreeMap::from([(7, decisions)]),
            offered_actions_by_card: BTreeMap::from([(7, 2 * decisions)]),
            chosen_by_card: BTreeMap::from([(7, decisions)]),
        });
        AttemptOutcome {
            decisions,
            physical_decisions: Some(decisions),
            policy_steps: Some(decisions),
            end,
            last_action_source: (!halted && self.watchdog_episode != Some(spec.episode))
                .then_some(7),
            first_player_seat: Some(spec.seats[0]),
            last_acting_seat: Some(spec.seats[1]),
            pilot_sample: sample,
        }
    }
}

impl GamePilot for FixturePilot {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, spec: &AttemptSpec<'_>, _: &GameCaps) -> AttemptOutcome {
        self.outcome(spec, false)
    }

    fn play_sampled(&self, spec: &AttemptSpec<'_>, _: &GameCaps) -> AttemptOutcome {
        self.outcome(spec, true)
    }
}

pub(super) const M5: ReadPlanSetOptions = ReadPlanSetOptions {
    record_version: PodRecordVersion::V3,
    pilot_sample_denom: crate::cube_training_driver_v1::M5_PILOT_SAMPLE_DENOM,
};

/// A worker that runs its pod in process with the journal, like the M5 pod
/// worker, but dies after its first `die_after` finalized games: the journal
/// keeps exactly those lines (with their samples), and the worker's partial
/// files are left for the supervisor to remove.
pub(super) struct JournalWorker<'a> {
    pub(super) pool: &'a CubePool,
    pub(super) pilot: &'a FixturePilot,
    pub(super) die_after: BTreeMap<u64, usize>,
    pub(super) drop_sidecar: Option<u64>,
}

impl PodWorkerLauncher for JournalWorker<'_> {
    fn hand_rule(&self) -> HandRule {
        self.pilot.hand_rule()
    }

    fn run_pod(
        &self,
        plan: &ReadPlanV1,
        _: &Path,
        record_path: &Path,
        _: &Path,
        journal_path: &Path,
        execution: u64,
    ) -> Result<SupervisedPodOutcome, PodRunnerError> {
        let journal = PodProgressJournal::create(journal_path.to_path_buf())?;
        let options = ReadPlanRunOptions {
            execution,
            workers: 1,
            host: "test-host",
            watchdog_override: None,
            journal: Some(&journal),
            record_version: M5.record_version,
            pilot_sample_denom: M5.pilot_sample_denom,
        };
        let out = execute_read_plan_v1(self.pool, plan, &UniformSeatFactory, self.pilot, &options)?;
        drop(journal);
        if let Some(&keep) = self.die_after.get(&plan.pod_index) {
            // The death: the journal holds the header and `keep` games.
            let text = fs::read_to_string(journal_path).unwrap();
            let kept: String = text
                .lines()
                .take(1 + keep)
                .map(|l| format!("{l}\n"))
                .collect();
            fs::write(journal_path, kept).unwrap();
            fs::write(record_path, b"{\"partial\":").unwrap();
            return Ok(SupervisedPodOutcome::ProcessDied {
                reason: "simulated death".to_owned(),
            });
        }
        let exec_dir = record_path.parent().unwrap().parent().unwrap();
        let entry = write_read_pod_outputs(
            exec_dir,
            plan,
            M5,
            ReadPodOutputs {
                record: &out.record,
                timings: &out.timings,
                pilot_sample: out.pilot_sample.as_ref(),
                diagnostics: &out.diagnostics,
            },
        )?;
        if self.drop_sidecar == Some(plan.pod_index) {
            fs::remove_file(read_pilot_path_path(exec_dir, plan.pod_index)).unwrap();
        }
        Ok(SupervisedPodOutcome::Complete(entry))
    }
}

pub(super) struct Scratch(pub(super) PathBuf);

impl Scratch {
    pub(super) fn new(label: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("m5pr4-{label}-{}-{n}", std::process::id()));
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

/// PR4 round B3 (Neon finding 3): a prep retry checks its previous
/// execution's slot by its own metadata before probing its receipt, so a
/// regular file at exec-0 is refused alike on every platform. ee6754b39 met
/// ENOTDIR on Linux but read no receipt on Windows, where the retry went on.
#[test]
fn b3_a_retry_refuses_a_previous_slot_that_is_no_directory() {
    let scratch = Scratch::new("b3-retry");
    let previous = scratch.0.join("exec-0");
    fs::write(&previous, b"not a directory\n").unwrap();
    for claim_ended in [true, false] {
        let error = check_prep_retry(&previous, claim_ended)
            .unwrap_err()
            .to_string();
        assert!(error.contains("is not a directory"), "{error}");
    }
    // An absent previous slot holds no receipt, as before.
    fs::remove_file(&previous).unwrap();
    assert!(check_prep_retry(&previous, true).is_ok());
}

fn sidecar(set_dir: &Path, pod: u64) -> ReadPilotPathSidecar {
    let bytes = fs::read(read_pilot_path_path(&set_dir.join("exec-0"), pod)).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn record(set_dir: &Path, pod: u64) -> Value {
    serde_json::from_slice(
        &fs::read(set_dir.join(format!("exec-0/records/pod-{pod}.json"))).unwrap(),
    )
    .unwrap()
}

pub(super) fn supervise(
    set_dir: &Path,
    pool: &CubePool,
    worker: &dyn PodWorkerLauncher,
    window: Option<ReadWindow>,
) -> Result<PlanExecutionReceipt, PodRunnerError> {
    supervise_plan_set_execution_with_window(
        pool,
        set_dir,
        0,
        &UniformSeatFactory,
        &verification(),
        worker,
        M5,
        window,
    )
}

#[test]
fn a_crash_before_game_zero_publishes_the_empty_prefix_and_its_sidecar() {
    // Ruling 5: total_games is the prefix length, zero for a death before game 0.
    let scratch = Scratch::new("crash-zero");
    let set_dir = scratch.0.join("test/v1/fixed");
    write_set(&set_dir, &[aa_plan(0, 0), aa_plan(0, 1)]);
    let pool = pool();
    let pilot = FixturePilot::natural();
    let worker = JournalWorker {
        pool: &pool,
        pilot: &pilot,
        die_after: BTreeMap::from([(0, 0)]),
        drop_sidecar: None,
    };
    let receipt = supervise(&set_dir, &pool, &worker, None).unwrap();
    assert_eq!(receipt.ended, PlanExecutionEnded::Interrupted);
    assert_eq!(receipt.records.len(), 1);
    assert_eq!(receipt.records[0].status, PodStatus::Stopped);
    let stopped = record(&set_dir, 0);
    assert_eq!(stopped["games"].as_array().unwrap().len(), 0);
    assert_eq!(stopped["stop"]["attempts"][0]["stop_kind"], "process_death");
    assert_eq!(
        stopped["stop"]["attempts"][0]["last_action_source"],
        Value::Null
    );
    let side = sidecar(&set_dir, 0);
    assert_eq!(
        (side.total_games, side.sampled_games, side.sampled_attempts),
        (0, 0, 0)
    );
    assert_eq!(side.sample_denom, 16);
    accept_m5_plan_execution(&set_dir, 0, M5).unwrap();
}

#[test]
fn a_crash_after_sampled_games_publishes_exactly_its_prefix_sidecar() {
    // Ruling 5: each finalized game's sample is journaled with it, and the
    // sidecar sums exactly the finalized prefix in logical order.
    let scratch = Scratch::new("crash-sampled");
    let set_dir = scratch.0.join("test/v1/fixed");
    let plan = aa_plan(0, 0);
    let sampled: Vec<u32> = plan
        .games
        .iter()
        .map(|g| g.game)
        .filter(|&g| is_pilot_sample_game("test", "v1", 0, g, 16).unwrap())
        .collect();
    assert!(!sampled.is_empty(), "the fixture pod samples a game");
    let keep = sampled[0] as usize + 1 + usize::from(sampled[0] < 30);
    write_set(&set_dir, &[plan.clone(), aa_plan(0, 1)]);
    let pool = pool();
    let pilot = FixturePilot::natural();
    let worker = JournalWorker {
        pool: &pool,
        pilot: &pilot,
        die_after: BTreeMap::from([(0, keep)]),
        drop_sidecar: None,
    };
    let receipt = supervise(&set_dir, &pool, &worker, None).unwrap();
    assert_eq!(receipt.ended, PlanExecutionEnded::Interrupted);
    let stopped = record(&set_dir, 0);
    let games = stopped["games"].as_array().unwrap();
    assert_eq!(games.len(), keep);
    let side = sidecar(&set_dir, 0);
    let prefix_sampled: Vec<&PlanGame> = plan.games[..keep]
        .iter()
        .filter(|g| sampled.contains(&g.game))
        .collect();
    let decisions: u64 = prefix_sampled.iter().map(|g| 3 + g.episode).sum();
    assert_eq!(side.total_games, keep as u64);
    assert_eq!(side.sampled_games, prefix_sampled.len() as u64);
    assert_eq!(side.sampled_attempts, prefix_sampled.len() as u64);
    assert_eq!(side.sampled_decisions, decisions);
    assert_eq!(side.chosen_by_card["7"], decisions);
    assert_eq!(side.chosen_null, 0);
    // The crashed game never enters the prefix: its attempt is only in stop.attempts.
    assert_eq!(stopped["stop"]["game"], keep as u64);
    accept_m5_plan_execution(&set_dir, 0, M5).unwrap();
    // A journal sample that disagrees with the game's preselection is refused:
    // the pod's own journal (its lines in the writer's key order, which the
    // reader requires), with its first game's sample flipped.
    let journal_path = scratch.0.join("flipped.journal.jsonl");
    let journal = PodProgressJournal::create(journal_path.clone()).unwrap();
    let options = ReadPlanRunOptions {
        execution: 0,
        workers: 1,
        host: "test-host",
        watchdog_override: None,
        journal: Some(&journal),
        record_version: M5.record_version,
        pilot_sample_denom: M5.pilot_sample_denom,
    };
    execute_read_plan_v1(&pool, &plan, &UniformSeatFactory, &pilot, &options).unwrap();
    drop(journal);
    let text = fs::read_to_string(&journal_path).unwrap();
    let mut lines = text.lines();
    let header = lines.next().unwrap();
    let first = lines.next().unwrap();
    assert!(
        first.starts_with("{\"kind\":\"game\",\"game\":{\"game\":0,"),
        "{first}"
    );
    let (body, sample) = first.rsplit_once(",\"sample\":").unwrap();
    assert_eq!(sample == "null}", !sampled.contains(&0), "{first}");
    let flipped = if sample == "null}" {
        let contribution = GameSampleContribution {
            attempts: 1,
            counts: PilotSampleCounts {
                decisions: 1,
                ..PilotSampleCounts::default()
            },
        };
        let contribution = serde_json::to_string(&contribution).unwrap();
        format!("{body},\"sample\":{contribution}}}")
    } else {
        format!("{body},\"sample\":null}}")
    };
    fs::write(&journal_path, format!("{header}\n{flipped}\n")).unwrap();
    let error = finalize_stopped_pod_from_journal(&plan, &journal_path, None, M5, 0)
        .unwrap_err()
        .to_string();
    assert!(error.contains("disagrees with its preselection"), "{error}");
}

#[test]
fn a_missing_sidecar_is_refused_at_supervision_and_acceptance() {
    let scratch = Scratch::new("missing-sidecar");
    let pool = pool();
    let pilot = FixturePilot::natural();
    // At supervision: a worker that completes without its sidecar.
    let set_dir = scratch.0.join("a/test/v1/fixed");
    write_set(&set_dir, &[aa_plan(0, 0), aa_plan(0, 1)]);
    let worker = JournalWorker {
        pool: &pool,
        pilot: &pilot,
        die_after: BTreeMap::new(),
        drop_sidecar: Some(1),
    };
    let error = supervise(&set_dir, &pool, &worker, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("has no pilot-path sidecar"), "{error}");
    assert!(!set_dir.join("exec-0/execution.json").exists());
    // At acceptance: a complete execution whose sidecar was removed later.
    let set_dir = scratch.0.join("b/test/v1/fixed");
    write_set(&set_dir, &[aa_plan(0, 0), aa_plan(0, 1)]);
    let worker = JournalWorker {
        pool: &pool,
        pilot: &pilot,
        die_after: BTreeMap::new(),
        drop_sidecar: None,
    };
    assert_eq!(
        supervise(&set_dir, &pool, &worker, None).unwrap().ended,
        PlanExecutionEnded::Complete
    );
    accept_m5_plan_execution(&set_dir, 0, M5).unwrap();
    fs::remove_file(read_pilot_path_path(&set_dir.join("exec-0"), 1)).unwrap();
    let error = accept_m5_plan_execution(&set_dir, 0, M5)
        .unwrap_err()
        .to_string();
    assert!(error.contains("missing entries"), "{error}");
    // An orphan sidecar is refused too.
    fs::write(read_pilot_path_path(&set_dir.join("exec-0"), 1), b"{}").unwrap();
    fs::write(read_pilot_path_path(&set_dir.join("exec-0"), 9), b"{}").unwrap();
    assert!(accept_m5_plan_execution(&set_dir, 0, M5).is_err());
}

#[test]
fn a_full_mode_read_window_fires_after_the_games_end_and_voids_the_read() {
    // M5 rulings item 4: decided after the execution's games end, with the
    // training tracker; a rate rule closes with the window on the last game,
    // so every game is played and every pod completes, yet the read is void.
    let scratch = Scratch::new("window");
    let pool = pool();
    let plans = [aa_plan(0, 0), aa_plan(0, 1)];
    // Six episodes of 64 games halt with "known" (baseline 5 of 2,000).
    let pilot = FixturePilot {
        halt_episodes: [0u64, 1, 2].into_iter().collect(),
        panic_episode: None,
        watchdog_episode: None,
    };
    let halted: usize = plans
        .iter()
        .flat_map(|plan| plan.games.iter())
        .filter(|game| pilot.halt_episodes.contains(&game.episode))
        .count();
    assert!(halted >= 5, "{halted}");
    let run = |name: &str, baseline: &[(&str, u64, u64)]| {
        let set_dir = scratch.0.join(name).join("test/v1/fixed");
        write_set(&set_dir, &plans);
        let worker = JournalWorker {
            pool: &pool,
            pilot: &pilot,
            die_after: BTreeMap::new(),
            drop_sidecar: None,
        };
        let receipt = supervise(
            &set_dir,
            &pool,
            &worker,
            Some(ReadWindow::for_test(64, baseline)),
        )
        .unwrap();
        (set_dir, receipt)
    };
    let (set_dir, receipt) = run("fires", &[("known", 5, 2000)]);
    assert_eq!(receipt.ended, PlanExecutionEnded::Interrupted);
    assert!(receipt
        .records
        .iter()
        .all(|entry| entry.status == PodStatus::Complete));
    let firing: ReadTripwireRecord =
        serde_json::from_slice(&fs::read(read_tripwire_path(&set_dir.join("exec-0"))).unwrap())
            .unwrap();
    assert_eq!(firing.planned_games, 64);
    assert_eq!(firing.observed_games, 64);
    assert_eq!(firing.game, 63);
    assert_eq!((firing.pod_index, firing.pod_game), (1, 31));
    assert!(matches!(
        firing.firing.rule,
        crate::cube_training_driver_v1::TripwireRule::StopKind { ref stop_kind, .. } if stop_kind == "known"
    ));
    accept_m5_plan_execution(&set_dir, 0, M5).unwrap();
    // A wide baseline fires nothing: the read stands, with no tripwire record.
    let (set_dir, receipt) = run("stands", &[("known", 900, 2000)]);
    assert_eq!(receipt.ended, PlanExecutionEnded::Complete);
    assert!(!read_tripwire_path(&set_dir.join("exec-0")).exists());
    accept_m5_plan_execution(&set_dir, 0, M5).unwrap();
    // A window that plans other than the set's games is refused before any write.
    let set_dir = scratch.0.join("refused/test/v1/fixed");
    write_set(&set_dir, &plans);
    let worker = JournalWorker {
        pool: &pool,
        pilot: &pilot,
        die_after: BTreeMap::new(),
        drop_sidecar: None,
    };
    assert!(supervise(
        &set_dir,
        &pool,
        &worker,
        Some(ReadWindow::for_test(65, &[]))
    )
    .is_err());
    assert!(!set_dir.join("exec-0").exists());
}

#[test]
fn a_v3_read_record_holds_only_reduced_ends_and_the_text_goes_to_diagnostics() {
    // #1161 ruling 5 and the M5 PR4 conditions: no free diagnostic text in
    // hashed v3 bytes.
    let scratch = Scratch::new("diagnostics");
    let set_dir = scratch.0.join("test/v1/fixed");
    let plan = aa_plan(0, 0);
    write_set(&set_dir, std::slice::from_ref(&plan));
    let pool = pool();
    let pilot = FixturePilot {
        halt_episodes: BTreeSet::new(),
        panic_episode: Some(plan.games[0].episode),
        watchdog_episode: None,
    };
    let worker = JournalWorker {
        pool: &pool,
        pilot: &pilot,
        die_after: BTreeMap::new(),
        drop_sidecar: None,
    };
    supervise(&set_dir, &pool, &worker, None).unwrap();
    let bytes = fs::read(set_dir.join("exec-0/records/pod-0.json")).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(!text.contains("Users"), "the hashed record names a path");
    assert!(text.contains("\"message\": \"panic\""));
    let diagnostics =
        fs::read_to_string(read_diagnostics_path(&set_dir.join("exec-0"), 0)).unwrap();
    assert!(
        diagnostics.contains("C:\\\\Users\\\\runner"),
        "{diagnostics}"
    );
    assert!(diagnostics.contains(READ_ATTEMPT_DIAGNOSTICS_SCHEMA_V1));
    accept_m5_plan_execution(&set_dir, 0, M5).unwrap();
}

#[test]
fn dose_m5_manifests_follow_the_parity_cases_shared_with_python() {
    // M5 rulings item 5 condition: Python (tools/cube_v1/tests/test_m5_pr4.py)
    // and Rust read the same cases and must give the same verdicts.
    #[derive(Deserialize)]
    struct Case {
        name: String,
        valid: bool,
        manifest_json: String,
    }
    #[derive(Deserialize)]
    struct Cases {
        schema: String,
        cases: Vec<Case>,
    }
    let doc: Cases = serde_json::from_str(include_str!(
        "../../tests/fixtures/cube_v1/dose_m5_restart_cases.json"
    ))
    .unwrap();
    assert_eq!(doc.schema, "mtg-kernel-m5-dose-restart-parity/v1");
    assert!(doc.cases.len() >= 20);
    for case in doc.cases {
        // Each manifest is its exact text, whose key order the strict
        // order-preserving parser needs.
        let verdict = parse_and_validate_manifest_json(&case.manifest_json);
        assert_eq!(verdict.is_ok(), case.valid, "{}: {verdict:?}", case.name);
    }
}

// ---------------------------------------------------------------------------
// PR4 round A2: each test below fails at 0551219ed, shown by a run, and passes
// here. They use only interfaces that exist at 0551219ed (a new file is named
// by its literal path), apart from the two verification helpers just below.
// ---------------------------------------------------------------------------

/// [`verification`] with the M5 launcher's verified context for one set.
fn m5_bound(run: &str, set: &str, plan_set_sha256: &str) -> RuntimeVerification {
    RuntimeVerification {
        m5_binding: Some(M5BindingContext {
            run: run.to_owned(),
            set: set.to_owned(),
            plan_set_sha256: plan_set_sha256.to_owned(),
            restart_authorized: false,
            verified_panel: None,
        }),
        ..verification()
    }
}

/// A pod journal of `plan`, written by the plan's own in-process execution
/// (its header, then each game in logical order).
pub(super) fn real_journal(
    dir: &Path,
    pool: &CubePool,
    plan: &ReadPlanV1,
    set_options: ReadPlanSetOptions,
) -> Vec<String> {
    let path = dir.join(format!("real-{}.journal.jsonl", plan.pod_index));
    let journal = PodProgressJournal::create(path.clone()).unwrap();
    let options = ReadPlanRunOptions {
        execution: 0,
        workers: 1,
        host: "test-host",
        watchdog_override: None,
        journal: Some(&journal),
        record_version: set_options.record_version,
        pilot_sample_denom: set_options.pilot_sample_denom,
    };
    execute_read_plan_v1(
        pool,
        plan,
        &UniformSeatFactory,
        &FixturePilot::natural(),
        &options,
    )
    .unwrap();
    drop(journal);
    fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

pub(super) fn joined(lines: &[String]) -> String {
    lines.iter().map(|line| format!("{line}\n")).collect()
}

#[test]
fn a2_a_v2_journal_in_the_pre_pr4_layout_keeps_its_finalized_prefix() {
    // Finding 11: a D8 journal written before PR4 has no `sample` member.
    let scratch = Scratch::new("a2-v2-journal");
    let pool = pool();
    let plan = aa_plan(0, 0);
    let lines = real_journal(&scratch.0, &pool, &plan, ReadPlanSetOptions::default());
    let mut old = vec![lines[0].clone()];
    for line in &lines[1..6] {
        let body = line.strip_suffix(",\"sample\":null}").unwrap();
        old.push(format!("{body}}}"));
    }
    let path = scratch.0.join("old.journal.jsonl");
    fs::write(&path, joined(&old)).unwrap();
    let stopped =
        finalize_stopped_pod_from_journal(&plan, &path, None, ReadPlanSetOptions::default(), 0)
            .unwrap();
    assert_eq!(stopped.record.games.len(), 5);
    assert_eq!(
        stopped.record.stop.as_ref().unwrap().game,
        plan.games[5].game
    );
}

#[test]
fn a2_a_torn_multibyte_tail_keeps_the_rows_before_it() {
    // Finding 11: only the unterminated tail is torn; the rows before it stand.
    let scratch = Scratch::new("a2-torn-tail");
    let pool = pool();
    let plan = aa_plan(0, 0);
    let lines = real_journal(&scratch.0, &pool, &plan, M5);
    let mut bytes = joined(&lines[..4]).into_bytes();
    bytes.extend_from_slice(b"{\"kind\":\"game\",\"game\":{\"note\":\"caf\xc3");
    let path = scratch.0.join("torn.journal.jsonl");
    fs::write(&path, bytes).unwrap();
    let stopped = finalize_stopped_pod_from_journal(&plan, &path, None, M5, 0).unwrap();
    assert_eq!(stopped.record.games.len(), 3);
}

#[test]
fn a2_a_damaged_complete_row_is_refused_never_skipped() {
    // Finding 11: a complete row is parsed strictly; a damaged one is an error
    // and never silently drops the finalized rows after it.
    let scratch = Scratch::new("a2-damaged-row");
    let pool = pool();
    let plan = aa_plan(0, 0);
    let lines = real_journal(&scratch.0, &pool, &plan, M5);
    let mut rows = lines[..2].to_vec();
    rows.push("{\"kind\":\"game\",\"damaged\":true}".to_owned());
    rows.extend_from_slice(&lines[2..5]);
    let path = scratch.0.join("damaged.journal.jsonl");
    fs::write(&path, joined(&rows)).unwrap();
    let error = finalize_stopped_pod_from_journal(&plan, &path, None, M5, 0)
        .unwrap_err()
        .to_string();
    assert!(error.contains("damaged"), "{error}");
}

#[test]
fn a2_a_death_after_the_last_journaled_game_is_a_publication_failure() {
    // Finding 4: the journal holds every planned game, so the worker died while
    // publishing. The pod is its own finished record, never a stop that invents
    // an attempt on a finished game, and the execution names the failure.
    let scratch = Scratch::new("a2-publication");
    let set_dir = scratch.0.join("test/v1/fixed");
    let plans = [aa_plan(0, 0), aa_plan(0, 1)];
    write_set(&set_dir, &plans);
    let pool = pool();
    let pilot = FixturePilot::natural();
    let worker = JournalWorker {
        pool: &pool,
        pilot: &pilot,
        die_after: BTreeMap::from([(0, plans[0].games.len())]),
        drop_sidecar: None,
    };
    let receipt = supervise(&set_dir, &pool, &worker, None).unwrap();
    assert_eq!(receipt.ended, PlanExecutionEnded::Interrupted);
    assert_eq!(receipt.records.len(), 1);
    let published = record(&set_dir, 0);
    assert_eq!(published["status"], "complete");
    assert!(published["stop"].is_null());
    assert_eq!(
        published["games"].as_array().unwrap().len(),
        plans[0].games.len()
    );
    let interruption: Value =
        serde_json::from_slice(&fs::read(set_dir.join("exec-0/interruption.json")).unwrap())
            .unwrap();
    assert_eq!(interruption["kind"], "publication_failure");
    assert_eq!(interruption["pod_index"], 0);
    assert_eq!(interruption["pod_games"], plans[0].games.len() as u64);
    accept_m5_plan_execution(&set_dir, 0, M5).unwrap();
}

/// A worker that plays its pod with a journal, then dies after damaging a
/// complete journal row and leaving a partial record.
struct DamagingWorker<'a> {
    pool: &'a CubePool,
}

impl PodWorkerLauncher for DamagingWorker<'_> {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn run_pod(
        &self,
        plan: &ReadPlanV1,
        _: &Path,
        record_path: &Path,
        _: &Path,
        journal_path: &Path,
        _: u64,
    ) -> Result<SupervisedPodOutcome, PodRunnerError> {
        let lines = real_journal(journal_path.parent().unwrap(), self.pool, plan, M5);
        let mut rows = lines[..2].to_vec();
        rows.push("{\"kind\":\"game\",\"damaged\":true}".to_owned());
        rows.extend_from_slice(&lines[2..4]);
        fs::write(journal_path, joined(&rows)).unwrap();
        fs::write(record_path, b"{\"partial\":").unwrap();
        Ok(SupervisedPodOutcome::ProcessDied {
            reason: "simulated death".to_owned(),
        })
    }
}

#[test]
fn a2_recovery_is_validated_before_any_partial_file_is_removed() {
    // Finding 4: a journal that cannot be finalized keeps every file, and
    // nothing is published.
    let scratch = Scratch::new("a2-validate-first");
    let set_dir = scratch.0.join("test/v1/fixed");
    write_set(&set_dir, &[aa_plan(0, 0), aa_plan(0, 1)]);
    let pool = pool();
    let error = supervise(&set_dir, &pool, &DamagingWorker { pool: &pool }, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("damaged"), "{error}");
    assert_eq!(
        fs::read(set_dir.join("exec-0/records/pod-0.json")).unwrap(),
        b"{\"partial\":"
    );
    assert!(!set_dir.join("exec-0/execution.json").exists());
}

#[test]
fn a2_a_typed_worker_failure_is_no_process_death() {
    // Finding 4: a worker that refuses its pod writes its typed report beside
    // its journal and exits 3; the supervisor returns that error and publishes
    // no stopped record and no receipt.
    let scratch = Scratch::new("a2-typed-failure");
    let set_dir = scratch.0.join("test/v1/fixed");
    write_set(&set_dir, &[aa_plan(0, 0), aa_plan(0, 1)]);
    let pool = pool();
    let report = r#"{"schema":"mtg-kernel-cube-pod-worker-failure/v1","pod_index":0,"kind":"refused","message":"the inputs file differs from the supervisor's admitted inputs"}"#;
    let launcher = CommandPodWorkerLauncher::new(move |_, _, _, journal: &Path, _| {
        let mut name = journal.file_name().unwrap().to_os_string();
        name.push(".failure.json");
        let mut command = Command::new(if cfg!(windows) { "python" } else { "python3" });
        command.args([
            "-c",
            "import pathlib, sys; pathlib.Path(sys.argv[1]).write_text(sys.argv[2]); sys.exit(3)",
        ]);
        command.arg(journal.with_file_name(name)).arg(report);
        command
    });
    let error = supervise_plan_set_execution_with_window(
        &pool,
        &set_dir,
        0,
        &UniformSeatFactory,
        &verification(),
        &launcher,
        M5,
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("worker failed"), "{error}");
    assert!(error.contains("admitted inputs"), "{error}");
    assert!(!set_dir.join("exec-0/records/pod-0.json").exists());
    assert!(!set_dir.join("exec-0/execution.json").exists());
}

/// A worker that, like the real one, dies when it cannot create its journal,
/// and otherwise plays its pod and publishes it.
struct ExclusiveJournalWorker<'a> {
    pool: &'a CubePool,
    pilot: &'a FixturePilot,
}

impl PodWorkerLauncher for ExclusiveJournalWorker<'_> {
    fn hand_rule(&self) -> HandRule {
        self.pilot.hand_rule()
    }

    fn run_pod(
        &self,
        plan: &ReadPlanV1,
        plan_path: &Path,
        record_path: &Path,
        timing_path: &Path,
        journal_path: &Path,
        execution: u64,
    ) -> Result<SupervisedPodOutcome, PodRunnerError> {
        if journal_path.exists() {
            return Ok(SupervisedPodOutcome::ProcessDied {
                reason: "the journal exists; exclusive creation failed".to_owned(),
            });
        }
        JournalWorker {
            pool: self.pool,
            pilot: self.pilot,
            die_after: BTreeMap::new(),
            drop_sidecar: None,
        }
        .run_pod(
            plan,
            plan_path,
            record_path,
            timing_path,
            journal_path,
            execution,
        )
    }
}

#[test]
fn a2_a_leftover_journal_is_classified_before_any_write() {
    // Finding 2: a supervisor that died left a journal; the execution never
    // replays as itself and the journal is never read as a new death.
    let scratch = Scratch::new("a2-leftover");
    let set_dir = scratch.0.join("test/v1/fixed");
    let plans = [aa_plan(0, 0), aa_plan(0, 1)];
    write_set(&set_dir, &plans);
    let pool = pool();
    let lines = real_journal(&scratch.0, &pool, &plans[0], M5);
    let journal_dir = set_dir.join(".supervisor-exec-0");
    fs::create_dir_all(&journal_dir).unwrap();
    fs::write(journal_dir.join("pod-0.journal.jsonl"), joined(&lines[..5])).unwrap();
    let pilot = FixturePilot::natural();
    let worker = ExclusiveJournalWorker {
        pool: &pool,
        pilot: &pilot,
    };
    let error = supervise(&set_dir, &pool, &worker, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("interrupted before its receipt"), "{error}");
    assert!(!set_dir.join("exec-0").exists());
}

#[test]
fn a2_a_supervisor_death_before_its_receipt_never_replays() {
    // The receipt-publication crash point: every pod published, no receipt (or
    // only a staged one). The execution is classified as interrupted.
    let scratch = Scratch::new("a2-receipt-crash");
    let pool = pool();
    let pilot = FixturePilot::natural();
    for staged in [false, true] {
        let set_dir = scratch.0.join(format!("{staged}/test/v1/fixed"));
        write_set(&set_dir, &[aa_plan(0, 0), aa_plan(0, 1)]);
        let worker = JournalWorker {
            pool: &pool,
            pilot: &pilot,
            die_after: BTreeMap::new(),
            drop_sidecar: None,
        };
        supervise(&set_dir, &pool, &worker, None).unwrap();
        let receipt = set_dir.join("exec-0/execution.json");
        let bytes = fs::read(&receipt).unwrap();
        fs::remove_file(&receipt).unwrap();
        if staged {
            fs::write(set_dir.join("exec-0/.execution.json.tmp-1-0"), &bytes[..10]).unwrap();
        }
        let error = supervise(&set_dir, &pool, &worker, None)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("interrupted before its receipt"),
            "{staged}: {error}"
        );
    }
}

/// A worker that publishes its pilot-path sidecar and dies before its record.
struct PairCrashWorker<'a> {
    pool: &'a CubePool,
    keep: usize,
}

impl PodWorkerLauncher for PairCrashWorker<'_> {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn run_pod(
        &self,
        plan: &ReadPlanV1,
        _: &Path,
        record_path: &Path,
        _: &Path,
        journal_path: &Path,
        _: u64,
    ) -> Result<SupervisedPodOutcome, PodRunnerError> {
        let lines = real_journal(journal_path.parent().unwrap(), self.pool, plan, M5);
        fs::write(journal_path, joined(&lines[..1 + self.keep])).unwrap();
        let exec_dir = record_path.parent().unwrap().parent().unwrap();
        let mut sample = PodPilotSample::default();
        sample.add_game(None);
        write_read_pilot_path_sidecar(
            &read_pilot_path_path(exec_dir, plan.pod_index),
            plan,
            16,
            &sample,
        )?;
        Ok(SupervisedPodOutcome::ProcessDied {
            reason: "died between the sidecar and the record".to_owned(),
        })
    }
}

#[test]
fn a2_a_death_inside_the_pair_publishes_the_prefix_pair() {
    // The pair-publication crash point: the sidecar's half of the pair is
    // removed only after the journal's recovery is planned, and the published
    // pair is the finalized prefix's.
    let scratch = Scratch::new("a2-pair-crash");
    let set_dir = scratch.0.join("test/v1/fixed");
    write_set(&set_dir, &[aa_plan(0, 0), aa_plan(0, 1)]);
    let pool = pool();
    let receipt = supervise(
        &set_dir,
        &pool,
        &PairCrashWorker {
            pool: &pool,
            keep: 5,
        },
        None,
    )
    .unwrap();
    assert_eq!(receipt.ended, PlanExecutionEnded::Interrupted);
    assert_eq!(sidecar(&set_dir, 0).total_games, 5);
    assert_eq!(record(&set_dir, 0)["games"].as_array().unwrap().len(), 5);
    accept_m5_plan_execution(&set_dir, 0, M5).unwrap();
}

#[test]
fn a2_a_rerun_follows_only_a_complete_execution_0_voided_by_a_watchdog_halt() {
    // Finding 3: execution 0 met a watchdog halt in pod 0 and then a death in
    // pod 1. That interruption is final; no rerun is allowed.
    let scratch = Scratch::new("a2-rerun");
    let set_dir = scratch.0.join("test/v1/fixed");
    let plans = [aa_plan(0, 0), aa_plan(0, 1)];
    write_set(&set_dir, &plans);
    let pool = pool();
    let expiring = plans[0].games[1].episode;
    let pilot = FixturePilot {
        halt_episodes: BTreeSet::new(),
        panic_episode: None,
        watchdog_episode: Some(expiring),
    };
    let worker = JournalWorker {
        pool: &pool,
        pilot: &pilot,
        die_after: BTreeMap::from([(1, 3)]),
        drop_sidecar: None,
    };
    let e0 = supervise(&set_dir, &pool, &worker, None).unwrap();
    assert_eq!(e0.ended, PlanExecutionEnded::Interrupted);
    // Execution 0's own expired games, as its records hold them.
    let expired = receipt_watchdogs(&set_dir, &e0).unwrap();
    assert!(!expired.is_empty());
    let manifest_path = set_dir.join("manifest.json");
    let mut manifest =
        parse_and_validate_manifest_json(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    manifest.executions.push(ManifestExecutionEntry {
        execution: 1,
        reason: ExecutionReason::WatchdogRerun,
        expired_games: expired,
        binary: pin_hex(0x11),
        platform: "test-platform-v1".to_owned(),
        claim_id: None,
    });
    fs::write(&manifest_path, to_canonical_pretty_json(&manifest).unwrap()).unwrap();
    let error = supervise_plan_set_execution_with_window(
        &pool,
        &set_dir,
        1,
        &UniformSeatFactory,
        &verification(),
        &JournalWorker {
            pool: &pool,
            pilot: &FixturePilot::natural(),
            die_after: BTreeMap::new(),
            drop_sidecar: None,
        },
        M5,
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("follows only a complete execution 0"),
        "{error}"
    );
    assert!(!set_dir.join("exec-1").exists());
}

#[test]
fn a2_a_firing_is_reconciled_with_the_planned_game_sequence() {
    // Finding 7: a tripwire record must name the firing's own place in the
    // complete planned game sequence and its true planned count.
    let scratch = Scratch::new("a2-reconcile");
    let set_dir = scratch.0.join("test/v1/fixed");
    let plans = [aa_plan(0, 0), aa_plan(0, 1)];
    write_set(&set_dir, &plans);
    let pool = pool();
    let pilot = FixturePilot {
        halt_episodes: [0u64, 1, 2].into_iter().collect(),
        panic_episode: None,
        watchdog_episode: None,
    };
    let worker = JournalWorker {
        pool: &pool,
        pilot: &pilot,
        die_after: BTreeMap::new(),
        drop_sidecar: None,
    };
    let receipt = supervise(
        &set_dir,
        &pool,
        &worker,
        Some(ReadWindow::for_test(64, &[("known", 5, 2000)])),
    )
    .unwrap();
    assert_eq!(receipt.ended, PlanExecutionEnded::Interrupted);
    accept_m5_plan_execution(&set_dir, 0, M5).unwrap();
    let path = read_tripwire_path(&set_dir.join("exec-0"));
    let original: ReadTripwireRecord = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let tampered = |edit: &dyn Fn(&mut ReadTripwireRecord)| {
        let mut record = original.clone();
        edit(&mut record);
        fs::write(&path, to_canonical_pretty_json(&record).unwrap()).unwrap();
        accept_m5_plan_execution(&set_dir, 0, M5)
    };
    assert!(tampered(&|record| record.pod_game -= 1).is_err());
    assert!(tampered(&|record| {
        record.planned_games += 1;
        record.observed_games += 1;
    })
    .is_err());
    assert!(tampered(&|_| {}).is_ok());
}

#[test]
fn a2_history_reads_an_m5_set_under_the_m5_acceptance_rule() {
    // Finding 7: restart history accepts a dose-m5 execution under the M5 rule
    // (here: a pod without its pilot-path sidecar), never the generic one.
    let scratch = Scratch::new("a2-history");
    let set_dir = scratch.0.join("test/v1/fixed");
    write_set(&set_dir, &[aa_plan(0, 0), aa_plan(0, 1)]);
    let pool = pool();
    let pilot = FixturePilot::natural();
    let worker = JournalWorker {
        pool: &pool,
        pilot: &pilot,
        die_after: BTreeMap::new(),
        drop_sidecar: None,
    };
    supervise(&set_dir, &pool, &worker, None).unwrap();
    fs::remove_file(read_pilot_path_path(&set_dir.join("exec-0"), 1)).unwrap();
    let mut m5_manifest = parse_and_validate_manifest_json(
        &fs::read_to_string(set_dir.join("manifest.json")).unwrap(),
    )
    .unwrap();
    m5_manifest.namespace = "dose-m5".to_owned();
    assert!(d8_set_status(&set_dir, &m5_manifest).is_err());
}

/// A parity-case manifest written at `root/<namespace>/<run>/<set>`.
fn parity_set(root: &Path, name: &str) -> (PathBuf, SetManifest) {
    #[derive(Deserialize)]
    struct Case {
        name: String,
        manifest_json: String,
    }
    #[derive(Deserialize)]
    struct Cases {
        cases: Vec<Case>,
    }
    let doc: Cases = serde_json::from_str(include_str!(
        "../../tests/fixtures/cube_v1/dose_m5_restart_cases.json"
    ))
    .unwrap();
    let text = doc
        .cases
        .into_iter()
        .find(|case| case.name == name)
        .unwrap()
        .manifest_json;
    let manifest = parse_and_validate_manifest_json(&text).unwrap();
    let set_dir = root
        .join(&manifest.namespace)
        .join(&manifest.run)
        .join(&manifest.set);
    fs::create_dir_all(&set_dir).unwrap();
    fs::write(set_dir.join("manifest.json"), &text).unwrap();
    (set_dir, manifest)
}

#[test]
fn a2_every_dose_m5_launch_needs_the_m5_context_of_its_own_set() {
    // Finding 5: v1 is no exemption from the generic guard.
    let scratch = Scratch::new("a2-guard");
    let (set_dir, manifest) = parity_set(&scratch.0, "v1 dose-0 fresh");
    assert!(verify_d8_launch(&set_dir, &manifest, &verification()).is_err());
    let bound = m5_bound("v1", "dose-0", &manifest.plan_set_sha256);
    verify_d8_launch(&set_dir, &manifest, &bound).unwrap();
    let other = m5_bound("v1", "dose-1", &manifest.plan_set_sha256);
    assert!(verify_d8_launch(&set_dir, &manifest, &other).is_err());
}

#[test]
fn a2_an_m5_prep_set_covers_every_planned_unit() {
    // Finding 6: a prep-panel set of 32 units that lists 31 requests.
    let scratch = Scratch::new("a2-coverage");
    let (set_dir, mut manifest) = parity_set(&scratch.0, "v1 prep-panel");
    manifest.plans.pop();
    manifest.plan_set_sha256 = compute_plan_set_sha256(&manifest.plans).unwrap();
    fs::write(
        set_dir.join("manifest.json"),
        to_canonical_pretty_json(&manifest).unwrap(),
    )
    .unwrap();
    let pool = pool();
    let bound = m5_bound("v1", "prep-panel", &manifest.plan_set_sha256);
    let error = run_prep_set_execution_with_ended_claim(
        &pool,
        &set_dir,
        0,
        &UniformSeatFactory,
        &bound,
        None,
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("must cover every reserved unit"), "{error}");
}

#[test]
fn a2_an_m5_plan_set_resolves_its_accepted_prep_execution_first() {
    // Finding 6: the plan set names dose-m5/v1/prep-dose-0/exec-0, which is not
    // an accepted prep execution here.
    let scratch = Scratch::new("a2-provenance");
    let (set_dir, manifest) = parity_set(&scratch.0, "v1 dose-0 fresh");
    let pool = pool();
    let bound = m5_bound("v1", "dose-0", &manifest.plan_set_sha256);
    let error = supervise_plan_set_execution_with_window(
        &pool,
        &set_dir,
        0,
        &UniformSeatFactory,
        &bound,
        &JournalWorker {
            pool: &pool,
            pilot: &FixturePilot::natural(),
            die_after: BTreeMap::new(),
            drop_sidecar: None,
        },
        M5,
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("prep-dose-0"), "{error}");
}

#[test]
fn a2_an_m5_receipt_is_read_strictly_in_history() {
    // Finding 9: a dose-m5 receipt is published whole, so a torn one is an
    // error in history, never a partial list of pods.
    let scratch = Scratch::new("a2-strict-history");
    let (set_dir, manifest) = parity_set(&scratch.0, "v1 dose-0 fresh");
    fs::create_dir_all(set_dir.join("exec-0")).unwrap();
    fs::write(
        set_dir.join("exec-0/execution.json"),
        b"{\"execution\":0,\"records\":[{\"pod_index\":3",
    )
    .unwrap();
    assert!(d8_started_units(&set_dir, &manifest).is_err());
}

/// A worker that plays another plan than its own (other seeds) and publishes
/// that pod's consistent record and sidecar at its own pod's paths.
struct RogueWorker<'a> {
    pool: &'a CubePool,
}

impl PodWorkerLauncher for RogueWorker<'_> {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn run_pod(
        &self,
        plan: &ReadPlanV1,
        _: &Path,
        record_path: &Path,
        _: &Path,
        _: &Path,
        execution: u64,
    ) -> Result<SupervisedPodOutcome, PodRunnerError> {
        let mut rogue = plan.clone();
        for game in &mut rogue.games {
            game.game_seed ^= 1;
        }
        let options = ReadPlanRunOptions {
            execution,
            workers: 1,
            host: "test-host",
            watchdog_override: None,
            journal: None,
            record_version: M5.record_version,
            pilot_sample_denom: M5.pilot_sample_denom,
        };
        let out = execute_read_plan_v1(
            self.pool,
            &rogue,
            &UniformSeatFactory,
            &FixturePilot::natural(),
            &options,
        )?;
        let exec_dir = record_path.parent().unwrap().parent().unwrap();
        let entry = write_read_pod_outputs(
            exec_dir,
            &rogue,
            M5,
            ReadPodOutputs {
                record: &out.record,
                timings: &out.timings,
                pilot_sample: out.pilot_sample.as_ref(),
                diagnostics: &out.diagnostics,
            },
        )?;
        Ok(SupervisedPodOutcome::Complete(entry))
    }
}

#[test]
fn a2_the_supervisor_checks_each_record_against_its_own_plan() {
    // Finding 12: a record is the supervisor's admitted plan's, whatever the
    // worker reports.
    let scratch = Scratch::new("a2-rogue");
    let set_dir = scratch.0.join("test/v1/fixed");
    write_set(&set_dir, &[aa_plan(0, 0), aa_plan(0, 1)]);
    let pool = pool();
    let error = supervise(&set_dir, &pool, &RogueWorker { pool: &pool }, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("supervisor's plan"), "{error}");
    assert!(!set_dir.join("exec-0/execution.json").exists());
}

#[test]
fn a2_the_ring_refuses_an_out_of_range_deck_with_a_typed_error() {
    // Advisory: never an index panic.
    let deck = crate::cube_seat_v1::canonical_deck(&[0u16; 40]);
    let games = [crate::cube_pod_runner_v1::RingGame {
        game: 0,
        decks: [0, 5],
        game_seed: 1,
        episode: 0,
        arms: ["anchor".to_owned(), "other".to_owned()],
    }];
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::cube_pod_runner_v1::execute_ring_games(
            "m5-calibration",
            "v1",
            &games,
            std::slice::from_ref(&deck),
            &FixturePilot::natural(),
            1,
            "test-host",
            false,
            16,
            None,
        )
    }));
    assert!(matches!(result, Ok(Err(PodRunnerError::InvalidPlan(_)))));
}
