use super::*;
use crate::cube_pod_runner_v1::POD_RECORD_SCHEMA;

fn execution_entry(execution: u64, reason: ExecutionReason) -> ManifestExecutionEntry {
    ManifestExecutionEntry {
        execution,
        reason,
        expired_games: Vec::new(),
        binary: "b".repeat(64),
        platform: "test-platform".to_owned(),
        claim_id: None,
    }
}

fn d8_manifest(namespace: &str, run: &str, set: &str, kind: ManifestKind) -> SetManifest {
    let units = if namespace == "dose-d8" {
        dose_panel_range(run).unwrap()
    } else {
        let n = d8_run_number(run).unwrap();
        [4 * (n - 1), 4 * n]
    };
    SetManifest {
        schema: READ_PLAN_SCHEMA.to_owned(),
        kind,
        family: if namespace == "dose-d8" { "dose" } else { "aa" }.to_owned(),
        namespace: namespace.to_owned(),
        run: run.to_owned(),
        set: set.to_owned(),
        interfaces: M4_INTERFACES_VERSION.to_owned(),
        declaration_sha256: "a".repeat(64),
        look: None,
        units,
        reserved: Some(units),
        pools_with: None,
        panel_sha256: (namespace == "dose-d8" && set != "prep-panel").then(|| "c".repeat(64)),
        prep_set: (namespace == "dose-d8" && kind == ManifestKind::Plans)
            .then(|| format!("dose-d8/{run}/prep-dose-0/exec-0")),
        replaces: None,
        retired: Vec::new(),
        plans: Vec::new(),
        plan_set_sha256: compute_plan_set_sha256(&[]).unwrap(),
        executions: Vec::new(),
    }
}

