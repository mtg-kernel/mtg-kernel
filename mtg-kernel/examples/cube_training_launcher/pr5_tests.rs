//! M5 PR5 part A: Gate 5's signed gate entry (rulings Q1, Q2), K2's pause at
//! entry and its pilot (Q3, Q4), and K2-phase dose reads under the gate
//! (D11:95, D11:249).

use super::pr4_tests::{
    parity_manifest, read_fixture, read_set_binding, with_entry, with_panel_evidence,
};
use super::*;
use mtg_kernel::cube_training_driver_v1::{
    Continuation, PickBoundary, PilotPin, PilotRole, PilotSchedule, PilotSelection, PilotSwitch,
    RunConfig,
};

/// The gate's checkpoint pin: P1's fixture pin with another checkpoint.
fn gate_pin() -> PilotPin {
    PilotPin {
        checkpoint_sha256: "99".repeat(32),
        after_state_sha256: "98".repeat(32),
        ..m5_p1()
    }
}

const GATE_LINE: &str = "Research lead, K2 is authorized under the gate pilot";

/// Gate 5 on `spec`: the gate's pinned `D9PilotConfig` in the inputs' pilots
/// map and its `m5_pilot` entry, lead-signed by its fixed note when `signed`.
/// Returns the pin and the config digest.
fn with_gate(root: &Path, spec: &mut Value, signed: bool) -> (PilotPin, String) {
    let pin = gate_pin();
    let bytes = m5_pilot_config_bytes(pin.clone(), 0.0);
    let digest = sha256_hex(&bytes);
    spec["pilots"] = json!({"gate": {"config": write_pin(root, "gate-config.json", &bytes)}});
    let path = spec["manifest"]["path"].as_str().unwrap().to_owned();
    let seq = fs::read_to_string(path)
        .unwrap()
        .matches("## Entry ")
        .count()
        + 1;
    let mut body = json!({"role":"gate","pin":pin,"config_sha256":digest});
    if signed {
        let note = format!("Gate 5 note.\n{GATE_LINE}\n");
        let name = format!("entry-{seq}.note.md");
        fs::write(root.join(&name), &note).unwrap();
        body["signature_line"] = json!(GATE_LINE);
        body["note_path"] = json!(name);
        body["note_sha256"] = json!(sha256_hex(note.as_bytes()));
    }
    with_entry(root, spec, "m5_pilot", body);
    (pin, digest)
}

/// What `m5::admit` and `m5::config` make of `run` on `spec`.
fn plan_of(root: &Path, spec: &Value, run: &str) -> ResultBox<RunConfig> {
    let inputs: m5::M5Inputs = serde_json::from_value(spec.clone())?;
    let admitted = m5::admit(&inputs)?;
    m5::config(
        &m5_args(root, "m5-prepare", run),
        &inputs,
        &admitted,
        run,
        OpenIntent::PrepareFresh,
    )
}

/// B1 prepared on host-a, and K1's directory standing as a completed K1
/// (`complete`) or as an interrupted one, as K2's entry reads it read-only.
fn lineage_through_k1(root: &Path, spec: &Value, complete: bool) {
    m5_set_host(Some("host-a"));
    m5_launch(&m5_args(root, "m5-prepare", "b1"), spec).unwrap();
    let k1 = plan_of(root, spec, "k1").unwrap();
    let last = k1.update_range[1] - 1;
    let dir = root.join("k1");
    fs::create_dir_all(dir.join(format!("updates/update-{last:04}"))).unwrap();
    fs::write(dir.join("run.json"), b"{}").unwrap();
    fs::write(dir.join("runner.lock"), b"").unwrap();
    if complete {
        fs::write(
            dir.join(format!("updates/update-{last:04}/commit.json")),
            b"{}",
        )
        .unwrap();
    } else {
        fs::write(dir.join("runner-active.json"), b"{}").unwrap();
    }
    // The lineage lock B1's preparation left: K2's pause must not create it.
    let lock = m5::lineage_lock_path(root, 1);
    if lock.exists() {
        fs::remove_file(lock).unwrap();
    }
}

/// The whole root, the lineage lock's presence included.
fn whole(root: &Path) -> std::collections::BTreeMap<String, Option<Vec<u8>>> {
    m5_tree(root, &root.join("no-such-entry"))
}

