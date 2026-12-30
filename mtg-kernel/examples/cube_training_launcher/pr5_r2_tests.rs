//! M5 PR5 round 2 (Astra on c8283fb3e, findings 1 to 3; the lead's round 2
//! items 1 to 3): K2 on a lineage whose B1 and K1 trained through real league
//! snapshot boundaries, by the launcher's own checks.
//!
//! The test-only `m5-driver-fixtures` feature gives the short configuration:
//! B1 and K1 of 16 updates each (`set_fixture_m5_phases`), so each publishes
//! its own update-16 snapshot and K1's roster mixes B1's checkpoints 0 and 16
//! with its own 16. The launcher prepares B1 and K1; the driver trains them on
//! the launcher's own run configs with an in-process pilot (the launcher plays
//! checkpoint pilots only in D9 workers, too slow for 32 updates). K2's pause,
//! preparation, run and reopen then go through `m5-prepare` and `m5-run`, K2
//! playing the gate's certified export in the scripted D9 worker.

use super::d9_tests::{m5_certified_fixture, scripted};
use super::pr4_tests::with_entry;
use super::*;
use mtg_kernel::cube_pilot_adapter_v1::{
    D9DecodingMode, D9PilotConfig, FastSessionCollector, M2FastSessionCollectorV1,
};
use mtg_kernel::cube_seat_v1::PilotSampleCounts;
use mtg_kernel::cube_training_driver_v1::{
    m5_run_id, m5_run_phase, set_fixture_m5_phases, Checkpoint, M5Phase, M5Sizing, PilotPin,
};
use mtg_kernel::expanded_deck_training_v1::cube_d9_collector_v1::write_fixture_export_v1;
use std::collections::BTreeMap;

/// B1 and K1 updates under the short configuration.
pub(super) const SHORT: (u64, u64) = (16, 16);

/// The in-process stand-in for P1 while the fixture trains B1 and K1: natural
/// games with authoritative seats and null-sourced pilot-path counts, which
/// M5's preselected games need.
struct Natural;

impl GamePilot for Natural {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, spec: &AttemptSpec<'_>, _: &GameCaps) -> AttemptOutcome {
        AttemptOutcome {
            decisions: 4,
            physical_decisions: Some(4),
            policy_steps: Some(4),
            end: GameEnd::Natural {
                winner_seat: Some(spec.seats[(spec.action_seed % 2) as usize]),
                reason: "fixture".into(),
            },
            last_action_source: None,
            first_player_seat: Some(spec.seats[0]),
            last_acting_seat: Some(spec.seats[1]),
            pilot_sample: Some(PilotSampleCounts {
                decisions: 4,
                offered_decisions_null: 4,
                offered_actions_null: 8,
                chosen_null: 4,
                ..PilotSampleCounts::default()
            }),
        }
    }
}

struct InProcess;

