//! The signed file that admits a run. Schedule, file and build are invented.
use super::dealt_hand_tests::{child, fixture, part, profile, refusal, renamed};
use super::*;
use std::fs;
use std::process::Stdio;

const COMMIT: &str = "1111111111111111111111111111111111111111";
const TREE: &str = "2222222222222222222222222222222222222222";
const PROGRAM: &str = "3333333333333333333333333333333333333333333333333333333333333333";
const INVENTED: Build = Build {
    commit: COMMIT,
    tree: TREE,
    clean: "true",
    executable_sha256: || Ok(PROGRAM.to_owned()),
};

/// One folder with the four invented games of the by-name fixture.
struct Desk {
    dir: PathBuf,
    dealer: String,
    schedule: String,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Desk {
    fn new(name: &str) -> Self {
        Self::with(name, fixture(false))
    }

    /// The same games under the name of a rehearsal.
    fn rehearsal(name: &str) -> Self {
        Self::with(name, renamed(fixture(false), "rehearsal-\u{e9}"))
    }

    fn with(name: &str, (dealer, schedule): (String, String)) -> Self {
        let dir = tests::temp_dir(name);
        fs::write(dir.join("schedule.json"), &schedule).unwrap();
        Self {
            dir,
            dealer,
            schedule,
        }
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_str().unwrap().to_owned()
    }

    /// The form that fits this desk, with the games in two blocks.
    fn form(&self) -> Value {
        let doc: Value = serde_json::from_str(&self.schedule).unwrap();
        json!({
            "schema": "census-authorization/v1",
            "scope": "confirming-census",
            "program": {
                "namespace": doc["namespace"], "run": "one", "update_start": 3, "update_end": 4,
                "blocks": [[0, 2], [2, 4]], "parts": [],
                "cube_hand_profile": "cube-hand/v2", "hand_knowledge_by_name_v2": true,
                "hand_profile_sha256":
                    "78e89d96791381c9b0737e6824f32e3533d1fa28b1f3b58cc1ff4432aa969296",
                "hand_decision_sha256":
                    "2a4a106db58e0672e7f3bb8ccfb13bee3603f76a0fe9672c34ef7b197d24daf9",
                "opening": "london-handoff/v1",
                "run_record": "cube_b_census_run/v3", "game_record": "cube_b_census_game/v3",
                "max_driver_decisions": 16384, "max_physical_decisions": 16384,
                "max_policy_steps": 32768, "max_stack_objects": 128,
                "liveness": "per-decision-v1", "watchdog_seconds": 600,
                "git_commit": COMMIT, "git_tree": TREE, "executable_sha256": PROGRAM,
                "card_db_hash": format!("{KERNEL_CARDDB_HASH:016x}"),
                "pool_sha256": doc["pool_sha256"], "constants_sha256": doc["constants_sha256"],
                "dealer_sha256": sha256_hex(self.dealer.as_bytes()),
                "schedule_sha256": sha256_hex(self.schedule.as_bytes()),
            },
            "starter": {"hosts": [{"name": "invented", "workers": 12}], "any other name": null},
        })
    }

    /// A run of the games `[start, end)`. The digest is that of `page`.
    fn run(&self, page: &str, start: u64, end: u64) -> Args {
        fs::write(self.dir.join("signed.md"), page).unwrap();
        let flags = [
            ("--mode", DEALT_V2.to_owned()),
            ("--schedule", self.path("schedule.json")),
            ("--schedule-sha256", sha256_hex(self.schedule.as_bytes())),
            ("--dealer-sha256", sha256_hex(self.dealer.as_bytes())),
            ("--episode-start", start.to_string()),
            ("--episode-end", end.to_string()),
            ("--authorization", self.path("signed.md")),
            ("--authorization-sha256", sha256_hex(page.as_bytes())),
        ];
        let raw = flags.into_iter().flat_map(|(k, v)| [k.to_owned(), v]);
        Args {
            build: INVENTED,
            ..Args::parse(raw.collect()).unwrap()
        }
    }

    fn refuses(&self, page: &str) -> String {
        refusal(&self.run(page, 0, 2))
    }

    fn files(&self) -> Vec<std::ffi::OsString> {
        let mut names: Vec<_> = fs::read_dir(&self.dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    }
}

/// A page as people sign it, with a command in another fenced block.
fn page(form: impl std::fmt::Display) -> String {
    format!("# Invented\n\n```\na command\n```\n\n```json\n{form}\n```\n\nSigned: nobody\n")
}

fn set(args: &Args, name: &str, value: &str) -> Args {
    let mut args = Args {
        values: args.values.clone(),
        passthrough: args.passthrough.clone(),
        build: args.build,
    };
    args.values.insert(name.to_owned(), value.to_owned());
    args
}

#[test]
fn issue1342_signed_census_compares_every_value() {
    let desk = Desk::new("signed-values");
    let form = desk.form();
    load_run(&desk.run(&page(&form), 0, 2)).unwrap();
    let program = form["program"].as_object().unwrap();
    assert_eq!(program.len(), 27);
    for (name, value) in program {
        // The same type with another value.
        let other = match value {
            Value::Bool(on) => json!(!on),
            Value::Number(n) => json!(n.as_u64().unwrap() + 1),
            Value::String(text) => {
                // The last letter of the invented name has two bytes.
                let mut other = text.clone();
                let last = if other.pop() == Some('0') { '1' } else { '0' };
                other.push(last);
                json!(other)
            }
            _ => json!([[0, 2], [2, 5]]),
        };
        let mut wrong = vec![other, json!(null), json!([value]), json!({"x": value})];
        // The same text as another type.
        wrong.push(match value {
            Value::Number(n) => json!(n.as_u64().unwrap() as f64),
            Value::String(text) => json!(text.len()),
            other => json!(other.to_string()),
        });
        for value in wrong {
            let mut form = form.clone();
            form["program"][name] = value;
            let error = desk.refuses(&page(&form));
            assert!(error.contains(name.as_str()), "{name}: {error}");
        }
        let mut form = form.clone();
        form["program"].as_object_mut().unwrap().remove(name);
        let error = desk.refuses(&page(&form));
        assert!(error.contains(name.as_str()), "{name}: {error}");
    }
}

#[test]
fn issue1342_signed_census_checks_the_run_itself() {
    let desk = Desk::new("signed-run");
    let run = desk.run(&page(desk.form()), 0, 2);
    let other = |build: Build| {
        refusal(&Args {
            build,
            ..set(&run, "--workers", "1")
        })
    };
    assert!(other(Build {
        commit: TREE,
        ..INVENTED
    })
    .contains("git_commit"));
    assert!(other(Build {
        tree: COMMIT,
        ..INVENTED
    })
    .contains("git_tree"));
    assert!(other(Build {
        clean: "false",
        ..INVENTED
    })
    .contains("clean source"));
    let program = || Ok("4".repeat(64));
    let program = Build {
        executable_sha256: program,
        ..INVENTED
    };
    assert!(other(program).contains("executable_sha256"));
    let unknown = || Err("no file".to_owned());
    let unknown = Build {
        executable_sha256: unknown,
        ..INVENTED
    };
    assert!(other(unknown).contains("no file"));

    for (name, value, reason) in [
        ("--watchdog-seconds", "601", "watchdog_seconds"),
        ("--max-driver-decisions", "16385", "not the A2.1 caps"),
        ("--max-stack-objects", "none", "not the A2.1 caps"),
        ("--allow-non-a2-caps", "true", "does not apply"),
        ("--allow-non-a2-caps", "false", "does not apply"),
    ] {
        assert!(refusal(&set(&run, name, value)).contains(reason), "{name}");
    }
    // Another schedule that is right in itself, with a file for this one.
    let (dealer, schedule) = fixture(true);
    fs::write(desk.dir.join("schedule.json"), &schedule).unwrap();
    let run = set(&run, "--dealer-sha256", &sha256_hex(dealer.as_bytes()));
    let run = set(&run, "--schedule-sha256", &sha256_hex(schedule.as_bytes()));
    assert!(refusal(&run).contains("dealer_sha256"));

    // The real program names the build it comes from and its own file.
    let real = Args::parse(Vec::new()).unwrap().build;
    assert_eq!(real.commit, env!("MTG_KERNEL_BUILD_GIT_HEAD"));
    assert_eq!(real.tree, env!("MTG_KERNEL_BUILD_GIT_TREE"));
    assert_eq!(real.clean, env!("MTG_KERNEL_BUILD_GIT_CLEAN"));
    let file = fs::read(std::env::current_exe().unwrap()).unwrap();
    assert_eq!((real.executable_sha256)().unwrap(), sha256_hex(&file));
}

#[test]
fn issue1342_signed_census_refuses_another_form() {
    let desk = Desk::new("signed-form");
    let form = desk.form();
    let text = form.to_string();
    // A name twice, at the top, in `program` and deep in `starter`.
    for entry in [
        r#""scope":"confirming-census""#,
        r#""run":"one""#,
        r#""workers":12"#,
    ] {
        assert_eq!(text.matches(entry).count(), 1);
        let double = text.replace(entry, &format!("{entry},{entry}"));
        assert!(desk.refuses(&page(double)).contains("duplicate"), "{entry}");
    }
    let list = |object: &Value| -> Value {
        let values = object.as_object().unwrap().values();
        values.cloned().collect()
    };
    for (name, value) in [
        ("schema", json!("census-authorization/v2")),
        ("scope", json!("confirming_census")),
        ("scope", json!(null)),
        ("program", list(&form["program"])),
        ("program", json!(null)),
        ("starter", json!([])),
        ("starter", json!("")),
        ("starter", json!(null)),
        ("extra", json!(1)),
    ] {
        let mut wrong = form.clone();
        wrong[name] = value;
        let error = desk.refuses(&page(&wrong));
        assert!(error.contains(name), "{name}: {error}");
        wrong.as_object_mut().unwrap().remove(name);
        // Without the extra name it is the right form again.
        if name != "extra" {
            let error = desk.refuses(&page(&wrong));
            assert!(error.contains(name), "{name}: {error}");
        }
    }
    let mut extra = form.clone();
    extra["program"]["extra"] = json!(1);
    assert!(desk.refuses(&page(&extra)).contains("extra"));
    desk.refuses(&page(list(&form)));
    desk.refuses(&page(format!("{form} {form}")));
}

#[test]
fn issue1342_signed_census_finds_exactly_one_form() {
    let desk = Desk::new("signed-page");
    let good = page(desk.form());
    // The longest file that is allowed, and an end without a line break.
    let filled = |bytes: usize| format!("{good}{}", "x".repeat(bytes - good.len()));
    load_run(&desk.run(&filled(65_536), 0, 2)).unwrap();
    let form = format!("```json\n{}\n```", desk.form());
    load_run(&desk.run(&form, 0, 2)).unwrap();
    for (page, reason) in [
        (filled(65_537), "longer than"),
        (String::new(), "no form"),
        (good.replace("```json", "```"), "no form"),
        (good.replace("```json", " ```json"), "no form"),
        (good.replace("```json", "```JSON"), "no form"),
        (good.replace("```json", "```json "), "no form"),
        (form.trim_end_matches('`').to_owned(), "no end"),
        (good.replace("}\n```\n", "}\n ```\n"), "no end"),
        (good.repeat(2), "two forms"),
        (good.replace("```json", "```json\n```json"), "two forms"),
        (good.replace('\n', "\r\n"), "CR line ends"),
    ] {
        let error = desk.refuses(&page);
        assert!(error.contains(reason), "{reason}: {error}");
    }

    // Neither a wrong digest nor half of the pair counts as "no file".
    let run = desk.run(&good, 0, 2);
    let digest = sha256_hex(good.as_bytes());
    for wrong in ["", &digest[1..], &digest.to_uppercase(), PROGRAM] {
        let run = set(&run, "--authorization-sha256", wrong);
        assert!(refusal(&run).contains(&digest), "{wrong}");
    }
    for name in ["--authorization", "--authorization-sha256"] {
        let mut half = set(&run, "--workers", "1");
        half.values.remove(name);
        assert!(refusal(&half).contains("belong together"));
    }
    for missing in ["", &desk.path("missing.md")] {
        refusal(&set(&run, "--authorization", missing));
    }
}

/// A run is one entry of `blocks` or one of `parts`, never a range that
/// somebody chose inside of one.
#[test]
fn issue1342_signed_census_admits_only_a_signed_range() {
    let desk = Desk::new("signed-range");
    let ranges = |blocks: &Value, parts: &Value| {
        let mut form = desk.form();
        form["program"]["blocks"] = blocks.clone();
        form["program"]["parts"] = parts.clone();
        page(form)
    };
    // The second file is signed after a hang of game 1, the third after one of
    // game 0, where nothing is left in front of it.
    for (blocks, parts) in [
        (json!([[0, 2], [2, 4]]), json!([])),
        (json!([[0, 4]]), json!([[0, 1], [2, 4]])),
        (json!([[0, 2], [2, 4]]), json!([[1, 2]])),
    ] {
        let page = ranges(&blocks, &parts);
        for start in 0..4_u64 {
            for end in start + 1..=4 {
                let entry = json!([start, end]);
                let holds = |list: &Value| list.as_array().unwrap().contains(&entry);
                let list = if holds(&blocks) {
                    "blocks"
                } else if holds(&parts) {
                    "parts"
                } else {
                    let error = refusal(&desk.run(&page, start, end));
                    assert!(error.contains("no entry of blocks or parts"), "{error}");
                    continue;
                };
                let record = load_run(&desk.run(&page, start, end)).unwrap().record;
                assert_eq!(json!([record["index_start"], record["index_end"]]), entry);
                assert_eq!(record["qualification"], true);
                let block = match (blocks.as_array().unwrap().len(), start) {
                    (1, _) => json!([0, 4]),
                    (_, 0 | 1) => json!([0, 2]),
                    _ => json!([2, 4]),
                };
                assert_eq!(
                    record["signed_range"],
                    json!({"list": list, "entry": entry, "block": block})
                );
            }
        }
    }

    let refuses = |blocks: &Value, parts: &Value, name: &str| {
        let error = desk.refuses(&ranges(blocks, parts));
        assert!(error.starts_with(&desk.path("signed.md")), "{error}");
        assert!(error.contains(name), "{blocks} {parts}: {error}");
    };
    for blocks in [
        json!([]),
        json!([[0, 2]]),
        json!([[0, 2], [2, 5]]),
        json!([[0, 2], [3, 4]]),
        json!([[0, 2], [1, 4]]),
        json!([[1, 2], [2, 4]]),
        json!([[2, 4], [0, 2]]),
        json!([[0, 2], [2, 2], [2, 4]]),
        json!([[0, 2, 4]]),
        json!([[0], [2, 4]]),
        json!([[0, 2], [2, "4"]]),
    ] {
        refuses(&blocks, &json!([]), "blocks");
    }
    for (blocks, parts) in [
        // A whole block, two blocks at once, and games that don't exist.
        (json!([[0, 2], [2, 4]]), json!([[0, 2]])),
        (json!([[0, 2], [2, 4]]), json!([[1, 3]])),
        (json!([[0, 2], [2, 4]]), json!([[0, 4]])),
        (json!([[0, 2], [2, 4]]), json!([[3, 5]])),
        // Empty, backwards, in the wrong order, twice, and with a common game.
        (json!([[0, 2], [2, 4]]), json!([[0, 0]])),
        (json!([[0, 2], [2, 4]]), json!([[1, 0]])),
        (json!([[0, 2], [2, 4]]), json!([[3, 4], [0, 1]])),
        (json!([[0, 2], [2, 4]]), json!([[0, 1], [0, 1]])),
        (json!([[0, 2], [2, 4]]), json!([[0, 1], [1, 1]])),
        // No pairs of whole numbers.
        (json!([[0, 2], [2, 4]]), json!([[0]])),
        (json!([[0, 2], [2, 4]]), json!([[0, 1, 2]])),
        (json!([[0, 2], [2, 4]]), json!([[0, "1"]])),
        (json!([[0, 2], [2, 4]]), json!([[0.0, 1]])),
        (json!([[0, 2], [2, 4]]), json!([[-1, 1]])),
        (json!([[0, 2], [2, 4]]), json!([0, 1])),
    ] {
        refuses(&blocks, &parts, "parts");
    }
    // Parts with a common game, in one block that is large enough for them.
    let error = refusal(&desk.run(&ranges(&json!([[0, 4]]), &json!([[0, 2], [1, 3]])), 0, 4));
    assert!(error.contains("parts: [1, 3)"), "{error}");
}

#[test]
fn issue1342_signed_census_marks_the_run_and_each_row() {
    let real = Desk::new("signed-rows");
    let rehearsal = Desk::rehearsal("signed-rehearsal");
    let mut played: Vec<(Run, [Part; 2], Vec<String>)> = Vec::new();
    for (desk, scope, qualifies) in [
        (&real, "confirming-census", true),
        (&real, "byte-check", false),
        (&rehearsal, "rehearsal-confirming-census", false),
        (&rehearsal, "rehearsal-byte-check", false),
    ] {
        let mut form = desk.form();
        form["scope"] = json!(scope);
        let page = page(&form);
        let request = desk.run(&page, 0, 2);
        let run = load_run(&request).unwrap();
        let record = &run.record;
        assert_eq!(record["qualification"], qualifies);
        assert_eq!(record["watchdog_seconds"], 600);
        assert_eq!(record["binary"]["executable_sha256"], PROGRAM);
        assert_eq!(record["caps"]["a2_caps"], true);
        assert_eq!(record["starter_not_checked_here"], form["starter"]);
        let admission = &record["admission"];
        assert_eq!(admission["qualification"], qualifies);
        assert_eq!(admission["authorization_scope"], scope);
        assert_eq!(
            admission["authorization_sha256"],
            sha256_hex(page.as_bytes())
        );

        // Whole games under the signed limits, one worker for each.
        let folder = desk.dir.join(scope);
        fs::create_dir(&folder).unwrap();
        let parts = [part(&folder, 0, 1), part(&folder, 1, 2)];
        for part in &parts {
            worker(&child(&request, part)).unwrap();
        }
        let (out, path) = (folder.join("all.jsonl"), folder.join("run.json"));
        let games = profiled::publish(profile(&run), &run, &parts, &out, &path).unwrap();
        assert_eq!(games, 2);
        assert_eq!(fs::read_to_string(path).unwrap(), run.record_text());
        let rows = fs::read_to_string(out).unwrap();
        let rows: Vec<String> = rows.lines().map(str::to_owned).collect();
        for row in &rows {
            let game: Value = serde_json::from_str(row).unwrap();
            assert_eq!(&game["admission"], admission);
            assert_eq!(game["completed"], true);
        }
        played.push((run, parts, rows));
    }

    // Each run takes its own rows, cursors and parts and those of no other
    // run. So nothing from a rehearsal gets into a real run.
    for (a, (run, _, _)) in played.iter().enumerate() {
        let census = profile(run);
        for (b, (other, parts, rows)) in played.iter().enumerate() {
            for (part, row) in parts.iter().zip(rows) {
                let index = part.start;
                assert_eq!(census.verify_played(index, row).is_ok(), a == b);
                let cursor = profile(other).progress(index);
                let named = profiled::progress_index(census, &cursor, part);
                assert_eq!(named, (a == b).then_some(index), "{a} {b}");
            }
            let path = |end: &str| real.dir.join(format!("{a}-{b}.{end}"));
            let (out, record) = (path("jsonl"), path("json"));
            let published = profiled::publish(census, run, parts, &out, &record);
            assert_eq!(published.is_ok(), a == b, "{a} {b}");
            assert_eq!([out.exists(), record.exists()], [a == b; 2]);
        }
    }

    // Neither kind of file admits the other kind of games.
    for (desk, other, scopes) in [
        (&real, &rehearsal, ["confirming-census", "byte-check"]),
        (
            &rehearsal,
            &real,
            ["rehearsal-confirming-census", "rehearsal-byte-check"],
        ),
    ] {
        for scope in scopes {
            let mut form = desk.form();
            form["scope"] = json!(scope);
            load_run(&desk.run(&page(&form), 0, 2)).unwrap();
            let error = other.refuses(&page(&form));
            assert!(error.contains("dealer_sha256"), "{error}");
            // Nor does it if everything else in it is right.
            let mut form = other.form();
            form["scope"] = json!(scope);
            let error = other.refuses(&page(&form));
            assert!(error.contains("doesn't go with scope"), "{error}");
        }
    }
}

#[test]
fn issue1342_signed_census_is_checked_by_every_worker() {
    let desk = Desk::new("signed-worker");
    let request = desk.run(&page(desk.form()), 0, 2);
    let run = load_run(&request).unwrap();
    let parts = [part(&desk.dir, 0, 1), part(&desk.dir, 1, 2)];
    let [part, _] = &parts;
    let worker_args = child(&request, part);
    assert_eq!(load_run(&worker_args).unwrap().record, run.record);
    // Not even a file that would fit takes the place of the first one.
    let mut other = desk.form();
    other["scope"] = json!("byte-check");
    for text in [page(&other), String::new()] {
        fs::write(desk.dir.join("signed.md"), text).unwrap();
        assert!(worker(&worker_args).unwrap_err().contains("SHA-256"));
        assert!(!part.out.exists() && !part.progress.exists());
    }
    fs::remove_file(desk.dir.join("signed.md")).unwrap();
    assert!(worker(&worker_args).is_err());
    assert!(!part.out.exists() && !part.progress.exists());

    // The supervisor takes nothing from workers without the signed file.
    for part in &parts {
        let mut bare = child(&request, part);
        bare.values.remove("--authorization");
        bare.values.remove("--authorization-sha256");
        worker(&bare).unwrap();
        let row = fs::read_to_string(&part.out).unwrap();
        let verified = profile(&run).verify_played(part.start, row.trim_end());
        assert!(verified.is_err());
    }
    let (out, path) = (desk.dir.join("all.jsonl"), desk.dir.join("run.json"));
    assert!(profiled::publish(profile(&run), &run, &parts, &out, &path).is_err());
    assert!(!out.exists() && !path.exists());
}

/// A worker that dies ends the run, with a signed file and without. Nobody
/// plays its games again, and nothing is published. The dying worker is this
/// test program itself. It doesn't know `--mode`, so it ends at once.
#[test]
fn issue1342_a_dead_worker_ends_the_by_name_census() {
    let desk = Desk::new("signed-death");
    let signed = desk.run(&page(desk.form()), 0, 2);
    let mut unsigned = set(&signed, "--workers", "2");
    unsigned.values.remove("--authorization");
    unsigned.values.remove("--authorization-sha256");
    let dies_in_game_0 = |args: &Args, name: &str| {
        let folder = desk.dir.join(name);
        fs::create_dir(&folder).unwrap();
        let run = load_run(args).unwrap();
        let mut parts = [part(&folder, 0, 2)];
        let cursor = match &run.source {
            Source::Profiled(census) => census.progress(0),
            _ => "0".to_owned(),
        };
        fs::write(&parts[0].progress, cursor).unwrap();
        fs::write(&parts[0].out, "").unwrap();
        let watchdog = Duration::from_secs(600);
        let mut said: Vec<u8> = Vec::new();
        let error = collect_parts(args, &run, &mut parts, watchdog, &mut said).unwrap_err();
        assert!(parts[0].child.is_none());
        let rows = fs::read_to_string(&parts[0].out).unwrap().lines().count();
        (error, parts[0].next, rows, events(&said))
    };
    for (name, args) in [("signed", &signed), ("unsigned", &unsigned)] {
        let (error, next, rows, said) = dies_in_game_0(args, name);
        assert!(error.contains("stopping the run"), "{error}");
        assert_eq!((next, rows), (0, 0));
        // Its end is said once, as something that it did by itself.
        let [ended] = &said[..] else {
            panic!("{said:?}")
        };
        assert_eq!(ended["event"], "worker_ended");
        assert_eq!(ended["worker"], 0);
        assert_eq!(ended["games"], json!([0, 2]));
        assert_eq!(ended["ended_by_program"], false);
        assert_ne!(ended["status"], "Exit(0)");
        assert!(ended["process"].is_u64());
        // The whole run with two workers.
        let (out, record) = (desk.path("all.jsonl"), desk.path("run.json"));
        let mut args = set(args, "--workers", "2");
        args = set(&args, "--out", &out);
        args = set(&args, "--record", &record);
        let error = supervise(&args).unwrap_err();
        assert!(error.contains("stopping the run"), "{error}");
        assert!(!Path::new(&out).exists() && !Path::new(&record).exists());
    }
    // In an older mode the same death gets a row, and a new worker goes on.
    let folder = desk.dir.join("older-schedule");
    fs::create_dir(&folder).unwrap();
    let schedule = tests::write_dealt_schedule(&folder);
    let older = ["--mode", "dealt", "--schedule", schedule.to_str().unwrap()];
    let older = Args::parse(older.map(str::to_owned).to_vec()).unwrap();
    let (error, next, rows, said) = dies_in_game_0(&older, "older");
    assert!(error.contains("outside a game"), "{error}");
    assert_eq!((next, rows), (1, 1));
    assert!(said.is_empty(), "{said:?}");
}

/// What was said, with one event in each line.
fn events(said: &[u8]) -> Vec<Value> {
    let text = std::str::from_utf8(said).unwrap();
    assert!(text.is_empty() || text.ends_with('\n'));
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// A message stream that nobody reads.
struct Closed;

impl Write for Closed {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::ErrorKind::BrokenPipe.into())
    }
}

const WAITS: &str = "CUBE_CENSUS_TEST_WORKER_WAITS";
/// How the system tells of a process that was ended from outside.
const KILLED: &str = if cfg!(windows) {
    "Exit(1)"
} else {
    "Signal(9)"
};

/// This test program with the next test alone, as a worker that does nothing.
/// It ends by itself as soon as nobody holds the other end of its input.
fn waiting() -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "authorization_tests::issue1342_a_worker_waits"])
        .env(WAITS, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn issue1342_a_worker_waits() {
    if std::env::var_os(WAITS).is_some() {
        let _ = std::io::stdin().read_line(&mut String::new());
    }
}

#[test]
fn issue1342_each_worker_gets_one_last_line() {
    let dir = tests::temp_dir("last-lines");
    let mut parts: Vec<Part> = (0..4).map(|k| part(&dir, 3 * k, 3 * k + 3)).collect();
    // Worker 1 was never started. Worker 2 has ended by itself.
    for k in [0, 2, 3] {
        parts[k].child = Some(waiting());
    }
    let two = parts[2].child.as_mut().unwrap();
    assert!(two.wait().unwrap().success());
    let ids: Vec<_> = parts
        .iter()
        .map(|part| part.child.as_ref().map(Child::id))
        .collect();
    let line = |k: usize, status: &str, ended_by_program: bool| {
        json!({
            "event": "worker_ended", "worker": k, "process": ids[k],
            "games": [3 * k, 3 * k + 3], "status": status,
            "ended_by_program": ended_by_program,
        })
    };
    let mut said: Vec<u8> = Vec::new();
    for _ in 0..2 {
        profiled::end_all(&mut parts, &mut said);
        assert!(parts.iter().all(|part| part.child.is_none()));
        // Nothing is said again.
        let expected = [
            line(2, "Exit(0)", false),
            line(0, KILLED, true),
            line(3, KILLED, true),
        ];
        assert_eq!(events(&said), expected);
    }
    // They are ended just the same if nobody can read the lines.
    parts[0].child = Some(waiting());
    profiled::end_all(&mut parts, &mut Closed);
    assert!(parts[0].child.is_none());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn issue1342_a_standstill_is_said_with_its_game() {
    let desk = Desk::new("standstill");
    let mut form = desk.form();
    form["program"]["blocks"] = json!([[0, 4]]);
    let args = desk.run(&page(form), 0, 4);
    let run = load_run(&args).unwrap();
    let watchdog = Duration::from_secs(5);
    let long_ago = Instant::now().checked_sub(4 * watchdog).unwrap();
    // A worker in its first game that was last seen to move long ago.
    let still = |start: u64, end: u64, cursor: &str, live: Option<&str>| {
        let mut part = part(&desk.dir, start, end);
        fs::write(&part.progress, cursor).unwrap();
        if let Some(live) = live {
            fs::write(part.progress.with_added_extension("live"), live).unwrap();
        }
        part.child = Some(waiting());
        part.seen = part_progress(&part);
        part.seen_at = long_ago;
        part
    };
    let cursor = |index: u64| profile(&run).progress(index);
    let mut parts = [
        still(0, 1, &cursor(0), Some("0 9")),
        still(1, 2, &cursor(1), Some("1 187")),
        still(2, 3, &cursor(2), Some("2 9")),
        still(3, 4, &cursor(3), None),
    ];
    // Worker 0 moved a moment ago. Worker 2 did so after the last look.
    parts[0].seen_at = Instant::now();
    parts[2].seen.live = "2 8".to_owned();
    let mut said: Vec<u8> = Vec::new();
    let error = watch_parts(&args, &run, &mut parts, watchdog, &mut said).unwrap_err();
    assert_eq!(error, "hang: worker 1 made no progress for 5s at game 1 (last decision 187); the batch is void (A2.1), no output written");
    // The lines tell of every game that stood still, and then of the ends.
    let said = events(&said);
    assert_eq!(said.len(), 6, "{said:?}");
    let standstill = |event: &Value, worker: u64, game: Option<u64>, decisions: Option<u64>| {
        let idle = event["idle_ms"].as_u64().unwrap();
        assert!(idle >= 20_000, "{event}");
        let expected = json!({
            "event": "standstill", "worker": worker, "game": game, "decisions": decisions,
            "idle_ms": idle,
        });
        assert_eq!(event, &expected);
    };
    let ended = |event: &Value, worker: usize| {
        assert_eq!(event["event"], "worker_ended");
        assert_eq!(event["worker"], worker);
        assert_eq!(event["status"], KILLED);
        assert_eq!(event["ended_by_program"], true);
    };
    standstill(&said[0], 1, Some(1), Some(187));
    standstill(&said[1], 3, Some(3), None);
    for (worker, event) in said[2..].iter().enumerate() {
        ended(event, worker);
    }

    // Without a confirmed game the program doesn't guess one.
    let mut parts = [still(0, 4, "0", Some("0 9"))];
    let mut said: Vec<u8> = Vec::new();
    let error = watch_parts(&args, &run, &mut parts, watchdog, &mut said).unwrap_err();
    assert_eq!(error, "worker 0: unconfirmed game at timeout");
    end_workers(&run, &mut parts, &mut said);
    let said = events(&said);
    assert_eq!(said.len(), 2, "{said:?}");
    standstill(&said[0], 0, None, None);
    ended(&said[1], 0);

    // A heartbeat about another game says nothing about this one.
    for (live, decisions) in [
        ("3 187", Some(187)),
        ("2 187", None),
        ("3 ", None),
        ("3", None),
        ("", None),
    ] {
        assert_eq!(decisions_of(3, live), decisions, "{live:?}");
    }
}

#[test]
fn issue1342_check_only_makes_the_checks_and_plays_nothing() {
    let desk = Desk::new("check-only");
    let mut run = desk.run(&page(desk.form()), 0, 2);
    for (name, value) in [
        ("--out", desk.path("all.jsonl")),
        ("--record", desk.path("run.json")),
        ("--check-only", "true".to_owned()),
    ] {
        run = set(&run, name, &value);
    }
    let mut unsigned = set(&run, "--workers", "2");
    unsigned.values.remove("--authorization");
    unsigned.values.remove("--authorization-sha256");
    let before = desk.files();
    supervise(&run).unwrap();
    supervise(&unsigned).unwrap();
    // It refuses what a real start refuses.
    for (name, value) in [
        ("--authorization-sha256", PROGRAM),
        ("--watchdog-seconds", "601"),
        ("--episode-end", "3"),
        ("--check-only", "yes"),
    ] {
        assert!(supervise(&set(&run, name, value)).is_err(), "{name}");
    }
    assert!(worker(&child(&run, &part(&desk.dir, 0, 1)))
        .unwrap_err()
        .contains("no worker"));
    assert_eq!(desk.files(), before);
    fs::write(desk.path("all.jsonl"), "").unwrap();
    assert!(supervise(&run).unwrap_err().contains("exists"));
}

#[test]
fn issue1342_only_the_by_name_mode_knows_the_signed_file() {
    let desk = Desk::new("signed-older");
    let run = desk.run(&page(desk.form()), 0, 2);
    let names = ["--authorization", "--authorization-sha256", "--check-only"];
    for mode in ["drafted", "dealt"] {
        for name in names {
            let raw = ["--mode", mode, name, "true"].map(str::to_owned);
            let error = refusal(&Args::parse(raw.to_vec()).unwrap());
            assert_eq!(error, format!("{name} does not apply to --mode {mode}"));
        }
    }
    // Without a signed file nothing in the record is new, and nobody asks
    // what the program's own file is.
    let mut unsigned = set(&run, "--workers", "1");
    unsigned.values.remove(names[0]);
    unsigned.values.remove(names[1]);
    unsigned.build.executable_sha256 = || panic!("not needed");
    let record = load_run(&unsigned).unwrap().record;
    assert_eq!(record["qualification"], false);
    assert_eq!(record["admission"]["qualification"], false);
    let text = record.to_string();
    for name in [
        "authorization",
        "executable_sha256",
        "watchdog_seconds",
        "signed_range",
        "starter",
    ] {
        assert!(!text.contains(name), "{name}");
    }
}