#[test]
fn pr5_k2_without_gate_5_pauses_only_on_a_checked_k1() {
    // Rulings Q3 with round 2 item 2: K2 pauses (status 75) only on its
    // lineage's checked, completed K1 (pr5_r2_tests, on a trained lineage).
    // A K1 that only has the files of one (run.json, its lock and a last
    // commit, each `{}`) is refused as not a completed K1, naming the cause,
    // never paused, before any write: the lineage lock included.
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    lineage_through_k1(&root.0, &spec, true);
    for stage in ["m5-prepare", "m5-run"] {
        fs::write(root.0.join("m5-inputs"), spec.to_string()).unwrap();
        let before = whole(&root.0);
        let error = m5_launch_unchecked(&m5_args(&root.0, stage, "k2")).unwrap_err();
        assert!(whole(&root.0) == before, "{stage}: the tree is unchanged");
        assert!(
            !error.is::<m5::K2Paused>(),
            "{stage}: the refusal is no pause"
        );
        assert_eq!(exit_status(error.as_ref()), 1);
        let message = error.to_string();
        assert!(
            message.contains("not a completed K1"),
            "the message names its expected text"
        );
        assert!(
            message.contains("nothing is cleared"),
            "the message names its expected text"
        );
        assert!(
            m5_refusal(error.as_ref()).0 == m5::Recovery::Prerequisite,
            "{stage}: K2's prerequisite refusal"
        );
        assert!(!m5::lineage_lock_path(&root.0, 1).exists());
        assert!(!root.0.join("k2").exists());
    }
    // The pause's own status and advice, as the recovery table gives them.
    let paused = m5::K2Paused(m5::InterruptedPreparation {
        run: "k2".to_owned(),
        requested: "k2".to_owned(),
        host: None,
        state: "waits for Gate 5's signed gate pin".to_owned(),
        recovery: m5::Recovery::AwaitGate,
        binding: m5::Binding::ThisHost,
    });
    let paused: Box<dyn std::error::Error> = Box::new(paused);
    assert_eq!(exit_status(paused.as_ref()), m5::K2_PAUSED_EXIT);
    let message = paused.to_string();
    assert!(
        message.contains("Gate 5"),
        "the message names its expected text"
    );
    assert!(
        message.contains("nothing is cleared"),
        "the message names its expected text"
    );
    assert!(
        !message.contains("have the lead clear"),
        "the pause advises no clearing"
    );
    // A refusal that is no pause keeps the launcher's usual status.
    assert_eq!(
        exit_status(&*Box::<dyn std::error::Error>::from("refused")),
        1
    );
    m5_set_host(None);
}

#[test]
fn pr5_r3_a_k1_failure_is_k2s_prerequisite_never_k2_clearing_advice() {
    // Round 3 item 1: under Gate 5, a store I/O failure reading K1 while
    // preparing K2 is K2's prerequisite refusal: it names k1 and k2, keeps the
    // typed cause, sends the lead to K1 and clears nothing (never "clear k2",
    // a run that does not exist), with nothing written.
    let root = Scratch::new();
    let (_, mut spec) = m5_fixture(&root.0);
    lineage_through_k1(&root.0, &spec, true);
    with_gate(&root.0, &mut spec, true);
    let baseline = spec["baseline"]["pin"].clone();
    with_entry(
        &root.0,
        &mut spec,
        "training_run",
        json!({"run_id":"m5-train/k1","tripwire":{"mode":"full","baseline":baseline},
            "files":{"run.json":"ab".repeat(32)}}),
    );
    fs::remove_file(root.0.join("k1/run.json")).unwrap();
    fs::create_dir(root.0.join("k1/run.json")).unwrap();
    let error = m5_launch(&m5_args(&root.0, "m5-prepare", "k2"), &spec).unwrap_err();
    let failure = error
        .downcast_ref::<m5::PrerequisiteFailure>()
        .expect("K2's prerequisite refusal");
    assert!(
        failure.refusal.run == "k1" && failure.refusal.requested == "k2",
        "the refusal names k1 and k2"
    );
    assert!(
        failure.refusal.recovery == m5::Recovery::Prerequisite,
        "the advice sends the lead to K1"
    );
    assert!(
        matches!(
            failure.cause.downcast_ref::<TrainingDriverError>(),
            Some(TrainingDriverError::Io(_))
        ),
        "the cause stays a typed store I/O error"
    );
    let message = error.to_string();
    assert!(
        message.starts_with("k1 ") && message.contains("rerun k2"),
        "the refusal is about k1, for k2"
    );
    assert!(
        message.contains("nothing is cleared") && !message.contains("have the lead clear"),
        "the advice clears nothing"
    );
    assert!(!root.0.join("k2").exists());
    m5_set_host(None);
}

