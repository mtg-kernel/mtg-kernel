//! M5 PR5 round 4 (Astra on ee5224403; RULINGS-PR5.md round 4): actual M5
//! cases on short lineages trained through their league snapshots, lineage 1
//! and the restart lineage 2. Each K2 prerequisite's failure names the run it
//! read (B1 or K1, with its restart suffix), keeps its typed cause and gets
//! advice that clears nothing, before a preparation, after a plan and on a
//! reopen, while K2's own damage keeps K2's recovery (finding 1). A
//! continuation starts fresh and reopens on its checked predecessor with its
//! persisted M5 binding exact (findings 2 and 3), and its roster ancestry is
//! bounded by phase (finding 4).

use super::pr5_r2_tests::{
    copy_notes, copy_of, copy_tree, inherited_b1_16, k1_last, refusal_of, short_thread,
    trained_lineage_of, truncate, with_gate_5, SHORT,
};
use super::*;
use mtg_kernel::cube_training_driver_v1::{
    m5_run_id, verify_m5_manifest_bytes, ContinuationError, M5Phase,
};

/// A file's bytes with one space inserted (damage that keeps its length class).
fn damage(path: &Path) {
    let mut bytes = fs::read(path).unwrap();
    bytes.insert(1, b' ');
    fs::write(path, bytes).unwrap();
}

/// B1's own committed update-16 snapshot, the one K1's roster inherits.
fn b1_own_16(root: &Path) -> PathBuf {
    let inherited = inherited_b1_16(root);
    root.join("b1")
        .join(inherited.strip_prefix(root.join("k1")).unwrap())
}

/// The whole tree under `dir`.
fn tree_of(dir: &Path) -> std::collections::BTreeMap<String, Option<Vec<u8>>> {
    m5_tree(dir, &dir.join("no-such-entry"))
}

/// `names` of `from`, copied into a fresh root.
fn copy_named(from: &Path, names: &[&str]) -> Scratch {
    let copy = Scratch::new();
    for name in names {
        copy_tree(&from.join(name), &copy.0.join(name));
    }
    copy
}

/// A JSON store file rewritten as the driver writes it (pretty, one final
/// newline) after `edit`.
fn edit_json(path: &Path, edit: impl Fn(&mut Value)) {
    let mut value: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    edit(&mut value);
    let mut bytes = serde_json::to_vec_pretty(&value).unwrap();
    bytes.push(b'\n');
    fs::write(path, bytes).unwrap();
}

