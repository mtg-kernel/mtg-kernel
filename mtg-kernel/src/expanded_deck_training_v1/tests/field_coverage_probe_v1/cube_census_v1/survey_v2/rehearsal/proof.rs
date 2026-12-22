//! For one hosted run only, and removed after it: the runbook's own commands
//! with this test binary, and the sample run once more through the launcher.

use super::*;
use std::process::{Command, Stdio};

/// The Bash blocks of the runbook's numbered steps, without their indent.
fn steps() -> Vec<String> {
    let text = String::from_utf8(repo_file("tools/cube_v1/SURVEY_RUNBOOK.md")).unwrap();
    let mut steps = Vec::new();
    let mut open: Option<String> = None;
    for line in text.lines() {
        match line {
            "   ```bash" => open = Some(String::new()),
            "   ```" => steps.push(open.take().unwrap()),
            line => {
                if let Some(step) = &mut open {
                    step.push_str(line.strip_prefix("   ").unwrap_or(line));
                    step.push('\n');
                }
            }
        }
    }
    steps
}

/// Runs a script at the root of the repository. The test harness does not keep
/// back what other programs print, so all of it is in the job's log.
fn bash(script: &str, folder: &Path) {
    // The steps say `python`, which a system may lack.
    let script = format!(
        "PS4='+ ${{SECONDS}}s '\ncommand -v python || python() {{ python3 \"$@\"; }}\n\
         python --version\n{script}"
    );
    let status = Command::new("bash")
        .args(["-euxo", "pipefail", "-c", script.as_str()])
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(".."))
        .env("BINARY", std::env::current_exe().unwrap())
        .env("R", folder)
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
}

#[test]
fn issue1342_survey_proof_the_runbook_ends_with_a_clean_verdict() {
    let holder = TempTestDir::new_v1("cube-survey-runbook");
    let folder = holder.join("rehearsal");
    let steps = steps();
    assert_eq!(steps.len(), 7);
    // Step 1 builds the binary and names the folder. This is that binary.
    let script = format!(
        "{}cat \"$R/screen-verdict.json\" \"$R/verdict.json\"\n",
        steps[1..].concat()
    );
    bash(&script, &folder);

    for deal in ["screen", "final"] {
        for name in ["pool.json", "decks.jsonl"] {
            let [given, rebuilt] = ["", "-rebuild"]
                .map(|end| fs::read(folder.join(format!("{deal}{end}")).join(name)).unwrap());
            assert!(given == rebuilt, "{deal}/{name}");
        }
    }
    let screens = read_json(&folder.join("screen-verdict.json"));
    let verdict = read_json(&folder.join("verdict.json"));
    for (verdict, mode, games) in [
        (&screens, "screen", json!([4, 4, 4, 4, 1, 1])),
        (&verdict, "survey", json!([4, 4, 4, 4, 1, 1, 8])),
    ] {
        assert_eq!(verdict["mode"], mode);
        assert_eq!(verdict["result"], "clean");
        assert_eq!(verdict["reasons"], json!([]));
        assert_eq!(verdict["purpose"], "rehearsal");
        assert_eq!(verdict["eligible"], false);
        assert_eq!(verdict["width"], screens["width"]);
        let runs = verdict["runs"].as_array().unwrap();
        let played: Vec<&Value> = runs.iter().map(|run| &run["games"]).collect();
        assert_eq!(json!(played), games);
    }
}

#[test]
fn issue1342_survey_proof_the_launcher_makes_the_sample_run() {
    let own = sample_run(&flat_v9_policy());
    let folder = TempTestDir::new_v1("cube-survey-launched");
    // Every input, and nothing that a run leaves.
    for (name, bytes) in own.iter().filter(|(name, _)| !name.starts_with("run")) {
        fs::write(folder.join(name), bytes).unwrap();
    }
    bash(
        r#"digest() { sha256sum < "$R/$1" | cut -d ' ' -f 1; }
python -I -B tools/cube_v1/survey_launch.py "$BINARY" "$R/permit.json" $(digest permit.json)
python -I -B tools/cube_v1/survey_reader.py confirmation --out "$R/verdict" --run "$R/permit.json" $(digest permit.json)
python -I -B tools/cube_v1/survey_rebuild.py "$R/deal.json" $(digest deal.json) "$R/rebuild"
cmp "$R/pool.json" "$R/rebuild/pool.json"
cmp "$R/decks.jsonl" "$R/rebuild/decks.jsonl"
cat "$R/verdict" "$R/run.exit.json" "$R/run.log"
"#,
        &folder,
    );
    let [launched, own] = [files_of_run(&folder), own].map(|files| {
        let mut files = settled(files);
        // The log holds a time, and the exit record its digest. The verdict is
        // no file of the run.
        for name in ["run.log", "run.exit.json", "verdict"] {
            files.remove(name);
        }
        files
    });
    assert_eq!(launched.len(), 16);
    assert!(launched == own);
}
