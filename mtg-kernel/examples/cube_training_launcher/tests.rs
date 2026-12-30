use super::*;
use mtg_kernel::cube_draft_v1::{basic_land_ids, GameCaps, GameEnd};
use mtg_kernel::cube_seat_v1::{AttemptOutcome, AttemptSpec};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../target/d8-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn pinned(path: &Path) -> Value {
    json!({"path":path,"sha256":sha256_hex(&fs::read(path).unwrap())})
}
fn write_pin(root: &Path, name: &str, bytes: &[u8]) -> Value {
    let path = root.join(name);
    fs::write(&path, bytes).unwrap();
    pinned(&path)
}
fn append_entry(buffer: &mut String, seq: usize, kind: &str, mut body: Value) {
    body["seq"] = json!(seq);
    if kind == "d0_signed" {
        body["lead_branch"] = json!("lead");
    }
    body["kind"] = json!(kind);
    body["time_et"] = json!("2026-11-25 12:00 ET");
    body["prefix_sha256"] = json!(sha256_hex(buffer.as_bytes()));
    if body.get("files").is_none() {
        body["files"] = json!({});
    }
    buffer.push_str(&format!("## Entry {seq}: {kind}\n\n```json\n{body}\n```\n"));
}
fn fixture(root: &Path) -> (Args, Value, Vec<u16>) {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data");
    let list = data.join("cube_v1/mtgo_vintage_cube_20261007.json");
    let cube = CubePool::from_json_texts(&fs::read_to_string(&list).unwrap(), "{}", None).unwrap();
    let mut ids = cube.ids().to_vec();
    ids.sort_unstable();
    assert_ne!(cube.ids(), ids);
    let mut manifest = String::new();
    for (i, k) in ["d0_signed", "a6_part2_countersigned", "panel", "fixtures"]
        .iter()
        .enumerate()
    {
        append_entry(&mut manifest, i + 1, k, json!({}));
    }
    let spec = json!({
        "host":"fixture-host","build_profile":"test",
        "cube_table":pinned(&data.join("card_semantics_v1/cube_table_v1.json")),
        "cube_list":pinned(&list),
        "ordered_pool":write_pin(root,"pool",format!("{}\n",json!(ids)).as_bytes()),
        "card_database":write_pin(root,"db",json!({"schema":"cube_card_ids/v1","kernel_carddb_hash":format!("{KERNEL_CARDDB_HASH:016x}"),"cards":ids.iter().copied().chain(basic_land_ids().unwrap()).map(|id|json!({"card_id":id,"name":mtg_kernel::card_def::CARD_DEFS[usize::from(id)].name})).collect::<Vec<_>>()}).to_string().as_bytes()),
        "fence":write_pin(root,"fence",b"{\"cards\":[]}"),
        "read_plan":write_pin(root,"read-plan",b"# mtg-kernel-cube-read-plan/v3"),
        "manifest":write_pin(root,"manifest",manifest.as_bytes()),
        "manifest_prefix_sha256":sha256_hex(manifest.as_bytes()),
        "card_index_sha256":"fb2f6fa80f612fb100be983b1c2a4947f8c3add61aa2d81b187d8e49ea526b63",
        "binary_sha256":sha256_hex(&fs::read(env::current_exe().unwrap()).unwrap()),
        "initial_state_sha256":"90cff6d7f7c58ad606c71d14274457a2cbe2836e2113e192d8012eec9fd2016f"
    });
    let argv = [
        "prepare".into(),
        root.display().to_string(),
        "b1".into(),
        root.join("inputs").display().to_string(),
        "--threads".into(),
        "1".into(),
    ];
    (Args::parse(&argv).unwrap(), spec, ids)
}

fn prepare_and_authorize(args: &mut Args, spec: &mut Value) {
    fs::write(&args.inputs, spec.to_string()).unwrap();
    assert!(launch(args).unwrap());
    let pin = pinned(&args.root.join("b1/run.json"))["sha256"].clone();
    let mut manifest = fs::read_to_string(args.root.join("manifest")).unwrap();
    append_entry(
        &mut manifest,
        5,
        "training_run",
        json!({"run_id":"shakedown-pods/b1","tripwire":{"mode":"q9"},"files":{"b1/run.json":pin}}),
    );
    args.prepare = false;
    spec["manifest"] = write_pin(&args.root, "manifest", manifest.as_bytes());
    fs::write(&args.inputs, spec.to_string()).unwrap();
}

#[test]
fn each_pin_refuses_before_any_game() {
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    for prepare in [true, false] {
        if !prepare {
            prepare_and_authorize(&mut args, &mut spec);
        }
        for field in [
            "cube_table",
            "cube_list",
            "ordered_pool",
            "card_database",
            "fence",
            "read_plan",
            "manifest",
            "manifest_prefix_sha256",
            "card_index_sha256",
            "binary_sha256",
            "initial_state_sha256",
        ] {
            let mut wrong = spec.clone();
            if wrong[field].is_object() {
                wrong[field]["sha256"] = json!("0".repeat(64));
            } else {
                wrong[field] = json!("0".repeat(64));
            }
            fs::write(&args.inputs, wrong.to_string()).unwrap();
            let error = launch(&args).unwrap_err().to_string();
            assert!(
                error.contains("sha256") || error.contains("prefix") || error.contains("run pin"),
                "{field}: {error}"
            );
            assert!(!root.0.join("b1/updates/update-0000").exists());
            assert!(!root.0.join("b1/pending/update-0000").exists());
            if prepare {
                assert!(!root.0.join("b1").exists(), "{field} changed the segment");
            }
        }
    }
}

#[test]
fn pool_uses_pinned_ascending_bytes() {
    let root = Scratch::new();
    let (_, mut spec, mut ids) = fixture(&root.0);
    let load = |s: Value| serde_json::from_value::<Inputs>(s).unwrap().load();
    assert_eq!(load(spec.clone()).unwrap().pool.ids(), ids);
    ids.swap(0, 1);
    spec["ordered_pool"] = write_pin(&root.0, "pool", format!("{}\n", json!(ids)).as_bytes());
    assert!(load(spec).err().unwrap().to_string().contains("ascending"));
}

struct Fixture;

#[test]
fn pool_must_equal_fenced_nonbasic_indexed_cube() {
    let root = Scratch::new();
    let (args, spec, ids) = fixture(&root.0);
    let mut stale = spec.clone();
    let name = mtg_kernel::card_def::CARD_DEFS[usize::from(ids[0])].name;
    stale["fence"] = write_pin(
        &root.0,
        "nonempty-fence",
        json!({"cards":[{"name":name,"reason":"test"}]})
            .to_string()
            .as_bytes(),
    );
    let mut basic = ids.clone();
    basic.push(basic_land_ids().unwrap()[0]);
    basic.sort_unstable();
    for bad in [
        stale,
        {
            let mut s = spec.clone();
            s["ordered_pool"] =
                write_pin(&root.0, "basic", format!("{}\n", json!(basic)).as_bytes());
            s
        },
        {
            let mut s = spec.clone();
            s["ordered_pool"] = write_pin(
                &root.0,
                "omitted",
                format!("{}\n", json!(ids[1..])).as_bytes(),
            );
            s
        },
        {
            let mut s = spec;
            s["fence"] = write_pin(&root.0, "garbage", b"not json");
            s
        },
    ] {
        fs::write(&args.inputs, bad.to_string()).unwrap();
        assert!(launch(&args).is_err());
        assert!(!root.0.join("b1").exists());
    }
}

#[test]
fn prepare_leaves_existing_or_interrupted_runs_untouched() {
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    let prefix = fs::read(root.0.join("manifest")).unwrap();
    let mut original = spec.clone();
    prepare_and_authorize(&mut args, &mut spec);
    original["manifest"] = write_pin(&root.0, "original", &prefix);
    args.prepare = true;
    fs::write(&args.inputs, original.to_string()).unwrap();
    assert!(launch(&args)
        .unwrap_err()
        .to_string()
        .contains("fresh segment"));
    let marker = root.0.join("b1/runner-active.json");
    fs::write(&marker, b"null\n").unwrap();
    assert!(launch(&args)
        .unwrap_err()
        .to_string()
        .contains("fresh segment"));
    args.run = "k1".into();
    spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();
    fs::write(&args.inputs, spec.to_string()).unwrap();
    assert!(launch(&args)
        .unwrap_err()
        .to_string()
        .contains("interrupted"));
    assert_eq!(fs::read(&marker).unwrap(), b"null\n");
    fs::remove_file(marker).unwrap();
    fs::create_dir(root.0.join("b1/pending/update-0000")).unwrap();
    assert!(launch(&args)
        .unwrap_err()
        .to_string()
        .contains("interrupted"));
    assert!(!root.0.join("b1/stops/stop-0000.json").exists());
    assert!(!root.0.join("k1").exists());
}

#[test]
fn signed_manifest_header_and_worker_count_are_checked() {
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    let raw = fs::read_to_string(root.0.join("manifest")).unwrap();
    for branch in [None, Some("bad branch"), Some("bad..branch"), Some("lead")] {
        let mut manifest = String::new();
        for (i, e) in shakedown_entry_values(raw.as_bytes())
            .unwrap()
            .into_iter()
            .enumerate()
        {
            let kind = e["kind"].as_str().unwrap().to_owned();
            let mut e = e;
            e["prefix_sha256"] = json!(sha256_hex(manifest.as_bytes()));
            if i == 0 {
                e["lead_branch"] = json!(branch);
            }
            manifest.push_str(&format!(
                "## Entry {}: {kind}\n\n```json\n{e}\n```\n",
                i + 1
            ));
        }
        if branch == Some("lead") {
            manifest.pop();
        }
        let mut bad = spec.clone();
        bad["manifest"] = write_pin(&root.0, "bad-manifest", manifest.as_bytes());
        bad["manifest_prefix_sha256"] = bad["manifest"]["sha256"].clone();
        fs::write(&args.inputs, bad.to_string()).unwrap();
        assert!(launch(&args).is_err());
        assert!(!root.0.join("b1").exists());
    }
    prepare_and_authorize(&mut args, &mut spec);
    args.threads = 2;
    assert!(launch(&args)
        .unwrap_err()
        .to_string()
        .contains("worker count"));
    assert!(!root.0.join("b1/runner-active.json").exists());
}

struct DyingWorker;

// Only the duration changes. Both segments use the production pin checks,
// manifest, boundary, resume, optimizer and league paths.
fn one_update(args: &Args, spec: &Value) -> ResultBox<Vec<Value>> {
    run_with_updates(args, spec, 1)
}

fn run_with_updates(args: &Args, spec: &Value, updates: u64) -> ResultBox<Vec<Value>> {
    fs::write(&args.inputs, spec.to_string())?;
    let inputs: Inputs = serde_json::from_slice(&fs::read(&args.inputs)?)?;
    let data = inputs.load()?;
    let mut config = inputs.config(args, &data)?;
    config.update_range = [0, updates];
    let mut receipts = Vec::new();
    assert!(execute(args, &inputs, data, config, &Fixture, |r| {
        receipts.push(r);
        Ok(())
    })?);
    Ok(receipts)
}

fn append_training(spec: &mut Value, seq: usize, prepared: &Value) {
    let path = PathBuf::from(spec["manifest"]["path"].as_str().unwrap());
    let mut manifest = fs::read_to_string(&path).unwrap();
    append_entry(
        &mut manifest,
        seq,
        "training_run",
        json!({"run_id":prepared["run_id"],"tripwire":prepared["tripwire"],"files":{"run.json":prepared["run_json_sha256"]}}),
    );
    fs::write(&path, manifest).unwrap();
    spec["manifest"] = pinned(&path);
}

fn baseline(root: &Path, spec: &Value) -> Value {
    let summary=write_pin(root,"summary",br#"{"games":1,"completed":1,"halted":0,"stop_kinds":[],"cards":[],"order_errors":[],"stop_kind_mismatches":[]}"#);
    let auth = write_pin(root, "authorization", b"fixture authorization");
    let mut pin = json!({"run":"census-b","build_sha256":spec["binary_sha256"],"fence_sha256":spec["fence"]["sha256"],"summary_sha256":summary["sha256"],"authorization_sha256":auth["sha256"]});
    let manifest = write_pin(root, "baseline-manifest", pin.to_string().as_bytes());
    pin["manifest_sha256"] = manifest["sha256"].clone();
    json!({"pin":pin,"summary":summary["path"],"manifest":manifest["path"],"authorization":auth["path"]})
}

#[test]
fn k1_prepares_from_completed_full_mode_builder_and_runs() {
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    spec["baseline"] = baseline(&root.0, &spec);
    let mut bad = spec.clone();
    bad["baseline"]["pin"]["manifest_sha256"] = json!("0".repeat(64));
    assert!(one_update(&args, &bad).is_err());
    assert!(!root.0.join("b1").exists());
    let prepared = one_update(&args, &spec).unwrap();
    assert_eq!(prepared[0]["tripwire"]["mode"], "full");
    append_training(&mut spec, 5, &prepared[0]);
    args.prepare = false;
    let end = one_update(&args, &spec).unwrap().pop().unwrap();
    args.prepare = true;
    args.run = "k1".into();
    spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();
    spec["builder_baseline"] = spec.as_object_mut().unwrap().remove("baseline").unwrap();
    let inputs: Inputs = serde_json::from_value(spec.clone()).unwrap();
    let data = inputs.load().unwrap();
    let mut different_platform = inputs.config(&args, &data).unwrap();
    different_platform.platform = Some("other-platform".into());
    different_platform.update_range = [0, 1];
    assert!(
        execute(&args, &inputs, data, different_platform, &Fixture, |_| Ok(
            ()
        ))
        .unwrap_err()
        .to_string()
        .contains("segment boundary")
    );
    assert!(!root.0.join("k1").exists());
    let pick = one_update(&args, &spec).unwrap();
    assert_eq!(pick[0]["tripwire"]["mode"], "q9");
    let record: Value =
        serde_json::from_slice(&fs::read(root.0.join("k1/run.json")).unwrap()).unwrap();
    assert_eq!(
        record["boundary"]["builder_final_state_sha256"],
        end["checkpoint_state_sha256"]
    );
    assert_eq!(record["host"], "fixture-host");
    assert_eq!(record["build_profile"], "test");
    append_training(&mut spec, 6, &pick[0]);
    args.prepare = false;
    let end = one_update(&args, &spec).unwrap().pop().unwrap();
    assert_eq!(end["status"], "complete");
    assert_eq!(end["checkpoint"], 1);
}

#[test]
fn k1_uses_pinned_builder_length() {
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    let prepared = one_update(&args, &spec).unwrap();
    append_training(&mut spec, 5, &prepared[0]);
    args.prepare = false;
    let builder_end = one_update(&args, &spec).unwrap().pop().unwrap();
    assert_eq!(builder_end["checkpoint"], 1);

    args.prepare = true;
    args.run = "k1".into();
    spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();
    let pick = run_with_updates(&args, &spec, 2).unwrap();
    let pick_root = root.0.join("k1");
    let run_json = fs::read(pick_root.join("run.json")).unwrap();
    let record: Value = serde_json::from_slice(&run_json).unwrap();
    assert_eq!(record["update_range"], json!([0, 2]));
    assert_eq!(
        record["boundary"]["builder_final_state_sha256"],
        builder_end["checkpoint_state_sha256"]
    );

    let journal = pick_root.join("pick-boundary.json");
    let journal_bytes = fs::read(&journal).unwrap();
    let initial = pick_root.join("initial/checkpoint.json");
    let initial_bytes = fs::read(&initial).unwrap();
    append_training(&mut spec, 6, &pick[0]);
    args.prepare = false;
    let pick_end = run_with_updates(&args, &spec, 2).unwrap().pop().unwrap();
    assert_eq!(pick_end["status"], "complete");
    assert_eq!(pick_end["checkpoint"], 2);
    assert_eq!(fs::read(pick_root.join("run.json")).unwrap(), run_json);
    assert_eq!(fs::read(journal).unwrap(), journal_bytes);
    assert_eq!(fs::read(initial).unwrap(), initial_bytes);
}

#[test]
fn k1_refuses_builder_short_of_its_pinned_end() {
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    let prepared = run_with_updates(&args, &spec, 2).unwrap();
    append_training(&mut spec, 5, &prepared[0]);
    args.prepare = false;
    let inputs: Inputs = serde_json::from_value(spec.clone()).unwrap();
    let data = inputs.load().unwrap();
    let mut builder = inputs.config(&args, &data).unwrap();
    builder.update_range = [0, 2];
    // Return from the launcher after the first update commits, without stopping B1.
    let error = execute(&args, &inputs, data, builder, &Fixture, |receipt| {
        // An update receipt carries event "update"; only exit receipts carry status.
        assert_eq!(receipt["event"], "update");
        assert_eq!(receipt["stop_kind"], Value::Null);
        assert_eq!(receipt["checkpoint"], 1);
        Err("fixture finished collecting the first update".into())
    })
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "fixture finished collecting the first update"
    );
    assert!(root.0.join("b1/updates/update-0000/commit.json").is_file());
    assert!(!root.0.join("b1/updates/update-0001").exists());
    assert!(!root.0.join("b1/runner-active.json").exists());

    args.prepare = true;
    args.run = "k1".into();
    spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();
    let error = one_update(&args, &spec).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("the pick phase requires a completed builder segment"),
        "{error}"
    );
    assert!(!root.0.join("k1").exists());
}