/// A prerequisite refusal of `requested` naming `run`: its cause typed, its
/// message about `run`, and the generalized advice, which names the lineage's
/// earlier runs and neither clears nor resumes the requested run.
fn assert_names(error: &(dyn std::error::Error + 'static), run: &str, requested: &str, what: &str) {
    let failure = error
        .downcast_ref::<m5::PrerequisiteFailure>()
        .expect("a prerequisite refusal");
    assert!(
        failure.refusal.run == run && failure.refusal.requested == requested,
        "{what}: the refusal names the run it read and the requested run"
    );
    assert!(
        failure.refusal.recovery == m5::Recovery::Prerequisite,
        "{what}: the prerequisite's recovery"
    );
    assert!(
        failure
            .cause
            .downcast_ref::<TrainingDriverError>()
            .is_some(),
        "{what}: the cause stays a typed driver failure"
    );
    let message = error.to_string();
    let advice = m5::recovery_advice(
        requested,
        m5::Recovery::Prerequisite,
        &m5::Binding::ThisHost,
        None,
    );
    assert!(
        message.starts_with(&format!("{run} ")) && message.ends_with(&advice),
        "{what}: the message is about the run read, with the prerequisite's advice"
    );
    assert!(
        advice.contains("nothing is cleared") && !advice.contains("have the lead clear"),
        "{what}: the advice clears nothing"
    );
}

/// Round 5 (finding 1): an I/O fault on B1's provisional host record (a
/// directory where the record would be), which only B1's preparation and an
/// unprepared lineage read.
fn fault_provisional(root: &Path, lineage: u64) {
    fs::create_dir_all(m5::provisional_host_path(root, lineage)).unwrap();
}

/// Round 5 (advisory 2): `spec`'s manifest committed to a records repository on
/// the lead branch under `root`, every signed note beside it byte for byte,
/// with a resume entry for `run_id` (`last` published, batch `batch`) and its
/// signed sidecar naming this host. Returns the spec pinning it and the
/// resume args of `run` on `root`.
///
/// Round 6 (item 1): the history the signed resume verification requires, as
/// PR4's fixture builds it: the pre-resume manifest (with `run`'s training
/// entry) committed first, then the resume entry appended in one single-parent
/// commit; the base, the entry, the pin and admission are checked.
fn with_resume(root: &Path, spec: &Value, run: &str, last: u64, batch: u64) -> (Value, Args, u64) {
    let repo = root.join("records");
    fs::create_dir_all(&repo).unwrap();
    fixture_git(&repo, &["init", "-q", "-b", "lead"]);
    let relative = "LANES/lead/reviews/cube-briefs-20261122/decl-20261124/d11/M5-MANIFEST.md";
    let path = repo.join(relative);
    let dir = path.parent().unwrap().to_path_buf();
    fs::create_dir_all(&dir).unwrap();
    let source = PathBuf::from(spec["manifest"]["path"].as_str().unwrap());
    copy_notes(source.parent().unwrap(), &dir);
    let base = fs::read_to_string(&source).unwrap();
    fs::write(&path, &base).unwrap();
    fixture_git(&repo, &["add", "--", relative]);
    fixture_git(&repo, &["commit", "-qm", "Pin the run"]);
    let mut manifest = base.clone();
    let seq = manifest.matches("## Entry ").count() + 1;
    append_entry(
        &mut manifest,
        seq,
        "resume",
        json!({"run_id":format!("m5-train/{run}"),"last_published_update":last,
            "resume_batch":batch}),
    );
    fs::write(&path, &manifest).unwrap();
    write_host_sidecar(&dir, seq as u64, "host-a", true);
    fixture_git(&repo, &["add", "--", relative]);
    fixture_git(&repo, &["commit", "-qm", "Record the host loss"]);
    assert!(
        fixture_git_out(&repo, &["show", &format!("HEAD~1:{relative}")]) == base.as_bytes(),
        "the base commit holds the pre-resume manifest"
    );
    let parents = fixture_git_out(&repo, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert!(
        String::from_utf8(parents)
            .unwrap()
            .split_whitespace()
            .count()
            == 2,
        "the resume entry is appended in one single-parent commit"
    );
    let entries = verify_m5_manifest_bytes(manifest.as_bytes()).expect("the extended manifest");
    assert!(
        entries.len() == seq
            && entries[seq - 1]["kind"] == "resume"
            && entries[seq - 1]["run_id"] == format!("m5-train/{run}"),
        "the last entry is the resume entry of the run"
    );
    let mut spec = spec.clone();
    spec["manifest"] = pinned(&path);
    assert!(
        spec["manifest"]["sha256"] == json!(sha256_hex(manifest.as_bytes())),
        "the pin names the extended manifest's bytes"
    );
    let inputs: m5::M5Inputs = serde_json::from_value(spec.clone()).unwrap();
    assert!(m5::admit(&inputs).is_ok(), "the extended manifest admits");
    let args = Args::parse(&[
        "m5-run".into(),
        root.display().to_string(),
        run.into(),
        root.join("m5-inputs").display().to_string(),
        "--threads".into(),
        "1".into(),
        "--resume-entry".into(),
        seq.to_string(),
        "--records-repository".into(),
        repo.display().to_string(),
    ])
    .unwrap();
    (spec, args, seq as u64)
}

/// Round 6 (item 1): a git command's output in a fixture repository, with the
/// fixture's identity and no background maintenance.
fn fixture_git_out(repo: &Path, args: &[&str]) -> Vec<u8> {
    let output = std::process::Command::new("git")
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
    assert!(output.status.success(), "a fixture git command");
    output.stdout
}

/// Round 6 (item 3): a test-limited launch of `run` stopped after publishing
/// `update`: its receipt says so, the update's commit names the batch and pins
/// the published checkpoint, nothing beyond is published and no batch of the
/// update is left pending.
fn assert_published(receipts: &[Value], root: &Path, run: &str, update: u64, what: &str) {
    let exit = receipts.last().expect("a receipt");
    assert!(
        exit["status"] == "test-limit" && exit["update"] == update,
        "{what}: stopped at the test limit after publishing the update"
    );
    let updates = root.join(run).join("updates");
    let folder = updates.join(format!("update-{update:04}"));
    let commit: Value =
        serde_json::from_slice(&fs::read(folder.join("commit.json")).unwrap()).unwrap();
    let checkpoint = fs::read(folder.join("checkpoint.json")).unwrap();
    assert!(
        commit["batch_index"] == update
            && commit["files"]["checkpoint.json"] == json!(sha256_hex(&checkpoint)),
        "{what}: the commit names the batch and pins the published checkpoint"
    );
    assert!(
        !updates.join(format!("update-{:04}", update + 1)).exists(),
        "{what}: nothing beyond the update is published"
    );
    assert!(
        !root
            .join(run)
            .join(format!("pending/update-{update:04}"))
            .exists(),
        "{what}: no batch of the update is left pending"
    );
}

/// Round 6 (item 2): both K2 commands without Gate 5, the committed host
/// record readable once (custody's own read) and failing on any later read:
/// each pauses (exit 75) with advice that clears nothing, no lineage lock and
/// the whole tree unchanged. With the first read failing too, custody's own
/// refusal stands (ResolveStore, naming the builder), the tree unchanged.
fn pauses_on_one_host_read(root: &Path, spec: &Value, k2: &str, lineage: u64) {
    let builder = m5_run_id(M5Phase::B1, lineage);
    for (reads, stage) in [
        (1, "m5-prepare"),
        (1, "m5-run"),
        (0, "m5-prepare"),
        (0, "m5-run"),
    ] {
        fs::write(root.join("m5-inputs"), spec.to_string()).unwrap();
        let before = tree_of(root);
        m5::TEST_HOST_READS.with(|left| left.set(Some(reads)));
        let result = m5_launch_unchecked(&m5_args(root, stage, k2));
        m5::TEST_HOST_READS.with(|left| left.set(None));
        let Err(error) = result else {
            panic!("{stage}: K2 without Gate 5 is never launched");
        };
        assert!(tree_of(root) == before, "{stage}: the tree is unchanged");
        assert!(
            !m5::lineage_lock_path(root, lineage).exists(),
            "{stage}: no lineage lock"
        );
        let message = error.to_string();
        assert!(
            message.contains("nothing is cleared") && !message.contains("have the lead clear"),
            "{stage}: the advice clears nothing"
        );
        if reads == 1 {
            assert!(
                error.is::<m5::K2Paused>() && exit_status(error.as_ref()) == m5::K2_PAUSED_EXIT,
                "{stage}: a healthy pause on custody's one read, exit 75"
            );
        } else {
            let (recovery, run, requested) = refusal_of(error.as_ref());
            assert!(
                recovery == m5::Recovery::ResolveStore && run == builder && requested == k2,
                "{stage}: custody's first-read refusal, naming the builder"
            );
        }
    }
}

/// Round 5 (finding 1): `stage` of `requested` on `root`, its lineage's
/// committed host record made unreadable (a directory in its place) right
/// after the plan's settlement resolved custody: a later read would fail.
fn launch_after_settlement(
    root: &Path,
    spec: &Value,
    stage: &str,
    requested: &str,
    lineage: u64,
) -> ResultBox<Vec<Value>> {
    m5::TEST_AFTER_SETTLEMENT.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move |root: &Path| {
            let committed = m5::prepare_host_path(root, lineage);
            fs::remove_file(&committed).unwrap();
            fs::create_dir_all(&committed).unwrap();
        }))
    });
    fs::write(root.join("m5-inputs"), spec.to_string()).unwrap();
    let result = m5_launch_unchecked(&m5_args(root, stage, requested));
    m5::TEST_AFTER_SETTLEMENT.with(|slot| *slot.borrow_mut() = None);
    result
}