#[test]
fn pr5_r3_the_pause_path_resolves_custody_before_admission() {
    // Round 3 item 2: without Gate 5, K2's entry resolves the lineage's custody
    // as the locked path does, with no lock: a healthy committed B1 host and an
    // earlier resume entry without its signed sidecar give that sidecar
    // failure on both commands (never "a host record that could not be read"),
    // writing nothing, the lineage lock included.
    let root = Scratch::new();
    let (spec, _, _) = super::pr4_tests::prepared_with_resume(&root.0, "host-a");
    let lock = m5::lineage_lock_path(&root.0, 1);
    if lock.exists() {
        fs::remove_file(&lock).unwrap();
    }
    for stage in ["m5-prepare", "m5-run"] {
        fs::write(root.0.join("m5-inputs"), spec.to_string()).unwrap();
        let before = whole(&root.0);
        let error = m5_launch_unchecked(&m5_args(&root.0, stage, "k2")).unwrap_err();
        assert!(whole(&root.0) == before, "{stage}: the tree is unchanged");
        assert!(!lock.exists(), "{stage}: no lineage lock");
        assert!(!error.is::<m5::K2Paused>(), "{stage}: no pause");
        let message = error.to_string();
        assert!(
            message.contains("resume entry 7 of lineage 1 needs its signed host sidecar"),
            "{stage}: the sidecar failure is reported"
        );
        assert!(
            !message.contains("could not be read"),
            "{stage}: never an unreadable host record"
        );
        assert!(
            m5_refusal(error.as_ref()) == (m5::Recovery::ResolveStore, None),
            "{stage}: the advice resolves the store and clears nothing"
        );
    }
    m5_set_host(None);
}

#[test]
fn pr5_r3_another_host_comes_before_an_input_fault_on_the_pause_path() {
    // Round 3 item 2: with B1 committed on host-a and this machine host-b,
    // both K2 commands report the host change naming host-a, before an input
    // fault admission would find (the build record's pin), writing nothing.
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    m5_launch(&m5_args(&root.0, "m5-prepare", "b1"), &spec).unwrap();
    let lock = m5::lineage_lock_path(&root.0, 1);
    if lock.exists() {
        fs::remove_file(&lock).unwrap();
    }
    m5_set_host(Some("host-b"));
    let mut faulty = spec.clone();
    faulty["build_record"]["sha256"] = json!("00".repeat(32));
    for stage in ["m5-prepare", "m5-run"] {
        fs::write(root.0.join("m5-inputs"), faulty.to_string()).unwrap();
        let before = whole(&root.0);
        let error = m5_launch_unchecked(&m5_args(&root.0, stage, "k2")).unwrap_err();
        assert!(whole(&root.0) == before, "{stage}: the tree is unchanged");
        assert!(!lock.exists(), "{stage}: no lineage lock");
        assert!(
            m5_refusal(error.as_ref())
                == (m5::Recovery::AuthorizedElsewhere, Some("host-a".to_owned())),
            "{stage}: the host change, naming host-a"
        );
    }
    m5_set_host(None);
}

#[test]
fn pr5_k2_before_k1_completes_is_refused_as_such_first() {
    // Rulings Q3, order: an interrupted K1 is refused as such, never a pause.
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    lineage_through_k1(&root.0, &spec, false);
    let before = whole(&root.0);
    fs::write(root.0.join("m5-inputs"), spec.to_string()).unwrap();
    let error = m5_launch_unchecked(&m5_args(&root.0, "m5-prepare", "k2")).unwrap_err();
    assert!(whole(&root.0) == before, "the tree is unchanged");
    assert!(!error.is::<m5::K2Paused>(), "the refusal is no pause");
    assert_eq!(exit_status(error.as_ref()), 1);
    assert!(
        error.to_string().contains("not a completed K1"),
        "the message names its expected text"
    );
    assert!(
        m5_refusal(error.as_ref()).0 == m5::Recovery::Prerequisite,
        "K2's prerequisite refusal"
    );
    m5_set_host(None);
}