fn fixture_git(repo: &Path, args: &[&str]) {
    let result = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@invalid.test",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        // Nothing runs in the background: on Linux a commit starts git's
        // auto-maintenance detached, and its objects/maintenance.lock comes
        // and goes under the lineage root that the refusal snapshots compare.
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
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn resume_cli_accepts_lead_entry_and_refuses_merge_introduction() {
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    let prepared = one_update(&args, &spec).unwrap();
    append_training(&mut spec, 5, &prepared[0]);
    let prefix = fs::read_to_string(root.0.join("manifest")).unwrap();
    fs::write(root.0.join("b1/runner-active.json"), b"null\n").unwrap();
    for merged in [true, false] {
        let repo = root.0.join(if merged { "merged" } else { "direct" });
        let path = repo
            .join("LANES/lead/reviews/cube-briefs-20261122/decl-20261124/d0/SHAKEDOWN-MANIFEST.md");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fixture_git(&repo, &["init", "-q", "-b", "lead"]);
        fs::write(&path, &prefix).unwrap();
        fixture_git(&repo, &["add", "."]);
        fixture_git(&repo, &["commit", "-qm", "Prepared run"]);
        if merged {
            fixture_git(&repo, &["switch", "-qc", "other"]);
        }
        let mut manifest = prefix.clone();
        append_entry(
            &mut manifest,
            6,
            "resume",
            json!({"run_id":"shakedown-pods/b1","host_loss_evidence":"fixture boot record","last_published_update":0,"resume_batch":0}),
        );
        fs::write(&path, &manifest).unwrap();
        fixture_git(&repo, &["add", "."]);
        fixture_git(&repo, &["commit", "-qm", "Record host loss"]);
        if merged {
            fixture_git(&repo, &["switch", "-q", "lead"]);
            fixture_git(&repo, &["merge", "--no-ff", "-qm", "Merge record", "other"]);
        }
        spec["manifest"] = pinned(&path);
        args = Args::parse(&[
            "run".into(),
            root.0.display().to_string(),
            "b1".into(),
            args.inputs.display().to_string(),
            "--threads".into(),
            "1".into(),
            "--resume-entry".into(),
            "6".into(),
            "--records-repository".into(),
            repo.display().to_string(),
        ])
        .unwrap();
        let result = one_update(&args, &spec);
        if merged {
            assert!(result.unwrap_err().to_string().contains("non-merge"));
            assert!(root.0.join("b1/runner-active.json").exists());
            assert!(!root.0.join("b1/stops/stop-0000.json").exists());
        } else {
            assert_eq!(result.unwrap().last().unwrap()["checkpoint"], 1);
            assert!(root
                .0
                .join("b1/resumes/entry-00000000000000000006.json")
                .is_file());
            assert!(!root.0.join("b1/runner-active.json").exists());
        }
    }
}

impl PilotProvider for DyingWorker {
    fn uniform_pilot(&self) -> Arc<dyn GamePilot + Sync> {
        let mut pilot =
            worker::SupervisedUniformPilot::new(Duration::from_secs(600), false, HandRule::Legacy);
        pilot.worker_command = Some(|| {
            let mut cmd = Command::new(if cfg!(windows) { "python" } else { "python3" });
            cmd.args(["-c", "import sys; sys.stdin.readline(); sys.exit(37)"]);
            cmd
        });
        Arc::new(pilot)
    }
    fn load_checkpoint(
        &self,
        pin: &PilotPin,
        config: &D9PilotConfig,
    ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError> {
        UniformOnlyPilotProvider.load_checkpoint(pin, config)
    }
}

#[test]
fn attempt_child_exit_fires_process_death_at_the_failed_game() {
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    prepare_and_authorize(&mut args, &mut spec);
    assert!(!launch_with_pilots(&args, &DyingWorker).unwrap());
    let stop: Value =
        serde_json::from_slice(&fs::read(root.0.join("b1/stops/stop-0000.json")).unwrap()).unwrap();
    assert_eq!(stop["kind"], "process_death");
    assert_eq!(stop["pod"], 0);
    assert_eq!(stop["game"], 0);
    assert!(stop["process_death"]["found_unix_ms"].is_number());
    assert_eq!(stop["firing"]["rule"]["target"], "process_death");
    let exit = stop["error"].as_str().unwrap();
    assert!(
        exit.contains("pid ") && exit.contains("37") && exit.contains("attempt 0"),
        "{exit}"
    );
    assert!(!root.0.join("b1/updates/update-0000").exists());
}

#[test]
fn training_waits_for_its_own_manifest_entry() {
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    fs::write(&args.inputs, spec.to_string()).unwrap();
    assert!(launch(&args).unwrap());
    args.prepare = false;
    assert!(launch(&args)
        .unwrap_err()
        .to_string()
        .contains("missing training_run"));
    let prefix = fs::read_to_string(root.0.join("manifest")).unwrap();
    let actual = pinned(&root.0.join("b1/run.json"))["sha256"].clone();
    for (run, pin, mode, expected) in [
        (
            "shakedown-pods/k1",
            actual.clone(),
            "q9",
            "missing training_run",
        ),
        (
            "shakedown-pods/b1",
            json!("0".repeat(64)),
            "q9",
            "training_run differs",
        ),
        (
            "shakedown-pods/b1",
            actual.clone(),
            "full",
            "training_run differs",
        ),
    ] {
        let mut manifest = prefix.clone();
        append_entry(
            &mut manifest,
            5,
            "training_run",
            json!({"run_id":run,"tripwire":{"mode":mode},"files":{"run.json":pin}}),
        );
        spec["manifest"] = write_pin(&root.0, "manifest", manifest.as_bytes());
        fs::write(&args.inputs, spec.to_string()).unwrap();
        assert!(launch(&args).unwrap_err().to_string().contains(expected));
    }
    assert!(!root.0.join("b1/updates/update-0000").exists());
    assert!(!root.0.join("b1/runner-active.json").exists());
    let mut manifest = prefix;
    append_entry(
        &mut manifest,
        5,
        "training_run",
        json!({"run_id":"shakedown-pods/b1","tripwire":{"mode":"q9"},"files":{"b1/run.json":actual}}),
    );
    spec["manifest"] = write_pin(&root.0, "manifest", manifest.as_bytes());
    spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();
    fs::write(&args.inputs, spec.to_string()).unwrap();
    args.prepare = true;
    args.run = "k1".into();
    assert!(launch(&args)
        .unwrap_err()
        .to_string()
        .contains("completed builder segment"));
    assert!(!root.0.join("k1/run.json").exists());
}

impl GamePilot for Fixture {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, spec: &AttemptSpec<'_>, _: &GameCaps) -> AttemptOutcome {
        AttemptOutcome {
            decisions: 1,
            physical_decisions: Some(1),
            policy_steps: Some(1),
            end: GameEnd::Natural {
                winner_seat: Some(spec.seats[(spec.action_seed % 2) as usize]),
                reason: "fixture".into(),
            },
            last_action_source: None,
            first_player_seat: Some(spec.seats[0]),
            last_acting_seat: Some(spec.seats[0]),
            pilot_sample: None,
        }
    }
}
impl PilotProvider for Fixture {
    fn uniform_pilot(&self) -> Arc<dyn GamePilot + Sync> {
        Arc::new(Fixture)
    }
    fn load_checkpoint(
        &self,
        pin: &PilotPin,
        config: &D9PilotConfig,
    ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError> {
        UniformOnlyPilotProvider.load_checkpoint(pin, config)
    }
}

#[test]
fn two_updates_match_across_thread_counts() {
    let root = Scratch::new();
    let (_, spec, mut ids) = fixture(&root.0);
    ids.extend(basic_land_ids().unwrap());
    ids.sort_unstable();
    ids.dedup();
    let n = ids.len();
    let rows = Arc::new(
        ModelCardRowsV1::with_registry_basics_v1(ids, 1, vec![0.; n], 1, vec![0.; n]).unwrap(),
    );
    let run = |threads| {
        let run_root = root.0.join(format!("w{threads}"));
        fs::create_dir(&run_root).unwrap();
        let (mut args, _, _) = fixture(&run_root);
        args.threads = threads;
        let mut inputs: Inputs = serde_json::from_value(spec.clone()).unwrap();
        let mut data = inputs.load().unwrap();
        data.rows = rows.clone();
        let mut config = inputs.config(&args, &data).unwrap();
        config.update_range = [0, 2];
        let mut reference = config.clone();
        reference.root = run_root.join("init");
        let init = seed(&[
            SeedPart::Str("shakedown-pods"),
            SeedPart::Str("pod"),
            SeedPart::Str("i1"),
            SeedPart::Int(0),
        ])
        .unwrap();
        inputs.initial_state_sha256 = TrainingDriver::open(reference, rows.clone(), init)
            .unwrap()
            .checkpoint_state_sha256()
            .to_owned();
        config
            .launch_pins
            .insert("initial_state".into(), inputs.initial_state_sha256.clone());
        let mut prepared = Value::Null;
        assert!(
            execute(&args, &inputs, data, config.clone(), &Fixture, |r| {
                prepared = r;
                Ok(())
            })
            .unwrap()
        );
        let mut manifest = fs::read_to_string(&inputs.manifest.path).unwrap();
        append_entry(
            &mut manifest,
            5,
            "training_run",
            json!({"run_id":prepared["run_id"],"tripwire":prepared["tripwire"],"files":{"b1/run.json":prepared["run_json_sha256"]}}),
        );
        inputs.manifest =
            serde_json::from_value(write_pin(&run_root, "manifest", manifest.as_bytes())).unwrap();
        let mut data = inputs.load().unwrap();
        data.rows = rows.clone();
        args.prepare = false;
        config.open_intent = OpenIntent::Run;
        let mut receipts = Vec::new();
        assert!(execute(&args, &inputs, data, config, &Fixture, |r| {
            receipts.push(r);
            Ok(())
        })
        .unwrap());
        assert_eq!(receipts[0]["checkpoint"], 1);
        assert_eq!(receipts[1]["checkpoint"], 2);
        for (update, receipt) in receipts.iter().take(2).enumerate() {
            let path = run_root.join(format!("b1/updates/update-{update:04}/checkpoint.json"));
            let checkpoint: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(
                receipt["checkpoint_state_sha256"],
                checkpoint["state_sha256"]
            );
        }
        assert_ne!(
            receipts[0]["checkpoint_state_sha256"],
            receipts[1]["checkpoint_state_sha256"]
        );
        assert_eq!(receipts.last().unwrap()["event"], "exit");
        // Reference checkpoints from this fixture with the system allocator.
        assert_eq!(
            receipts[0]["checkpoint_state_sha256"],
            "03a641b0421c2ee9d1f21b5ec34388285d0f30e3a7c98b9fc6967c15316b18ed"
        );
        assert_eq!(
            receipts[1]["checkpoint_state_sha256"],
            "7e567b34f15b15f8c7b1bf836ab35a23f9de52ecd9871b6a56a59cdadd25ae0f"
        );
        receipts
    };
    assert_eq!(run(1), run(2));
}

#[test]
fn killed_launcher_refuses_reopen_without_resume() {
    const CHILD: &str = "D8_FIXTURE_CHILD_ROOT";
    if let Some(root) = env::var_os(CHILD) {
        struct BeforeBatch(PathBuf);
        impl PilotProvider for BeforeBatch {
            fn uniform_pilot(&self) -> Arc<dyn GamePilot + Sync> {
                fs::write(self.0.join("ready"), b"").unwrap();
                loop {
                    std::thread::park();
                }
            }
            fn load_checkpoint(
                &self,
                pin: &PilotPin,
                config: &D9PilotConfig,
            ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError> {
                UniformOnlyPilotProvider.load_checkpoint(pin, config)
            }
        }
        let root = PathBuf::from(root);
        let args = Args::parse(&[
            "run".into(),
            root.display().to_string(),
            "b1".into(),
            root.join("inputs").display().to_string(),
            "--threads".into(),
            "1".into(),
        ])
        .unwrap();
        launch_with_pilots(&args, &BeforeBatch(root)).unwrap();
        panic!("driver did not reach the first batch");
    }
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    prepare_and_authorize(&mut args, &mut spec);
    assert!(root.0.join("b1/runner.lock").is_file());
    assert!(!root.0.join("b1/runner-active.json").exists());
    let mut child = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::killed_launcher_refuses_reopen_without_resume",
        ])
        .env(CHILD, &root.0)
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(90);
    while !root.0.join("ready").exists() {
        assert!(child.try_wait().unwrap().is_none());
        if std::time::Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("child never opened D6");
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let err = launch(&args).unwrap_err();
    assert!(err.to_string().contains("stop ledger"), "{err}");
    let receipt = failure_receipt(&args, err.as_ref());
    assert_eq!(receipt["stop_kind"], "process_death");
    assert_eq!(
        receipt["checkpoint_state_sha256"],
        spec["initial_state_sha256"]
    );
    let stop: Value =
        serde_json::from_slice(&fs::read(root.0.join("b1/stops/stop-0000.json")).unwrap()).unwrap();
    assert_eq!(stop["kind"], "process_death");
    assert!(!root.0.join("b1/updates/update-0000").exists());
}

#[test]
fn restart_run_ids_parse_and_prepare_after_stopped_b1() {
    assert_eq!(parse_training_run("b1"), Some((Segment::BuilderOnly, 1)));
    assert_eq!(parse_training_run("b2"), Some((Segment::BuilderOnly, 2)));
    assert_eq!(parse_training_run("k1"), Some((Segment::PickPhase, 1)));
    assert_eq!(parse_training_run("k2"), Some((Segment::PickPhase, 2)));
    for bad in ["", "b", "k", "b0", "k0", "b01", "k02", "i1", "b-1", "x2"] {
        assert_eq!(parse_training_run(bad), None, "{bad}");
    }

    // Prepare b1 first to produce the archived pinned initial checkpoint (state sha256 90cff6d7...).
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    fs::write(&args.inputs, spec.to_string()).unwrap();
    assert!(launch(&args).unwrap());
    let b1_init_path = root.0.join("b1/initial/checkpoint.json");
    let b1_init_pin = pinned(&b1_init_path);
    let b1_ckpt: Value = serde_json::from_slice(&fs::read(&b1_init_path).unwrap()).unwrap();
    assert_eq!(
        b1_ckpt["state_sha256"],
        "90cff6d7f7c58ad606c71d14274457a2cbe2836e2113e192d8012eec9fd2016f"
    );

    let b1_run_pin = pinned(&root.0.join("b1/run.json"))["sha256"].clone();
    let mut manifest = fs::read_to_string(root.0.join("manifest")).unwrap();
    append_entry(
        &mut manifest,
        5,
        "training_run",
        json!({"run_id":"shakedown-pods/b1","tripwire":{"mode":"q9"},"files":{"b1/run.json":b1_run_pin}}),
    );
    append_entry(
        &mut manifest,
        6,
        "stop",
        json!({"run_id":"shakedown-pods/b1","stop_kind":"tripwire"}),
    );
    spec["manifest"] = write_pin(&root.0, "manifest", manifest.as_bytes());
    spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();

    // Restart b2 refuses without pinned initial_checkpoint (D0.12 / D0.18).
    args.run = "b2".into();
    args.prepare = true;
    fs::write(&args.inputs, spec.to_string()).unwrap();
    assert!(launch(&args)
        .unwrap_err()
        .to_string()
        .contains("initial_checkpoint"));
    assert!(!root.0.join("b2").exists());

    // Restart b2 refuses if initial_state_sha256 does not match the archived file's signed state digest.
    let mut wrong_pin = spec.clone();
    wrong_pin["initial_checkpoint"] = b1_init_pin.clone();
    wrong_pin["initial_state_sha256"] = json!("0".repeat(64));
    fs::write(&args.inputs, wrong_pin.to_string()).unwrap();
    assert!(launch(&args)
        .unwrap_err()
        .to_string()
        .contains("state sha256 mismatch"));
    assert!(!root.0.join("b2").exists());

    // Restart b2 loads the archived b1 initial checkpoint under its signed digest 90cff6d7... with no seed draw.
    spec["initial_checkpoint"] = b1_init_pin.clone();
    fs::write(&args.inputs, spec.to_string()).unwrap();
    assert!(launch(&args).unwrap());
    assert!(root.0.join("b2/run.json").is_file());
    assert!(!root.0.join("b2/updates/update-0000").exists());
    let b2_ckpt: Value =
        serde_json::from_slice(&fs::read(root.0.join("b2/initial/checkpoint.json")).unwrap())
            .unwrap();
    assert_eq!(b2_ckpt["run"], "b2");
    assert_eq!(b2_ckpt["model"], b1_ckpt["model"]);
    let b2_run_doc: Value =
        serde_json::from_slice(&fs::read(root.0.join("b2/run.json")).unwrap()).unwrap();
    assert_eq!(
        b2_run_doc["launch_pins"]["initial_state"],
        "90cff6d7f7c58ad606c71d14274457a2cbe2836e2113e192d8012eec9fd2016f"
    );
    assert_eq!(
        b2_run_doc["launch_pins"]["initial_checkpoint"],
        b1_init_pin["sha256"]
    );

    // Authorizing b2 at seq 7 passes verify_run; tampering with b2/initial/checkpoint.json
    // (e.g. empty league with a valid recomputed canonical state_sha256) must be refused by
    // both b2 run (keeping b2's pre-entry-7 prefix) and k2 prepare, as well as direct driver open.
    let b2_prefix = spec["manifest_prefix_sha256"].clone();
    let b2_pin = pinned(&root.0.join("b2/run.json"))["sha256"].clone();
    append_entry(
        &mut manifest,
        7,
        "training_run",
        json!({"run_id":"shakedown-pods/b2","tripwire":{"mode":"q9"},"files":{"b2/run.json":b2_pin}}),
    );
    spec["manifest"] = write_pin(&root.0, "manifest", manifest.as_bytes());

    let b2_init_path = root.0.join("b2/initial/checkpoint.json");
    let b2_init_raw = fs::read(&b2_init_path).unwrap();
    let mut tampered: mtg_kernel::cube_training_driver_v1::Checkpoint =
        serde_json::from_slice(&b2_init_raw).unwrap();
    tampered.league.clear();
    tampered.state_sha256.clear();
    let mut pin_bytes = b"mtg-kernel-cube-checkpoint-state/v1\0".to_vec();
    serde_json::to_writer(&mut pin_bytes, &tampered).unwrap();
    tampered.state_sha256 = sha256_hex(&pin_bytes);
    fs::write(&b2_init_path, serde_json::to_vec(&tampered).unwrap()).unwrap();

    spec["manifest_prefix_sha256"] = b2_prefix;
    fs::write(&args.inputs, spec.to_string()).unwrap();
    args.run = "b2".into();
    args.prepare = false;
    let err = launch(&args).unwrap_err().to_string();
    assert!(err.contains("state sha256 mismatch"), "{err}");
    assert!(!root.0.join("b2/updates/update-0000").exists());

    // Direct driver open under lock also rejects the tampered staged checkpoint 0.
    let inputs: Inputs = serde_json::from_slice(&fs::read(&args.inputs).unwrap()).unwrap();
    let data = inputs.load().unwrap();
    let cfg = inputs.config(&args, &data).unwrap();
    let (src_ckpt, _, _) = load_checkpoint_read_only_bytes_v1(
        &inputs.initial_checkpoint.as_ref().unwrap().read().unwrap(),
        &data.table,
    )
    .unwrap();
    let drv_err = TrainingDriver::open_from_initial_checkpoint(
        cfg,
        data.rows,
        &src_ckpt,
        &inputs.initial_state_sha256,
    )
    .err()
    .unwrap()
    .to_string();
    assert!(
        drv_err.contains("expected canonical checkpoint 0"),
        "{drv_err}"
    );

    spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();
    fs::write(&args.inputs, spec.to_string()).unwrap();
    args.run = "k2".into();
    args.prepare = true;
    let err = launch(&args).unwrap_err().to_string();
    assert!(err.contains("state sha256 mismatch"), "{err}");
    assert!(!root.0.join("k2/run.json").exists());

    // Restore valid staged b2 checkpoint 0; k2 prepare now rejects only because b2 is incomplete.
    fs::write(&b2_init_path, &b2_init_raw).unwrap();
    let err = launch(&args).unwrap_err().to_string();
    assert!(err.contains("completed builder segment"), "{err}");
    assert!(!root.0.join("k2/run.json").exists());
}

// ---------------------------------------------------------------------------
// M5 admission (D11; lead rulings 1 to 3). These refuse before any game.

/// `deck_signal_summary.q8_sizing(0.09, observed=1024, halted=0).to_record()`.
const M5_Q8_S_0_09: &str = r#"{"spread":"3242591731706757/36028797018963968","f_raw":"324518553658426726783156020576256/262860028463325629238805986426225","f":"324518553658426726783156020576256/262860028463325629238805986426225","b1_updates":159,"k1_updates":317,"switch_update":476,"k2_updates":256,"b1_dose_step":40,"k1_dose_step":80,"halt_share":"0","requires_spread_sign_off":false,"requires_halt_authorization":false,"marks":{"b1":{"dose_reads":[40,80,120,159],"owner_views":[159],"read_candidates":[]},"k1":{"dose_reads":[80,160,240,317],"owner_views":[158,317],"read_candidates":[317]},"k2":{"dose_reads":[64,128,192,256],"owner_views":[128,256],"read_candidates":[256]}}}"#;

/// The M5 b1 genesis checkpoint-0 state, seed(["m5-train","pod","i1",0]), on the
/// fixture tables.
const M5_GENESIS_B1_STATE: &str =
    "d89bdd9763a8ce311fa33810bc50992c90ba7af5718ff090c15e616250245cba";

fn m5_p1() -> PilotPin {
    use mtg_kernel::cube_pilot_adapter_v1::D9DecodingMode;
    PilotPin {
        checkpoint_sha256: "11".repeat(32),
        after_state_sha256: "22".repeat(32),
        card_database_sha256: format!("{KERNEL_CARDDB_HASH:016x}"),
        table_sha256: "44".repeat(32),
        training_math: "portable-math-v1".to_owned(),
        source_binary_sha256: "55".repeat(32),
        decoding: D9DecodingMode::SampleTemp1Wide.as_str().to_owned(),
    }
}

/// P1's pin as the spec's pinned `D9PilotConfig` names it (PR3: a certified
/// export's real pin), else the fixture pin.
fn m5_spec_p1(spec: &Value) -> PilotPin {
    spec["pilot_config"]["path"]
        .as_str()
        .and_then(|path| fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<D9PilotConfig>(&bytes).ok())
        .map_or_else(m5_p1, |config| config.pin)
}

fn m5_pilot_config_bytes(pin: PilotPin, keep_offset: f32) -> Vec<u8> {
    use mtg_kernel::cube_pilot_adapter_v1::{D9DecodingMode, D9PilotConfig};
    let config =
        D9PilotConfig::for_compiled_kernel(pin, D9DecodingMode::SampleTemp1Wide, keep_offset);
    mtg_kernel::cube_read_plan_v1::to_canonical_compact_json(&config)
        .unwrap()
        .into_bytes()
}

/// Gate 2 evidence for a confirming census of `build` with `games` drafted games.
fn m5_baseline(root: &Path, build: &Value, fence: &Value, run: &str, games: u64) -> Value {
    let summary = json!({"games":games,"completed":games,"halted":0,"stop_kinds":[],"cards":[],"order_errors":[],"stop_kind_mismatches":[],
        "tripwire":{"schema":"mtg-kernel-census-b-eligible/v2","games":games,"cards":[]}});
    // Distinct file names keep every fixture's evidence intact.
    let tag = format!("{run}-{games}-{}", &build.as_str().unwrap()[..8]);
    let summary = write_pin(
        root,
        &format!("m5-summary-{tag}"),
        summary.to_string().as_bytes(),
    );
    let auth = write_pin(
        root,
        &format!("m5-authorization-{tag}"),
        b"Research lead, fixture authorization",
    );
    let mut pin = json!({"run":run,"build_sha256":build,"fence_sha256":fence,"summary_sha256":summary["sha256"],"authorization_sha256":auth["sha256"]});
    let manifest = write_pin(
        root,
        &format!("m5-census-manifest-{tag}"),
        pin.to_string().as_bytes(),
    );
    pin["manifest_sha256"] = manifest["sha256"].clone();
    json!({"pin":pin,"summary":summary["path"],"manifest":manifest["path"],"authorization":auth["path"]})
}

/// The M5 manifest through Gate 4, with `census` overriding the census entry fields.
fn m5_manifest(spec: &Value, census: Value, initial_state: &str) -> String {
    m5_manifest_with(
        spec,
        census,
        initial_state,
        serde_json::from_str(M5_Q8_S_0_09).unwrap(),
        json!({}),
    )
}

/// The M5 manifest through Gate 4 with the Q8 `q8` record and extra `sizing`
/// fields. No entry names a host (ruling 3).
fn m5_manifest_with(
    spec: &Value,
    census: Value,
    initial_state: &str,
    q8: Value,
    sizing: Value,
) -> String {
    // Refinement 3: canonical entries only, no prose.
    let mut manifest = String::new();
    append_entry(
        &mut manifest,
        1,
        "d11_signed",
        json!({"lead_branch":"lead"}),
    );
    let record = &spec["build_record"]["sha256"];
    append_entry(
        &mut manifest,
        2,
        "m5_build",
        json!({"build_record_sha256":record,
            "platform":format!("{}-{}", env::consts::ARCH, env::consts::OS),
            "files":{"build_record":record}}),
    );
    let mut entry = json!({"census":spec["baseline"]["pin"],"scope":"drafted","drafted_blocks":15,
        "drafted_games":200004,"accepted":true});
    for (key, value) in census.as_object().unwrap() {
        entry[key] = value.clone();
    }
    append_entry(&mut manifest, 3, "m5_census", entry);
    append_entry(
        &mut manifest,
        4,
        "m5_pilot",
        json!({"role":"p1","pin":m5_spec_p1(spec),"config_sha256":spec["pilot_config"]["sha256"]}),
    );
    let mut entry = json!({"q8":q8,"initial_state_sha256":initial_state});
    for (key, value) in sizing.as_object().unwrap() {
        entry[key] = value.clone();
    }
    append_entry(&mut manifest, 5, "m5_sizing", entry);
    manifest
}

/// The authorized host of `lineage` under `spec`'s admitted inputs (PR4: the
/// latest lead-signed replacement, else the committed first-preparation host).
fn m5_authorized(root: &Path, spec: &Value, lineage: u64) -> Option<String> {
    let inputs: m5::M5Inputs = serde_json::from_value(spec.clone()).unwrap();
    let admitted = m5::admit(&inputs).unwrap();
    m5::authorized_host(root, &admitted, lineage).unwrap()
}

/// Writes `manifest` as the spec's pinned manifest and prefix.
fn m5_use_manifest(root: &Path, spec: &mut Value, manifest: &str) {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let name = format!("M5-MANIFEST-use-{}.md", SEQ.fetch_add(1, Ordering::Relaxed));
    spec["manifest"] = write_pin(root, &name, manifest.as_bytes());
    spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();
}

/// The b1 plan error for `spec`, or None when admitted.
fn m5_b1_config_error(root: &Path, spec: &Value) -> Option<String> {
    let inputs: m5::M5Inputs = serde_json::from_value(spec.clone()).unwrap();
    // Strict entry schemas and bound notes are checked at admission.
    let admitted = match m5::admit(&inputs) {
        Ok(admitted) => admitted,
        Err(error) => return Some(error.to_string()),
    };
    m5::config(
        &m5_args(root, "m5-prepare", "b1"),
        &inputs,
        &admitted,
        "b1",
        OpenIntent::PrepareFresh,
    )
    .err()
    .map(|error| error.to_string())
}

fn m5_write_manifest(root: &Path, spec: &mut Value, census: Value, initial_state: &str) {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let manifest = m5_manifest(spec, census, initial_state);
    let name = format!("M5-MANIFEST-{}.md", SEQ.fetch_add(1, Ordering::Relaxed));
    spec["manifest"] = write_pin(root, &name, manifest.as_bytes());
    spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();
    spec["initial_state_sha256"] = json!(initial_state);
}

fn m5_args(root: &Path, stage: &str, run: &str) -> Args {
    let argv = [
        stage.to_owned(),
        root.display().to_string(),
        run.to_owned(),
        root.join("m5-inputs").display().to_string(),
        "--threads".into(),
        "1".into(),
    ];
    Args::parse(&argv).unwrap()
}

fn m5_genesis(args: &Args, spec: &Value) -> String {
    m5_genesis_of(args, spec, "b1")
}

/// PR5 round 4: the genesis digest of the B1 `run` of its lineage n, seeded
/// with i<n> (D11.5 items 1 and 4).
fn m5_genesis_of(args: &Args, spec: &Value, run: &str) -> String {
    let inputs: m5::M5Inputs = serde_json::from_value(spec.clone()).unwrap();
    let admitted = m5::admit(&inputs).unwrap();
    let config = m5::config(args, &inputs, &admitted, run, OpenIntent::PrepareFresh).unwrap();
    let lineage = mtg_kernel::cube_training_driver_v1::m5_run_phase(run)
        .unwrap()
        .1;
    let genesis = format!("i{lineage}");
    let init = seed(&[
        SeedPart::Str("m5-train"),
        SeedPart::Str("pod"),
        SeedPart::Str(&genesis),
        SeedPart::Int(0),
    ])
    .unwrap();
    let inputs_rows = TablePins {
        cube_table: &inputs_pinned(spec, "cube_table"),
        cube_list: &inputs_pinned(spec, "cube_list"),
        ordered_pool: &inputs_pinned(spec, "ordered_pool"),
        card_database: &inputs_pinned(spec, "card_database"),
        fence: &inputs_pinned(spec, "fence"),
        read_plan: &inputs_pinned(spec, "read_plan"),
        card_index_sha256: spec["card_index_sha256"].as_str().unwrap(),
        host: None,
    }
    .load()
    .unwrap()
    .rows;
    TrainingDriver::initial_state_sha256(&config, &inputs_rows, init).unwrap()
}

fn inputs_pinned(spec: &Value, key: &str) -> Pinned {
    serde_json::from_value(spec[key].clone()).unwrap()
}

/// A complete M5 b1 admission fixture at s = 0.09 with its true genesis digest.
fn m5_fixture(root: &Path) -> (Args, Value) {
    let (_, d8, _) = fixture(root);
    let build = json!({"schema":"mtg-kernel-m5-build-record/v1","source_commit":"ab".repeat(20),
        "crate_tree":"cd".repeat(20),"profile":"test","fence_sha256":d8["fence"]["sha256"],
        "executables":{"training_launcher":d8["binary_sha256"]}});
    let build_record = write_pin(root, "build-record.json", build.to_string().as_bytes());
    let pilot_config = write_pin(root, "p1-config.json", &m5_pilot_config_bytes(m5_p1(), 0.0));
    let baseline = m5_baseline(
        root,
        &build_record["sha256"],
        &d8["fence"]["sha256"],
        "census-b-r1",
        200_004,
    );
    let mut spec = json!({
        "cube_table":d8["cube_table"],"cube_list":d8["cube_list"],"ordered_pool":d8["ordered_pool"],
        "card_database":d8["card_database"],"fence":d8["fence"],"read_plan":d8["read_plan"],
        "card_index_sha256":d8["card_index_sha256"],
        "build_record":build_record,"pilot_config":pilot_config,"baseline":baseline,
    });
    // PR4 round A4 item B: the dealer documents Gate 4's panel is assembled
    // from, which prep-panel and every B open on that panel read.
    a3_tests::with_dealer_inputs(root, &mut spec);
    let args = m5_args(root, "m5-prepare", "b1");
    // The genesis digest does not depend on the pinned initial-state label.
    m5_write_manifest(root, &mut spec, json!({}), &"00".repeat(32));
    let genesis = m5_genesis(&args, &spec);
    m5_write_manifest(root, &mut spec, json!({}), &genesis);
    (args, spec)
}

/// Refinement 6: an M5 launch that is refused writes nothing. Every failing
/// `m5_launch` asserts that the whole lineage root, host records included, is
/// byte-identical afterwards (the lineage lock file aside).
fn m5_launch(args: &Args, spec: &Value) -> ResultBox<Vec<Value>> {
    fs::write(&args.inputs, spec.to_string())?;
    let lineage = mtg_kernel::cube_training_driver_v1::m5_run_phase(&args.run)
        .map_or(1, |(_, lineage)| lineage);
    let before = m5_snapshot(&args.root, lineage);
    let result = m5_launch_unchecked(args);
    if result.is_err() {
        // PR5 round 3: a fixed label; neither the refusal nor the trees are printed.
        assert!(
            m5_snapshot(&args.root, lineage) == before,
            "a refused launch changed the lineage root"
        );
    }
    result
}

/// The lineage root, without the exact lock file of the active lineage
/// (refinement 8: nothing else is excluded). The lock file is skipped by its
/// exact path before any read: on Windows a lineage lock the test holds
/// refuses reads of that file through any other handle (OS error 33).
fn m5_snapshot(root: &Path, lineage: u64) -> std::collections::BTreeMap<String, Option<Vec<u8>>> {
    m5_tree(root, &m5::lineage_lock_path(root, lineage))
}

/// Runs a refusal of lineage 1 that does not go through `m5_launch` and
/// asserts the root is byte-identical afterwards (every refusal test).
fn m5_unchanged<T>(root: &Path, refuse: impl FnOnce() -> T) -> T {
    let before = m5_snapshot(root, 1);
    let result = refuse();
    assert_eq!(
        m5_snapshot(root, 1),
        before,
        "a refusal changed the lineage root"
    );
    result
}

/// A launch whose run may fail after writing (a run, not a refusal).
fn m5_launch_writes(args: &Args, spec: &Value) -> ResultBox<Vec<Value>> {
    fs::write(&args.inputs, spec.to_string())?;
    m5_launch_unchecked(args)
}

fn m5_launch_unchecked(args: &Args) -> ResultBox<Vec<Value>> {
    let mut receipts = Vec::new();
    m5::launch(args, &Fixture, |receipt| {
        receipts.push(receipt);
        Ok(())
    })?;
    Ok(receipts)
}

#[test]
fn m5_run_ids_reserve_k2_and_never_name_a_k1_restart() {
    use mtg_kernel::cube_training_driver_v1::{m5_run_id, m5_run_phase, M5Phase};
    assert_eq!(m5_run_phase("b1"), Some((M5Phase::B1, 1)));
    assert_eq!(m5_run_phase("b2"), Some((M5Phase::B1, 2)));
    assert_eq!(m5_run_phase("k1"), Some((M5Phase::K1, 1)));
    assert_eq!(m5_run_phase("k1r2"), Some((M5Phase::K1, 2)));
    assert_eq!(m5_run_phase("k2"), Some((M5Phase::K2, 1)));
    assert_eq!(m5_run_phase("k2r3"), Some((M5Phase::K2, 3)));
    for bad in [
        "", "b", "b0", "b01", "k", "k0", "k3", "k1r", "k1r1", "k1r02", "k2r1", "k12", "k1x2", "x1",
    ] {
        assert_eq!(m5_run_phase(bad), None, "{bad}");
    }
    // D11.5 item 1: the K1 restart of lineage 2 is k1r2; k2 is never a K1 restart.
    assert_eq!(m5_run_id(M5Phase::K1, 2), "k1r2");
    assert_ne!(
        m5_run_phase("k2").map(|(phase, _)| phase),
        Some(M5Phase::K1)
    );
    // D8 keeps its own grammar, where k2 is the second pick phase.
    assert_eq!(parse_training_run("k2"), Some((Segment::PickPhase, 2)));
    assert!(Args::parse(&[
        "m5-prepare".into(),
        "root".into(),
        "k1r2".into(),
        "inputs".into(),
        "--threads".into(),
        "1".into()
    ])
    .is_ok());
    assert!(Args::parse(&[
        "prepare".into(),
        "root".into(),
        "k1r2".into(),
        "inputs".into(),
        "--threads".into(),
        "1".into()
    ])
    .is_err());
    // M5 refuses the D8 runtime flags: no tail filling, no uniform transport.
    for flag in ["--fill-pod-tails", "--typed-uniform-pilot"] {
        assert!(Args::parse(&[
            "m5-run".into(),
            "root".into(),
            "b1".into(),
            "inputs".into(),
            "--threads".into(),
            "1".into(),
            flag.into()
        ])
        .is_err());
    }

    // k2 is admitted only as K2, which starts at its lineage's completed K1
    // (PR5: refused as such first, before any pause for Gate 5).
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let error = m5_launch(&m5_args(&root.0, "m5-prepare", "k2"), &spec).unwrap_err();
    assert!(
        error.to_string().contains("not a completed K1"),
        "k2 is refused as no completed K1"
    );
    assert!(!root.0.join("k2").exists());
}

#[test]
fn m5_genesis_is_seeded_in_the_m5_namespace() {
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let m5_state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    // A literal digest catches drift shared by the seed recipe and initializer.
    assert_eq!(m5_state, M5_GENESIS_B1_STATE);
    // D11.5 item 1: seed(["m5-train","pod","i1",0]), not D8's shakedown-pods seed.
    assert_ne!(
        m5_state,
        "90cff6d7f7c58ad606c71d14274457a2cbe2836e2113e192d8012eec9fd2016f"
    );
    let mut shakedown_seed = spec.clone();
    m5_write_manifest(
        &root.0,
        &mut shakedown_seed,
        json!({}),
        "90cff6d7f7c58ad606c71d14274457a2cbe2836e2113e192d8012eec9fd2016f",
    );
    let error = m5_launch(&args, &shakedown_seed).unwrap_err();
    assert!(
        error.to_string().contains("state sha256 mismatch"),
        "{error}"
    );
    assert!(!root.0.join("b1").exists());

    fs::write(&args.inputs, spec.to_string()).unwrap();
    let mut spec = spec;
    m5_write_manifest(&root.0, &mut spec, json!({}), &m5_state);
    let prepared = m5_launch(&args, &spec).unwrap().pop().unwrap();
    assert_eq!(prepared["status"], "prepared");
    assert_eq!(prepared["run_id"], "m5-train/b1");
    assert_eq!(prepared["checkpoint_state_sha256"], json!(m5_state));
    assert_eq!(prepared["tripwire"]["mode"], "full");
    let stored: Value =
        serde_json::from_slice(&fs::read(root.0.join("b1/initial/checkpoint.json")).unwrap())
            .unwrap();
    assert_eq!(stored["state_sha256"], json!(m5_state));
}

#[test]
fn m5_admission_pins_the_binding_marks_and_no_host() {
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let prepared = m5_launch(&args, &spec).unwrap().pop().unwrap();
    let run: Value =
        serde_json::from_slice(&fs::read(root.0.join("b1/run.json")).unwrap()).unwrap();
    assert_eq!(
        prepared["run_json_sha256"],
        pinned(&root.0.join("b1/run.json"))["sha256"]
    );
    // Ruling 3: no host in run.json; ruling 2: P1's config digest is bound.
    assert!(run.get("host").is_none());
    assert_eq!(run["namespace"], "m5-train");
    assert_eq!(run["label"], "m5");
    assert_eq!(run["update_range"], json!([0, 159]));
    assert_eq!(run["pod_record_version"], "v3");
    assert_eq!(run["pilot_sample_denom"], 16);
    assert_eq!(run["host_loss_policy"], "replay_interrupted_batch");
    assert_eq!(run["tripwire"]["mode"], "full");
    assert_eq!(run["tripwire"]["baseline"]["run"], "census-b-r1");
    assert_eq!(
        run["m5"]["pilot_config_sha256"],
        spec["pilot_config"]["sha256"]
    );
    assert_eq!(
        run["m5"]["build_record_sha256"],
        spec["build_record"]["sha256"]
    );
    assert_eq!(run["m5"]["sizing"]["switch_update"], 476);
    assert_eq!(run["pilot"]["initial"]["pin"], json!(m5_p1()));
    // P4: marks from the Q8 record at s = 0.09, off the 16-update league grid.
    assert_eq!(run["marks"]["dose_reads"], json!([40, 80, 120, 159]));
    assert_eq!(run["marks"]["owner_views"], json!([159]));
    let config: RunConfig = serde_json::from_value(run).unwrap();
    for checkpoint in [40, 120] {
        assert!(
            mtg_kernel::cube_training_driver_v1::pin_reasons(&config, checkpoint)
                .contains(&mtg_kernel::cube_training_driver_v1::CheckpointPinReason::DoseRead)
        );
    }
    let k1 = m5::config(
        &m5_args(&root.0, "m5-prepare", "k1"),
        &serde_json::from_value(spec.clone()).unwrap(),
        &m5::admit(&serde_json::from_value(spec.clone()).unwrap()).unwrap(),
        "k1",
        OpenIntent::PrepareFresh,
    )
    .unwrap();
    assert_eq!(k1.update_range, [0, 317]);
    assert_eq!(k1.marks.dose_reads, vec![80, 160, 240, 317]);
    assert_eq!(k1.marks.owner_views, vec![158, 317]);
    assert_eq!(k1.marks.read_candidates, vec![317]);
    let reasons = mtg_kernel::cube_training_driver_v1::pin_reasons(&k1, 158);
    assert!(reasons.contains(&mtg_kernel::cube_training_driver_v1::CheckpointPinReason::OwnerView));

    // K1 cannot prepare before b1 completes.
    let error = m5_launch(&m5_args(&root.0, "m5-prepare", "k1"), &spec).unwrap_err();
    assert!(error.to_string().contains("missing b1 entry"), "{error}");
    assert!(!root.0.join("k1").exists());
}

#[test]
fn m5_prepare_refuses_a_wrong_prefix_host_or_override() {
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let mut wrong_prefix = spec.clone();
    wrong_prefix["manifest_prefix_sha256"] = json!("0".repeat(64));
    assert!(m5_launch(&args, &wrong_prefix)
        .unwrap_err()
        .to_string()
        .contains("exact manifest prefix"));
    // Ruling 3: no manifest entry names a host, and INPUTS.json names none.
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let pinned_host = m5_manifest_with(
        &spec,
        json!({}),
        &state,
        serde_json::from_str(M5_Q8_S_0_09).unwrap(),
        json!({"host":"another-host"}),
    );
    let mut hosted = spec.clone();
    m5_use_manifest(&root.0, &mut hosted, &pinned_host);
    assert!(m5_launch(&args, &hosted)
        .unwrap_err()
        .to_string()
        .contains("no M5-MANIFEST.md entry may name a host"));
    let mut named_host = spec.clone();
    named_host["host"] = json!(m5::machine_host().unwrap());
    assert!(m5_launch(&args, &named_host).is_err());
    // No input overrides v3, sampling, L3 or tail filling.
    for (key, value) in [
        ("pod_record_version", json!("v2")),
        ("pilot_sample_denom", json!(0)),
        ("host_loss_policy", json!("abandon_touched_batch")),
        ("fill_pod_tails", json!(true)),
    ] {
        let mut overridden = spec.clone();
        overridden[key] = value;
        assert!(m5_launch(&args, &overridden).is_err(), "{key}");
    }
    // Ruling 2: the London keep offset is exactly +0.0; negative zero is refused.
    let mut negative_zero = spec.clone();
    negative_zero["pilot_config"] = write_pin(
        &root.0,
        "p1-config-negative-zero.json",
        &m5_pilot_config_bytes(m5_p1(), -0.0),
    );
    assert!(m5_launch(&args, &negative_zero)
        .unwrap_err()
        .to_string()
        .contains("London keep offset"));
    assert!(!root.0.join("b1").exists());
}

#[test]
fn m5_census_must_be_complete_current_and_drafted() {
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let refuse = |spec: &Value, needle: &str| {
        let error = m5_launch(&args, spec).unwrap_err().to_string();
        assert!(error.contains(needle), "{needle}: {error}");
        assert!(!root.0.join("b1").exists());
    };
    // Incomplete: 14 drafted blocks, or a summary short of 200,004 games.
    let mut short_blocks = spec.clone();
    m5_write_manifest(
        &root.0,
        &mut short_blocks,
        json!({"drafted_blocks":14}),
        &state,
    );
    refuse(&short_blocks, "incomplete");
    let mut short_summary = spec.clone();
    short_summary["baseline"] = m5_baseline(
        &root.0,
        &spec["build_record"]["sha256"],
        &spec["fence"]["sha256"],
        "census-b-r1",
        199_999,
    );
    m5_write_manifest(&root.0, &mut short_summary, json!({}), &state);
    refuse(&short_summary, "incomplete");
    // Dealt: never a drafted-pod tripwire baseline.
    let mut dealt = spec.clone();
    m5_write_manifest(&root.0, &mut dealt, json!({"scope":"dealt"}), &state);
    refuse(&dealt, "dealt");
    // Stale: a census of an earlier build record.
    let mut stale = spec.clone();
    stale["baseline"] = m5_baseline(
        &root.0,
        &json!("ee".repeat(32)),
        &spec["fence"]["sha256"],
        "census-b-r1",
        200_004,
    );
    m5_write_manifest(&root.0, &mut stale, json!({}), &state);
    refuse(&stale, "stale");
    // Unauthorized: evidence the manifest does not name.
    let mut unlisted = spec.clone();
    unlisted["baseline"] = m5_baseline(
        &root.0,
        &spec["build_record"]["sha256"],
        &spec["fence"]["sha256"],
        "census-b-r2",
        200_004,
    );
    refuse(&unlisted, "does not authorize");
    // The fixture itself is admitted.
    assert!(m5_launch(&args, &spec).is_ok());
}

#[test]
fn m5_smoke_weights_never_seed_an_m5_restart_lineage() {
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    // D15's isolated two-update uniform smoke.
    let mut smoke_spec = spec.clone();
    for key in ["pilot_config", "baseline"] {
        smoke_spec.as_object_mut().unwrap().remove(key);
    }
    let smoke_args = m5_args(&root.0, "m4-smoke", "smoke");
    let receipts = m5_launch(&smoke_args, &smoke_spec).unwrap();
    let end = receipts.last().unwrap();
    assert_eq!(end["status"], "complete");
    assert_eq!(end["run_id"], "m4-smoke/smoke");
    assert_eq!(end["checkpoint"], 2);
    let smoke_run: Value =
        serde_json::from_slice(&fs::read(root.0.join("smoke/run.json")).unwrap()).unwrap();
    assert_eq!(smoke_run["namespace"], "m4-smoke");
    assert!(smoke_run.get("m5").is_none());

    // A restart entry naming either smoke checkpoint, its untrained checkpoint 0
    // or its trained final checkpoint, cannot seed lineage 2.
    let note = write_pin(
        &root.0,
        "entry-6.note.md",
        b"Restart lineage 2.\n\nResearch lead, fixture restart\n",
    );
    for (name, needle) in [
        (
            "smoke/initial/checkpoint.json",
            "earlier m5-train b<n> lineage",
        ),
        (
            "smoke/updates/update-0001/checkpoint.json",
            "untrained builder",
        ),
    ] {
        let checkpoint = root.0.join(name);
        let checkpoint_pin = pinned(&checkpoint);
        let state: Value = serde_json::from_slice(&fs::read(&checkpoint).unwrap()).unwrap();
        let state = state["state_sha256"].as_str().unwrap().to_owned();
        let mut restart = spec.clone();
        let mut manifest = m5_manifest(
            &restart,
            json!({}),
            spec["initial_state_sha256"].as_str().unwrap(),
        );
        append_entry(
            &mut manifest,
            6,
            "restart",
            json!({"lineage":2,"signature_line":"Research lead, fixture restart",
                "note_path":"entry-6.note.md","note_sha256":note["sha256"],
                "initial_state_sha256":state,"initial_checkpoint_sha256":checkpoint_pin["sha256"]}),
        );
        m5_use_manifest(&root.0, &mut restart, &manifest);
        restart["initial_state_sha256"] = json!(state);
        restart["initial_checkpoint"] = checkpoint_pin;
        let error = m5_launch(&m5_args(&root.0, "m5-prepare", "b2"), &restart)
            .unwrap_err()
            .to_string();
        assert!(error.contains(needle), "{name}: {error}");
        assert!(!root.0.join("b2/run.json").exists());
    }
}

fn execute_with(
    args: &Args,
    spec: &Value,
    adjust: impl FnOnce(&mut RunConfig),
) -> ResultBox<Vec<Value>> {
    fs::write(&args.inputs, spec.to_string())?;
    let inputs: Inputs = serde_json::from_slice(&fs::read(&args.inputs)?)?;
    let data = inputs.load()?;
    let mut config = inputs.config(args, &data)?;
    adjust(&mut config);
    let mut receipts = Vec::new();
    assert!(execute(args, &inputs, data, config, &Fixture, |r| {
        receipts.push(r);
        Ok(())
    })?);
    Ok(receipts)
}

#[test]
fn predecessor_plan_takes_the_verified_recorded_plan() {
    // A5 (M5): the predecessor's plan comes from its verified run.json; only
    // runtime fields come from this process.
    let mut previous = RunConfig::shakedown("rebuilt", "b1", Segment::BuilderOnly);
    previous.open_intent = OpenIntent::ReadCompletedBuilder;
    previous.runtime_host = Some("this-host".into());
    let mut saved = RunConfig::shakedown("ignored", "b1", Segment::BuilderOnly);
    saved.update_range = [0, 1];
    saved.marks.dose_reads = vec![1];
    saved.workers = 7;
    let plan = predecessor_plan(previous, saved);
    assert_eq!(plan.root, PathBuf::from("rebuilt"));
    assert_eq!(plan.open_intent, OpenIntent::ReadCompletedBuilder);
    assert_eq!(plan.runtime_host.as_deref(), Some("this-host"));
    assert_eq!(plan.update_range, [0, 1]);
    assert_eq!(plan.marks.dose_reads, vec![1]);
    assert_eq!(plan.workers, 7);
    assert!(plan.resume.is_none());
}

#[test]
fn d8_k1_still_refuses_a_builder_plan_the_inputs_do_not_rebuild() {
    // Ruling 5: A5 is M5-only, so D8 keeps PR1's refusal byte for byte.
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    let plan = |config: &mut RunConfig| {
        config.update_range = [0, 1];
        config.marks.dose_reads = vec![1];
        config.marks.owner_views = vec![1];
    };
    let prepared = execute_with(&args, &spec, plan).unwrap();
    append_training(&mut spec, 5, &prepared[0]);
    args.prepare = false;
    let builder_end = execute_with(&args, &spec, plan).unwrap().pop().unwrap();
    assert_eq!(builder_end["status"], "complete");

    args.prepare = true;
    args.run = "k1".into();
    spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();
    let error = run_with_updates(&args, &spec, 2).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("resume changed a run pin, plan or tripwire mode"),
        "{error}"
    );
    assert!(!root.0.join("k1/run.json").exists());
}

#[test]
fn restart_pick_phase_uses_the_restarted_builders_length() {
    // A4: the restart path (b<n> to its pick phase) with unequal segment lengths.
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    fs::write(&args.inputs, spec.to_string()).unwrap();
    assert!(launch(&args).unwrap());
    let b1_init_pin = pinned(&root.0.join("b1/initial/checkpoint.json"));
    let b1_run_pin = pinned(&root.0.join("b1/run.json"))["sha256"].clone();
    let mut manifest = fs::read_to_string(root.0.join("manifest")).unwrap();
    append_entry(
        &mut manifest,
        5,
        "training_run",
        json!({"run_id":"shakedown-pods/b1","tripwire":{"mode":"q9"},"files":{"b1/run.json":b1_run_pin}}),
    );
    append_entry(
        &mut manifest,
        6,
        "stop",
        json!({"run_id":"shakedown-pods/b1","stop_kind":"tripwire"}),
    );
    spec["manifest"] = write_pin(&root.0, "manifest", manifest.as_bytes());
    spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();
    spec["initial_checkpoint"] = b1_init_pin;

    args.run = "b2".into();
    let one = |config: &mut RunConfig| config.update_range = [0, 1];
    let prepared = execute_with(&args, &spec, one).unwrap();
    append_training(&mut spec, 7, &prepared[0]);
    args.prepare = false;
    let builder_end = execute_with(&args, &spec, one).unwrap().pop().unwrap();
    assert_eq!(builder_end["status"], "complete");
    assert_eq!(builder_end["checkpoint"], 1);

    args.prepare = true;
    args.run = "k2".into();
    spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();
    let pick = run_with_updates(&args, &spec, 2).unwrap();
    assert_eq!(pick[0]["status"], "prepared");
    let record: Value =
        serde_json::from_slice(&fs::read(root.0.join("k2/run.json")).unwrap()).unwrap();
    assert_eq!(record["update_range"], json!([0, 2]));
    assert_eq!(record["boundary"]["builder_run"], "b2");
    assert_eq!(
        record["boundary"]["builder_final_state_sha256"],
        builder_end["checkpoint_state_sha256"]
    );
    append_training(&mut spec, 8, &pick[0]);
    args.prepare = false;
    let pick_end = run_with_updates(&args, &spec, 2).unwrap().pop().unwrap();
    assert_eq!(pick_end["status"], "complete");
    assert_eq!(pick_end["checkpoint"], 2);
}

#[test]
fn m5_restart_and_sign_off_lines_must_match_their_signed_note() {
    // Ruling 4: D0's restart rule, before any restart lineage opens.
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let note = write_pin(
        &root.0,
        "entry-6.note.md",
        b"Restart lineage 2.\n\nResearch lead, fixture restart\n",
    );
    let restart_with = |fields: Value| {
        let mut entry = json!({"lineage":2,"signature_line":"Research lead, fixture restart",
            "note_path":"entry-6.note.md","note_sha256":note["sha256"],"initial_state_sha256":state});
        for (key, value) in fields.as_object().unwrap() {
            entry[key] = value.clone();
        }
        let mut manifest = m5_manifest(&spec, json!({}), &state);
        append_entry(&mut manifest, 6, "restart", entry);
        let mut restart = spec.clone();
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let name = format!(
            "M5-MANIFEST-note-{}.md",
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        restart["manifest"] = write_pin(&root.0, &name, manifest.as_bytes());
        restart["manifest_prefix_sha256"] = restart["manifest"]["sha256"].clone();
        restart
    };
    let config_error = |restart: &Value| {
        let inputs: m5::M5Inputs = serde_json::from_value(restart.clone()).unwrap();
        let admitted = match m5::admit(&inputs) {
            Ok(admitted) => admitted,
            Err(error) => return Some(error.to_string()),
        };
        let args = m5_args(&root.0, "m5-prepare", "b2");
        m5::config(&args, &inputs, &admitted, "b2", OpenIntent::PrepareFresh)
            .err()
            .map(|error| error.to_string())
    };
    // The signed note matches: lineage 2 is admitted.
    assert_eq!(config_error(&restart_with(json!({}))), None);
    // The note's hash does not match its entry.
    let error = config_error(&restart_with(json!({"note_sha256":"0".repeat(64)}))).unwrap();
    assert!(error.contains("signed note's sha256 differs"), "{error}");
    // The line is not in the note, or lacks the lead's signature.
    let error = config_error(&restart_with(
        json!({"signature_line":"Research lead, another restart"}),
    ))
    .unwrap();
    assert!(error.contains("complete line"), "{error}");
    let error = config_error(&restart_with(json!({"signature_line":"fixture restart"}))).unwrap();
    assert!(error.contains("signature line"), "{error}");
    // A sign-off flag the evidence does not support is refused (signed sign-off
    // lines are covered by m5_q8_flags_must_be_typed_and_match_the_evidence_and_marks).
    let mut flagged = spec.clone();
    let manifest = m5_manifest(&spec, json!({}), &state).replace(
        r#""requires_spread_sign_off":false"#,
        r#""requires_spread_sign_off":true"#,
    );
    flagged["manifest"] = write_pin(&root.0, "M5-MANIFEST-flagged.md", manifest.as_bytes());
    flagged["manifest_prefix_sha256"] = flagged["manifest"]["sha256"].clone();
    let inputs: m5::M5Inputs = serde_json::from_value(flagged).unwrap();
    let admitted = m5::admit(&inputs).unwrap();
    let error = m5::config(
        &m5_args(&root.0, "m5-prepare", "b1"),
        &inputs,
        &admitted,
        "b1",
        OpenIntent::PrepareFresh,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("sign-off flags differ"), "{error}");
}

#[test]
fn m5_q8_flags_must_be_typed_and_match_the_evidence_and_marks() {
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let q8: Value = serde_json::from_str(M5_Q8_S_0_09).unwrap();
    let error_for = |q8: Value, sizing: Value| {
        let manifest = m5_manifest_with(&spec, json!({}), &state, q8, sizing);
        let mut flagged = spec.clone();
        m5_use_manifest(&root.0, &mut flagged, &manifest);
        m5_b1_config_error(&root.0, &flagged)
    };
    assert_eq!(error_for(q8.clone(), json!({})), None);
    // A missing or mistyped flag is a refusal.
    let mut missing = q8.clone();
    missing
        .as_object_mut()
        .unwrap()
        .remove("requires_halt_authorization");
    let error = error_for(missing, json!({})).unwrap();
    assert!(
        error.contains("invalid Q8 record") || error.contains("invalid M5 manifest entry"),
        "{error}"
    );
    let mut mistyped = q8.clone();
    mistyped["requires_spread_sign_off"] = json!("false");
    let error = error_for(mistyped, json!({})).unwrap();
    assert!(
        error.contains("invalid Q8 record") || error.contains("invalid M5 manifest entry"),
        "{error}"
    );
    // 52 of 1,024 halts is above 5%: the flag must say so, and the lead must sign.
    let mut unflagged = q8.clone();
    unflagged["halt_share"] = json!("13/256");
    assert!(error_for(unflagged.clone(), json!({}))
        .unwrap()
        .contains("sign-off flags differ"));
    let mut flagged = unflagged;
    flagged["requires_halt_authorization"] = json!(true);
    assert!(error_for(flagged.clone(), json!({}))
        .unwrap()
        .contains("lead_authorization"));
    let note = write_pin(
        &root.0,
        "entry-5.note.md",
        b"Q8 launch decision.\nResearch lead, proceed with the signed Q8 values\n",
    );
    let signed = json!({"lead_authorization":"Research lead, proceed with the signed Q8 values",
        "note_path":"entry-5.note.md","note_sha256":note["sha256"]});
    assert_eq!(error_for(flagged, signed), None);
    // An undefined spread must carry the sign-off flag.
    let mut undefined = q8.clone();
    for key in ["spread", "f_raw"] {
        undefined[key] = json!("undefined: zero");
    }
    assert!(error_for(undefined, json!({}))
        .unwrap()
        .contains("sign-off flags differ"));
    // Recorded marks that disagree with the sizes are refused.
    let mut moved = q8.clone();
    moved["marks"]["k1"]["read_candidates"] = json!([316]);
    assert!(error_for(moved, json!({}))
        .unwrap()
        .contains("checkpoint marks differ"));
}

#[test]
fn m5_signature_fragments_and_pending_lines_never_authorize() {
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let error_for = |line: &str, note: &[u8]| {
        let note = write_pin(&root.0, "entry-6.note.md", note);
        let mut manifest = m5_manifest(&spec, json!({}), &state);
        append_entry(
            &mut manifest,
            6,
            "restart",
            json!({"lineage":2,"signature_line":line,"note_path":"entry-6.note.md",
                "note_sha256":note["sha256"],"initial_state_sha256":state}),
        );
        let mut restart = spec.clone();
        m5_use_manifest(&root.0, &mut restart, &manifest);
        let inputs: m5::M5Inputs = serde_json::from_value(restart).unwrap();
        let admitted = m5::admit(&inputs).unwrap();
        m5::config(
            &m5_args(&root.0, "m5-prepare", "b2"),
            &inputs,
            &admitted,
            "b2",
            OpenIntent::PrepareFresh,
        )
        .err()
        .map(|error| error.to_string())
    };
    // A fragment of a note line is not the signer's line.
    let error = error_for(
        "Research lead,",
        b"Example signer: Research lead, pending\n",
    )
    .unwrap();
    assert!(error.contains("signature line"), "{error}");
    let error = error_for(
        "Research lead, fixture",
        b"Research lead, fixture restart\n",
    )
    .unwrap();
    assert!(error.contains("complete line"), "{error}");
    // A pending signer line never authorizes, even when the note holds it.
    let error = error_for("Research lead, pending", b"Research lead, pending\n").unwrap();
    assert!(error.contains("signature line"), "{error}");
    assert_eq!(
        error_for(
            "Research lead, fixture restart",
            b"Restart.\r\nResearch lead, fixture restart\r\n"
        ),
        None
    );
}

/// The host-change refusal's advice after its authorized host (PR4: ruling 3,
/// refinements 1 to 3), spelled out here so a wording change fails the tests.
const HOST_CHANGE: &str = "another host takes over only under a lead-signed resume host sidecar whose note binds it as the destination";

#[test]
fn m5_restart_checkpoint_pins_and_hosts_are_strict() {
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let note = write_pin(
        &root.0,
        "entry-6.note.md",
        b"Research lead, fixture restart\n",
    );
    // A present but malformed checkpoint pin is refused, never fresh genesis.
    // A wrong JSON type is refused by the entry's strict schema at admission, a
    // null by canonical rendering, and a malformed string by the lineage plan.
    for pin in [json!(5), json!(null), json!("not-a-sha256")] {
        let mut entry = json!({"lineage":2,"signature_line":"Research lead, fixture restart",
            "note_path":"entry-6.note.md","note_sha256":note["sha256"],
            "initial_state_sha256":state,"initial_checkpoint_sha256":pin});
        entry["lineage"] = json!(2);
        let mut manifest = m5_manifest(&spec, json!({}), &state);
        append_entry(&mut manifest, 6, "restart", entry);
        let mut restart = spec.clone();
        m5_use_manifest(&root.0, &mut restart, &manifest);
        let inputs: m5::M5Inputs = serde_json::from_value(restart).unwrap();
        let error = match m5::admit(&inputs) {
            Err(error) => error.to_string(),
            Ok(admitted) => m5::config(
                &m5_args(&root.0, "m5-prepare", "b2"),
                &inputs,
                &admitted,
                "b2",
                OpenIntent::PrepareFresh,
            )
            .unwrap_err()
            .to_string(),
        };
        assert!(
            error.contains("not a sha256")
                || error.contains("invalid M5 manifest entry")
                || error.contains("canonical entries"),
            "{pin}: {error}"
        );
    }
    // Ruling 3: a restart entry never names a host, for any lineage, lineage 1
    // included, so no host enters a pinned pre-run entry.
    let machine = m5::machine_host().unwrap();
    let mut entry = json!({"signature_line":"Research lead, fixture restart",
        "note_path":"entry-6.note.md","note_sha256":note["sha256"],
        "initial_state_sha256":state,"host":"another-host"});
    for lineage in [1, 2] {
        entry["lineage"] = json!(lineage);
        let mut manifest = m5_manifest(&spec, json!({}), &state);
        append_entry(&mut manifest, 6, "restart", entry.clone());
        let mut restart = spec.clone();
        m5_use_manifest(&root.0, &mut restart, &manifest);
        let inputs: m5::M5Inputs = serde_json::from_value(restart).unwrap();
        let error = m5::admit(&inputs).err().expect("a restart host is refused");
        assert!(
            error
                .to_string()
                .contains("no M5-MANIFEST.md entry may name a host"),
            "lineage {lineage}: {error}"
        );
    }

    // Refinement 3 (PR4): another host takes over only under a lead-signed host
    // sidecar. A resume entry carries no host text; its signed sidecar carries
    // the evidence and names the authorized host.
    let mut manifest = m5_manifest(&spec, json!({}), &state);
    append_entry(
        &mut manifest,
        6,
        "resume",
        json!({"run_id":"m5-train/b1","last_published_update":0,"resume_batch":0}),
    );
    let mut resume_spec = spec.clone();
    m5_use_manifest(&root.0, &mut resume_spec, &manifest);
    let admitted_now = || {
        let inputs: m5::M5Inputs = serde_json::from_value(resume_spec.clone()).unwrap();
        let admitted = m5::admit(&inputs).unwrap();
        (inputs, admitted)
    };
    // The first preparation commits this machine as the lineage's host.
    let plain = root.0.join("plain");
    fs::create_dir_all(&plain).unwrap();
    let (inputs, admitted) = admitted_now();
    assert!(m5::execute(
        &m5_args(&plain, "m5-prepare", "b1"),
        &inputs,
        admitted,
        &Fixture,
        |_| Ok(()),
    )
    .unwrap());
    // Round B2 (Neon finding 1): once the host is committed, the lineage's
    // resume entry 6 needs its sidecar; without one no host is authorized.
    let error = m5::authorized_host(&plain, &admitted_now().1, 1)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("resume entry 6 of lineage 1 needs its signed host sidecar"),
        "{error}"
    );
    assert!(!m5::provisional_host_path(&plain, 1).exists());
    let resume_args = Args::parse(&[
        "m5-run".into(),
        plain.display().to_string(),
        "b1".into(),
        plain.join("m5-inputs").display().to_string(),
        "--threads".into(),
        "1".into(),
        "--resume-entry".into(),
        "6".into(),
        "--records-repository".into(),
        plain.display().to_string(),
    ])
    .unwrap();
    let resume_error = || {
        let (inputs, admitted) = admitted_now();
        m5_unchanged(&plain, || {
            m5::execute(&resume_args, &inputs, admitted, &Fixture, |_| Ok(()))
        })
        .unwrap_err()
        .to_string()
    };
    // A signed sidecar naming the recorded host passes every host check (and
    // stops later, at the missing training_run entry).
    write_host_sidecar(&root.0, 6, &machine, true);
    assert_eq!(
        m5::authorized_host(&plain, &admitted_now().1, 1)
            .unwrap()
            .as_deref(),
        Some(machine.as_str())
    );
    let error = resume_error();
    assert!(error.contains("missing training_run entry"), "{error}");
    // PR4: a signed sidecar naming another host makes that host the lineage's
    // authorized host, so this machine is refused, naming the replacement.
    write_host_sidecar(&root.0, 6, "replacement-host", true);
    let error = resume_error();
    assert!(
        error.contains("authorized host is replacement-host"),
        "{error}"
    );
    // Unsigned, or absent, the sidecar is refused before the driver.
    write_host_sidecar(&root.0, 6, &machine, false);
    assert!(resume_error().contains("signature line"));
    fs::remove_file(m5::host_sidecar_path(&root.0, 6)).unwrap();
    assert!(resume_error().contains("needs its signed host sidecar"));
    // A resume entry that names a host, or carries host-loss text, is refused.
    for extra in [
        json!({"host":"another-host"}),
        json!({"host_loss_evidence":"node-a rebooted"}),
    ] {
        let mut entry = json!({"run_id":"m5-train/b1","last_published_update":0,"resume_batch":0});
        for (key, value) in extra.as_object().unwrap() {
            entry[key] = value.clone();
        }
        let mut hosted = m5_manifest(&spec, json!({}), &state);
        append_entry(&mut hosted, 6, "resume", entry);
        let mut hosted_spec = spec.clone();
        m5_use_manifest(&root.0, &mut hosted_spec, &hosted);
        let inputs: m5::M5Inputs = serde_json::from_value(hosted_spec).unwrap();
        let error = m5::admit(&inputs).err().unwrap().to_string();
        assert!(
            error.contains("may name a host") || error.contains("no host or free text"),
            "{extra}: {error}"
        );
    }
    // A lineage committed to another host refuses this machine and creates
    // nothing (resume entry 6 has a signed sidecar again, for that host).
    write_host_sidecar(&root.0, 6, "another-host", true);
    let elsewhere = root.0.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    assert_eq!(
        m5::record_prepare_host(&elsewhere, 1, "another-host").unwrap(),
        "another-host"
    );
    let (inputs, admitted) = admitted_now();
    let error = m5_unchanged(&elsewhere, || {
        m5::execute(
            &m5_args(&elsewhere, "m5-prepare", "b1"),
            &inputs,
            admitted,
            &Fixture,
            |_| Ok(()),
        )
    })
    .unwrap_err()
    .to_string();
    // Round 16 finding 1: a lineage committed to another host is a host
    // change, refused as such (never "clear and rerun" on this machine).
    assert!(error.contains(HOST_CHANGE), "{error}");
    assert!(!error.contains("clear"), "{error}");
    assert!(!elsewhere.join("b1").exists());
}

/// `deck_signal_summary.q8_sizing(0.2, observed=1024, halted=0).to_record()`.
const M5_Q8_S_0_20: &str = r#"{"spread":"3602879701896397/18014398509481984","f_raw":"81129638414606681695789005144064/324518553658426762811953039540225","f":"1/2","b1_updates":64,"k1_updates":128,"switch_update":192,"k2_updates":256,"b1_dose_step":16,"k1_dose_step":32,"halt_share":"0","requires_spread_sign_off":false,"requires_halt_authorization":false,"marks":{"b1":{"dose_reads":[16,32,48,64],"owner_views":[64],"read_candidates":[]},"k1":{"dose_reads":[32,64,96,128],"owner_views":[64,128],"read_candidates":[128]},"k2":{"dose_reads":[64,128,192,256],"owner_views":[128,256],"read_candidates":[256]}}}"#;

#[test]
fn m5_q8_factor_must_follow_the_exact_spread() {
    // Finding 2: only f_raw changes, to "4"; clamping 4 would need U_B1 = 512, so
    // the 159-update B1 plan is refused.
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let mut q8: Value = serde_json::from_str(M5_Q8_S_0_09).unwrap();
    q8["f_raw"] = json!("4");
    let manifest = m5_manifest_with(&spec, json!({}), &state, q8, json!({}));
    let mut altered = spec.clone();
    m5_use_manifest(&root.0, &mut altered, &manifest);
    let error = m5_b1_config_error(&root.0, &altered).unwrap();
    assert!(error.contains("exact spread"), "{error}");
    // The floor: Python's record at s = 0.2 has f_raw just below 1/4 and f = 1/2.
    let floor: Value = serde_json::from_str(M5_Q8_S_0_20).unwrap();
    let manifest = m5_manifest_with(&spec, json!({}), &state, floor, json!({}));
    let mut floored = spec.clone();
    m5_use_manifest(&root.0, &mut floored, &manifest);
    assert_eq!(m5_b1_config_error(&root.0, &floored), None);
}

#[test]
fn m5_shakedown_checkpoint_zero_never_seeds_an_m5_lineage() {
    // Finding 5: a D8 checkpoint 0 with matching metadata carries no m5-train
    // namespace, so an M5 restart refuses it.
    let d8_root = Scratch::new();
    let (args, d8, _) = fixture(&d8_root.0);
    fs::write(&args.inputs, d8.to_string()).unwrap();
    assert!(launch(&args).unwrap());
    let checkpoint = d8_root.0.join("b1/initial/checkpoint.json");
    let stored: Value = serde_json::from_slice(&fs::read(&checkpoint).unwrap()).unwrap();
    assert_eq!(stored["run"], "b1");
    assert!(stored.get("namespace").is_none());

    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let checkpoint_pin = pinned(&checkpoint);
    let state = stored["state_sha256"].as_str().unwrap().to_owned();
    let note = write_pin(
        &root.0,
        "entry-6.note.md",
        b"Research lead, fixture restart\n",
    );
    let mut manifest = m5_manifest(
        &spec,
        json!({}),
        spec["initial_state_sha256"].as_str().unwrap(),
    );
    append_entry(
        &mut manifest,
        6,
        "restart",
        json!({"lineage":2,"signature_line":"Research lead, fixture restart",
            "note_path":"entry-6.note.md","note_sha256":note["sha256"],
            "initial_state_sha256":state,"initial_checkpoint_sha256":checkpoint_pin["sha256"]}),
    );
    let mut restart = spec.clone();
    m5_use_manifest(&root.0, &mut restart, &manifest);
    restart["initial_state_sha256"] = json!(state);
    restart["initial_checkpoint"] = checkpoint_pin;
    let error = m5_launch(&m5_args(&root.0, "m5-prepare", "b2"), &restart)
        .unwrap_err()
        .to_string();
    assert!(error.contains("earlier m5-train b<n> lineage"), "{error}");
    assert!(!root.0.join("b2/run.json").exists());
}

#[test]
fn m5_pending_is_refused_only_as_a_whole_word() {
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let error_for = |line: &str| {
        let note = write_pin(&root.0, "entry-6.note.md", format!("{line}\n").as_bytes());
        let mut manifest = m5_manifest(&spec, json!({}), &state);
        append_entry(
            &mut manifest,
            6,
            "restart",
            json!({"lineage":2,"signature_line":line,"note_path":"entry-6.note.md",
                "note_sha256":note["sha256"],"initial_state_sha256":state}),
        );
        let mut restart = spec.clone();
        m5_use_manifest(&root.0, &mut restart, &manifest);
        let inputs: m5::M5Inputs = serde_json::from_value(restart).unwrap();
        let admitted = m5::admit(&inputs).unwrap();
        m5::config(
            &m5_args(&root.0, "m5-prepare", "b2"),
            &inputs,
            &admitted,
            "b2",
            OpenIntent::PrepareFresh,
        )
        .err()
        .map(|error| error.to_string())
    };
    assert_eq!(
        error_for("Research lead, approved after suspending the prior run"),
        None
    );
    assert!(error_for("Research lead, PENDING review")
        .unwrap()
        .contains("signature line"));
}

#[test]
fn m5_hostname_is_in_no_pinned_or_hashed_bytes() {
    // Ruling 3: a fresh preparation records the runtime host only in the timing
    // area; the manifest, inputs, run.json and every other run file omit it.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_launch(&args, &spec).unwrap();
    let machine = m5::machine_host().unwrap();
    let contains = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .to_ascii_lowercase()
            .contains(&machine.to_ascii_lowercase())
    };
    for key in [
        "manifest",
        "build_record",
        "pilot_config",
        "fence",
        "read_plan",
    ] {
        let path = PathBuf::from(spec[key]["path"].as_str().unwrap());
        assert!(!contains(&fs::read(&path).unwrap()), "{key}");
    }
    for key in ["summary", "manifest", "authorization"] {
        let path = PathBuf::from(spec["baseline"][key].as_str().unwrap());
        assert!(!contains(&fs::read(&path).unwrap()), "baseline {key}");
    }
    fn visit(directory: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name != "timing") {
                    visit(&path, found);
                }
            } else {
                found.push(path);
            }
        }
    }
    let mut files = Vec::new();
    visit(&root.0.join("b1"), &mut files);
    assert!(files.iter().any(|path| path.ends_with("run.json")));
    for path in files {
        // Round 23 (class B): an unreadable artifact fails the test, by path.
        let bytes = fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert!(!contains(&bytes), "{}", path.display());
    }
    let record: Value =
        serde_json::from_slice(&fs::read(root.0.join("m5-timing/prepare-host-b1.json")).unwrap())
            .unwrap();
    assert_eq!(record["host"], json!(machine));
    assert_eq!(record["run_id"], "m5-train/b1");
}