impl PilotProvider for InProcess {
    fn load_checkpoint(
        &self,
        _: &PilotPin,
        _: &D9PilotConfig,
    ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError> {
        Ok(Arc::new(Natural))
    }
}

/// The fixture's s = 0.09 Q8 record with B1 and K1 of 16 updates each and its
/// marks to match (the record the short configuration admits).
fn short_q8() -> Value {
    let mut q8: Value = serde_json::from_str(M5_Q8_S_0_09).unwrap();
    let sizing = M5Sizing {
        f: q8["f"].as_str().unwrap().to_owned(),
        b1_updates: SHORT.0,
        k1_updates: SHORT.1,
        switch_update: SHORT.0 + SHORT.1,
        k2_updates: 256,
        b1_dose_step: SHORT.0,
        k1_dose_step: SHORT.1,
    };
    for (key, value) in [
        ("b1_updates", SHORT.0),
        ("k1_updates", SHORT.1),
        ("switch_update", SHORT.0 + SHORT.1),
        ("b1_dose_step", SHORT.0),
        ("k1_dose_step", SHORT.1),
    ] {
        q8[key] = json!(value);
    }
    q8["marks"] = json!({"b1": sizing.marks(M5Phase::B1), "k1": sizing.marks(M5Phase::K1),
        "k2": sizing.marks(M5Phase::K2)});
    q8
}

/// The thread's short configuration and host, which every launch of the
/// fixture's lineage needs on its own thread.
pub(super) fn short_thread() {
    set_fixture_m5_phases(Some(SHORT));
    m5_set_host(Some("host-a"));
}

/// Trains `run` (prepared by the launcher) to its end with the driver on the
/// launcher's own run config, as `m5-run` would open it.
fn train(root: &Path, spec: &Value, run: &str) {
    let inputs: m5::M5Inputs = serde_json::from_value(spec.clone()).unwrap();
    let admitted = m5::admit(&inputs).unwrap();
    let args = m5_args(root, "m5-run", run);
    let config = m5::config(&args, &inputs, &admitted, run, OpenIntent::Run).unwrap();
    let mut driver = if run.starts_with('b') {
        // Round 4: lineage n's genesis seed, i<n>.
        let genesis = format!("i{}", m5_run_phase(run).unwrap().1);
        let init = seed(&[
            SeedPart::Str("m5-train"),
            SeedPart::Str("pod"),
            SeedPart::Str(&genesis),
            SeedPart::Int(0),
        ])
        .unwrap();
        TrainingDriver::open(config, admitted.rows(), init).unwrap()
    } else {
        TrainingDriver::open_existing_pick_phase(config, admitted.rows()).unwrap()
    };
    let pool = admitted.pool();
    loop {
        match driver.run_next_update(pool, &InProcess).unwrap() {
            RunOutcome::Published { .. } => {}
            RunOutcome::Completed => break,
            _ => panic!("{run} ended before its last update"),
        }
    }
    driver.close().unwrap();
}

/// A lineage through K1: B1 and K1 prepared by the launcher and trained to
/// their ends, with their training entries. `spec` pins that manifest, whose
/// prefix is K1's preparation's; `before_k1` is the manifest text without
/// K1's entry.
pub(super) struct Lineage {
    pub(super) root: Scratch,
    pub(super) spec: Value,
    pub(super) before_k1: String,
    /// Round 4: the restart lineage n (1, or a restart's 2).
    pub(super) n: u64,
}

impl Lineage {
    /// The lineage's B1 and K1 run ids (b<n>, and k1 or k1r<n>).
    pub(super) fn runs(&self) -> (String, String) {
        (
            m5_run_id(M5Phase::B1, self.n),
            m5_run_id(M5Phase::K1, self.n),
        )
    }
}

fn trained_lineage() -> Lineage {
    trained_lineage_of(1)
}

/// Round 4: lineage `n` trained through K1. A restart lineage (n > 1) starts
/// under the lead's signed restart entry (6), at its own genesis (seed i<n>).
pub(super) fn trained_lineage_of(n: u64) -> Lineage {
    let root = Scratch::new();
    let (_, mut spec) = m5_certified_fixture(&root.0);
    short_thread();
    let (b, k1) = (m5_run_id(M5Phase::B1, n), m5_run_id(M5Phase::K1, n));
    let note = (n > 1).then(|| {
        write_pin(
            &root.0,
            "entry-6.note.md",
            format!("Restart lineage {n}.\n\nResearch lead, fixture restart\n").as_bytes(),
        )
    });
    let short = |spec: &mut Value, state: &str| {
        let mut manifest = m5_manifest_with(spec, json!({}), state, short_q8(), json!({}));
        if let Some(note) = &note {
            append_entry(
                &mut manifest,
                6,
                "restart",
                json!({"lineage":n,"signature_line":"Research lead, fixture restart",
                    "note_path":"entry-6.note.md","note_sha256":note["sha256"],
                    "initial_state_sha256":state}),
            );
        }
        m5_use_manifest(&root.0, spec, &manifest);
        spec["initial_state_sha256"] = json!(state);
    };
    short(&mut spec, &"00".repeat(32));
    let genesis = m5_genesis_of(&m5_args(&root.0, "m5-prepare", &b), &spec, &b);
    short(&mut spec, &genesis);
    let mut manifest = String::new();
    let first = if n > 1 { 7 } else { 6 };
    for (seq, run) in [(first, b.as_str()), (first + 1, k1.as_str())] {
        spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();
        let prepared = m5_launch(&m5_args(&root.0, "m5-prepare", run), &spec)
            .unwrap()
            .pop()
            .unwrap();
        manifest = fs::read_to_string(spec["manifest"]["path"].as_str().unwrap()).unwrap();
        let before = manifest.clone();
        append_entry(
            &mut manifest,
            seq,
            "training_run",
            json!({"run_id":format!("m5-train/{run}"),"tripwire":prepared["tripwire"],
                "files":{"run.json":prepared["run_json_sha256"]}}),
        );
        m5_use_manifest(&root.0, &mut spec, &manifest);
        spec["manifest_prefix_sha256"] = prepared["prefix_sha256"].clone();
        train(&root.0, &spec, run);
        if run == k1 {
            return Lineage {
                root,
                spec,
                before_k1: before,
                n,
            };
        }
    }
    unreachable!("{manifest}")
}

/// Every file and directory under `from`, copied to `to`.
pub(super) fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&path, &target);
        } else {
            fs::copy(&path, &target).unwrap();
        }
    }
}