#[test]
fn pr5_gate_5_is_one_signed_entry_read_only_for_gate_work() {
    // Rulings Q1 and Q2: the gate entry is lead-signed, refused at admission
    // otherwise (for every stage, never read as Gate 5 absent); the inputs'
    // pilots map names only declared roles; a gate entry whose input is missing
    // or differs refuses gate work only.
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let mut unsigned = spec.clone();
    with_gate(&root.0, &mut unsigned, false);
    let error = m5_b1_config_error(&root.0, &unsigned).unwrap();
    assert!(
        error.contains("lead-signed"),
        "the message names its expected text"
    );
    let mut unknown = spec.clone();
    unknown["pilots"] = json!({"gate2": {"config": spec["pilot_config"].clone()}});
    let error = m5_b1_config_error(&root.0, &unknown).unwrap();
    assert!(
        error.contains("unknown role"),
        "the message names its expected text"
    );

    let mut gated = spec.clone();
    let (gate, digest) = with_gate(&root.0, &mut gated, true);
    assert!(
        m5_b1_config_error(&root.0, &gated).is_none(),
        "Gate 5's signed entry is admitted"
    );
    // K2's plan plays the gate from update 0: no switch, the gate's config bound.
    let k2 = plan_of(&root.0, &gated, "k2").unwrap();
    assert_eq!(
        k2.pilot,
        PilotSchedule {
            initial: PilotSelection::Checkpoint { pin: gate.clone() },
            switch: None,
        }
    );
    let binding = k2.m5.as_ref().unwrap();
    assert_eq!(binding.gate_config_sha256.as_deref(), Some(digest.as_str()));
    assert_eq!(binding.pilot_config_sha256, spec["pilot_config"]["sha256"]);
    assert_eq!(
        k2.checkpoint_pilot_config(&gate, PilotRole::Initial)
            .unwrap()
            .pin,
        gate
    );
    assert!(k2
        .checkpoint_pilot_config(&m5_p1(), PilotRole::Initial)
        .is_err());
    assert!(k2.preflight_open().is_ok());
    // B1 and K1 keep P1 and bind no gate digest.
    let k1 = plan_of(&root.0, &gated, "k1").unwrap();
    assert_eq!(k1.m5.as_ref().unwrap().gate_config_sha256, None);
    assert_eq!(
        k1.pilot.initial,
        PilotSelection::Checkpoint { pin: m5_p1() }
    );
    // Gate 5 recorded but its input missing, or another config: gate work only
    // is refused.
    let mut missing = gated.clone();
    missing.as_object_mut().unwrap().remove("pilots");
    assert!(
        m5_b1_config_error(&root.0, &missing).is_none(),
        "a gate entry without its input still admits B1"
    );
    let error = plan_of(&root.0, &missing, "k2").unwrap_err().to_string();
    assert!(
        error.contains("pilots.gate.config"),
        "the message names its expected text"
    );
    let mut other = gated.clone();
    other["pilots"]["gate"]["config"] = spec["pilot_config"].clone();
    assert!(
        m5_b1_config_error(&root.0, &other).is_none(),
        "a gate entry with another config still admits B1"
    );
    assert!(plan_of(&root.0, &other, "k2").is_err());
}