#[test]
fn m5_interrupted_first_preparation_retries_on_any_host() {
    // Refinement 3: a crash before the commit leaves only a provisional record,
    // which never binds: a rerun on any host prepares and commits its own host.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let machine = m5::machine_host().unwrap();
    m5::write_provisional_host(&root.0, 1, "another-host").unwrap();
    assert!(m5::provisional_host_path(&root.0, 1).is_file());
    assert_eq!(m5_authorized(&root.0, &spec, 1), None);
    let prepared = m5_launch(&args, &spec).unwrap().pop().unwrap();
    assert_eq!(prepared["status"], "prepared");
    assert_eq!(
        m5_authorized(&root.0, &spec, 1).as_deref(),
        Some(machine.as_str())
    );
    assert!(!m5::provisional_host_path(&root.0, 1).exists());
    // A committed record naming another host binds the lineage to that host.
    let other = Scratch::new();
    let (args, spec) = m5_fixture(&other.0);
    assert_eq!(
        m5::record_prepare_host(&other.0, 1, "another-host").unwrap(),
        "another-host"
    );
    let error = m5_launch(&args, &spec).unwrap_err().to_string();
    assert!(error.contains(HOST_CHANGE), "{error}");
    assert!(!other.0.join("b1").exists());
}

#[test]
fn m5_refused_first_preparation_records_no_host() {
    // Finding 4: the host record is written only after the read-only checks.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let record = m5::prepare_host_path(&root.0, 1);
    let mut wrong_prefix = spec.clone();
    wrong_prefix["manifest_prefix_sha256"] = json!("0".repeat(64));
    assert!(m5_launch(&args, &wrong_prefix).is_err());
    assert!(!record.exists());
    let mut wrong_state = spec.clone();
    m5_write_manifest(&root.0, &mut wrong_state, json!({}), &"ab".repeat(32));
    assert!(m5_launch(&args, &wrong_state)
        .unwrap_err()
        .to_string()
        .contains("state sha256 mismatch"));
    assert!(!record.exists());
    assert!(!root.0.join("b1").exists());
    // A link at B1 (here to a missing directory) is refused, typed, by the B1
    // classifier before anything is written (refinement 6).
    let b1 = root.0.join("b1");
    dangling_directory_link(&b1);
    m5::TEST_MACHINE_HOST.with(|host| *host.borrow_mut() = Some("host-a".to_owned()));
    let error = m5_launch(&args, &spec).unwrap_err();
    assert_eq!(m5_refusal(error.as_ref()).0, m5::Recovery::LeadClears);
    assert!(!record.exists());
    assert!(!m5::provisional_host_path(&root.0, 1).exists());
    remove_directory_link(&b1);
    // A later attempt on another host then prepares and commits that host.
    m5::TEST_MACHINE_HOST.with(|host| *host.borrow_mut() = Some("host-b".to_owned()));
    let prepared = m5_launch(&args, &spec).unwrap().pop().unwrap();
    assert_eq!(prepared["status"], "prepared");
    let stored: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    assert_eq!(stored["host"], "host-b");
    m5::TEST_MACHINE_HOST.with(|host| *host.borrow_mut() = None);
}