#[test]
fn live_prep_claim_is_the_sixth_execution_key() {
    let mut manifest = d8_manifest("dose-d8", "v1", "prep-panel", ManifestKind::Prep);
    manifest
        .executions
        .push(execution_entry(0, ExecutionReason::First));
    let unclaimed = to_canonical_compact_json(&manifest).unwrap();
    assert!(parse_and_validate_manifest_json(&unclaimed).is_err());

    manifest.executions[0].claim_id = Some("claim-0".to_owned());
    let claimed = to_canonical_compact_json(&manifest).unwrap();
    assert!(claimed.ends_with(r#""platform":"test-platform","claim_id":"claim-0"}]}"#));
    assert_eq!(
        parse_and_validate_manifest_json(&claimed)
            .unwrap()
            .executions[0]
            .claim_id
            .as_deref(),
        Some("claim-0")
    );
    let reordered = claimed.replace(
        r#""platform":"test-platform","claim_id":"claim-0""#,
        r#""claim_id":"claim-0","platform":"test-platform""#,
    );
    assert!(parse_and_validate_manifest_json(&reordered).is_err());
    let empty = claimed.replace("claim-0", " ");
    assert!(parse_and_validate_manifest_json(&empty).is_err());

    let mut played = d8_manifest("read-d8-aa", "v1", "fixed", ManifestKind::Plans);
    played.executions = manifest.executions;
    assert!(
        parse_and_validate_manifest_json(&to_canonical_compact_json(&played).unwrap()).is_err()
    );
}

struct HistoryDir(PathBuf);

impl HistoryDir {
    fn new(label: &str) -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("d5-history-{label}-{}-{stamp}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn set(&self, manifest: &SetManifest) -> PathBuf {
        let path = self
            .0
            .join(&manifest.namespace)
            .join(&manifest.run)
            .join(&manifest.set);
        put(
            &path.join("manifest.json"),
            to_canonical_pretty_json(manifest).unwrap(),
        );
        path
    }
}

impl Drop for HistoryDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn put(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn add_pod(manifest: &mut SetManifest, pod_index: u64) {
    manifest.plans.push(ManifestEntry::Pod(ManifestPodEntry {
        pod_index,
        file: format!("plans/pod-{pod_index}.json"),
        sha256: "d".repeat(64),
    }));
    manifest.plan_set_sha256 = compute_plan_set_sha256(&manifest.plans).unwrap();
}

fn write_history_receipt(
    set_dir: &Path,
    manifest: &SetManifest,
    execution: u64,
    ended: PlanExecutionEnded,
    watchdog_game: Option<u32>,
) {
    let dir = set_dir.join(format!("exec-{execution}"));
    let entry = &manifest.executions[execution as usize];
    let games: Vec<_> = watchdog_game
        .into_iter()
        .map(|game| PodGameRecord {
            game,
            group: game,
            role: GameRole::Cross,
            pairing: None,
            decks: [0, 1],
            chairs: [Some(0), Some(1)],
            seat_rule: SeatRule::Schedule,
            game_seed: 2,
            episode: u64::from(game),
            attempts: vec![AttemptRecord {
                attempt: 0,
                deal_seed: 2,
                env_seed: 3,
                action_seed: 4,
                decisions: 0,
                physical_decisions: None,
                policy_steps: None,
                end: crate::cube_pod_runner_v1::watchdog_game_end(),
                halted: true,
                stop_kind: Some(WATCHDOG_STOP_KIND.to_owned()),
                last_action_source: None,
                first_player_seat: None,
                last_acting_seat: None,
                last_acting_arm: None,
                v3: false,
            }],
            scores: None,
            hand_rule: HandRule::Legacy,
        })
        .collect();
    let (halts, status, stop) =
        collect_halts_and_stop(&games, ended == PlanExecutionEnded::WatchdogStop);
    let pod_index = match &manifest.plans[0] {
        ManifestEntry::Pod(entry) => entry.pod_index,
        ManifestEntry::Unit(_) => panic!("expected played fixture"),
    };
    let record = PodRecord {
        schema: POD_RECORD_SCHEMA,
        interfaces: M4_INTERFACES_VERSION,
        pod_use: if manifest.family == "aa" {
            PodUse::ReadA
        } else {
            PodUse::Dose
        },
        namespace: manifest.namespace.clone(),
        run: manifest.run.clone(),
        pod_index,
        seeds: PodSeeds::for_read(1, 2, None, &manifest.namespace, &manifest.namespace),
        pins: PodPins::default(),
        pilot: PilotInfo::uniform(),
        caps: PodCaps::read_a2(),
        draft: None,
        chairs: Vec::new(),
        decks: Vec::new(),
        games,
        paired_builds: Vec::new(),
        halts,
        status,
        stop,
    }
    .to_json_line();
    validate_pod_record_json(&record).unwrap();
    put(&dir.join(format!("records/pod-{pod_index}.json")), &record);
    let receipt = PlanExecutionReceipt {
        execution,
        plan_set_sha256: manifest.plan_set_sha256.clone(),
        binary: entry.binary.clone(),
        platform: entry.platform.clone(),
        ended,
        records: vec![ExecutionRecordEntry {
            pod_index,
            sha256: sha256_hex(record.as_bytes()),
            status,
        }],
    };
    put(
        &dir.join("execution.json"),
        to_canonical_pretty_json(&receipt).unwrap(),
    );
}

#[test]
fn d8_history_retires_only_unstarted_units_across_all_executions() {
    let root = HistoryDir::new("started");
    let mut prior = d8_manifest("read-d8-aa", "v1", "fixed", ManifestKind::Plans);
    add_pod(&mut prior, 0);
    prior
        .executions
        .push(execution_entry(0, ExecutionReason::First));
    let prior_dir = root.set(&prior);
    write_history_receipt(&prior_dir, &prior, 0, PlanExecutionEnded::Interrupted, None);
    put(
        &prior_dir.join("exec-1/execution.json"),
        r#"{"records":[{"pod_index":4}]}"#,
    );
    put(&prior_dir.join("exec-1/timing/pod-6.jsonl"), "");
    put(
        &prior_dir.join(".supervisor-exec-2/pod-3.journal.jsonl"),
        "",
    );
    assert_eq!(
        d8_started_units(&prior_dir, &prior).unwrap(),
        BTreeSet::from([0, 1, 2, 3])
    );

    let mut next = d8_manifest("read-d8-aa", "v2", "fixed-restart-1", ManifestKind::Plans);
    next.replaces = Some("v1/fixed".to_owned());
    verify_d8_history(&root.set(&next), &next, Some(RestartKind::Note)).unwrap();
    next.retired = vec![[1, 4]];
    assert!(
        verify_d8_history(&root.set(&next), &next, Some(RestartKind::Note))
            .unwrap_err()
            .to_string()
            .contains("unused units")
    );
}

#[test]
fn d8_history_distinguishes_same_game_hangs_and_different_game_voids() {
    let root = HistoryDir::new("watchdog");
    let mut prior = d8_manifest("read-d8-aa", "v1", "fixed", ManifestKind::Plans);
    add_pod(&mut prior, 0);
    prior
        .executions
        .push(execution_entry(0, ExecutionReason::First));
    let mut rerun = execution_entry(1, ExecutionReason::WatchdogRerun);
    rerun.expired_games = vec![[0, 0]];
    prior.executions.push(rerun);
    let prior_dir = root.set(&prior);
    write_history_receipt(&prior_dir, &prior, 0, PlanExecutionEnded::Complete, Some(0));

    let mut next = d8_manifest("read-d8-aa", "v2", "fixed-restart-1", ManifestKind::Plans);
    next.replaces = Some("v1/fixed".to_owned());
    next.retired = vec![[1, 4]];
    let next_dir = root.set(&next);

    // A started rerun that has no receipt is an interruption.
    verify_d8_history(&next_dir, &next, Some(RestartKind::Note)).unwrap();
    write_history_receipt(
        &prior_dir,
        &prior,
        1,
        PlanExecutionEnded::WatchdogStop,
        Some(0),
    );
    verify_d8_history(&next_dir, &next, Some(RestartKind::Note)).unwrap();
    write_history_receipt(
        &prior_dir,
        &prior,
        1,
        PlanExecutionEnded::WatchdogStop,
        Some(1),
    );
    assert!(verify_d8_history(&next_dir, &next, Some(RestartKind::Note))
        .unwrap_err()
        .to_string()
        .contains("not a restartable"));
    write_history_receipt(&prior_dir, &prior, 1, PlanExecutionEnded::Complete, None);
    assert!(verify_d8_history(&next_dir, &next, Some(RestartKind::Note)).is_err());
}

#[test]
fn d8_history_uses_valid_markers_for_interrupted_prep() {
    let root = HistoryDir::new("prep");
    let mut prior = d8_manifest("dose-d8", "v1", "prep-dose-0", ManifestKind::Prep);
    let mut first = execution_entry(0, ExecutionReason::First);
    first.claim_id = Some("first-claim".to_owned());
    prior.executions.push(first);
    let prior_dir = root.set(&prior);
    let data = b"completed unit";
    let digest = sha256_hex(data);
    put(&prior_dir.join("exec-0/prep/unit-0.json"), data);
    let marker = PrepMarker {
        unit: 0,
        files: [PrepMarkerFile {
            file: prep_output_name(0),
            sha256: &digest,
        }],
    };
    put(
        &prior_dir.join("exec-0/done/0.json"),
        to_canonical_pretty_json(&marker).unwrap(),
    );
    put(
        &prior_dir.join("exec-0/prep/unit-1.json"),
        b"unmarked partial",
    );
    let mut next = d8_manifest("dose-d8", "v2", "prep-dose-0-restart-1", ManifestKind::Prep);
    next.replaces = Some("v1/prep-dose-0".to_owned());
    next.retired = vec![[1, 32]];
    verify_d8_history(&root.set(&next), &next, Some(RestartKind::Note)).unwrap();
}

#[test]
fn d8_history_names_and_refuses_a_prep_receipt_with_an_invalid_schema() {
    let root = HistoryDir::new("invalid-prep-receipt");
    let mut prior = d8_manifest("dose-d8", "v1", "prep-dose-0", ManifestKind::Prep);
    let mut first = execution_entry(0, ExecutionReason::First);
    first.claim_id = Some("first-claim".to_owned());
    let mut retry = execution_entry(1, ExecutionReason::PrepRetry);
    retry.claim_id = Some("retry-claim".to_owned());
    prior.executions.extend([first, retry]);
    let prior_dir = root.set(&prior);
    let mut next = d8_manifest("dose-d8", "v2", "prep-dose-0-restart-1", ManifestKind::Prep);
    next.replaces = Some("v1/prep-dose-0".to_owned());
    next.retired = vec![prior.units];
    let next_dir = root.set(&next);

    for execution in [0, 1] {
        let receipt = prior_dir.join(format!("exec-{execution}/execution.json"));
        put(&receipt, b"{}");
        let canonical_receipt = fs::canonicalize(&receipt).unwrap();
        let error = verify_d8_history(&next_dir, &next, Some(RestartKind::Note))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(&canonical_receipt.display().to_string()),
            "{error}"
        );
        fs::remove_file(receipt).unwrap();
    }
    verify_d8_history(&next_dir, &next, Some(RestartKind::Note)).unwrap();
}

fn interrupted_dose(run: &str, set: &str) -> SetManifest {
    let mut manifest = d8_manifest("dose-d8", run, set, ManifestKind::Plans);
    let first_unit = manifest.units[0];
    add_pod(&mut manifest, first_unit);
    manifest
        .executions
        .push(execution_entry(0, ExecutionReason::First));
    manifest
}

#[test]
fn dose_note_considers_only_the_latest_plan_on_the_new_build() {
    let root = HistoryDir::new("dose-note-after-amendment");
    let v1 = interrupted_dose("v1", "dose-0");
    let path_v1 = root.set(&v1);
    write_history_receipt(&path_v1, &v1, 0, PlanExecutionEnded::Complete, None);

    let mut v2 = interrupted_dose("v2", "dose-0");
    v2.executions[0].binary = "e".repeat(64);
    let mut rerun = execution_entry(1, ExecutionReason::WatchdogRerun);
    rerun.binary.clone_from(&v2.executions[0].binary);
    rerun.expired_games = vec![[v2.units[0], 0]];
    v2.executions.push(rerun);
    let path_v2 = root.set(&v2);
    verify_d8_history(&path_v2, &v2, Some(RestartKind::Amendment)).unwrap();
    write_history_receipt(&path_v2, &v2, 0, PlanExecutionEnded::Complete, Some(0));
    write_history_receipt(&path_v2, &v2, 1, PlanExecutionEnded::WatchdogStop, Some(1));
    assert_eq!(
        d8_set_status(&path_v2, &v2).unwrap(),
        D8SetStatus::InfrastructureFailure
    );

    let next_sets = [
        d8_manifest("dose-d8", "v3", "dose-0", ManifestKind::Plans),
        d8_manifest("dose-d8", "v3", "prep-dose-0", ManifestKind::Prep),
    ];
    for next in &next_sets {
        verify_d8_history(&root.set(next), next, Some(RestartKind::Note)).unwrap();
    }

    write_history_receipt(&path_v2, &v2, 1, PlanExecutionEnded::Complete, None);
    for next in &next_sets {
        assert!(
            verify_d8_history(&root.set(next), next, Some(RestartKind::Note))
                .unwrap_err()
                .to_string()
                .contains("cannot replay a completed dose ordinal")
        );
    }
}

#[test]
fn dose_restart_chains_follow_the_ordinal_across_runs() {
    let root = HistoryDir::new("dose-chain");
    let v1 = interrupted_dose("v1", "dose-0");
    root.set(&v1);
    let mut v2 = interrupted_dose("v2", "dose-0-restart-1");
    v2.replaces = Some("v1/dose-0".to_owned());
    v2.retired = vec![v1.units];
    let path_v2 = root.set(&v2);
    verify_d8_history(&path_v2, &v2, Some(RestartKind::Note)).unwrap();

    let mut consecutive = interrupted_dose("v3", "dose-0-restart-2");
    consecutive.replaces = Some("v2/dose-0-restart-1".to_owned());
    consecutive.retired = vec![v2.units];
    verify_d8_history(
        &root.set(&consecutive),
        &consecutive,
        Some(RestartKind::Note),
    )
    .unwrap();
}

#[test]
fn dose_history_rejects_a_duplicate_restart_index_in_a_later_run() {
    let root = HistoryDir::new("dose-duplicate-index");
    let v1 = interrupted_dose("v1", "dose-0");
    root.set(&v1);
    let mut v2 = interrupted_dose("v2", "dose-0-restart-1");
    v2.replaces = Some("v1/dose-0".to_owned());
    v2.retired = vec![v1.units];
    let path_v2 = root.set(&v2);
    verify_d8_history(&path_v2, &v2, Some(RestartKind::Note)).unwrap();

    let mut v3 = interrupted_dose("v3", "dose-0-restart-1");
    v3.replaces = Some("v2/dose-0".to_owned());
    v3.retired = vec![v2.units];
    root.set(&v3);
    let error = verify_d8_history(&path_v2, &v2, Some(RestartKind::Note))
        .unwrap_err()
        .to_string();
    assert!(error.contains("duplicate dose restart index 1"), "{error}");
    assert!(error.contains("v3/dose-0-restart-1"), "{error}");
}

#[test]
fn dose_restart_index_survives_a_fresh_ordinal_on_a_new_build() {
    let root = HistoryDir::new("dose-nonconsecutive");
    let v1 = interrupted_dose("v1", "dose-0");
    root.set(&v1);
    let mut v2 = interrupted_dose("v2", "dose-0-restart-1");
    v2.replaces = Some("v1/dose-0".to_owned());
    v2.retired = vec![v1.units];
    let path_v2 = root.set(&v2);
    verify_d8_history(&path_v2, &v2, Some(RestartKind::Note)).unwrap();
    write_history_receipt(&path_v2, &v2, 0, PlanExecutionEnded::Complete, None);

    let v3 = interrupted_dose("v3", "dose-0");
    let path_v3 = root.set(&v3);
    assert!(verify_d8_history(&path_v3, &v3, Some(RestartKind::Note)).is_err());
    verify_d8_history(&path_v3, &v3, Some(RestartKind::Amendment)).unwrap();

    let mut v4 = interrupted_dose("v4", "dose-0-restart-2");
    v4.replaces = Some("v3/dose-0".to_owned());
    v4.retired = vec![v3.units];
    let path_v4 = root.set(&v4);
    parse_and_validate_manifest_json(&to_canonical_compact_json(&v4).unwrap()).unwrap();
    verify_d8_history(&path_v4, &v4, Some(RestartKind::Note)).unwrap();

    let mut skipped = v4.clone();
    skipped.set = "dose-0-restart-3".to_owned();
    let path = root.0.join("dose-d8/v4/dose-0-restart-3");
    fs::create_dir_all(&path).unwrap();
    assert!(verify_d8_history(&path, &skipped, Some(RestartKind::Note)).is_err());

    let mut stale = v4.clone();
    stale.replaces = Some("v2/dose-0-restart-1".to_owned());
    assert!(verify_d8_history(&path_v4, &stale, Some(RestartKind::Note))
        .unwrap_err()
        .to_string()
        .contains("latest"));

    let mut fork = interrupted_dose("v5", "dose-0-restart-3");
    fork.replaces = Some("v3/dose-0".to_owned());
    fork.retired = vec![v3.units];
    root.set(&fork);
    assert!(verify_d8_history(&path_v4, &v4, Some(RestartKind::Note))
        .unwrap_err()
        .to_string()
        .contains("forked"));
}

#[test]
fn d8_restart_requires_pinned_structured_entry_appended_on_lead_branch() {
    use serde_json::json;

    fn git_fixture(repo: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture",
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
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    fn append_entry(prefix: &str, seq: u64, kind: &str, mut value: Value) -> String {
        value["seq"] = json!(seq);
        value["kind"] = json!(kind);
        value["time_et"] = json!("2026-11-25 12:00 ET");
        value["files"] = json!({});
        value["prefix_sha256"] = json!(sha256_hex(prefix.as_bytes()));
        format!("{prefix}## Entry {seq}: {kind}\n\n```json\n{value}\n```\n")
    }
    let root = HistoryDir::new("restart-authority");
    git_fixture(&root.0, &["init", "--initial-branch=lead-fixture"]);
    let path = root.0.join("SHAKEDOWN-MANIFEST.md");
    let first = append_entry("", 1, "d0_signed", json!({"lead_branch":"lead-fixture"}));
    put(&path, &first);
    git_fixture(&root.0, &["add", "SHAKEDOWN-MANIFEST.md"]);
    git_fixture(&root.0, &["commit", "-m", "Record the initial declaration"]);

    let mut manifest = d8_manifest("read-d8-aa", "v2", "fixed-restart-1", ManifestKind::Plans);
    manifest.replaces = Some("v1/fixed".to_owned());
    manifest.retired = vec![[1, 4]];
    let signature = "Research lead, fixture signature";
    let note = format!("{signature}\n");
    put(&root.0.join("restart-note.md"), &note);
    let restart = append_entry(
        &first,
        2,
        "restart",
        json!({
            "run": "v2", "restart_kind": "note", "note_path": "restart-note.md",
            "note_sha256": sha256_hex(note.as_bytes()), "signature_line": signature,
            "a6_part2_sha256": manifest.declaration_sha256,
            "panel": {"run":"v2", "sha256":"b".repeat(64)},
            "namespaces": null,
            "replacements": [{"namespace":"read-d8-aa", "set":"fixed-restart-1",
                "replaces":"v1/fixed", "retired":[[1, 4]]}],
        }),
    );
    let pin = ShakedownManifestPin {
        path: path.clone(),
        sha256: sha256_hex(restart.as_bytes()),
        records_repo: root.0.clone(),
    };
    put(&path, &restart);
    assert!(shakedown::authorize_restart(&manifest, &pin).is_err());
    git_fixture(
        &root.0,
        &["add", "SHAKEDOWN-MANIFEST.md", "restart-note.md"],
    );
    git_fixture(&root.0, &["commit", "-m", "Append a signed restart"]);
    assert_eq!(
        shakedown::authorize_restart(&manifest, &pin).unwrap(),
        RestartKind::Note
    );
    let mut dose = d8_manifest("dose-d8", "v2", "dose-0", ManifestKind::Plans);
    dose.panel_sha256 = Some("b".repeat(64));
    assert_eq!(
        shakedown::authorize_restart(&dose, &pin).unwrap(),
        RestartKind::Note
    );
    dose.panel_sha256 = Some("c".repeat(64));
    assert!(shakedown::authorize_restart(&dose, &pin)
        .unwrap_err()
        .to_string()
        .contains("panel differs"));
    manifest.retired = vec![[2, 4]];
    assert!(shakedown::authorize_restart(&manifest, &pin).is_err());
    manifest.retired = vec![[1, 4]];
    put(&path, &first);
    git_fixture(&root.0, &["add", "SHAKEDOWN-MANIFEST.md"]);
    git_fixture(&root.0, &["commit", "-m", "Truncate the manifest"]);
    put(&path, restart);
    assert!(shakedown::authorize_restart(&manifest, &pin).is_err());
}

#[test]
fn checkpoint_seats_verify_state_and_replay_both_heads_across_threads() {
    use crate::card_def::KERNEL_CARDDB_HASH;
    use crate::cube_draft_build_v1::card_index::{CardIndexV1, CubeTableSourceV1};
    use crate::cube_draft_build_v1::model::ModelCardRowsV1;
    use crate::cube_draft_v1::basic_land_ids;
    use crate::cube_seat_v1::{PassDirection, SeatPickView};
    use crate::cube_training_driver_v1::{RunConfig, Segment, TrainingDriver};

    let dir = HistoryDir::new("learned-seats");
    let basics = basic_land_ids().unwrap();
    let pool: Vec<_> = (1..)
        .filter(|id| !basics.contains(id))
        .take(POOL_CARDS)
        .collect();
    let mut ids = pool.clone();
    ids.extend(basics);
    ids.sort_unstable();
    let cards: Vec<_> = ids
        .iter()
        .map(|&id| {
            serde_json::json!({
                "card_id": id, "name": CARD_DEFS[id as usize].name, "vector": [1]
            })
        })
        .collect();
    let database = format!("{KERNEL_CARDDB_HASH:016x}");
    let bytes = serde_json::to_vec(&serde_json::json!({
        "schema": "card_semantics_table/v1", "kernel_carddb_hash": database,
        "vector_width": 1, "card_count": cards.len(),
        "vocabulary": [{"index": 0, "token": "fixture"}], "cards": cards,
    }))
    .unwrap();
    let table = CubeTableSourceV1::from_bytes_v1(&bytes, &sha256_hex(&bytes))
        .unwrap()
        .bind_v1(&CardIndexV1::from_ids(ids.clone()).unwrap())
        .unwrap();
    let rows = ModelCardRowsV1::with_registry_basics_v1(
        ids,
        table.vector_width(),
        table.scaled_rows().to_vec(),
        table.dense_columns().len(),
        table.dense_rows().to_vec(),
    )
    .unwrap();
    let mut cfg = RunConfig::shakedown(dir.0.join("b1"), "b1", Segment::BuilderOnly);
    cfg.pins.card_index = Some(table.index_pin().to_owned());
    cfg.pins.cube_table = Some(table.file_sha256().to_owned());
    cfg.metadata.card_database_sha256 = database;
    let driver = TrainingDriver::open(cfg, std::sync::Arc::new(rows), 17).unwrap();
    let pin = driver.checkpoint().unwrap().state_sha256;
    let path = dir.0.join("b1/initial/checkpoint.json");
    let mut one = CheckpointSeatFactory::default();
    assert!(one
        .load(&path, &"0".repeat(64), &table, 1)
        .unwrap_err()
        .contains("expected state"));
    one.load(&path, &pin, &table, 1).unwrap();
    let mut two = CheckpointSeatFactory::default();
    two.load(&path, &pin, &table, 2).unwrap();
    fs::remove_file(path).unwrap();
    let sample = |factory: &CheckpointSeatFactory| {
        let mut picker = factory
            .make_picker(&SeatRef {
                kind: SeatKind::Learned,
                pin: Some(pin.clone()),
            })
            .unwrap();
        let view = SeatPickView {
            round: 0,
            pick: 0,
            direction: PassDirection::Left,
            pack: &pool[..15],
            pool: &[],
            seen_not_taken: &[],
        };
        let pick = picker.pick(&view, &mut SplitMix64::seed(31)).unwrap();
        let mut builder = factory.make_builder(&BuilderRef::learned(&pin)).unwrap();
        let build = builder.build(&pool, &mut SplitMix64::seed(47)).unwrap();
        assert!(pick.row.is_some() && build.rows.is_some());
        (pick, build)
    };
    assert_eq!(sample(&one), sample(&two));
}