#[test]
fn pr5_k2_under_gate_5_needs_its_lineages_k1_and_writes_nothing_when_refused() {
    // With Gate 5, K2 passes its entry and plans from K1's training entry:
    // without it, a typed refusal before any write.
    let root = Scratch::new();
    let (_, mut spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    m5_launch(&m5_args(&root.0, "m5-prepare", "b1"), &spec).unwrap();
    with_gate(&root.0, &mut spec, true);
    let error = m5_launch(&m5_args(&root.0, "m5-prepare", "k2"), &spec).unwrap_err();
    assert!(!error.is::<m5::K2Paused>(), "the refusal is no pause");
    assert!(
        error.to_string().contains("missing k1 entry"),
        "the message names its expected text"
    );
    assert!(!root.0.join("k2").exists());
    m5_set_host(None);
}

#[test]
fn pr5_k2_phase_reads_play_the_gate_under_gate_5() {
    // D11:95 and D11:249: a K2 mark's read binds the gate's pin and config.
    // Ordinal 8 of the S = 0.09 map is k2-64.
    let root = Scratch::new();
    let text = with_panel_evidence(
        &root.0,
        &parity_manifest(
            "v1 dose-0 fresh",
            &[
                ("\"set\": \"dose-0\"", "\"set\": \"dose-8\""),
                ("prep-dose-0/exec-0", "prep-dose-8/exec-0"),
            ],
        ),
    );
    let manifest: Value = serde_json::from_str(&text).unwrap();
    let (args, spec) = read_fixture(&root.0, "dose-8", &text);
    let p1 = serde_json::to_value(m5_spec_p1(&spec)).unwrap();
    let p1_config = spec["pilot_config"]["sha256"].clone();
    // Without Gate 5: refused as a K2-phase read.
    let mut without = spec.clone();
    let entry = read_set_binding(&spec, &manifest, p1.clone(), &p1_config);
    with_entry(&root.0, &mut without, "m5_read_set", entry);
    fs::write(&args.inputs, without.to_string()).unwrap();
    let error = m5_launch_unchecked(&args).unwrap_err().to_string();
    assert!(
        error.contains("K2-phase read"),
        "the message names its expected text"
    );
    assert!(
        error.contains("Gate 5"),
        "the message names its expected text"
    );
    // Under Gate 5, a binding naming P1 is refused.
    let mut gated = spec.clone();
    let (gate, digest) = with_gate(&root.0, &mut gated, true);
    let mut on_p1 = gated.clone();
    let entry = read_set_binding(&spec, &manifest, p1, &p1_config);
    with_entry(&root.0, &mut on_p1, "m5_read_set", entry);
    fs::write(&args.inputs, on_p1.to_string()).unwrap();
    let error = m5_launch_unchecked(&args).unwrap_err().to_string();
    assert!(
        error.contains("the gate's pin and config"),
        "the message names its expected text"
    );
    // Bound to the gate it gets past its binding (the fixture's K2 never
    // trained, so its mark checkpoint is the next refusal).
    let mut on_gate = gated.clone();
    let entry = read_set_binding(
        &spec,
        &manifest,
        serde_json::to_value(&gate).unwrap(),
        &json!(digest),
    );
    with_entry(&root.0, &mut on_gate, "m5_read_set", entry);
    fs::write(&args.inputs, on_gate.to_string()).unwrap();
    let error = m5_launch_unchecked(&args).unwrap_err().to_string();
    assert!(
        error.contains("commit.json"),
        "the message names its expected text"
    );
    assert!(!root.0.join("dose-m5/v1/dose-8/exec-0").exists());
}

#[test]
fn pr5_b1_and_k1_reads_never_play_the_gate() {
    let root = Scratch::new();
    let text = parity_manifest("v1 dose-0 fresh", &[]);
    let manifest: Value = serde_json::from_str(&text).unwrap();
    let (args, mut spec) = read_fixture(&root.0, "dose-0", &text);
    let (gate, digest) = with_gate(&root.0, &mut spec, true);
    let entry = read_set_binding(
        &spec,
        &manifest,
        serde_json::to_value(&gate).unwrap(),
        &json!(digest),
    );
    with_entry(&root.0, &mut spec, "m5_read_set", entry);
    fs::write(&args.inputs, spec.to_string()).unwrap();
    let error = m5_launch_unchecked(&args).unwrap_err().to_string();
    assert!(
        error.contains("P1's pin and config"),
        "the message names its expected text"
    );
}

#[test]
fn pr5_only_k2_continues_its_own_k1_and_binds_the_gate() {
    // Rulings Q4 at the driver's M5 validation (`validate_m5`, which every
    // run.json derivation runs): no M5 run switches pilots inside itself; only
    // K2 binds the gate's config digest; only K2 carries `continues`, naming its
    // own lineage's K1, and it carries no builder boundary.
    let root = Scratch::new();
    let (_, mut spec) = m5_fixture(&root.0);
    with_gate(&root.0, &mut spec, true);
    let mut ids = basic_land_ids().unwrap().to_vec();
    ids.sort_unstable();
    ids.dedup();
    let n = ids.len();
    let rows =
        ModelCardRowsV1::with_registry_basics_v1(ids, 1, vec![0.; n], 1, vec![0.; n]).unwrap();
    let derives =
        |config: &RunConfig| TrainingDriver::planned_run_json(config, &rows, 0).map(|_| ());
    let continues = |run: &str| {
        Some(Continuation {
            run: run.to_owned(),
            final_state_sha256: "ab".repeat(32),
        })
    };

    let k2 = plan_of(&root.0, &spec, "k2").unwrap();
    derives(&k2).unwrap();
    let mut own = k2.clone();
    own.continues = continues("k1");
    derives(&own).unwrap();

    let mut refused = Vec::new();
    let mut other_lineage = k2.clone();
    other_lineage.continues = continues("k1r2");
    refused.push(("k2 continuing another lineage's K1", other_lineage));
    let mut builder = k2.clone();
    builder.continues = continues("b1");
    refused.push(("k2 continuing a builder", builder));
    let mut short_digest = k2.clone();
    short_digest.continues = Some(Continuation {
        run: "k1".to_owned(),
        final_state_sha256: "ab".to_owned(),
    });
    refused.push(("k2 continuing an invalid state digest", short_digest));
    let mut boundary = own.clone();
    boundary.boundary = Some(PickBoundary {
        builder_run: "b1".to_owned(),
        builder_final_state_sha256: "cd".repeat(32),
    });
    refused.push(("k2 with a builder boundary", boundary));
    let mut switch = k2.clone();
    switch.pilot.switch = Some(PilotSwitch {
        update: 0,
        gate: Some(gate_pin()),
    });
    refused.push(("k2 with a pilot switch", switch));
    let mut no_gate = k2.clone();
    no_gate.m5.as_mut().unwrap().gate_config_sha256 = None;
    refused.push(("k2 without the gate's config digest", no_gate));

    for run in ["b1", "k1"] {
        let plan = plan_of(&root.0, &spec, run).unwrap();
        derives(&plan).unwrap();
        let mut gate = plan.clone();
        gate.m5.as_mut().unwrap().gate_config_sha256 = Some("ef".repeat(32));
        refused.push(("a P1 run binding the gate's config digest", gate));
        let mut continuing = plan.clone();
        continuing.continues = continues("k1");
        refused.push(("a P1 run carrying continues", continuing));
        let mut switch = plan.clone();
        switch.pilot.switch = Some(PilotSwitch {
            update: 0,
            gate: Some(gate_pin()),
        });
        refused.push(("a P1 run with a pilot switch", switch));
    }
    for (what, config) in refused {
        let error = derives(&config).unwrap_err().to_string();
        assert!(
            error.contains("one checkpoint pilot"),
            "{what}: the message names its expected text"
        );
    }
}

#[test]
fn pr5_r2_plan_identity_cases_get_their_verdicts() {
    // Round 2 (finding 5): every dose plan plays its admitted binding's pilot
    // and carries its Q8 mark. reads.rs plan_identity_ok and read_sets.py's
    // m5_plan_identity_ok give the shared cases the same verdicts.
    use m5::reads::plan_identity_ok;
    use mtg_kernel::cube_pod_runner_v1::PilotInfo;
    use mtg_kernel::cube_read_plan_v1::PlanMark;
    use mtg_kernel::cube_training_driver_v1::{DoseMark, M5Phase};
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/cube_v1/m5_plan_identity_cases.json");
    let doc: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let cases = doc["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 12);
    for case in cases {
        let pin: PilotPin = serde_json::from_value(case["pin"].clone()).unwrap();
        let mark = (!case["mark"].is_null()).then(|| DoseMark {
            ordinal: case["mark"]["ordinal"].as_u64().unwrap(),
            phase: match case["mark"]["phase"].as_str().unwrap() {
                "b1" => M5Phase::B1,
                "k1" => M5Phase::K1,
                _ => M5Phase::K2,
            },
            update: case["mark"]["update"].as_u64().unwrap(),
        });
        if let Some(mark) = &mark {
            assert_eq!(mark.label(), case["mark"]["label"], "{}", case["id"]);
        }
        let plan_pilot: PilotInfo = serde_json::from_value(case["plan"]["pilot"].clone()).unwrap();
        let plan_mark: Option<PlanMark> =
            serde_json::from_value(case["plan"]["mark"].clone()).unwrap();
        let ok = plan_identity_ok(&plan_pilot, plan_mark.as_ref(), &pin, mark.as_ref());
        assert_eq!(
            if ok { "ok" } else { "refused" },
            case["expect"],
            "{}: {}",
            case["id"],
            case["about"]
        );
    }
}