#[test]
fn m5_concurrent_first_preparations_have_one_winner() {
    // Finding 4: first writer wins; a record is never replaced.
    for _ in 0..8 {
        let root = Scratch::new();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let handles: Vec<_> = ["host-a", "host-b"]
            .into_iter()
            .map(|host| {
                let (root, barrier) = (root.0.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    (host, m5::record_prepare_host(&root, 1, host).unwrap())
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let winners: Vec<_> = results
            .iter()
            .filter(|(host, recorded)| host == recorded)
            .collect();
        assert_eq!(winners.len(), 1, "{results:?}");
        assert!(results.iter().all(|(_, recorded)| recorded == winners[0].0));
        let stored: Value =
            serde_json::from_slice(&fs::read(m5::prepare_host_path(&root.0, 1)).unwrap()).unwrap();
        assert_eq!(stored["host"], json!(winners[0].0));
    }
}

/// A signed or unsigned host sidecar for resume entry `seq`, with its note.
fn write_host_sidecar(manifest_dir: &Path, seq: u64, host: &str, signed: bool) {
    let line = "Research lead, resume on the recorded host";
    let note = write_pin(
        manifest_dir,
        &format!("resume-{seq}.note.md"),
        format!("Host claim renewed.\nDestination host: {host}\n{line}\n").as_bytes(),
    );
    let mut sidecar = json!({"schema":"mtg-kernel-m5-resume-host/v1","entry_seq":seq,
        "host":host,"host_loss_evidence":"the claim lapsed and was renewed"});
    if signed {
        sidecar["signature_line"] = json!(line);
        sidecar["note_path"] = json!(format!("resume-{seq}.note.md"));
        sidecar["note_sha256"] = note["sha256"].clone();
    }
    fs::write(
        m5::host_sidecar_path(manifest_dir, seq),
        sidecar.to_string(),
    )
    .unwrap();
}

/// Makes `link` a directory link to a missing directory, so creating anything
/// inside it fails while `link` itself reads as absent.
fn dangling_directory_link(link: &Path) {
    let target = link.with_extension("missing-target");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, link).unwrap();
    #[cfg(windows)]
    {
        fs::create_dir(&target).unwrap();
        // cmd reads a forward slash as a switch, so pass backslash paths.
        let native = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(native(link))
            .arg(native(&target))
            .output()
            .unwrap();
        assert!(status.status.success(), "{status:?}");
        fs::remove_dir(&target).unwrap();
    }
    assert!(!link.try_exists().unwrap());
}

fn remove_directory_link(link: &Path) {
    #[cfg(unix)]
    fs::remove_file(link).unwrap();
    #[cfg(windows)]
    fs::remove_dir(link).unwrap();
}

#[test]
fn m5_manifest_with_prose_or_host_filename_is_refused() {
    // Refinement 3: the pinned bytes are the canonical entries only, and files
    // are pinned by fixed roles, so no host text can enter them.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let manifest = m5_manifest(&spec, json!({}), &state);
    let refused = |bytes: String| {
        let mut altered = spec.clone();
        m5_use_manifest(&root.0, &mut altered, &bytes);
        let error = m5_launch(&args, &altered).unwrap_err().to_string();
        assert!(!root.0.join("b1").exists());
        error
    };
    // Rebuild the same entries with valid prefix digests around added prose.
    let rebuild = |header: &str, between: &str| {
        let mut out = header.to_owned();
        for (index, entry) in shakedown_entry_values(manifest.as_bytes())
            .unwrap()
            .into_iter()
            .enumerate()
        {
            if index == 2 {
                out.push_str(between);
            }
            let kind = entry["kind"].as_str().unwrap().to_owned();
            append_entry(&mut out, index + 1, &kind, entry);
        }
        out
    };
    assert_eq!(rebuild("", ""), manifest);
    let error = refused(rebuild("# Moved to node-a\n\n", ""));
    assert!(error.contains("no prose"), "{error}");
    let error = refused(rebuild("", "node-a was rebooted\n"));
    assert!(error.contains("no prose"), "{error}");
    let mut evidence = manifest.clone();
    append_entry(
        &mut evidence,
        6,
        "resume",
        json!({"run_id":"m5-train/b1","last_published_update":0,"resume_batch":0,
            "files":{"node-a-boot-log.txt":"aa".repeat(32)}}),
    );
    let error = refused(evidence);
    assert!(error.contains("fixed roles"), "{error}");
    // Untouched, the canonical manifest is admitted.
    assert!(m5_launch(&args, &spec).is_ok());
}

#[test]
fn m5_stage_exclusive_never_truncates_a_leftover_name() {
    // Finding 5: a staging name left by a crash may be a link to a published
    // record; staging creates its files exclusively and skips such a name.
    let root = Scratch::new();
    let published = root.0.join("record.json");
    fs::write(&published, b"published").unwrap();
    let leftover = root.0.join(".stage-leftover.tmp");
    fs::hard_link(&published, &leftover).unwrap();
    let staged = m5::stage_exclusive(
        &root.0,
        [
            ".stage-leftover.tmp".to_owned(),
            ".stage-fresh.tmp".to_owned(),
        ],
        b"new",
    )
    .unwrap();
    assert_eq!(staged, root.0.join(".stage-fresh.tmp"));
    assert_eq!(fs::read(&published).unwrap(), b"published");
    assert_eq!(fs::read(&staged).unwrap(), b"new");
}

#[test]
fn m5_resume_receipts_through_admission_on_two_hosts_match() {
    // Coverage: two lineages, each first prepared on its own host and resumed
    // through the launcher's sidecar admission with its own proof. The real
    // receipts, run.json and manifests are byte-identical; only sidecars differ.
    let mut results = Vec::new();
    for host in ["host-a", "host-b"] {
        m5::TEST_MACHINE_HOST.with(|machine| *machine.borrow_mut() = Some(host.to_owned()));
        let root = Scratch::new();
        // PR3: m5-run plays P1 only through its certified export.
        let (args, mut spec) = d9_tests::m5_certified_fixture(&root.0);
        let prepared = m5_launch(&args, &spec).unwrap().pop().unwrap();
        // The records repository: the manifest at its fixed path on the lead branch.
        let repo = root.0.join("records");
        fs::create_dir_all(&repo).unwrap();
        fixture_git(&repo, &["init", "-q", "-b", "lead"]);
        let relative = "LANES/lead/reviews/cube-briefs-20261122/decl-20261124/d11/M5-MANIFEST.md";
        let path = repo.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut manifest = fs::read_to_string(spec["manifest"]["path"].as_str().unwrap()).unwrap();
        append_entry(
            &mut manifest,
            6,
            "training_run",
            json!({"run_id":"m5-train/b1","tripwire":prepared["tripwire"],
                "files":{"run.json":prepared["run_json_sha256"]}}),
        );
        fs::write(&path, &manifest).unwrap();
        fixture_git(&repo, &["add", "--", relative]);
        fixture_git(&repo, &["commit", "-qm", "Pin b1"]);
        append_entry(
            &mut manifest,
            7,
            "resume",
            json!({"run_id":"m5-train/b1","last_published_update":0,"resume_batch":0}),
        );
        // PR4 round A3 item 4: B1 opens, resumed too, only on Gate 4's pin and its
        // evidence (appended last, so the entries above keep their numbers).
        a3_tests::append_panel_pin(&root.0, &mut manifest, "v1");
        fs::write(&path, &manifest).unwrap();
        fixture_git(&repo, &["add", "--", relative]);
        fixture_git(&repo, &["commit", "-qm", "Record the claim renewal"]);
        write_host_sidecar(path.parent().unwrap(), 7, host, true);
        spec["manifest"] = pinned(&path);
        fs::write(root.0.join("b1/runner-active.json"), b"null\n").unwrap();
        let resume_args = Args::parse(&[
            "m5-run".into(),
            root.0.display().to_string(),
            "b1".into(),
            root.0.join("m5-inputs").display().to_string(),
            "--threads".into(),
            "1".into(),
            "--resume-entry".into(),
            "7".into(),
            "--records-repository".into(),
            repo.display().to_string(),
        ])
        .unwrap();
        // The receipt is published when the driver opens. P1 then plays only
        // through its certified export, in a supervised D9 worker (PR3). PR4:
        // the worker is a stable scripted one that answers ready and exits 41
        // in its first game, so the run ends on that process-death stop and
        // never relies on how libtest answers the worker flag.
        pr4_tests::use_scripted_d9_worker(&spec, "die-in-game");
        let receipts = m5_launch_writes(&resume_args, &spec).unwrap();
        pr4_tests::clear_scripted_d9_worker();
        let exit = receipts.last().unwrap();
        assert_eq!(exit["event"], "exit", "{exit}");
        assert_eq!(exit["stop_kind"], "process_death", "{exit}");
        let death = fs::read_to_string(root.0.join("b1/stops/stop-0000.error.txt")).unwrap();
        assert_eq!(worker::failure_exit_code(&death), Some(41), "{death}");
        let receipt = fs::read(root.0.join("b1/resumes/entry-00000000000000000007.json")).unwrap();
        assert!(!String::from_utf8_lossy(&receipt).contains(host));
        results.push((
            sha256_hex(&receipt),
            sha256_hex(&fs::read(root.0.join("b1/run.json")).unwrap()),
            sha256_hex(manifest.as_bytes()),
        ));
    }
    m5::TEST_MACHINE_HOST.with(|machine| *machine.borrow_mut() = None);
    assert_eq!(results[0], results[1]);
}

#[test]
fn m5_hashed_text_never_names_this_runs_host() {
    // Refinement 4: entry fields, signature lines and digest-bound notes must not
    // name this machine or the authorized host; other host names are author text.
    m5::TEST_MACHINE_HOST.with(|host| *host.borrow_mut() = Some("host-q7".to_owned()));
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let config_error = |line: &str, note_text: &str, note_path: &str| -> Option<String> {
        let note = write_pin(&root.0, "entry-6.note.md", note_text.as_bytes());
        let mut manifest = m5_manifest(&spec, json!({}), &state);
        append_entry(
            &mut manifest,
            6,
            "restart",
            json!({"lineage":2,"signature_line":line,"note_path":note_path,
                "note_sha256":note["sha256"],"initial_state_sha256":state}),
        );
        let mut restart = spec.clone();
        m5_use_manifest(&root.0, &mut restart, &manifest);
        let inputs: m5::M5Inputs = serde_json::from_value(restart).unwrap();
        let admitted = match m5::admit(&inputs) {
            Ok(admitted) => admitted,
            Err(error) => return Some(error.to_string()),
        };
        m5::config(
            &m5_args(&root.0, "m5-prepare", "b2"),
            &inputs,
            &admitted,
            "b2",
            OpenIntent::PrepareFresh,
        )
        .err()
        .map(|error| error.to_string())
    };
    // A signature line naming this machine, in any case, is refused.
    let line = "Research lead, restart on HOST-Q7";
    let error = config_error(line, &format!("{line}\n"), "entry-6.note.md").unwrap();
    assert!(error.contains("names this run's host"), "{error}");
    // So is a bound note naming it, even when the line does not.
    let line = "Research lead, fixture restart";
    let error = config_error(
        line,
        &format!("Moved from host-q7.\n{line}\n"),
        "entry-6.note.md",
    )
    .unwrap();
    assert!(error.contains("names this run's host"), "{error}");
    // Other host names in author text are accepted.
    let line = "Research lead, restart after node-z failed";
    assert_eq!(
        config_error(
            line,
            &format!("node-z lost power.\n{line}\n"),
            "entry-6.note.md"
        ),
        None
    );
    // A note under a free file name is refused.
    let error = config_error(line, &format!("{line}\n"), "restart-notes.md").unwrap();
    assert!(error.contains("must name its note"), "{error}");
    // The authorized host's name is refused as well.
    assert_eq!(
        m5::record_prepare_host(&root.0, 2, "host-r9").unwrap(),
        "host-r9"
    );
    let line = "Research lead, restart on host-r9";
    let error = config_error(line, &format!("{line}\n"), "entry-6.note.md").unwrap();
    assert!(error.contains("names this run's host"), "{error}");
    m5::TEST_MACHINE_HOST.with(|host| *host.borrow_mut() = None);
}

/// The fixture manifest rebuilt entry by entry with valid prefix digests, with
/// `change` applied to entry `target` (1-based) first.
fn m5_rebuilt(manifest: &str, target: usize, change: impl Fn(&mut Value)) -> String {
    let mut out = String::new();
    for (index, mut entry) in shakedown_entry_values(manifest.as_bytes())
        .unwrap()
        .into_iter()
        .enumerate()
    {
        if index + 1 == target {
            change(&mut entry);
        }
        let kind = entry["kind"].as_str().unwrap().to_owned();
        append_entry(&mut out, index + 1, &kind, entry);
    }
    out
}

#[test]
fn m5_unknown_entry_fields_are_refused_for_every_kind() {
    // Class 4: every entry decodes with its kind's deny_unknown_fields schema,
    // and only known fields are rendered, so an extra field anywhere is refused.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let mut manifest = m5_manifest(&spec, json!({}), &state);
    let note = write_pin(
        &root.0,
        "entry-6.note.md",
        b"Research lead, fixture restart\n",
    );
    append_entry(
        &mut manifest,
        6,
        "restart",
        json!({"lineage":2,"signature_line":"Research lead, fixture restart",
            "note_path":"entry-6.note.md","note_sha256":note["sha256"],"initial_state_sha256":state}),
    );
    append_entry(
        &mut manifest,
        7,
        "resume",
        json!({"run_id":"m5-train/b1","last_published_update":0,"resume_batch":0}),
    );
    let mut clean = spec.clone();
    m5_use_manifest(&root.0, &mut clean, &manifest);
    assert!(m5::admit(&serde_json::from_value(clean).unwrap()).is_ok());
    for (target, kind) in (1..=7).zip([
        "d11_signed",
        "m5_build",
        "m5_census",
        "m5_pilot",
        "m5_sizing",
        "restart",
        "resume",
    ]) {
        let altered = m5_rebuilt(&manifest, target, |entry| {
            entry["comment"] = json!("moved from node-a");
        });
        let error =
            mtg_kernel::cube_training_driver_v1::verify_m5_manifest_bytes(altered.as_bytes())
                .unwrap_err()
                .to_string();
        assert!(error.contains("unknown field"), "{kind}: {error}");
        let mut spec_altered = spec.clone();
        m5_use_manifest(&root.0, &mut spec_altered, &altered);
        assert!(m5_launch(&args, &spec_altered).is_err(), "{kind}");
    }
    // A nested schema too: an extra field inside the sizing entry's Q8 record.
    let altered = m5_rebuilt(&manifest, 5, |entry| {
        entry["q8"]["note"] = json!("x");
    });
    assert!(
        mtg_kernel::cube_training_driver_v1::verify_m5_manifest_bytes(altered.as_bytes()).is_err()
    );
    assert!(!root.0.join("b1").exists());
}

#[test]
fn m5_bound_notes_are_read_once_and_must_match_their_digest() {
    // Class 1: every note a hashed entry binds, selected lineage or not, is read
    // once, digest-checked and host-scanned at admission; absent or mismatched
    // notes are refused.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let with_restart = |lineage: u64, note_sha256: &Value| {
        let mut manifest = m5_manifest(&spec, json!({}), &state);
        append_entry(
            &mut manifest,
            6,
            "restart",
            json!({"lineage":lineage,"signature_line":"Research lead, fixture restart",
                "note_path":"entry-6.note.md","note_sha256":note_sha256,
                "initial_state_sha256":state}),
        );
        let mut restart = spec.clone();
        m5_use_manifest(&root.0, &mut restart, &manifest);
        restart
    };
    // Lineage 3 is not the one being prepared, yet its note is still checked.
    let pinned_note = json!(sha256_hex(b"Research lead, fixture restart\n"));
    let absent = m5_launch(&args, &with_restart(3, &pinned_note))
        .unwrap_err()
        .to_string();
    assert!(absent.contains("is absent"), "{absent}");
    // A clean substitute under the fixed name does not match the pinned digest.
    write_pin(&root.0, "entry-6.note.md", b"Research lead, substitute\n");
    let mismatched = m5_launch(&args, &with_restart(3, &pinned_note))
        .unwrap_err()
        .to_string();
    assert!(mismatched.contains("sha256 differs"), "{mismatched}");
    assert!(!root.0.join("b1").exists());
    // The matching note is admitted, and b1 prepares.
    write_pin(
        &root.0,
        "entry-6.note.md",
        b"Research lead, fixture restart\n",
    );
    let prepared = m5_launch(&args, &with_restart(3, &pinned_note)).unwrap();
    assert_eq!(prepared.last().unwrap()["status"], "prepared");
}

#[test]
fn m5_author_strings_naming_this_host_are_refused_before_any_write() {
    // Class 2: the build profile reaches run.json, so it takes a closed format,
    // and every pinned input is scanned for this machine's name on its one read.
    m5::TEST_MACHINE_HOST.with(|host| *host.borrow_mut() = Some("host-q7".to_owned()));
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let with_profile = |profile: &str| {
        let mut build: Value = serde_json::from_slice(
            &fs::read(spec["build_record"]["path"].as_str().unwrap()).unwrap(),
        )
        .unwrap();
        build["profile"] = json!(profile);
        let mut altered = spec.clone();
        altered["build_record"] = write_pin(
            &root.0,
            &format!("build-record-{}.json", sha256_hex(profile.as_bytes())),
            build.to_string().as_bytes(),
        );
        let manifest = m5_manifest(&altered, json!({}), &state);
        m5_use_manifest(&root.0, &mut altered, &manifest);
        m5_launch(&args, &altered).unwrap_err().to_string()
    };
    let error = with_profile("release-HOST-Q7");
    assert!(error.contains("names this run's host"), "{error}");
    let error = with_profile("release profile/2");
    assert!(error.contains("build profile"), "{error}");
    // A census authorization naming this machine is refused too.
    let mut census = spec.clone();
    fs::write(
        census["baseline"]["authorization"].as_str().unwrap(),
        b"Research lead, authorized on host-q7",
    )
    .unwrap();
    let authorization = pinned(&PathBuf::from(
        census["baseline"]["authorization"].as_str().unwrap(),
    ));
    census["baseline"]["pin"]["authorization_sha256"] = authorization["sha256"].clone();
    let manifest = m5_manifest(&census, json!({}), &state);
    m5_use_manifest(&root.0, &mut census, &manifest);
    let error = m5_launch(&args, &census).unwrap_err().to_string();
    assert!(
        error.contains("names this run's host") || error.contains("authorization"),
        "{error}"
    );
    assert!(!root.0.join("b1").exists());
    m5::TEST_MACHINE_HOST.with(|host| *host.borrow_mut() = None);
}

fn m5_set_host(host: Option<&str>) {
    m5::TEST_MACHINE_HOST.with(|machine| *machine.borrow_mut() = host.map(str::to_owned));
}

/// Removes everything in `b1` except what the driver writes before run.json.
fn m5_keep_pre_run_json_files(b1: &Path) {
    for entry in fs::read_dir(b1).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !matches!(name.as_str(), "runner.lock" | "pending" | "updates") {
            if path.is_dir() {
                fs::remove_dir_all(&path).unwrap();
            } else {
                fs::remove_file(&path).unwrap();
            }
        }
    }
}