/// A fresh copy of the lineage root: the stores, the host records and the
/// pinned inputs the spec names (whose paths stay the template's).
pub(super) fn copy_of(lineage: &Lineage) -> Scratch {
    let copy = Scratch::new();
    let (b, k1) = lineage.runs();
    for name in [b.as_str(), k1.as_str(), "m5-timing"] {
        copy_tree(&lineage.root.0.join(name), &copy.0.join(name));
    }
    copy_notes(&lineage.root.0, &copy.0);
    copy
}

/// Round 5: every signed note beside the manifest in `from` (a restart's note
/// among them), byte for byte, beside the manifest a copy republishes in `to`.
pub(super) fn copy_notes(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".note.md") && entry.file_type().unwrap().is_file() {
            fs::copy(entry.path(), to.join(&name)).unwrap();
        }
    }
}

/// The whole root, the lineage lock's presence included.
fn whole(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    m5_tree(root, &root.join("no-such-entry"))
}

/// The roster K1 hands on, by entry: B1's checkpoints 0 and 16 and K1's 16.
pub(super) fn k1_roster(root: &Path) -> Vec<(String, u64, String)> {
    let last: Checkpoint = serde_json::from_slice(
        &fs::read(root.join(format!(
            "k1/updates/update-{:04}/checkpoint.json",
            SHORT.1 - 1
        )))
        .unwrap(),
    )
    .unwrap();
    last.league
        .iter()
        .map(|entry| {
            (
                format!("{:?}", entry.segment),
                entry.update,
                entry.path.clone(),
            )
        })
        .collect()
}