/// Runs `stage` of `requested` on `root` with `hook` between the plan and the
/// apply's checks, and returns the refusal.
fn refused_after_plan(
    root: &Path,
    spec: &Value,
    stage: &str,
    requested: &str,
    hook: impl Fn(&Path) + 'static,
) -> Box<dyn std::error::Error> {
    m5::TEST_AFTER_PLAN.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    fs::write(root.join("m5-inputs"), spec.to_string()).unwrap();
    let result = m5_launch_unchecked(&m5_args(root, stage, requested));
    m5::TEST_AFTER_PLAN.with(|slot| *slot.borrow_mut() = None);
    let Err(error) = result else {
        panic!("the launch is refused");
    };
    error
}

#[test]
fn pr5_r4_k2s_prerequisites_name_the_run_they_read() {
    let lineage = trained_lineage_of(1);
    // Round 6 (item 2): without Gate 5, both commands pause on custody's one
    // read of the committed record.
    {
        let root = copy_of(&lineage);
        short_thread();
        pauses_on_one_host_read(&root.0, &lineage.spec, "k2", 1);
    }
    let gated = copy_of(&lineage);
    short_thread();
    let mut spec = lineage.spec.clone();
    let (_, worker) = with_gate_5(&gated.0, &mut spec);
    m5::TEST_D9_WORKER.with(|slot| *slot.borrow_mut() = Some(worker.clone()));
    crate::TEST_UPDATE_LIMIT.set(Some(1));

    // Before K2's preparation: B1's damage names B1 (its stored checkpoint 0,
    // a committed snapshot K1's roster names), K1's names K1. `m5_launch`
    // asserts the whole lineage root is unchanged by each refusal.
    type Damage = Box<dyn Fn(&Path)>;
    let prepare_cases: Vec<(&str, Damage, &str)> = vec![
        (
            "B1's stored checkpoint 0 truncated",
            Box::new(|root: &Path| truncate(&root.join("b1/initial/checkpoint.json"))),
            "b1",
        ),
        (
            "B1's committed update-16 snapshot damaged",
            Box::new(|root: &Path| damage(&b1_own_16(root))),
            "b1",
        ),
        (
            "K1's copy of B1's update-16 snapshot damaged",
            Box::new(|root: &Path| damage(&inherited_b1_16(root))),
            "k1",
        ),
        (
            "K1's final checkpoint truncated",
            Box::new(|root: &Path| truncate(&k1_last(root).join("checkpoint.json"))),
            "k1",
        ),
    ];
    for (what, damage, run) in &prepare_cases {
        let root = copy_of(&lineage);
        short_thread();
        damage(&root.0);
        let error = m5_launch(&m5_args(&root.0, "m5-prepare", "k2"), &spec).unwrap_err();
        assert_names(error.as_ref(), run, "k2", what);
        assert!(!root.0.join("k2").exists(), "{what}: K2 is not written");
    }
    // Round 5 (finding 1): an I/O fault on B1's provisional record never
    // reaches gated K2, whose custody is settled by the committed, authorized
    // host; an unreadable committed record is the custody's typed refusal,
    // naming b1 with advice that clears nothing (the binding is unknown).
    {
        let root = copy_of(&lineage);
        short_thread();
        fault_provisional(&root.0, 1);
        let k2 = m5_launch(&m5_args(&root.0, "m5-prepare", "k2"), &spec)
            .expect("B1's provisional record does not decide K2's preparation");
        assert!(
            k2.last().unwrap()["status"] == "prepared",
            "K2 is prepared with B1's provisional record faulted"
        );
    }
    {
        let root = copy_of(&lineage);
        short_thread();
        let committed = m5::prepare_host_path(&root.0, 1);
        fs::remove_file(&committed).unwrap();
        fs::create_dir_all(&committed).unwrap();
        let error = m5_launch(&m5_args(&root.0, "m5-prepare", "k2"), &spec).unwrap_err();
        let (recovery, run, requested) = refusal_of(error.as_ref());
        assert!(
            recovery == m5::Recovery::ResolveStore && run == "b1" && requested == "k2",
            "an unreadable committed record: custody's refusal, naming b1"
        );
        assert!(
            error.to_string().contains("nothing is cleared"),
            "an unreadable committed record clears nothing"
        );
    }
    // Round 5 (finding 1): a later read after successful resolution. The
    // committed record becomes unreadable once the plan has settled custody;
    // the plan's configurations carry the settled host, so the preparation
    // proceeds without reading it again.
    {
        let root = copy_of(&lineage);
        short_thread();
        let k2 = launch_after_settlement(&root.0, &spec, "m5-prepare", "k2", 1)
            .expect("the settled custody carries K2's preparation");
        assert!(
            k2.last().unwrap()["status"] == "prepared",
            "K2 is prepared on the settled custody"
        );
    }
    // After the plan: K1's endpoint lost before the start checks K1 again.
    {
        let root = copy_of(&lineage);
        short_thread();
        let b1_before = tree_of(&root.0.join("b1"));
        let error = refused_after_plan(&root.0, &spec, "m5-prepare", "k2", |root: &Path| {
            fs::remove_file(k1_last(root).join("checkpoint.json")).unwrap()
        });
        assert_names(
            error.as_ref(),
            "k1",
            "k2",
            "K1's endpoint lost after the plan",
        );
        assert!(
            !root.0.join("k2").exists(),
            "after the plan: K2 is not written"
        );
        assert!(
            tree_of(&root.0.join("b1")) == b1_before,
            "after the plan: B1 is unchanged"
        );
    }

    // A fresh start, then one gate update.
    let prepared = m5_launch(&m5_args(&gated.0, "m5-prepare", "k2"), &spec)
        .unwrap()
        .pop()
        .unwrap();
    let mut manifest = fs::read_to_string(spec["manifest"]["path"].as_str().unwrap()).unwrap();
    let seq = manifest.matches("## Entry ").count() + 1;
    append_entry(
        &mut manifest,
        seq,
        "training_run",
        json!({"run_id":"m5-train/k2","tripwire":prepared["tripwire"],
            "files":{"run.json":prepared["run_json_sha256"]}}),
    );
    m5_use_manifest(&gated.0, &mut spec, &manifest);
    spec["manifest_prefix_sha256"] = prepared["prefix_sha256"].clone();
    let stores = ["b1", "k1", "k2", "m5-timing"];
    let prepared_only = copy_named(&gated.0, &stores);
    let receipts = m5_launch_writes(&m5_args(&gated.0, "m5-run", "k2"), &spec).unwrap();
    assert_published(&receipts, &gated.0, "k2", 0, "K2's first update");
    // Round 5 (finding 1): a run of K2 with B1's provisional record faulted
    // publishes K2's next update.
    {
        let root = copy_named(&gated.0, &stores);
        short_thread();
        fault_provisional(&root.0, 1);
        let receipts = m5_launch_writes(&m5_args(&root.0, "m5-run", "k2"), &spec)
            .expect("B1's provisional record does not decide K2's run");
        assert_published(
            &receipts,
            &root.0,
            "k2",
            1,
            "K2's next update with B1's provisional record faulted",
        );
    }
    // Round 5 (finding 1): the same later read on a run of K2.
    {
        let root = copy_named(&gated.0, &stores);
        short_thread();
        let receipts = launch_after_settlement(&root.0, &spec, "m5-run", "k2", 1)
            .expect("the settled custody carries K2's run");
        assert_published(
            &receipts,
            &root.0,
            "k2",
            1,
            "K2's next update on the settled custody",
        );
    }
    // Round 5 (advisory 2): an actual M5 K2 opens only on its checked
    // predecessor: the plain pick-phase open of the published store and of the
    // journal alone is refused with the store unchanged.
    {
        let inputs: m5::M5Inputs = serde_json::from_value(spec.clone()).unwrap();
        let admitted = m5::admit(&inputs).unwrap();
        for journal_only in [false, true] {
            let root = copy_named(
                if journal_only {
                    &prepared_only.0
                } else {
                    &gated.0
                },
                &stores,
            );
            short_thread();
            let k2 = root.0.join("k2");
            if journal_only {
                fs::remove_file(k2.join("run.json")).unwrap();
                fs::remove_file(k2.join("initial/checkpoint.json")).unwrap();
            }
            let args = m5_args(&root.0, "m5-run", "k2");
            let config = m5::config(&args, &inputs, &admitted, "k2", OpenIntent::Run).unwrap();
            let before = tree_of(&k2);
            let Err(error) = TrainingDriver::open_existing_pick_phase(config, admitted.rows())
            else {
                panic!("the plain open is refused");
            };
            assert!(
                error.to_string().contains("checked predecessor"),
                "a plain open of an M5 K2 needs its checked predecessor"
            );
            assert!(tree_of(&k2) == before, "the plain open writes nothing");
        }
    }
    // Round 5 (advisory 2): an actual M5 K2 recovering an L3 host loss under its
    // signed resume entry (synthetic fixture custody: a same-host sidecar):
    // K1's damage names K1 with the store unchanged; intact, the interrupted
    // batch is replayed.
    for damaged in [true, false] {
        let root = copy_named(&gated.0, &stores);
        short_thread();
        fs::create_dir_all(root.0.join("k2/pending/update-0001/partial")).unwrap();
        fs::write(root.0.join("k2/runner-active.json"), b"null\n").unwrap();
        let (resume_spec, resume_args, seq) = with_resume(&root.0, &spec, "k2", 0, 1);
        if damaged {
            truncate(&k1_last(&root.0).join("checkpoint.json"));
            let error = m5_launch(&resume_args, &resume_spec).unwrap_err();
            assert_names(
                error.as_ref(),
                "k1",
                "k2",
                "K1's damage under a signed resume",
            );
            assert!(
                root.0.join("k2/pending/update-0001/partial").exists(),
                "the interrupted batch stays pending"
            );
        } else {
            let receipts = m5_launch_writes(&resume_args, &resume_spec)
                .expect("the signed resume recovers K2");
            assert_published(&receipts, &root.0, "k2", 1, "the replayed batch");
            let receipt: Value = serde_json::from_slice(
                &fs::read(root.0.join(format!("k2/resumes/entry-{seq:020}.json")))
                    .expect("the resume receipt"),
            )
            .expect("the resume receipt parses");
            assert!(
                receipt.is_object(),
                "the signed resume leaves its durable receipt"
            );
            assert!(
                !root.0.join("k2/pending/update-0001").exists(),
                "no interrupted batch is left"
            );
        }
    }

    // Reopens: B1's damage names B1 and K1's endpoint lost after the plan
    // names K1, with K2's store unchanged; K2's own damage keeps K2's
    // recovery (the local control).
    {
        let root = copy_named(&gated.0, &stores);
        short_thread();
        damage(&b1_own_16(&root.0));
        let error = m5_launch(&m5_args(&root.0, "m5-run", "k2"), &spec).unwrap_err();
        assert_names(
            error.as_ref(),
            "b1",
            "k2",
            "B1's snapshot damaged before a reopen",
        );
    }
    {
        let root = copy_named(&gated.0, &stores);
        short_thread();
        let k2_before = tree_of(&root.0.join("k2"));
        let error = refused_after_plan(&root.0, &spec, "m5-run", "k2", |root: &Path| {
            fs::remove_file(k1_last(root).join("checkpoint.json")).unwrap()
        });
        assert_names(
            error.as_ref(),
            "k1",
            "k2",
            "K1's endpoint lost after a reopen's plan",
        );
        assert!(
            tree_of(&root.0.join("k2")) == k2_before,
            "after a reopen's plan: K2 is unchanged"
        );
    }
    {
        let root = copy_named(&gated.0, &stores);
        short_thread();
        let copy = root.0.join("k2").join(
            inherited_b1_16(&root.0)
                .strip_prefix(root.0.join("k1"))
                .unwrap(),
        );
        damage(&copy);
        let error = m5_launch(&m5_args(&root.0, "m5-run", "k2"), &spec).unwrap_err();
        let (recovery, run, requested) = refusal_of(error.as_ref());
        assert!(
            recovery == m5::Recovery::SignedResume && run == "k2" && requested == "k2",
            "K2's own damage keeps K2's recovery"
        );
        assert!(
            error.downcast_ref::<m5::PrerequisiteFailure>().is_none(),
            "K2's own damage is no prerequisite refusal"
        );
    }

    // Finding 3: K2's persisted M5 binding is exactly its preparation's, in a
    // journal-only store and a published one: an absent or different gate
    // digest is refused before any write; the matching one reopens.
    let inputs: m5::M5Inputs = serde_json::from_value(spec.clone()).unwrap();
    let admitted = m5::admit(&inputs).unwrap();
    for journal_only in [true, false] {
        for (what, gate) in [
            ("absent", Some(Value::Null)),
            ("different", Some(json!("ab".repeat(32)))),
            ("matching", None),
        ] {
            let state = if journal_only {
                "journal-only"
            } else {
                "published"
            };
            let root = copy_named(&prepared_only.0, &stores);
            short_thread();
            let k2 = root.0.join("k2");
            if journal_only {
                fs::remove_file(k2.join("run.json")).unwrap();
                fs::remove_file(k2.join("initial/checkpoint.json")).unwrap();
            }
            if let Some(gate) = &gate {
                let (file, at) = if journal_only {
                    ("pick-boundary.json", "/config/m5/gate_config_sha256")
                } else {
                    ("run.json", "/m5/gate_config_sha256")
                };
                edit_json(&k2.join(file), |value| {
                    *value.pointer_mut(at).expect("the gate digest") = gate.clone()
                });
            }
            let args = m5_args(&root.0, "m5-run", "k2");
            let (_, k1) = m5::test_checked_k1(&args, &inputs, &admitted, 1).unwrap();
            let config = m5::config(&args, &inputs, &admitted, "k2", OpenIntent::Run).unwrap();
            let planned = TrainingDriver::planned_continuation_files(&k1, &config).unwrap();
            let before = tree_of(&k2);
            match TrainingDriver::open_continuation(&k1, config) {
                Ok(driver) => {
                    assert!(
                        gate.is_none(),
                        "{state} {what}: only the matching binding reopens"
                    );
                    drop(driver);
                    for (path, bytes) in &planned {
                        assert!(
                            fs::read(k2.join(path)).unwrap() == *bytes,
                            "{state} {what}: each planned file stands as planned"
                        );
                    }
                }
                Err(error) => {
                    assert!(
                        gate.is_some(),
                        "{state} {what}: the matching binding reopens"
                    );
                    assert!(
                        matches!(
                            error,
                            ContinuationError::Own(TrainingDriverError::Damaged(_))
                        ) && error.to_string().contains("persisted M5 binding"),
                        "{state} {what}: K2's own damage, its binding"
                    );
                    assert!(tree_of(&k2) == before, "{state} {what}: nothing is written");
                }
            }
        }
    }

    // Finding 4: the roster's ancestry is bounded by phase. The lineage's own
    // overlapping update-16 snapshots (B1's and K1's) stand; a builder naming
    // a predecessor, K1 continuing (itself or B1) and K1 picking after another
    // lineage's builder are refused at once, each naming a run.
    let k1_of = |root: &Path| -> RunConfig {
        let mut config: RunConfig =
            serde_json::from_slice(&fs::read(root.join("k1/run.json")).unwrap()).unwrap();
        config.root = root.join("k1");
        config.runtime_host = Some("host-a".to_owned());
        config
    };
    {
        let root = copy_of(&lineage);
        TrainingDriver::check_predecessor_league_by_run(&k1_of(&root.0))
            .expect("the lineage's overlapping snapshots stand");
    }
    let boundary: Value =
        serde_json::from_slice::<Value>(&fs::read(lineage.root.0.join("k1/run.json")).unwrap())
            .unwrap()["boundary"]
            .clone();
    type Edit = Box<dyn Fn(&Path)>;
    // (what, edit, the run named, the specific ancestry cause)
    let phase_cases: Vec<(&str, Edit, &str, &str)> = vec![
        (
            "B1 names K1's boundary",
            Box::new(move |root: &Path| {
                let boundary = boundary.clone();
                edit_json(&root.join("b1/run.json"), move |value| {
                    value["boundary"] = boundary.clone()
                })
            }),
            "b1",
            "a builder inherits nothing",
        ),
        (
            "K1 continues itself",
            Box::new(|root: &Path| {
                edit_json(&root.join("k1/run.json"), |value| {
                    value["boundary"] = Value::Null;
                    value["continues"] = json!({"run":"k1","final_state_sha256":"ab".repeat(32)});
                })
            }),
            "k1",
            "is already on its roster's chain",
        ),
        (
            "K1 continues B1",
            Box::new(|root: &Path| {
                edit_json(&root.join("k1/run.json"), |value| {
                    value["boundary"] = Value::Null;
                    value["continues"] = json!({"run":"b1","final_state_sha256":"ab".repeat(32)});
                })
            }),
            "b1",
            "is not the run its boundary names in this lineage",
        ),
        (
            "K1 picks after another lineage's builder",
            Box::new(|root: &Path| {
                // A readable builder of lineage 2, so the lineage check
                // decides (round 5, advisory 1).
                fs::create_dir_all(root.join("b2")).unwrap();
                fs::copy(root.join("b1/run.json"), root.join("b2/run.json")).unwrap();
                edit_json(&root.join("b2/run.json"), |value| {
                    value["run"] = json!("b2");
                    value["m5"]["lineage"] = json!(2);
                });
                edit_json(&root.join("k1/run.json"), |value| {
                    value["boundary"]["builder_run"] = json!("b2");
                })
            }),
            "b2",
            "is not the run its boundary names in this lineage",
        ),
    ];
    for (what, edit, run, cause) in &phase_cases {
        let root = copy_of(&lineage);
        edit(&root.0);
        let Err(error) = TrainingDriver::check_predecessor_league_by_run(&k1_of(&root.0)) else {
            panic!("the ancestry is refused");
        };
        assert!(
            matches!(&error, ContinuationError::Predecessor { run: failed, .. } if failed == run),
            "{what}: the refusal names the run read"
        );
        assert!(
            matches!(error.error(), TrainingDriverError::Damaged(_))
                && error.to_string().contains(cause),
            "{what}: the specific ancestry cause"
        );
    }
    crate::TEST_UPDATE_LIMIT.set(None);
}