/// Every file under `dir` with its bytes, every directory, and every link (by
/// its target, not followed), by relative path, except the entry at exactly
/// `skip`, which is neither listed nor opened (a directory there is still
/// walked).
fn m5_tree(dir: &Path, skip: &Path) -> std::collections::BTreeMap<String, Option<Vec<u8>>> {
    let mut tree = std::collections::BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let name = path
                .strip_prefix(dir)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let kind = entry.file_type().unwrap();
            if path.as_path() == skip {
                if kind.is_dir() {
                    stack.push(path);
                }
                continue;
            }
            if kind.is_symlink() {
                let target = fs::read_link(&path).unwrap_or_default();
                tree.insert(
                    name,
                    Some(format!("link:{}", target.display()).into_bytes()),
                );
            } else if kind.is_dir() {
                tree.insert(name, None);
                stack.push(path);
            } else {
                tree.insert(name, Some(fs::read(&path).unwrap()));
            }
        }
    }
    tree
}

fn m5_refusal(error: &(dyn std::error::Error + 'static)) -> (m5::Recovery, Option<String>) {
    // PR5 round 3: a K2 prerequisite's refusal and a pause carry their typed
    // refusal too; a failure prints a fixed label, never the error.
    let typed = error
        .downcast_ref::<m5::InterruptedPreparation>()
        .or_else(|| {
            error
                .downcast_ref::<m5::PrerequisiteFailure>()
                .map(|failure| &failure.refusal)
        })
        .or_else(|| error.downcast_ref::<m5::K2Paused>().map(|paused| &paused.0))
        .expect("a typed refusal");
    (typed.recovery, typed.host.clone())
}

#[test]
fn m5_first_preparation_states_follow_the_table() {
    // Refinement 7: B1 preparation starts only from an empty lineage. A crash
    // after any write that left b1 (partial, published, with a runner marker,
    // or committed) is refused, typed, on every host, and nothing changes; the
    // lead's recovery (clear b1 and the host records, rerun) reproduces the
    // same receipt. A lock or a provisional record alone never binds.
    use m5::Recovery::{AuthorizedElsewhere, LeadClears};
    for step in [
        "lock",
        "provisional",
        "runner.lock",
        "run.json",
        "runner marker",
        "driver closed",
        "host commit",
    ] {
        let root = Scratch::new();
        let (args, spec) = m5_fixture(&root.0);
        m5_set_host(Some("host-a"));
        let first = m5_launch(&args, &spec).unwrap().pop().unwrap();
        let b1 = root.0.join("b1");
        let committed = m5::prepare_host_path(&root.0, 1);
        let provisional = m5::provisional_host_path(&root.0, 1);
        let uncommit = || fs::rename(&committed, &provisional).unwrap();
        // Rewind the disk to a crash right after `step`.
        match step {
            "lock" => {
                fs::remove_dir_all(&b1).unwrap();
                fs::remove_file(&committed).unwrap();
            }
            "provisional" => {
                fs::remove_dir_all(&b1).unwrap();
                uncommit();
            }
            "runner.lock" => {
                uncommit();
                m5_keep_pre_run_json_files(&b1);
            }
            "run.json" => {
                uncommit();
                fs::remove_dir_all(b1.join("initial")).unwrap();
            }
            "runner marker" => {
                uncommit();
                fs::write(b1.join("runner-active.json"), b"null\n").unwrap();
            }
            "driver closed" => uncommit(),
            _ => {}
        }
        if matches!(step, "lock" | "provisional") {
            // Nothing binds: another host prepares, discarding the provisional record.
            m5_set_host(Some("host-b"));
            let again = m5_launch(&args, &spec).unwrap().pop().unwrap();
            assert_eq!(again["run_json_sha256"], first["run_json_sha256"], "{step}");
            assert_eq!(m5_authorized(&root.0, &spec, 1).as_deref(), Some("host-b"));
            assert!(!provisional.exists(), "{step}");
            continue;
        }
        // Refused on every host, every time, with the root unchanged (m5_launch
        // asserts it). Once host-a's record is committed, host-b is refused as
        // a host change and never told to clear, which would rebind the lineage
        // (round 16 finding 1).
        let committed_step = step == "host commit";
        for host in ["host-a", "host-b", "host-a"] {
            m5_set_host(Some(host));
            let error = m5_launch(&args, &spec).unwrap_err();
            let expected = if committed_step && host == "host-b" {
                AuthorizedElsewhere
            } else {
                LeadClears
            };
            assert_eq!(
                m5_refusal(error.as_ref()),
                (expected, Some("host-a".to_owned())),
                "{step} on {host}"
            );
            let advice = error.to_string();
            if expected == AuthorizedElsewhere {
                assert!(advice.contains(HOST_CHANGE), "{step}: {advice}");
                assert!(!advice.contains("clear"), "{step}: {advice}");
            } else {
                assert!(
                    advice.contains("have the lead clear b1 and B1's host records"),
                    "{step}: {advice}"
                );
            }
        }
        // Follow host-b's advice. On the committed lineage it names no clearing,
        // so a rerun on host-b stays a refused host change, and only the lead on
        // host-a recovers. Uncommitted, host-b's advice (clear b1 and B1's host
        // records, rerun) prepares on host-b: that lineage never bound.
        let rerun_host = if committed_step {
            m5_set_host(Some("host-b"));
            let error = m5_launch(&args, &spec).unwrap_err();
            assert_eq!(m5_refusal(error.as_ref()).0, AuthorizedElsewhere, "{step}");
            "host-a"
        } else {
            "host-b"
        };
        fs::remove_dir_all(&b1).unwrap();
        for record in [&committed, &provisional] {
            if record.exists() {
                fs::remove_file(record).unwrap();
            }
        }
        m5_set_host(Some(rerun_host));
        let again = m5_launch(&args, &spec).unwrap().pop().unwrap();
        assert_eq!(
            m5_authorized(&root.0, &spec, 1).as_deref(),
            Some(rerun_host),
            "{step}"
        );
        for key in [
            "run_json_sha256",
            "checkpoint_state_sha256",
            "prefix_sha256",
        ] {
            assert_eq!(again[key], first[key], "{step} {key}");
        }
    }
    m5_set_host(None);
}

#[test]
fn m5_lineage_lock_comes_first_and_a_racer_never_takes_the_record() {
    // Round 9 finding 1: B cannot validate while A holds the lineage lock; after
    // A publishes B1 and crashes before its commit, B refuses, typed, and never
    // replaces A's record.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    m5_launch(&args, &spec).unwrap();
    let committed = m5::prepare_host_path(&root.0, 1);
    let provisional = m5::provisional_host_path(&root.0, 1);
    fs::rename(&committed, &provisional).unwrap();
    let recorded = fs::read(&provisional).unwrap();

    let held = m5::lock_preparation(&root.0, 1).unwrap();
    m5_set_host(Some("host-b"));
    let error = m5_launch(&args, &spec).unwrap_err().to_string();
    assert!(error.contains("another launch of this lineage"), "{error}");
    drop(held);

    let error = m5_launch(&args, &spec).unwrap_err();
    assert_eq!(
        m5_refusal(error.as_ref()),
        (m5::Recovery::LeadClears, Some("host-a".to_owned()))
    );
    assert_eq!(fs::read(&provisional).unwrap(), recorded);
    assert!(!committed.exists());
    m5_set_host(None);
}

#[test]
fn m5_recovery_never_deletes_what_b1_holds() {
    // Round 10 finding 1: settlement never deletes B1. Anything at b1 is
    // refused, typed, for a B1 preparation and for K1 alike, and left exactly
    // as it was.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let b1 = root.0.join("b1");
    fs::create_dir_all(&b1).unwrap();
    fs::write(b1.join("notes.txt"), b"lead notes").unwrap();
    let k1 = m5_args(&root.0, "m5-prepare", "k1");
    for args in [&args, &k1, &args] {
        let error = m5_launch(args, &spec).unwrap_err();
        assert_eq!(m5_refusal(error.as_ref()).0, m5::Recovery::LeadClears);
        assert!(error.to_string().contains("b1 already exists"), "{error}");
        assert_eq!(fs::read(b1.join("notes.txt")).unwrap(), b"lead notes");
    }
    assert!(!m5::provisional_host_path(&root.0, 1).exists());
    assert!(!m5::prepare_host_path(&root.0, 1).exists());
}

#[test]
fn m5_runner_markers_survive_and_refusals_come_before_writes() {
    // Round 10 finding 2 under refinement 7: a prepare on a prepared lineage,
    // with or without a runner marker and with either manifest, is refused,
    // typed, before any write; the marker and the records stay.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    let prepared = m5_launch(&args, &spec).unwrap().pop().unwrap();
    let marker = root.0.join("b1/runner-active.json");
    fs::write(&marker, b"null\n").unwrap();
    let mut training = spec.clone();
    let mut manifest = fs::read_to_string(spec["manifest"]["path"].as_str().unwrap()).unwrap();
    append_entry(
        &mut manifest,
        6,
        "training_run",
        json!({"run_id":"m5-train/b1","tripwire":prepared["tripwire"],
            "files":{"run.json":prepared["run_json_sha256"]}}),
    );
    m5_use_manifest(&root.0, &mut training, &manifest);
    training["manifest_prefix_sha256"] = json!(prepared["prefix_sha256"]);
    for inputs in [&training, &spec] {
        let error = m5_launch(&args, inputs).unwrap_err();
        assert_eq!(
            m5_refusal(error.as_ref()),
            (m5::Recovery::LeadClears, Some("host-a".to_owned()))
        );
        assert!(error.to_string().contains("already prepared"), "{error}");
        assert!(marker.is_file());
    }
}

#[test]
fn m5_duplicate_json_members_are_refused_and_raw_text_is_scanned() {
    // Round 10 finding 3: a later duplicate member cannot hide an earlier value.
    m5_set_host(Some("host-q7"));
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let with_authorization = |bytes: &[u8]| {
        let mut census = spec.clone();
        let path = PathBuf::from(census["baseline"]["authorization"].as_str().unwrap());
        fs::write(&path, bytes).unwrap();
        census["baseline"]["pin"]["authorization_sha256"] = pinned(&path)["sha256"].clone();
        let manifest = m5_manifest(&census, json!({}), &state);
        m5_use_manifest(&root.0, &mut census, &manifest);
        m5_launch(&args, &census).unwrap_err().to_string()
    };
    // Only the raw-text scan sees "host-q7": a decode would keep "ok".
    let error = with_authorization(br#"{"memo":"host-q7","memo":"ok"}"#);
    assert!(error.contains("names this run's host"), "{error}");
    let error = with_authorization(br#"{"memo":"a","memo":"b"}"#);
    assert!(error.contains("duplicate JSON member"), "{error}");
    // The inputs file itself refuses duplicates.
    let text = spec.to_string();
    let doubled = text.replacen('{', r#"{"card_index_sha256":"x","#, 1);
    fs::write(&args.inputs, doubled).unwrap();
    let mut receipts = Vec::new();
    let error = m5_unchanged(&root.0, || {
        m5::launch(&args, &Fixture, |receipt| {
            receipts.push(receipt);
            Ok(())
        })
    })
    .unwrap_err()
    .to_string();
    assert!(error.contains("duplicate JSON member"), "{error}");
    assert!(!root.0.join("b1").exists());
    m5_set_host(None);
}

#[test]
fn m5_each_file_has_one_digest_and_every_role_an_input() {
    // Round 10 finding 4: P1's config is bound only by config_sha256, D11's
    // documents have no input and so no role, and the build entry's files map
    // repeats build_record_sha256 exactly.
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let manifest = m5_manifest(&spec, json!({}), &state);
    let verify = |text: &str| {
        mtg_kernel::cube_training_driver_v1::verify_m5_manifest_bytes(text.as_bytes())
            .err()
            .map(|error| error.to_string())
    };
    assert_eq!(verify(&manifest), None);
    let other = "ab".repeat(32);
    let pilot = m5_rebuilt(&manifest, 4, |entry| {
        entry["files"] = json!({"pilot_config": other});
    });
    assert!(verify(&pilot).unwrap().contains("fixed roles"));
    for role in ["d11", "m4_interfaces"] {
        let d11 = m5_rebuilt(&manifest, 1, |entry| {
            entry["files"] = json!({role: other});
        });
        assert!(verify(&d11).unwrap().contains("fixed roles"), "{role}");
    }
    let build = m5_rebuilt(&manifest, 2, |entry| {
        entry["files"] = json!({"build_record": other});
    });
    assert!(verify(&build).unwrap().contains("pins its record once"));
    let missing = m5_rebuilt(&manifest, 2, |entry| {
        entry["files"] = json!({});
    });
    assert!(verify(&missing).unwrap().contains("pins its record once"));
}

#[test]
fn m5_decoded_escapes_cannot_hide_this_host() {
    // Finding 2: checks run on decoded values, so "release-\u0068ost-q7" in the
    // build record's JSON is the host name host-q7.
    m5_set_host(Some("host-q7"));
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let text = fs::read_to_string(spec["build_record"]["path"].as_str().unwrap()).unwrap();
    let escaped = text.replace(r#""profile":"test""#, r#""profile":"release-\u0068ost-q7""#);
    assert_ne!(escaped, text);
    assert!(!escaped.contains("host-q7"));
    let mut altered = spec.clone();
    altered["build_record"] = write_pin(&root.0, "build-record-escaped.json", escaped.as_bytes());
    let manifest = m5_manifest(&altered, json!({}), &state);
    m5_use_manifest(&root.0, &mut altered, &manifest);
    let error = m5_launch(&args, &altered).unwrap_err().to_string();
    assert!(error.contains("names this run's host"), "{error}");
    assert!(!root.0.join("b1").exists());
    m5_set_host(None);
}

#[test]
fn m5_sizing_note_fields_come_in_pairs() {
    // Finding 3: a digest field requires its path field, so every bound note is
    // opened, digest-checked and scanned.
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let q8: Value = serde_json::from_str(M5_Q8_S_0_09).unwrap();
    for sizing in [
        json!({"note_sha256":"ab".repeat(32)}),
        json!({"note_path":"entry-5.note.md"}),
        json!({"lead_authorization":"Research lead, proceed"}),
    ] {
        let manifest = m5_manifest_with(&spec, json!({}), &state, q8.clone(), sizing.clone());
        let error =
            mtg_kernel::cube_training_driver_v1::verify_m5_manifest_bytes(manifest.as_bytes())
                .unwrap_err()
                .to_string();
        assert!(
            error.contains("both note_path and note_sha256"),
            "{sizing}: {error}"
        );
    }
}

#[test]
fn m5_signed_restart_with_flagged_sizing_is_representable() {
    // Finding 5: the strict restart schema carries lead_authorization, so a
    // restart whose own Q8 record is flagged can be signed.
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let mut q8: Value = serde_json::from_str(M5_Q8_S_0_09).unwrap();
    q8["halt_share"] = json!("13/256");
    q8["requires_halt_authorization"] = json!(true);
    let note = write_pin(
        &root.0,
        "entry-6.note.md",
        b"Research lead, fixture restart\nResearch lead, proceed with the signed Q8 values\n",
    );
    let error_for = |authorization: Option<&str>| {
        let mut entry = json!({"lineage":2,"signature_line":"Research lead, fixture restart",
            "note_path":"entry-6.note.md","note_sha256":note["sha256"],
            "initial_state_sha256":state,"q8":q8});
        if let Some(line) = authorization {
            entry["lead_authorization"] = json!(line);
        }
        let mut manifest = m5_manifest(&spec, json!({}), &state);
        append_entry(&mut manifest, 6, "restart", entry);
        let mut restart = spec.clone();
        m5_use_manifest(&root.0, &mut restart, &manifest);
        let inputs: m5::M5Inputs = serde_json::from_value(restart).unwrap();
        let admitted = match m5::admit(&inputs) {
            Ok(admitted) => admitted,
            Err(error) => return Some(error.to_string()),
        };
        m5::config(
            &m5_args(&root.0, "m5-prepare", "b2"),
            &inputs,
            &admitted,
            "b2",
            OpenIntent::PrepareFresh,
        )
        .err()
        .map(|error| error.to_string())
    };
    assert_eq!(
        error_for(Some("Research lead, proceed with the signed Q8 values")),
        None
    );
    assert!(error_for(None).unwrap().contains("lead_authorization"));
}

#[test]
fn m5_manifest_prose_is_refused_by_the_rule_its_position_reaches() {
    // CI at c1fe6e7d1: prose before an entry changes the bytes its prefix hash
    // covers, so that hash refuses it first; prose after the last entry keeps
    // every prefix hash, and only the canonical no-prose rule refuses it.
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let canonical = m5_manifest(&spec, json!({}), &state);
    let verify = |text: String| {
        mtg_kernel::cube_training_driver_v1::verify_m5_manifest_bytes(text.as_bytes())
            .unwrap_err()
            .to_string()
    };
    let error = verify(format!("# Moved to node-a\n\n{canonical}"));
    assert!(error.contains("prefix hash does not match"), "{error}");
    let error = verify(format!("{canonical}\n# Moved to node-a\n"));
    assert!(error.contains("no prose"), "{error}");
}

#[test]
fn m5_refused_prepare_and_k1_preparation_write_nothing() {
    // Round 11 finding 1 under refinement 7: a B1 prepare on a published,
    // uncommitted B1 is refused (no reopen, no commit), and K1's predecessor
    // check runs before the stale provisional record beside the committed one
    // is discarded.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    m5_launch(&args, &spec).unwrap();
    let committed = m5::prepare_host_path(&root.0, 1);
    let provisional = m5::provisional_host_path(&root.0, 1);
    fs::rename(&committed, &provisional).unwrap();
    let error = m5_launch(&args, &spec).unwrap_err();
    assert_eq!(m5_refusal(error.as_ref()).0, m5::Recovery::LeadClears);
    assert!(provisional.is_file() && !committed.exists());
    // K1 without b1's training entry: refused, and the stale provisional
    // record beside the committed one is kept.
    fs::copy(&provisional, &committed).unwrap();
    let error = m5_launch(&m5_args(&root.0, "m5-prepare", "k1"), &spec)
        .unwrap_err()
        .to_string();
    assert!(error.contains("missing b1 entry"), "{error}");
    assert!(provisional.is_file());
    m5_set_host(None);
}

#[test]
fn m5_plan_scans_the_planned_run_json_and_creates_only_the_lock() {
    // Round 11 finding 2: the plan builds B1's run.json in memory with the
    // driver's own derivation and scans it before any write. A host name that
    // only a derived run.json field carries is refused with nothing written:
    // no B1, no provisional record, no timing directory (m5_launch checks the
    // whole root; only the lineage lock file may appear).
    m5_set_host(Some("tripwire_window"));
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let error = m5_launch(&args, &spec).unwrap_err().to_string();
    assert!(error.contains("run.json names this run's host"), "{error}");
    assert!(!root.0.join("b1").exists());
    assert!(!root.0.join("m5-timing").exists());
    assert!(m5::lineage_lock_path(&root.0, 1).is_file());
    m5_set_host(None);
}

#[test]
fn m5_host_record_links_are_typed_refusals() {
    // Round 11 finding 4: a dangling link at the committed host record is a
    // typed refusal naming the lineage and the lead's recovery, never "absent".
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    let record = m5::prepare_host_path(&root.0, 1);
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    dangling_directory_link(&record);
    let error = m5_launch(&args, &spec).unwrap_err();
    // An unreadable committed record leaves the binding unknown (refinement 8,
    // 17:26Z): nothing is cleared.
    assert_eq!(m5_refusal(error.as_ref()).0, m5::Recovery::ResolveStore);
    assert!(
        error
            .to_string()
            .contains("host record that could not be read"),
        "{error}"
    );
    assert!(!root.0.join("b1").exists());
    remove_directory_link(&record);
    m5_set_host(None);
}

#[test]
fn m5_b1_lookups_are_typed_refusals() {
    // Round 11 finding 4: a regular file at b1 and a dangling link at b1 are
    // typed refusals naming the run and the lead's recovery; a provisional
    // record beside them is kept.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    let b1 = root.0.join("b1");
    fs::write(&b1, b"not a directory").unwrap();
    let error = m5_launch(&args, &spec).unwrap_err();
    assert_eq!(m5_refusal(error.as_ref()).0, m5::Recovery::LeadClears);
    assert!(
        error.to_string().contains("b1 is not a directory"),
        "{error}"
    );
    fs::remove_file(&b1).unwrap();
    m5::write_provisional_host(&root.0, 1, "host-b").unwrap();
    dangling_directory_link(&b1);
    let error = m5_launch(&args, &spec).unwrap_err();
    assert_eq!(
        m5_refusal(error.as_ref()),
        (m5::Recovery::LeadClears, Some("host-b".to_owned()))
    );
    assert!(error.to_string().contains("is a link"), "{error}");
    assert!(m5::provisional_host_path(&root.0, 1).is_file());
    remove_directory_link(&b1);
    m5_set_host(None);
}

#[test]
fn m5_hex_only_or_short_host_names_are_refused_before_any_write() {
    // Refinement 7, 15:49Z: a current or authorized host name with no character
    // outside [0-9a-fA-F], or shorter than 3 characters, is refused, typed, at
    // admission or settlement, with the root unchanged (m5_launch checks it).
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    for host in ["cafe", "BEEF01", "q7", "a1"] {
        m5_set_host(Some(host));
        let error = m5_launch(&args, &spec).unwrap_err();
        let typed = error
            .downcast_ref::<m5::UnsafeHostName>()
            .unwrap_or_else(|| panic!("{host}: {error}"));
        assert_eq!(typed.host, host);
    }
    assert!(!root.0.join("b1").exists());
    // The authorized host: a committed record naming a hex-only host refuses
    // this (well-named) machine's K1 and B1 launches alike.
    m5_set_host(Some("host-a"));
    assert_eq!(
        m5::record_prepare_host(&root.0, 1, "dead01").unwrap(),
        "dead01"
    );
    for run in ["b1", "k1"] {
        let error = m5_launch(&m5_args(&root.0, "m5-prepare", run), &spec).unwrap_err();
        let typed = error
            .downcast_ref::<m5::UnsafeHostName>()
            .unwrap_or_else(|| panic!("{run}: {error}"));
        assert_eq!(typed.host, "dead01");
    }
    assert!(!root.0.join("b1").exists() && !root.0.join("k1").exists());
    m5_set_host(None);
}

#[test]
fn m5_failed_store_reads_are_typed_refusals() {
    // Round 12 finding 4: a failed store read of the predecessor's checkpoint
    // (here a directory where B1's initial checkpoint should be) is a typed
    // refusal naming the lineage and the lead's recovery, not a bare I/O error;
    // nothing is written (m5_launch compares the whole root).
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    m5_launch(&args, &spec).unwrap();
    let checkpoint = root.0.join("b1/initial/checkpoint.json");
    fs::remove_file(&checkpoint).unwrap();
    fs::create_dir(&checkpoint).unwrap();
    let error = m5_launch(&m5_args(&root.0, "m5-prepare", "k1"), &spec).unwrap_err();
    let typed = error
        .downcast_ref::<m5::InterruptedPreparation>()
        .unwrap_or_else(|| panic!("a typed refusal, not: {error}"));
    assert_eq!(typed.recovery, m5::Recovery::LeadClears);
    assert!(error.to_string().contains("store I/O error"), "{error}");
    // Refinement 8, 16:08Z: K1's recovery clears only k1 and keeps the
    // lineage's committed host record, which the completed builder needs.
    assert!(
        error
            .to_string()
            .contains("have the lead clear k1 only, keeping the lineage's committed host record"),
        "{error}"
    );
    assert!(
        !error.to_string().contains("and its host records"),
        "{error}"
    );
    assert!(m5::prepare_host_path(&root.0, 1).is_file());
    m5_set_host(None);
}

#[test]
fn m5_a_failed_receipt_write_is_not_a_store_failure() {
    // Round 13 finding 3: when only writing the receipt fails (a broken stdout
    // pipe, say), preparation has finished; the refusal says so and names the
    // lead's recovery, whose rerun reproduces the receipt.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    fs::write(&args.inputs, spec.to_string()).unwrap();
    let error = m5::launch(&args, &Fixture, |_| Err("broken pipe".into())).unwrap_err();
    // Refinement 8 ("receipt output"): external; the files are healthy and
    // nothing is cleared; the lead recovers the receipt from them.
    assert_eq!(m5_refusal(error.as_ref()).0, m5::Recovery::RecoverReceipt);
    let message = error.to_string();
    assert!(
        message.contains("only writing its receipt failed"),
        "{message}"
    );
    assert!(!message.contains("store I/O error"), "{message}");
    assert!(message.contains("its files are healthy"), "{message}");
    assert!(message.contains("nothing is cleared"), "{message}");
    assert!(!message.contains("have the lead clear"), "{message}");
    assert!(root.0.join("b1/run.json").is_file());
    m5_set_host(None);
}

#[test]
fn m5_recovery_table_keeps_committed_records_for_later_phases() {
    // Refinement 8, 17:26Z, as a literal table: phase x kind x binding. Another
    // host always refuses the host change naming it; an unknown binding always
    // resolves the store and clears nothing; only an absent binding or this
    // host gets clearing advice, B1's always with B1's host records, K1-and-
    // later never clearing a host record.
    use m5::Binding::{Absent, OtherHost, ThisHost, Unknown};
    use m5::Recovery::{
        AuthorizedElsewhere, AwaitGate, DropProof, Inspect, LeadClears, Prerequisite,
        RecoverReceipt, ResolveStore, RestoreInput, SignedResume, SupplyProof,
    };
    let supply = |run: &str| {
        format!("have the lead supply the signed resume entry that matches {run}'s next untouched batch, then rerun; nothing is cleared")
    };
    let inspect = |run: &str, binding: &m5::Binding| {
        let phase = if run.starts_with('b') {
            "B1"
        } else if run.starts_with("k2") {
            "K2"
        } else {
            "K1"
        };
        let binding = match binding {
            m5::Binding::Absent => "absent",
            m5::Binding::ThisHost => "this host",
            _ => unreachable!("only absent or this host reach the default row"),
        };
        format!("have the lead inspect and resolve it (phase {phase} {run}, binding {binding}), then rerun {run}; nothing is cleared")
    };
    let drop_proof =
        |run: &str| format!("rerun {run} without the resume entry; nothing is cleared");
    let restore = |run: &str| {
        format!("have the lead restore or fix the named input or tool, then rerun {run}; nothing is cleared")
    };
    let change = |host: &str| format!("the lineage's authorized host is {host}; {HOST_CHANGE}");
    let resolve = |run: &str| {
        format!("have the lead resolve the store error, then rerun {run}; nothing is cleared")
    };
    let b1_clears = |b: &str| {
        format!("have the lead clear {b} and B1's host records, then rerun the preparation")
    };
    let b1_resume = |b: &str| {
        format!("it continues only under a signed lead resume entry; otherwise the lead clears {b} and B1's host records, then reruns the preparation")
    };
    let later_clears = |run: &str| {
        format!("have the lead clear {run} only, keeping the lineage's committed host record, then rerun the preparation")
    };
    let later_resume = |run: &str| {
        format!("it continues only under a signed lead resume entry; otherwise the lead clears {run} only, keeping the lineage's committed host record")
    };
    let later_unbound = |run: &str, b: &str| {
        format!("the lineage has no committed B1 preparation: prepare {b} first (its own refusal names its recovery), then rerun {run}; no host record is cleared")
    };
    let mut expected = Vec::new();
    for (run, b) in [
        ("b1", "b1"),
        ("b2", "b2"),
        ("k1", "b1"),
        ("k1r2", "b2"),
        ("k2", "b1"),
        // Round 4 (finding 1): K2's restart suffix.
        ("k2r2", "b2"),
    ] {
        let later = !run.starts_with('b');
        for kind in [
            LeadClears,
            SignedResume,
            AuthorizedElsewhere,
            ResolveStore,
            RestoreInput,
            DropProof,
            SupplyProof,
            Inspect,
            RecoverReceipt,
            AwaitGate,
            Prerequisite,
        ] {
            for binding in [Absent, ThisHost, OtherHost("host-x".to_owned()), Unknown] {
                let advice = match (&binding, kind) {
                    (OtherHost(host), _) => change(host),
                    (Unknown, _) => resolve(run),
                    (_, AuthorizedElsewhere) => change("host-a"),
                    (_, ResolveStore) => resolve(run),
                    (_, RestoreInput) => restore(run),
                    (_, DropProof) => drop_proof(run),
                    (_, SupplyProof) => supply(run),
                    (_, Inspect) => inspect(run, &binding),
                    // PR5 (rulings Q3): K2's pause clears nothing.
                    (_, AwaitGate) => format!(
                        "{run} starts once Gate 5's gate entry is in M5-MANIFEST.md; nothing is cleared"
                    ),
                    // PR5 round 3 (item 1; round 4 finding 1): a prerequisite
                    // refusal names the lineage's earlier runs and sends the
                    // lead to the one it names; nothing is cleared.
                    (_, Prerequisite) => {
                        use mtg_kernel::cube_training_driver_v1::{m5_run_id, m5_run_phase, M5Phase};
                        let (phase, lineage) = m5_run_phase(run).unwrap();
                        let earlier = match phase {
                            M5Phase::B1 => "no earlier run".to_owned(),
                            M5Phase::K1 => format!(
                                "its lineage's completed B1 ({})",
                                m5_run_id(M5Phase::B1, lineage)
                            ),
                            M5Phase::K2 => format!(
                                "its lineage's completed B1 ({}) and K1 ({})",
                                m5_run_id(M5Phase::B1, lineage),
                                m5_run_id(M5Phase::K1, lineage)
                            ),
                        };
                        format!(
                            "{run} stands on {earlier}: have the lead inspect and repair the run this refusal names by that run's own recovery, then rerun {run}; nothing is cleared"
                        )
                    }
                    (_, RecoverReceipt) => format!(
                        "{run} is prepared and its files are healthy; only writing the receipt failed: have the lead recover the receipt from the prepared files (run.json and checkpoint 0); nothing is cleared"
                    ),
                    (_, LeadClears) if !later => b1_clears(b),
                    (_, SignedResume) if !later => b1_resume(b),
                    (ThisHost, LeadClears) => later_clears(run),
                    (ThisHost, SignedResume) => later_resume(run),
                    (Absent, LeadClears | SignedResume) => later_unbound(run, b),
                };
                expected.push((run, kind, binding, advice));
            }
        }
    }
    assert_eq!(expected.len(), 264);
    for (run, kind, binding, advice) in &expected {
        let row = format!("{run} {kind:?} {binding:?}");
        assert_eq!(
            &m5::recovery_advice(run, *kind, binding, Some("host-a")),
            advice,
            "{row}"
        );
        let clears = advice.contains("clear");
        match binding {
            OtherHost(_) => assert!(advice.contains("host-x") && !clears, "{row}"),
            Unknown => assert!(advice.contains("nothing is cleared"), "{row}"),
            Absent | ThisHost => {}
        }
        if !run.starts_with('b') {
            assert!(!advice.contains("host records"), "{row}");
        } else if clears && !advice.contains("nothing is cleared") {
            assert!(advice.contains("and B1's host records"), "{row}");
        }
    }
}

#[test]
fn m5_k1_settlement_read_error_keeps_the_committed_record() {
    // Rounds 15 and 18: a launch whose lineage host record cannot be read
    // (here a directory stands at its path) has an unknown binding, so its
    // advice clears nothing, for K1 and B1 alike (refinement 8, 17:26Z).
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let record = m5::prepare_host_path(&root.0, 1);
    fs::create_dir_all(&record).unwrap();
    let k1 = m5_args(&root.0, "m5-prepare", "k1");
    for args in [&k1, &args] {
        let error = m5_launch(args, &spec).unwrap_err();
        let message = error.to_string();
        assert_eq!(m5_refusal(error.as_ref()).0, m5::Recovery::ResolveStore);
        assert!(
            message.contains("host record that could not be read"),
            "{message}"
        );
        assert!(message.contains("nothing is cleared"), "{message}");
        assert!(!message.contains("have the lead clear"), "{message}");
    }
}

#[test]
fn m5_k1_receipt_failure_keeps_the_committed_record() {
    // Round 15 finding 2: a finished K1 preparation whose receipt write fails
    // takes K1's advice. (A full K1 preparation needs a completed M5 B1, so the
    // refusal the apply step builds is checked directly.)
    for run in ["k1", "b1"] {
        let error = m5::receipt_failure(run, "host-a", &"broken pipe");
        assert_eq!(m5_refusal(error.as_ref()).0, m5::Recovery::RecoverReceipt);
        let message = error.to_string();
        assert!(
            message.contains("only writing its receipt failed"),
            "{message}"
        );
        assert!(
            message.contains("recover the receipt from the prepared files"),
            "{message}"
        );
        assert!(message.contains("nothing is cleared"), "{message}");
        assert!(!message.contains("have the lead clear"), "{message}");
    }
}

#[test]
fn m5_any_launch_on_another_host_is_a_host_change_first() {
    // Round 17 finding 1: a B1 run (or resume) on host-b of a lineage committed
    // to host-a is refused as a host change before anything else, even when
    // the provisional record cannot be read; no clearing advice that would let
    // host-b prepare afresh.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    m5_launch(&args, &spec).unwrap();
    fs::create_dir_all(m5::provisional_host_path(&root.0, 1)).unwrap();
    m5_set_host(Some("host-b"));
    for stage in ["m5-run", "m5-prepare"] {
        let error = m5_launch(&m5_args(&root.0, stage, "b1"), &spec).unwrap_err();
        assert_eq!(
            m5_refusal(error.as_ref()),
            (m5::Recovery::AuthorizedElsewhere, Some("host-a".to_owned())),
            "{stage}: {error}"
        );
        assert!(!error.to_string().contains("clear"), "{stage}: {error}");
    }
    m5_set_host(None);
}

#[test]
fn m5_lineage_lock_errors_take_advice_from_the_unlocked_commit_status() {
    // Round 17 advisory: a lineage lock I/O error comes before settlement. On
    // an empty lineage K1 is told to prepare B1 first (no committed record to
    // keep); when the record cannot be read either, nothing is cleared.
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    fs::create_dir(m5::lineage_lock_path(&root.0, 1)).unwrap();
    let k1 = m5_args(&root.0, "m5-prepare", "k1");
    let error = m5_launch(&k1, &spec).unwrap_err();
    let message = error.to_string();
    assert_eq!(m5_refusal(error.as_ref()).0, m5::Recovery::LeadClears);
    assert!(
        message.contains("could not take the lineage lock"),
        "{message}"
    );
    assert!(message.contains("prepare b1 first"), "{message}");
    assert!(
        !message.contains("keeping the lineage's committed host record"),
        "{message}"
    );
    let record = m5::prepare_host_path(&root.0, 1);
    fs::create_dir_all(&record).unwrap();
    let error = m5_launch(&k1, &spec).unwrap_err();
    assert_eq!(m5_refusal(error.as_ref()).0, m5::Recovery::ResolveStore);
    assert!(error.to_string().contains("nothing is cleared"), "{error}");
    m5_set_host(None);
}

#[test]
fn m5_other_host_gets_no_clearing_advice_after_a_lock_failure() {
    // Round 18 finding 1: when the lineage lock cannot be taken, the fallback
    // reads the binding without the lock; host-b of a lineage committed to
    // host-a is refused as a host change naming host-a, never told to clear.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    m5_launch(&args, &spec).unwrap();
    fs::remove_file(m5::lineage_lock_path(&root.0, 1)).unwrap();
    fs::create_dir(m5::lineage_lock_path(&root.0, 1)).unwrap();
    m5_set_host(Some("host-b"));
    for stage in ["m5-prepare", "m5-run"] {
        let error = m5_launch(&m5_args(&root.0, stage, "b1"), &spec).unwrap_err();
        assert_eq!(
            m5_refusal(error.as_ref()),
            (m5::Recovery::AuthorizedElsewhere, Some("host-a".to_owned())),
            "{stage}: {error}"
        );
        assert!(
            error
                .to_string()
                .contains("could not take the lineage lock"),
            "{error}"
        );
        assert!(!error.to_string().contains("clear"), "{error}");
    }
    m5_set_host(None);
}

#[test]
fn m5_unreadable_committed_record_gets_no_clearing_advice() {
    // Round 18 finding 2: with the lock held, a read failure on host-a's
    // committed record leaves the binding unknown; host-b (and host-a) are told
    // to resolve the store error, and nothing is cleared.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    m5_launch(&args, &spec).unwrap();
    let record = m5::prepare_host_path(&root.0, 1);
    let saved = fs::read(&record).unwrap();
    fs::remove_file(&record).unwrap();
    fs::create_dir(&record).unwrap();
    for host in ["host-b", "host-a"] {
        m5_set_host(Some(host));
        for stage in ["m5-prepare", "m5-run"] {
            let error = m5_launch(&m5_args(&root.0, stage, "b1"), &spec).unwrap_err();
            assert_eq!(
                m5_refusal(error.as_ref()).0,
                m5::Recovery::ResolveStore,
                "{host} {stage}: {error}"
            );
            assert!(error.to_string().contains("nothing is cleared"), "{error}");
            assert!(
                !error.to_string().contains("have the lead clear"),
                "{error}"
            );
        }
    }
    fs::remove_dir(&record).unwrap();
    fs::write(&record, saved).unwrap();
    m5_set_host(None);
}

#[test]
fn m5_commit_race_refusal_names_the_winner() {
    // Round 19: when another host wins the first-writer-wins commit, the
    // refusal names the winner record_prepare_host returned (no second read
    // that a transient error could turn into ResolveStore).
    let error = m5::commit_race("b1", "b1", "host-z".to_owned());
    assert_eq!(
        m5_refusal(error.as_ref()),
        (m5::Recovery::AuthorizedElsewhere, Some("host-z".to_owned()))
    );
    let message = error.to_string();
    assert!(
        message.contains("the lineage's authorized host is host-z"),
        "{message}"
    );
    assert!(!message.contains("clear"), "{message}");
}

#[test]
fn m5_partial_k1_is_a_typed_refusal_that_keeps_the_committed_record() {
    // Round 20 finding 2: a crash after k1/runner.lock leaves a partial K1. Its
    // retry is refused, typed, with K1's advice (clear only k1, keep the
    // lineage's committed host record), and nothing changes (m5_launch checks
    // the whole root).
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    m5_launch(&args, &spec).unwrap();
    let k1 = root.0.join("k1");
    fs::create_dir(&k1).unwrap();
    fs::write(k1.join("runner.lock"), b"").unwrap();
    let error = m5_launch(&m5_args(&root.0, "m5-prepare", "k1"), &spec).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()),
        (m5::Recovery::LeadClears, Some("host-a".to_owned()))
    );
    assert!(message.contains("k1 already exists"), "{message}");
    assert!(
        message
            .contains("have the lead clear k1 only, keeping the lineage's committed host record"),
        "{message}"
    );
    assert!(m5::prepare_host_path(&root.0, 1).is_file());
    m5_set_host(None);
}

#[test]
fn k1_refuses_a_truncated_league_snapshot_before_writing() {
    // Round 21 finding 1: every league snapshot a pick phase inherits is checked
    // against its pin (and its update's committed bytes) before anything is
    // written for K1, so a truncated snapshot never reaches a prepared K1. The
    // driver check serves D8's pick preparation as well.
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    let prepared = one_update(&args, &spec).unwrap();
    append_training(&mut spec, 5, &prepared[0]);
    args.prepare = false;
    one_update(&args, &spec).unwrap();
    args.prepare = true;
    args.run = "k1".into();
    spec["manifest_prefix_sha256"] = spec["manifest"]["sha256"].clone();
    let snapshot = fs::read_dir(root.0.join("b1/league"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let bytes = fs::read(&snapshot).unwrap();
    // Round 23 (audit #11): a valid prefix (the snapshot without its final LF)
    // differs from the canonical writer's bytes and is refused as well.
    assert_eq!(bytes.last(), Some(&b'\n'));
    fs::write(&snapshot, &bytes[..bytes.len() - 1]).unwrap();
    let error = one_update(&args, &spec).unwrap_err().to_string();
    assert!(error.contains("canonical bytes"), "{error}");
    assert!(!root.0.join("k1").exists());
    fs::write(&snapshot, &bytes[..bytes.len() / 2]).unwrap();
    let error = one_update(&args, &spec).unwrap_err().to_string();
    assert!(
        error.contains("invalid JSON") || error.contains("league snapshot"),
        "{error}"
    );
    assert!(!root.0.join("k1").exists());
    // Restored, K1 prepares and copies exactly the checked bytes.
    fs::write(&snapshot, &bytes).unwrap();
    one_update(&args, &spec).unwrap();
    let copy = root.0.join("k1/league").join(snapshot.file_name().unwrap());
    assert_eq!(fs::read(copy).unwrap(), bytes);
}

#[test]
fn m5_interrupted_run_without_proof_gets_signed_resume_advice() {
    // Round 21 finding 2: a B1 run whose runner marker remains after a crash,
    // relaunched without a resume entry, gets the phase's signed-resume advice
    // from the recovery table (this host: B1's alternative clears b1 with B1's
    // host records), not the driver's shakedown message.
    let root = Scratch::new();
    // PR3: m5-run plays P1 only through its certified export, so the run
    // reaches the driver's open.
    let (_, spec) = d9_tests::m5_certified_fixture(&root.0);
    m5_set_host(Some("host-a"));
    let prepared = m5_launch(&m5_args(&root.0, "m5-prepare", "b1"), &spec)
        .unwrap()
        .pop()
        .unwrap();
    let mut training = spec.clone();
    let mut manifest = fs::read_to_string(spec["manifest"]["path"].as_str().unwrap()).unwrap();
    append_entry(
        &mut manifest,
        6,
        "training_run",
        json!({"run_id":"m5-train/b1","tripwire":prepared["tripwire"],
            "files":{"run.json":prepared["run_json_sha256"]}}),
    );
    m5_use_manifest(&root.0, &mut training, &manifest);
    training["manifest_prefix_sha256"] = json!(prepared["prefix_sha256"]);
    // PR4 round A3 item 4: B1 opens only on Gate 4's pin and its evidence.
    a3_tests::pin_panel(&root.0, &mut training, "v1");
    fs::write(root.0.join("b1/runner-active.json"), b"null\n").unwrap();
    // Round 22 finding 3: a refusal, so the snapshot helper checks it.
    let error = m5_launch(&m5_args(&root.0, "m5-run", "b1"), &training).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::SignedResume,
        "{message}"
    );
    assert!(message.contains("signed lead resume entry"), "{message}");
    assert!(message.contains("b1 and B1's host records"), "{message}");
    assert!(!message.contains("shakedown"), "{message}");
    assert!(root.0.join("b1/runner-active.json").is_file());
    m5_set_host(None);
}

#[test]
fn m5_plan_scans_every_generated_file_before_any_write() {
    // Round 22 finding 1: beyond run.json, a fresh B1's generated league
    // snapshot and checkpoint 0 are derived and host-scanned in the plan. A
    // host name that only the generated league path carries ("<hex>.json") is
    // refused with nothing written (m5_launch compares the whole root).
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    m5_launch(&args, &spec).unwrap();
    let snapshot = fs::read_dir(root.0.join("b1/league"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .into_string()
        .unwrap();
    let host = snapshot[snapshot.len() - 11..].to_owned();
    assert!(host.ends_with(".json"), "{host}");
    // The lead clears the lineage, then the host named like the path prepares.
    fs::remove_dir_all(root.0.join("b1")).unwrap();
    fs::remove_file(m5::prepare_host_path(&root.0, 1)).unwrap();
    m5_set_host(Some(host.as_str()));
    let error = m5_launch(&args, &spec).unwrap_err().to_string();
    assert!(error.contains("names this run's host"), "{error}");
    assert!(!root.0.join("b1").exists());
    m5_set_host(None);
}

#[test]
fn m5_damaged_pending_commit_gets_the_phase_advice() {
    // Round 22 finding 2: a surviving marker with a truncated pending commit is
    // store damage. The relaunch is refused, typed, with the phase's table
    // advice (a B1 run: signed resume), keeping the damage diagnostic.
    let root = Scratch::new();
    // PR3: m5-run plays P1 only through its certified export, so the run
    // reaches the driver's open.
    let (_, spec) = d9_tests::m5_certified_fixture(&root.0);
    m5_set_host(Some("host-a"));
    let prepared = m5_launch(&m5_args(&root.0, "m5-prepare", "b1"), &spec)
        .unwrap()
        .pop()
        .unwrap();
    let mut training = spec.clone();
    let mut manifest = fs::read_to_string(spec["manifest"]["path"].as_str().unwrap()).unwrap();
    append_entry(
        &mut manifest,
        6,
        "training_run",
        json!({"run_id":"m5-train/b1","tripwire":prepared["tripwire"],
            "files":{"run.json":prepared["run_json_sha256"]}}),
    );
    m5_use_manifest(&root.0, &mut training, &manifest);
    training["manifest_prefix_sha256"] = json!(prepared["prefix_sha256"]);
    // PR4 round A3 item 4: B1 opens only on Gate 4's pin and its evidence.
    a3_tests::pin_panel(&root.0, &mut training, "v1");
    fs::write(root.0.join("b1/runner-active.json"), b"null\n").unwrap();
    let pending = root.0.join("b1/pending/update-0000");
    fs::create_dir_all(&pending).unwrap();
    fs::write(pending.join("commit.json"), b"{\"batch_index\":0,\"fi").unwrap();
    let error = m5_launch(&m5_args(&root.0, "m5-run", "b1"), &training).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::SignedResume,
        "{message}"
    );
    assert!(message.contains("found damaged store state"), "{message}");
    assert!(message.contains("signed lead resume entry"), "{message}");
    m5_set_host(None);
}

#[test]
fn m5_another_host_is_refused_before_admission_scans() {
    // Round 23 (audit #6): the requested lineage's binding is read under the
    // lock before admission. host-b, whose name an input carries (the build
    // profile), gets the host change naming host-a, not the admission scan.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let mut build: Value =
        serde_json::from_slice(&fs::read(spec["build_record"]["path"].as_str().unwrap()).unwrap())
            .unwrap();
    build["profile"] = json!("host-b");
    let mut altered = spec.clone();
    altered["build_record"] = write_pin(
        &root.0,
        "build-record-host-b.json",
        build.to_string().as_bytes(),
    );
    let manifest = m5_manifest(&altered, json!({}), &state);
    m5_use_manifest(&root.0, &mut altered, &manifest);
    assert_eq!(
        m5::record_prepare_host(&root.0, 1, "host-a").unwrap(),
        "host-a"
    );
    m5_set_host(Some("host-b"));
    let error = m5_launch(&args, &altered).unwrap_err();
    assert_eq!(
        m5_refusal(error.as_ref()),
        (m5::Recovery::AuthorizedElsewhere, Some("host-a".to_owned())),
        "{error}"
    );
    m5_set_host(None);
}

#[test]
fn m5_k1_on_a_lock_only_lineage_is_told_to_prepare_b1_first() {
    // Round 23 (audit #7): with no B1 and no committed record (a first
    // preparation that died right after locking), K1 gets the absent-binding
    // advice through the table.
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    fs::write(m5::lineage_lock_path(&root.0, 1), b"").unwrap();
    let error = m5_launch(&m5_args(&root.0, "m5-prepare", "k1"), &spec).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()),
        (m5::Recovery::LeadClears, None),
        "{message}"
    );
    assert!(message.contains("prepare b1 first"), "{message}");
    m5_set_host(None);
}

#[test]
fn m5_unreadable_census_evidence_names_the_input_and_clears_nothing() {
    // Round 23 (audit #8): an unreadable census summary is evidence I/O, not
    // lineage-store I/O: the refusal names the input and clears nothing.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    let summary = PathBuf::from(spec["baseline"]["summary"].as_str().unwrap());
    let saved = fs::read(&summary).unwrap();
    fs::remove_file(&summary).unwrap();
    fs::create_dir(&summary).unwrap();
    let error = m5_launch(&args, &spec).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::RestoreInput,
        "{message}"
    );
    assert!(message.contains("the census baseline"), "{message}");
    assert!(message.contains("nothing is cleared"), "{message}");
    assert!(!message.contains("have the lead clear"), "{message}");
    fs::remove_dir(&summary).unwrap();
    fs::write(&summary, saved).unwrap();
    m5_set_host(None);
}

/// The fixture's B1 prepared on host-a, with b1's training_run entry appended
/// (the prepare prefix kept), for run-path tests.
fn m5_prepared_for_run(root: &Path) -> Value {
    let (_, spec) = m5_fixture(root);
    m5_set_host(Some("host-a"));
    let prepared = m5_launch(&m5_args(root, "m5-prepare", "b1"), &spec)
        .unwrap()
        .pop()
        .unwrap();
    let mut training = spec.clone();
    let mut manifest = fs::read_to_string(spec["manifest"]["path"].as_str().unwrap()).unwrap();
    append_entry(
        &mut manifest,
        6,
        "training_run",
        json!({"run_id":"m5-train/b1","tripwire":prepared["tripwire"],
            "files":{"run.json":prepared["run_json_sha256"]}}),
    );
    m5_use_manifest(root, &mut training, &manifest);
    training["manifest_prefix_sha256"] = json!(prepared["prefix_sha256"]);
    training
}

#[test]
fn m5_an_unneeded_resume_entry_is_a_usage_refusal() {
    // Round 24 finding 2: a resume entry given to a clean B1 (no marker, no
    // pending batch) is a usage error: rerun without it, nothing cleared, and
    // no damage advice.
    let root = Scratch::new();
    // PR3: m5-run plays P1 only through its certified export, so the run
    // reaches the driver's open.
    let (_, spec) = d9_tests::m5_certified_fixture(&root.0);
    m5_set_host(Some("host-a"));
    let prepared = m5_launch(&m5_args(&root.0, "m5-prepare", "b1"), &spec)
        .unwrap()
        .pop()
        .unwrap();
    let repo = root.0.join("records");
    fs::create_dir_all(&repo).unwrap();
    fixture_git(&repo, &["init", "-q", "-b", "lead"]);
    let relative = "LANES/lead/reviews/cube-briefs-20261122/decl-20261124/d11/M5-MANIFEST.md";
    let path = repo.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut manifest = fs::read_to_string(spec["manifest"]["path"].as_str().unwrap()).unwrap();
    append_entry(
        &mut manifest,
        6,
        "training_run",
        json!({"run_id":"m5-train/b1","tripwire":prepared["tripwire"],
            "files":{"run.json":prepared["run_json_sha256"]}}),
    );
    append_entry(
        &mut manifest,
        7,
        "resume",
        json!({"run_id":"m5-train/b1","last_published_update":0,"resume_batch":0}),
    );
    // PR4 round A3 item 4: B1 opens, resumed too, only on Gate 4's pin and its
    // evidence (appended last, so the entries above keep their numbers).
    a3_tests::append_panel_pin(&root.0, &mut manifest, "v1");
    fs::write(&path, &manifest).unwrap();
    fixture_git(&repo, &["add", "--", relative]);
    fixture_git(&repo, &["commit", "-qm", "Pin b1 and a resume"]);
    write_host_sidecar(path.parent().unwrap(), 7, "host-a", true);
    let mut spec = spec.clone();
    spec["manifest"] = pinned(&path);
    spec["manifest_prefix_sha256"] = json!(prepared["prefix_sha256"]);
    let resume_args = Args::parse(&[
        "m5-run".into(),
        root.0.display().to_string(),
        "b1".into(),
        root.0.join("m5-inputs").display().to_string(),
        "--threads".into(),
        "1".into(),
        "--resume-entry".into(),
        "7".into(),
        "--records-repository".into(),
        repo.display().to_string(),
    ])
    .unwrap();
    let error = m5_launch(&resume_args, &spec).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::DropProof,
        "{message}"
    );
    assert!(message.contains("without the resume entry"), "{message}");
    assert!(!message.contains("have the lead clear"), "{message}");
    m5_set_host(None);
}

#[test]
fn m5_census_evidence_is_bound_to_its_census() {
    // Round 24 finding 3: rates verified for one census never serve a run
    // pinned to another: the open refuses, before anything is written.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    let inputs: m5::M5Inputs = serde_json::from_value(spec.clone()).unwrap();
    let admitted = m5::admit(&inputs).unwrap();
    let mut config = m5::config(&args, &inputs, &admitted, "b1", OpenIntent::PrepareFresh).unwrap();
    let TripwireMode::Full { baseline } = &mut config.tripwire else {
        panic!("M5 runs in Full mode");
    };
    baseline.run = "census-b-r2".to_owned();
    let rows = TablePins {
        cube_table: &inputs_pinned(&spec, "cube_table"),
        cube_list: &inputs_pinned(&spec, "cube_list"),
        ordered_pool: &inputs_pinned(&spec, "ordered_pool"),
        card_database: &inputs_pinned(&spec, "card_database"),
        fence: &inputs_pinned(&spec, "fence"),
        read_plan: &inputs_pinned(&spec, "read_plan"),
        card_index_sha256: spec["card_index_sha256"].as_str().unwrap(),
        host: None,
    }
    .load()
    .unwrap()
    .rows;
    let error = TrainingDriver::open(config, rows, 1234)
        .err()
        .expect("evidence for another census is refused");
    assert!(error.to_string().contains("another census"), "{error}");
    assert!(!root.0.join("b1").exists());
}

#[test]
fn m5_damaged_stored_checkpoint_is_typed_damage() {
    // Round 24 finding 4: a B1 run whose stored initial checkpoint is truncated
    // gets the typed damage refusal with the run's advice, not a bare parse
    // error.
    let root = Scratch::new();
    let training = m5_prepared_for_run(&root.0);
    let checkpoint = root.0.join("b1/initial/checkpoint.json");
    let bytes = fs::read(&checkpoint).unwrap();
    fs::write(&checkpoint, &bytes[..bytes.len() / 2]).unwrap();
    let error = m5_launch(&m5_args(&root.0, "m5-run", "b1"), &training).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::SignedResume,
        "{message}"
    );
    assert!(message.contains("found damaged store state"), "{message}");
    m5_set_host(None);
}