/// Gate 5 on `spec`: the gate's certified export (its own fixture checkpoint),
/// its pinned config and export under the inputs' `pilots` map, and its signed
/// `m5_pilot` entry. Returns the gate's pin and the scripted worker that serves
/// it.
#[allow(clippy::type_complexity)]
pub(super) fn with_gate_5(
    root: &Path,
    spec: &mut Value,
) -> (
    PilotPin,
    Arc<dyn Fn() -> std::process::Command + Send + Sync>,
) {
    let export = write_fixture_export_v1(&root.join("gate-export"), &"6f".repeat(32)).unwrap();
    let pin = M2FastSessionCollectorV1::load_v1(&export)
        .unwrap()
        .pin()
        .clone();
    let config =
        D9PilotConfig::for_compiled_kernel(pin.clone(), D9DecodingMode::SampleTemp1Wide, 0.0);
    let config_bytes = mtg_kernel::cube_read_plan_v1::to_canonical_compact_json(&config).unwrap();
    let digest = config.canonical_sha256().unwrap();
    spec["pilots"] = json!({"gate": {
        "config": write_pin(root, "gate-config.json", config_bytes.as_bytes()),
        "export": write_pin(root, "gate-export.json", &serde_json::to_vec(&export).unwrap()),
    }});
    let path = spec["manifest"]["path"].as_str().unwrap().to_owned();
    let seq = fs::read_to_string(path)
        .unwrap()
        .matches("## Entry ")
        .count()
        + 1;
    let line = "Research lead, K2 is authorized under the gate pilot";
    let note = format!("Gate 5 note.\n{line}\n");
    // The note lies beside the manifest `with_entry` publishes, under `root`.
    let name = format!("entry-{seq}.note.md");
    fs::write(root.join(&name), &note).unwrap();
    with_entry(
        root,
        spec,
        "m5_pilot",
        json!({"role":"gate","pin":pin,"config_sha256":digest,"signature_line":line,
            "note_path":name,"note_sha256":sha256_hex(note.as_bytes())}),
    );
    let worker = Arc::from(scripted(&pin, &digest, "play-sampled"));
    (pin, worker)
}

