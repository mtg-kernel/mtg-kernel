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

fn pool() -> CubePool {
    let cube = fs::read_to_string(CUBE_LIST).expect("cube list");
    let gaps = fs::read_to_string(GAP_RECORD).expect("gap record");
    CubePool::from_json_texts(&cube, &gaps, Some(r#"{"cards": []}"#)).expect("draftable pool")
}

fn pin_hex(byte: u8) -> String {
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

fn verification() -> RuntimeVerification {
    RuntimeVerification {
        pins: runtime_pins(),
        platform: "test-platform-v1".to_owned(),
        host: "test-host".to_owned(),
        declaration_bytes: DECLARATION.to_vec(),
        pinned_panel_sha256: None,
        shakedown_manifest: None,
        m5_restart_authorized: false,
    }
}

/// A test-namespace (a) mirror plan of 32 games on uniform builds, its pilot
/// a v3 checkpoint pilot (the records' pilot field is not checked here).
fn aa_plan(unit: u64, mirror: u8) -> ReadPlanV1 {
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
fn write_set(set_dir: &Path, plans: &[ReadPlanV1]) {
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
struct FixturePilot {
    halt_episodes: BTreeSet<u64>,
    panic_episode: Option<u64>,
}

impl FixturePilot {
    fn natural() -> Self {
        Self {
            halt_episodes: BTreeSet::new(),
            panic_episode: None,
        }
    }

    fn outcome(&self, spec: &AttemptSpec<'_>, sampled: bool) -> AttemptOutcome {
        let decisions = 3 + spec.episode;
        let halted = self.halt_episodes.contains(&spec.episode);
        let end = if self.panic_episode == Some(spec.episode) {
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
            last_action_source: (!halted).then_some(7),
            first_player_seat: Some(spec.seats[0]),
            last_acting_seat: Some(spec.seats[1]),
            pilot_sample: sample,
        }
    }
}

impl GamePilot for FixturePilot {
    fn play(&self, spec: &AttemptSpec<'_>, _: &GameCaps) -> AttemptOutcome {
        self.outcome(spec, false)
    }

    fn play_sampled(&self, spec: &AttemptSpec<'_>, _: &GameCaps) -> AttemptOutcome {
        self.outcome(spec, true)
    }
}

const M5: ReadPlanSetOptions = ReadPlanSetOptions {
    record_version: PodRecordVersion::V3,
    pilot_sample_denom: crate::cube_training_driver_v1::M5_PILOT_SAMPLE_DENOM,
};

/// A worker that runs its pod in process with the journal, like the M5 pod
/// worker, but dies after its first `die_after` finalized games: the journal
/// keeps exactly those lines (with their samples), and the worker's partial
/// files are left for the supervisor to remove.
struct JournalWorker<'a> {
    pool: &'a CubePool,
    pilot: &'a FixturePilot,
    die_after: BTreeMap<u64, usize>,
    drop_sidecar: Option<u64>,
}

impl PodWorkerLauncher for JournalWorker<'_> {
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

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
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

fn supervise(
    set_dir: &Path,
    pool: &CubePool,
    worker: &JournalWorker<'_>,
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