#[test]
fn m5_a_wrong_batch_resume_entry_asks_for_the_matching_entry() {
    // Round 24 finding 2 (by type): a resume entry for another batch on an
    // intact interrupted B1 is a proof mismatch: supply the matching signed
    // entry; nothing is cleared, and no damage advice.
    let root = Scratch::new();
    // PR3: m5-run plays P1 only through its certified export, so the run
    // reaches the driver's open.
    let (_, spec) = d9_tests::m5_certified_fixture(&root.0);
    m5_set_host(Some("host-a"));
    let prepared = m5_launch(&m5_args(&root.0, "m5-prepare", "b1"), &spec)
        .unwrap()
        .pop()
        .unwrap();
    let repo = root.0.join("records");
    fs::create_dir_all(&repo).unwrap();
    fixture_git(&repo, &["init", "-q", "-b", "lead"]);
    let relative = "LANES/lead/reviews/cube-briefs-20261122/decl-20261124/d11/M5-MANIFEST.md";
    let path = repo.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut manifest = fs::read_to_string(spec["manifest"]["path"].as_str().unwrap()).unwrap();
    append_entry(
        &mut manifest,
        6,
        "training_run",
        json!({"run_id":"m5-train/b1","tripwire":prepared["tripwire"],
            "files":{"run.json":prepared["run_json_sha256"]}}),
    );
    append_entry(
        &mut manifest,
        7,
        "resume",
        json!({"run_id":"m5-train/b1","last_published_update":0,"resume_batch":1}),
    );
    // PR4 round A3 item 4: B1 opens, resumed too, only on Gate 4's pin and its
    // evidence (appended last, so the entries above keep their numbers).
    a3_tests::append_panel_pin(&root.0, &mut manifest, "v1");
    fs::write(&path, &manifest).unwrap();
    fixture_git(&repo, &["add", "--", relative]);
    fixture_git(
        &repo,
        &["commit", "-qm", "Pin b1 and a resume for another batch"],
    );
    write_host_sidecar(path.parent().unwrap(), 7, "host-a", true);
    let mut spec = spec.clone();
    spec["manifest"] = pinned(&path);
    spec["manifest_prefix_sha256"] = json!(prepared["prefix_sha256"]);
    fs::write(root.0.join("b1/runner-active.json"), b"null\n").unwrap();
    let resume_args = Args::parse(&[
        "m5-run".into(),
        root.0.display().to_string(),
        "b1".into(),
        root.0.join("m5-inputs").display().to_string(),
        "--threads".into(),
        "1".into(),
        "--resume-entry".into(),
        "7".into(),
        "--records-repository".into(),
        repo.display().to_string(),
    ])
    .unwrap();
    let error = m5_launch(&resume_args, &spec).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::SupplyProof,
        "{message}"
    );
    assert!(
        message.contains("matches b1's next untouched batch"),
        "{message}"
    );
    assert!(!message.contains("have the lead clear"), "{message}");
    assert!(root.0.join("b1/runner-active.json").is_file());
    m5_set_host(None);
}