/// Both K2 commands on `root` and `spec`: each refused, never paused, with the
/// whole root unchanged (no lineage lock either); returns the messages.
/// A refusal's recovery, the run that failed and the run requested (round 3:
/// a K2 prerequisite's refusal names K1 and K2).
pub(super) fn refusal_of(
    error: &(dyn std::error::Error + 'static),
) -> (m5::Recovery, String, String) {
    let typed = error
        .downcast_ref::<m5::InterruptedPreparation>()
        .or_else(|| {
            error
                .downcast_ref::<m5::PrerequisiteFailure>()
                .map(|failure| &failure.refusal)
        })
        .expect("a typed refusal");
    (typed.recovery, typed.run.clone(), typed.requested.clone())
}

/// K1's failure, met launching K2: K2's prerequisite refusal, naming k1 and
/// k2, with a typed cause and advice that clears nothing.
fn assert_prerequisite(error: &(dyn std::error::Error + 'static), what: &str) {
    let failure = error
        .downcast_ref::<m5::PrerequisiteFailure>()
        .expect("K1's failure is K2's prerequisite refusal");
    assert!(
        failure.refusal.run == "k1" && failure.refusal.requested == "k2",
        "{what}: the refusal names k1 and k2"
    );
    assert!(
        failure.refusal.recovery == m5::Recovery::Prerequisite,
        "{what}: the advice sends the lead to K1"
    );
    let message = error.to_string();
    assert!(
        message.contains("nothing is cleared") && !message.contains("have the lead clear"),
        "{what}: the advice clears nothing"
    );
}

fn both_refused(root: &Path, spec: &Value) -> Vec<(String, m5::Recovery, String)> {
    ["m5-prepare", "m5-run"]
        .into_iter()
        .map(|stage| {
            fs::write(root.join("m5-inputs"), spec.to_string()).unwrap();
            let before = whole(root);
            let error = m5_launch_unchecked(&m5_args(root, stage, "k2")).unwrap_err();
            assert!(whole(root) == before, "{stage}: the tree is unchanged");
            assert!(
                !error.is::<m5::K2Paused>(),
                "{stage}: the refusal is no pause"
            );
            assert_eq!(
                exit_status(error.as_ref()),
                1,
                "{stage}: the usual refusal status"
            );
            assert!(!m5::lineage_lock_path(root, 1).exists(), "{stage}");
            let (recovery, run, requested) = refusal_of(error.as_ref());
            assert!(
                requested == "k2",
                "{stage}: the refusal names the requested k2"
            );
            if recovery == m5::Recovery::Prerequisite {
                assert_prerequisite(error.as_ref(), stage);
            }
            (error.to_string(), recovery, run)
        })
        .collect()
}

/// K1's final update folder in `root`.
pub(super) fn k1_last(root: &Path) -> PathBuf {
    root.join(format!("k1/updates/update-{:04}", SHORT.1 - 1))
}

/// K1's copy of B1's update-16 snapshot in `root` (an inherited file).
pub(super) fn inherited_b1_16(root: &Path) -> PathBuf {
    let roster = k1_roster(root);
    let (_, _, path) = roster
        .iter()
        .find(|(segment, update, _)| segment == "BuilderOnly" && *update == 16)
        .expect("B1's update-16 snapshot in K1's roster");
    root.join("k1").join(path)
}

pub(super) fn truncate(path: &Path) {
    let bytes = fs::read(path).unwrap();
    fs::write(path, &bytes[..bytes.len() / 2]).unwrap();
}

#[test]
fn pr5_r2_k2_on_a_lineage_trained_through_its_snapshots() {
    let lineage = trained_lineage();
    let template = &lineage.root.0;
    // Finding 1: K1's roster mixes both origins at update 16 (and B1's
    // checkpoint 0), and the copies K1 holds are B1's committed bytes.
    let roster = k1_roster(template);
    let origins: Vec<(String, u64)> = roster.iter().map(|(s, u, _)| (s.clone(), *u)).collect();
    assert_eq!(
        origins,
        vec![
            ("BuilderOnly".to_owned(), 0),
            ("BuilderOnly".to_owned(), 16),
            ("PickPhase".to_owned(), 16)
        ]
    );
    for (_, _, path) in roster.iter().take(2) {
        assert!(
            fs::read(template.join("k1").join(path)).unwrap()
                == fs::read(template.join("b1").join(path)).unwrap(),
            "K1's copy of a B1 snapshot is B1's bytes"
        );
    }

    // The Gate 5 path first (finding 1 decides its preparation), then the
    // pause and the refusals without it (finding 2).
    type Damage = Box<dyn Fn(&Path, &mut Value)>;
    // Under Gate 5: K2 prepares on the checked K1, runs one gate update and
    // reopens for another, all through the launcher.
    let root = copy_of(&lineage);
    short_thread();
    let mut spec = lineage.spec.clone();
    let (gate, worker) = with_gate_5(&root.0, &mut spec);
    // A damaged inherited snapshot refuses the preparation too, nothing written.
    {
        let damaged = copy_of(&lineage);
        short_thread();
        let path = inherited_b1_16(&damaged.0);
        let mut bytes = fs::read(&path).unwrap();
        bytes.insert(1, b' ');
        fs::write(&path, bytes).unwrap();
        let error = m5_launch(&m5_args(&damaged.0, "m5-prepare", "k2"), &spec).unwrap_err();
        assert_prerequisite(error.as_ref(), "a damaged inherited snapshot");
        let cause = error
            .downcast_ref::<m5::PrerequisiteFailure>()
            .and_then(|failure| failure.cause.downcast_ref::<TrainingDriverError>());
        assert!(
            matches!(cause, Some(TrainingDriverError::Damaged(_))),
            "the cause stays typed damage"
        );
        assert!(!damaged.0.join("k2").exists());
    }
    // Round 3 item 1: K1's endpoint missing before K2 exists.
    {
        let missing = copy_of(&lineage);
        short_thread();
        fs::remove_file(k1_last(&missing.0).join("checkpoint.json")).unwrap();
        let error = m5_launch(&m5_args(&missing.0, "m5-prepare", "k2"), &spec).unwrap_err();
        assert_prerequisite(error.as_ref(), "K1's final checkpoint missing before K2");
        assert!(!missing.0.join("k2").exists());
    }
    let prepared = m5_launch(&m5_args(&root.0, "m5-prepare", "k2"), &spec)
        .unwrap()
        .pop()
        .unwrap();
    // Q4: checkpoint 0 carries K1's final state unchanged; the roster is K1's,
    // each copy its producing run's bytes.
    let k1_final: Checkpoint =
        serde_json::from_slice(&fs::read(k1_last(&root.0).join("checkpoint.json")).unwrap())
            .unwrap();
    let start: Checkpoint =
        serde_json::from_slice(&fs::read(root.0.join("k2/initial/checkpoint.json")).unwrap())
            .unwrap();
    assert!(
        serde_json::to_vec(&start.model).unwrap() == serde_json::to_vec(&k1_final.model).unwrap(),
        "K2's checkpoint 0 carries K1's final model and Adam state"
    );
    assert!(
        start.head_updates == k1_final.head_updates,
        "K2's checkpoint 0 carries K1's head counts"
    );
    assert!(
        start.league == k1_final.league,
        "K2's checkpoint 0 carries K1's roster"
    );
    assert!(
        start.lineage == k1_final.lineage,
        "K2's checkpoint 0 carries K1's lineage"
    );
    for (_, _, path) in k1_roster(&root.0) {
        assert!(
            fs::read(root.0.join("k2").join(&path)).unwrap()
                == fs::read(root.0.join("k1").join(&path)).unwrap(),
            "K2's copy of an inherited snapshot is its producing run's bytes"
        );
    }
    let run_json: Value =
        serde_json::from_slice(&fs::read(root.0.join("k2/run.json")).unwrap()).unwrap();
    assert_eq!(run_json["continues"]["run"], "k1");
    assert_eq!(
        run_json["continues"]["final_state_sha256"],
        json!(k1_final.state_sha256)
    );
    let mut manifest = fs::read_to_string(spec["manifest"]["path"].as_str().unwrap()).unwrap();
    let seq = manifest.matches("## Entry ").count() + 1;
    append_entry(
        &mut manifest,
        seq,
        "training_run",
        json!({"run_id":"m5-train/k2","tripwire":prepared["tripwire"],
            "files":{"run.json":prepared["run_json_sha256"]}}),
    );
    m5_use_manifest(&root.0, &mut spec, &manifest);
    spec["manifest_prefix_sha256"] = prepared["prefix_sha256"].clone();
    m5::TEST_D9_WORKER.with(|slot| *slot.borrow_mut() = Some(worker.clone()));
    crate::TEST_UPDATE_LIMIT.set(Some(1));
    for update in 0..2u64 {
        let receipts = m5_launch_writes(&m5_args(&root.0, "m5-run", "k2"), &spec).unwrap();
        let exit = receipts.last().unwrap();
        assert!(
            exit["status"] == "test-limit",
            "the K2 run stops at its test limit"
        );
        assert!(
            exit["update"] == update,
            "the K2 run publishes the next update"
        );
        let receipt: Value = serde_json::from_slice(
            &fs::read(
                root.0
                    .join(format!("k2/updates/update-{update:04}/update.json")),
            )
            .unwrap(),
        )
        .unwrap();
        // Each K2 update plays the gate's certified export.
        assert_eq!(receipt["pilot"]["pin"], json!(gate.checkpoint_sha256));
    }
    crate::TEST_UPDATE_LIMIT.set(None);
    // The positive interop sample: the original bytes of b1, k1 and k2.
    if let Some(out) = std::env::var_os("M5_PR5_INTEROP_OUT") {
        let out = PathBuf::from(out);
        for name in ["b1", "k1", "k2"] {
            copy_tree(&root.0.join(name), &out.join(name));
        }
    }

    // Round 2 item 3: every reopen stands on the checked K1 and on what K2
    // persisted from it; anything else is refused before any write.
    // Each case names the recovery it gets: K1's damage is K2's prerequisite;
    // damage local to K2 keeps K2's own recovery for a run (a signed resume).
    let reopen_cases: Vec<(&str, Damage, m5::Recovery)> = vec![
        (
            "K1's final checkpoint truncated",
            Box::new(|root: &Path, _: &mut Value| truncate(&k1_last(root).join("checkpoint.json"))),
            m5::Recovery::Prerequisite,
        ),
        (
            "K1's final checkpoint missing",
            Box::new(|root: &Path, _: &mut Value| {
                fs::remove_file(k1_last(root).join("checkpoint.json")).unwrap()
            }),
            m5::Recovery::Prerequisite,
        ),
        (
            "K2's checkpoint 0 replaced",
            Box::new(|root: &Path, _: &mut Value| {
                let other = fs::read(root.join("k2/updates/update-0000/checkpoint.json")).unwrap();
                fs::write(root.join("k2/initial/checkpoint.json"), other).unwrap();
            }),
            m5::Recovery::SignedResume,
        ),
        (
            "K2's copy of an inherited snapshot damaged",
            Box::new(|root: &Path, _: &mut Value| {
                let roster = k1_roster(root);
                let path = root.join("k2").join(&roster[1].2);
                let mut bytes = fs::read(&path).unwrap();
                bytes.insert(1, b' ');
                fs::write(&path, bytes).unwrap();
            }),
            m5::Recovery::SignedResume,
        ),
    ];
    for (what, damage, recovery) in &reopen_cases {
        let reopen = Scratch::new();
        for name in ["b1", "k1", "k2", "m5-timing"] {
            copy_tree(&root.0.join(name), &reopen.0.join(name));
        }
        short_thread();
        let mut spec = spec.clone();
        damage(&reopen.0, &mut spec);
        let error = m5_launch(&m5_args(&reopen.0, "m5-run", "k2"), &spec).unwrap_err();
        assert!(
            !error.is::<m5::K2Paused>(),
            "{what}: the refusal is no pause"
        );
        let (got, run, requested) = refusal_of(error.as_ref());
        assert!(got == *recovery, "{what}: the refusal's recovery");
        assert!(
            requested == "k2",
            "{what}: the refusal names the requested k2"
        );
        if *recovery == m5::Recovery::Prerequisite {
            assert_prerequisite(error.as_ref(), what);
        } else {
            assert!(run == "k2", "{what}: damage local to K2 names k2");
            assert!(
                error.to_string().contains("found damaged store state"),
                "{what}: the cause is K2's damage"
            );
        }
    }
    // Round 2 item 2: without Gate 5, both commands pause on this host, with
    // nothing written (the lineage lock included) and exit status 75.
    {
        let root = copy_of(&lineage);
        short_thread();
        for stage in ["m5-prepare", "m5-run"] {
            fs::write(root.0.join("m5-inputs"), lineage.spec.to_string()).unwrap();
            let before = whole(&root.0);
            let error = m5_launch_unchecked(&m5_args(&root.0, stage, "k2")).unwrap_err();
            assert!(whole(&root.0) == before, "{stage}: the tree is unchanged");
            assert!(
                error.is::<m5::K2Paused>(),
                "{stage}: the refusal is a pause"
            );
            assert_eq!(exit_status(error.as_ref()), m5::K2_PAUSED_EXIT);
            let message = error.to_string();
            assert!(
                message.contains("Gate 5"),
                "{stage}: the pause names Gate 5"
            );
            assert!(
                message.contains("nothing is cleared"),
                "{stage}: the pause clears nothing"
            );
            assert!(
                !message.contains("have the lead clear"),
                "{stage}: the pause advises no clearing"
            );
        }
    }

    // Round 2 item 2: anything short of a completed, checked K1 is refused,
    // never paused, with the whole root unchanged and the cause named.
    let before_k1 = lineage.before_k1.clone();
    let cases: Vec<(&str, Damage, &str)> = vec![
        // (what, damage, expected text); every K1 failure and the absent host
        // record are K2's prerequisite refusal, the unreadable manifest an input
        // refusal for k2.
        (
            "stale pins",
            Box::new(|root: &Path, spec: &mut Value| {
                let path = spec["manifest"]["path"].as_str().unwrap().to_owned();
                let text = fs::read_to_string(path).unwrap();
                let digest = spec["manifest_prefix_sha256"].clone();
                let run_json = sha256_hex(&fs::read(root.join("k1/run.json")).unwrap());
                assert_eq!(text.matches(&run_json).count(), 1);
                m5_use_manifest(root, spec, &text.replace(&run_json, &"ab".repeat(32)));
                spec["manifest_prefix_sha256"] = digest;
            }),
            "not a completed K1",
        ),
        (
            "no K1 entry",
            Box::new(move |root: &Path, spec: &mut Value| {
                m5_use_manifest(root, spec, &before_k1);
            }),
            "missing k1 entry",
        ),
        (
            "a damaged commit",
            Box::new(|root: &Path, _: &mut Value| truncate(&k1_last(root).join("commit.json"))),
            "not a completed K1",
        ),
        (
            "a truncated final checkpoint",
            Box::new(|root: &Path, _: &mut Value| truncate(&k1_last(root).join("checkpoint.json"))),
            "not a completed K1",
        ),
        (
            "an unreadable final checkpoint",
            Box::new(|root: &Path, _: &mut Value| {
                let path = k1_last(root).join("checkpoint.json");
                fs::remove_file(&path).unwrap();
                fs::create_dir(&path).unwrap();
            }),
            "not a completed K1",
        ),
        (
            "an active predecessor",
            Box::new(|root: &Path, _: &mut Value| {
                fs::write(root.join("k1/runner-active.json"), b"null\n").unwrap()
            }),
            "not a completed K1",
        ),
        (
            "a damaged inherited snapshot",
            Box::new(|root: &Path, _: &mut Value| {
                let path = inherited_b1_16(root);
                let mut bytes = fs::read(&path).unwrap();
                bytes.insert(1, b' ');
                fs::write(&path, bytes).unwrap();
            }),
            "not a completed K1",
        ),
        (
            "a missing host record",
            Box::new(|root: &Path, _: &mut Value| {
                fs::remove_file(m5::prepare_host_path(root, 1)).unwrap()
            }),
            "no committed host record",
        ),
        (
            "an unreadable manifest",
            Box::new(|_: &Path, spec: &mut Value| {
                spec["manifest"]["sha256"] = json!("00".repeat(32))
            }),
            "M5-MANIFEST.md",
        ),
    ];
    for (what, damage, want) in &cases {
        let root = copy_of(&lineage);
        short_thread();
        let mut spec = lineage.spec.clone();
        damage(&root.0, &mut spec);
        for (message, recovery, run) in both_refused(&root.0, &spec) {
            assert!(
                message.contains(want),
                "{what}: the message names its expected text"
            );
            if *what == "an unreadable manifest" {
                // Refinement 8: with the pinned manifest unreadable the
                // lineage's binding is unknown, so the input refusal for k2
                // gets the effective kind that resolves the store and clears
                // nothing (round 4: round 3 expected the input kind itself).
                assert!(
                    recovery == m5::Recovery::ResolveStore
                        && run == "k2"
                        && message.contains("nothing is cleared"),
                    "{what}: an input refusal for k2 under an unknown binding"
                );
            } else {
                assert!(
                    recovery == m5::Recovery::Prerequisite && run == "k1",
                    "{what}: K2's prerequisite refusal names k1"
                );
            }
        }
    }

    m5::TEST_D9_WORKER.with(|slot| *slot.borrow_mut() = None);
    set_fixture_m5_phases(None);
    m5_set_host(None);
}