#[test]
fn pr5_r4_a_restart_lineage_continues_through_its_checked_k1r2() {
    // Findings 1 and 2 on the restart lineage 2 (b2, k1r2, k2r2): B2's damage
    // before K2r2's preparation names b2; a fresh start and a checked reopen
    // play the gate; K1r2's endpoint lost after a reopen's plan names k1r2.
    let lineage = trained_lineage_of(2);
    // Round 6 (item 2): the ungated pause on the restart lineage too.
    {
        let paused = copy_of(&lineage);
        short_thread();
        pauses_on_one_host_read(&paused.0, &lineage.spec, "k2r2", 2);
    }
    let root = copy_of(&lineage);
    short_thread();
    let mut spec = lineage.spec.clone();
    let (gate, worker) = with_gate_5(&root.0, &mut spec);
    m5::TEST_D9_WORKER.with(|slot| *slot.borrow_mut() = Some(worker.clone()));
    crate::TEST_UPDATE_LIMIT.set(Some(1));
    // Round 5 (finding 2): the republished manifest admits, its signed restart
    // note beside it, before any damage.
    {
        let inputs: m5::M5Inputs = serde_json::from_value(spec.clone()).unwrap();
        assert!(
            m5::admit(&inputs).is_ok(),
            "the restart lineage's manifest admits with its signed notes"
        );
    }
    {
        let damaged = copy_of(&lineage);
        short_thread();
        truncate(&damaged.0.join("b2/initial/checkpoint.json"));
        let error = m5_launch(&m5_args(&damaged.0, "m5-prepare", "k2r2"), &spec).unwrap_err();
        assert_names(error.as_ref(), "b2", "k2r2", "B2's checkpoint 0 truncated");
        assert!(
            !damaged.0.join("k2r2").exists(),
            "B2's damage: K2r2 is not written"
        );
    }
    // Round 5 (finding 1) on the restart lineage: B2's provisional record
    // faulted does not decide K2r2's preparation.
    {
        let faulted = copy_of(&lineage);
        short_thread();
        fault_provisional(&faulted.0, 2);
        let k2 = m5_launch(&m5_args(&faulted.0, "m5-prepare", "k2r2"), &spec)
            .expect("B2's provisional record does not decide K2r2's preparation");
        assert!(
            k2.last().unwrap()["status"] == "prepared",
            "K2r2 is prepared with B2's provisional record faulted"
        );
    }
    let prepared = m5_launch(&m5_args(&root.0, "m5-prepare", "k2r2"), &spec)
        .unwrap()
        .pop()
        .unwrap();
    let run_json: Value =
        serde_json::from_slice(&fs::read(root.0.join("k2r2/run.json")).unwrap()).unwrap();
    assert!(
        run_json["continues"]["run"] == "k1r2" && run_json["m5"]["lineage"] == 2,
        "K2r2 continues its lineage's K1r2"
    );
    assert!(
        run_json["m5"]["gate_config_sha256"].is_string(),
        "K2r2 binds the gate's config"
    );
    let mut manifest = fs::read_to_string(spec["manifest"]["path"].as_str().unwrap()).unwrap();
    let seq = manifest.matches("## Entry ").count() + 1;
    append_entry(
        &mut manifest,
        seq,
        "training_run",
        json!({"run_id":"m5-train/k2r2","tripwire":prepared["tripwire"],
            "files":{"run.json":prepared["run_json_sha256"]}}),
    );
    m5_use_manifest(&root.0, &mut spec, &manifest);
    spec["manifest_prefix_sha256"] = prepared["prefix_sha256"].clone();
    for update in 0..2u64 {
        let receipts = m5_launch_writes(&m5_args(&root.0, "m5-run", "k2r2"), &spec).unwrap();
        assert_published(&receipts, &root.0, "k2r2", update, "K2r2's next update");
        let receipt: Value = serde_json::from_slice(
            &fs::read(
                root.0
                    .join(format!("k2r2/updates/update-{update:04}/update.json")),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(
            receipt["pilot"]["pin"] == json!(gate.checkpoint_sha256),
            "each K2r2 update plays the gate"
        );
    }
    // Round 5 (finding 1): the later read after successful resolution, on a
    // run of K2r2.
    {
        let settled = copy_named(&root.0, &["b2", "k1r2", "k2r2", "m5-timing"]);
        short_thread();
        let receipts = launch_after_settlement(&settled.0, &spec, "m5-run", "k2r2", 2)
            .expect("the settled custody carries K2r2's run");
        assert_published(
            &receipts,
            &settled.0,
            "k2r2",
            2,
            "K2r2's next update on the settled custody",
        );
    }
    // Round 5 (finding 1): B2's provisional record faulted does not decide a
    // run of K2r2 either.
    {
        let faulted = copy_named(&root.0, &["b2", "k1r2", "k2r2", "m5-timing"]);
        short_thread();
        fault_provisional(&faulted.0, 2);
        let receipts = m5_launch_writes(&m5_args(&faulted.0, "m5-run", "k2r2"), &spec)
            .expect("B2's provisional record does not decide K2r2's run");
        assert_published(
            &receipts,
            &faulted.0,
            "k2r2",
            2,
            "K2r2's next update with B2's provisional record faulted",
        );
    }
    {
        let reopen = copy_named(&root.0, &["b2", "k1r2", "k2r2", "m5-timing"]);
        short_thread();
        let k2_before = tree_of(&reopen.0.join("k2r2"));
        let error = refused_after_plan(&reopen.0, &spec, "m5-run", "k2r2", |root: &Path| {
            fs::remove_file(root.join(format!(
                "k1r2/updates/update-{:04}/checkpoint.json",
                SHORT.1 - 1
            )))
            .unwrap()
        });
        assert_names(
            error.as_ref(),
            "k1r2",
            "k2r2",
            "K1r2's endpoint lost after a reopen's plan",
        );
        assert!(
            tree_of(&reopen.0.join("k2r2")) == k2_before,
            "K2r2 is unchanged"
        );
    }
    crate::TEST_UPDATE_LIMIT.set(None);
}