#[test]
fn m5_an_unclassified_driver_error_gets_the_default_row() {
    // Refinement 8, safe default: an error of no typed kind or origin (here the
    // plan's wrong-prefix refusal) names the error, the phase and the binding,
    // and clears nothing.
    let root = Scratch::new();
    let (args, mut spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    spec["manifest_prefix_sha256"] = json!("0".repeat(64));
    let error = m5_launch(&args, &spec).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::Inspect,
        "{message}"
    );
    assert!(message.contains("exact manifest prefix"), "{message}");
    assert!(message.contains("phase B1 b1, binding absent"), "{message}");
    assert!(message.contains("nothing is cleared"), "{message}");
    m5_set_host(None);
}

#[test]
fn m5_only_lineage_store_origins_get_clearing_advice() {
    // Refinement 8, origin: for every phase and launch kind, external failures
    // (an admitted input, an external tool, an untyped error) get advice that
    // clears nothing; only the lineage store's damage or I/O may clear.
    let root = Scratch::new();
    for (stage, run) in [
        ("m5-prepare", "b1"),
        ("m5-run", "b1"),
        ("m5-prepare", "k1"),
        ("m5-run", "k1"),
    ] {
        let args = m5_args(&root.0, stage, run);
        let advice = |error: Box<dyn std::error::Error>| {
            m5::classify(&args, Some("host-a"), error).to_string()
        };
        let external: Vec<Box<dyn std::error::Error>> = vec![
            m5::external("an admitted input", "unreadable".into()),
            Box::new(TrainingDriverError::External(
                "git: program not found".into(),
            )),
            "an untyped refusal".into(),
            Box::new(TrainingDriverError::Invalid(
                "an untyped driver error".into(),
            )),
        ];
        for error in external {
            let text = advice(error);
            assert!(text.contains("nothing is cleared"), "{stage} {run}: {text}");
            assert!(
                !text.contains("have the lead clear"),
                "{stage} {run}: {text}"
            );
        }
        for error in [
            TrainingDriverError::Damaged("torn".into()),
            TrainingDriverError::Io("unreadable".into()),
        ] {
            let text = advice(Box::new(error));
            if stage == "m5-prepare" && run == "b1" {
                assert!(text.contains("clear b1 and B1's host records"), "{text}");
            }
            assert!(
                !text.contains("nothing is cleared"),
                "{stage} {run}: {text}"
            );
        }
    }
}

#[test]
fn m5_a_malformed_archived_checkpoint_is_an_external_input() {
    // Round 25 finding 1: a restart's archived checkpoint missing a required
    // field is an admitted input, not lineage-store damage: preparing b2 gets
    // restore-or-fix advice and clears nothing.
    let root = Scratch::new();
    let (_, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let note = write_pin(
        &root.0,
        "entry-6.note.md",
        b"Research lead, fixture restart\n",
    );
    let archive = write_pin(&root.0, "archive.json", br#"{"schema":"incomplete"}"#);
    let mut manifest = m5_manifest(&spec, json!({}), &state);
    append_entry(
        &mut manifest,
        6,
        "restart",
        json!({"lineage":2,"signature_line":"Research lead, fixture restart",
            "note_path":"entry-6.note.md","note_sha256":note["sha256"],
            "initial_state_sha256":state,"initial_checkpoint_sha256":archive["sha256"]}),
    );
    let mut restart = spec.clone();
    m5_use_manifest(&root.0, &mut restart, &manifest);
    restart["initial_checkpoint"] = archive;
    let error = m5_launch(&m5_args(&root.0, "m5-prepare", "b2"), &restart).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::RestoreInput,
        "{message}"
    );
    assert!(
        message.contains("the archived initial checkpoint"),
        "{message}"
    );
    assert!(message.contains("nothing is cleared"), "{message}");
    assert!(!message.contains("have the lead clear"), "{message}");
    m5_set_host(None);
}

#[test]
fn m5_a_git_failure_is_external() {
    // Round 25 finding 2: git failing to start during proof verification is
    // the driver's External origin (it displays as I/O, so D8 is unchanged)
    // and gets restore-or-fix advice, never the store's clearing advice.
    let root = Scratch::new();
    let args = m5_args(&root.0, "m5-run", "b1");
    let error = m5::classify(
        &args,
        Some("host-a"),
        Box::new(TrainingDriverError::External(
            "git: program not found".into(),
        )),
    );
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::RestoreInput,
        "{message}"
    );
    assert!(message.contains("nothing is cleared"), "{message}");
    assert_eq!(
        TrainingDriverError::External("x".into()).to_string(),
        TrainingDriverError::Io("x".into()).to_string()
    );
}

#[test]
fn m5_an_unknown_file_role_is_an_external_admission_failure() {
    // Round 25 finding 3: a manifest entry pinning an unknown file role fails
    // admission; the refusal still goes through the classifier and gets
    // restore-or-fix advice for the admitted inputs, clearing nothing.
    let root = Scratch::new();
    let (args, spec) = m5_fixture(&root.0);
    m5_set_host(Some("host-a"));
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    let manifest = m5_rebuilt(&m5_manifest(&spec, json!({}), &state), 4, |entry| {
        entry["files"] = json!({"pilot_config": "ab".repeat(32)});
    });
    let mut altered = spec.clone();
    m5_use_manifest(&root.0, &mut altered, &manifest);
    let error = m5_launch(&args, &altered).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::RestoreInput,
        "{message}"
    );
    assert!(message.contains("fixed roles"), "{message}");
    assert!(message.contains("nothing is cleared"), "{message}");
    m5_set_host(None);
}

#[test]
fn m5_a_records_repository_failure_is_external_through_the_real_conversion() {
    // Round 26 finding 1: proof verification against a records repository that
    // does not exist fails in git itself (the real conversion, not a built
    // value). The whole verification is external, so an interrupted B1 gets
    // restore-or-fix advice and nothing is cleared.
    let root = Scratch::new();
    // PR3: m5-run plays P1 only through its certified export, so the run
    // reaches the driver's open.
    let (_, spec) = d9_tests::m5_certified_fixture(&root.0);
    m5_set_host(Some("host-a"));
    let prepared = m5_launch(&m5_args(&root.0, "m5-prepare", "b1"), &spec)
        .unwrap()
        .pop()
        .unwrap();
    let proof = root.0.join("proof");
    fs::create_dir_all(&proof).unwrap();
    let path = proof.join("M5-MANIFEST.md");
    let mut manifest = fs::read_to_string(spec["manifest"]["path"].as_str().unwrap()).unwrap();
    append_entry(
        &mut manifest,
        6,
        "training_run",
        json!({"run_id":"m5-train/b1","tripwire":prepared["tripwire"],
            "files":{"run.json":prepared["run_json_sha256"]}}),
    );
    append_entry(
        &mut manifest,
        7,
        "resume",
        json!({"run_id":"m5-train/b1","last_published_update":0,"resume_batch":0}),
    );
    // PR4 round A3 item 4: B1 opens, resumed too, only on Gate 4's pin and its
    // evidence (appended last, so the entries above keep their numbers).
    a3_tests::append_panel_pin(&root.0, &mut manifest, "v1");
    fs::write(&path, &manifest).unwrap();
    write_host_sidecar(&proof, 7, "host-a", true);
    let mut spec = spec.clone();
    spec["manifest"] = pinned(&path);
    spec["manifest_prefix_sha256"] = json!(prepared["prefix_sha256"]);
    fs::write(root.0.join("b1/runner-active.json"), b"null\n").unwrap();
    let resume_args = Args::parse(&[
        "m5-run".into(),
        root.0.display().to_string(),
        "b1".into(),
        root.0.join("m5-inputs").display().to_string(),
        "--threads".into(),
        "1".into(),
        "--resume-entry".into(),
        "7".into(),
        "--records-repository".into(),
        root.0.join("no-such-records").display().to_string(),
    ])
    .unwrap();
    let error = m5_launch(&resume_args, &spec).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::RestoreInput,
        "{message}"
    );
    assert!(message.contains("external failure"), "{message}");
    // PR2 round 27 advisory: the diagnostic is git's own rev-parse failure.
    assert!(
        message.contains("cannot verify resume commit using git rev-parse"),
        "{message}"
    );
    assert!(message.contains("nothing is cleared"), "{message}");
    assert!(!message.contains("have the lead clear"), "{message}");
    assert!(root.0.join("b1/runner-active.json").is_file());
    m5_set_host(None);
}

// PR3: the D9 learned pilot in supervised workers and its M5 wiring.
#[path = "d9_tests.rs"]
mod d9_tests;

// PR4: D12's calibration stage, the dose ordinal map and the read stages.
#[path = "pr4_tests.rs"]
mod pr4_tests;

// PR4 round A3: the panel pin's evidence, the calibration rerun's
// reconciliation, and the conformance suite shared with the Python readers.
#[path = "a3_tests.rs"]
mod a3_tests;

// PR4 round A4: the differential mutation harness over the conformance suite,
// and the panel's provenance.
#[path = "a4_tests.rs"]
mod a4_tests;

// PR4 round B2: one resolver of the authorized host at every site.
#[path = "b2_tests.rs"]
mod b2_tests;

// PR4 round B3: the execution slots by their own metadata.
#[path = "b3_tests.rs"]
mod b3_tests;

// PR4 round B4: one read path, enforced by a scan of the whole area by tokens.
#[path = "b4_tests.rs"]
mod b4_tests;

// PR5 part A: Gate 5, K2's pause and pilot, and K2-phase reads under the gate.
#[path = "pr5_tests.rs"]
mod pr5_tests;

// PR5 round 2: K2 on a short lineage trained through its league snapshots
// (the test-only m5-driver-fixtures feature gives the short configuration).
#[cfg(feature = "m5-driver-fixtures")]
#[path = "pr5_r2_tests.rs"]
mod pr5_r2_tests;

// PR5 round 4: actual M5 cases on trained short lineages (1 and the restart
// lineage 2): prerequisite attribution, exact K2 binding, bounded rosters.
#[cfg(feature = "m5-driver-fixtures")]
#[path = "pr5_r4_tests.rs"]
mod pr5_r4_tests;
