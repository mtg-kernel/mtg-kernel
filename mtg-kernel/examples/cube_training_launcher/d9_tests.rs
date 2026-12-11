//! PR3: the D9 learned pilot on M2's native collector in supervised attempt
//! workers (D11.3, D11.9 items 1 and 3, M4 sections 2, 4 and 5, lead ruling 2),
//! and its M5 wiring. The certified export is a real on-disk M2 FlatV9
//! genesis (`write_fixture_export_v1`), not a trained or certified P1.

use super::{
    append_entry, append_training, fixture, m5_args, m5_fixture, m5_launch, m5_refusal,
    m5_set_host, m5_write_manifest, pinned, write_pin, Fixture, Scratch,
};
use crate::d9::{self, D9Binding, SupervisedD9Pilot};
use crate::worker::{failure_exit_code, failure_pid, gone_within, BOUND_SLACK};
use crate::{execute, m5, Args, Fallible, Inputs, ResultBox};
use mtg_kernel::cube_draft_v1::{basic_land_ids, CubePool, GameCaps, GameEnd};
use mtg_kernel::cube_pilot_adapter_v1::{
    D9DecodingMode, D9ExportV1, D9PilotConfig, D9PilotRegistry, FastSessionCollector,
    M2FastSessionCollectorV1, M3_SAMPLE_TEMP1_WIDE_V1,
};
use mtg_kernel::cube_pod_runner_v1::{
    run_read_plan, BuilderRef, DeckSource, GameRole, PilotInfo, PilotKind, PodCaps, PodSeeds,
    PodUse, ReadDeckSpec, ReadGameSpec, ReadPlan, ATTEMPT_PROCESS_DEATH, ATTEMPT_WORKER_IO,
};
use mtg_kernel::cube_read_plan_v1::to_canonical_compact_json;
use mtg_kernel::cube_seat_v1::{canonical_deck, AttemptSpec, GamePilot};
use mtg_kernel::cube_training_driver_v1::{
    OpenIntent, PilotPin, PilotProvider, PilotRole, PilotSelection, PilotSwitch, RunConfig,
    TrainingDriverError,
};
use mtg_kernel::expanded_deck_training_v1::cube_d9_collector_v1::write_fixture_export_v1;
use mtg_kernel::expanded_deck_training_v1::CardSemanticsConfigV1;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A real M2 FlatV9 genesis export and the M3 release config of its loaded pin.
fn d9_export(root: &Path) -> (D9ExportV1, D9PilotConfig) {
    let export = write_fixture_export_v1(&root.join("d9-export"), &"5e".repeat(32)).unwrap();
    let pin = M2FastSessionCollectorV1::load_v1(&export)
        .unwrap()
        .pin()
        .clone();
    let config = D9PilotConfig::for_compiled_kernel(pin, D9DecodingMode::SampleTemp1Wide, 0.0);
    (export, config)
}

/// Two 40-card decks of Vintage Cube cards and one basic land each.
fn cube_decks() -> [Vec<u16>; 2] {
    let list = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../data/cube_v1/mtgo_vintage_cube_20261007.json");
    let cube = CubePool::from_json_texts(&fs::read_to_string(list).unwrap(), "{}", None).unwrap();
    let basics = basic_land_ids().unwrap();
    [0usize, 1].map(|side| {
        let mut deck = cube.ids()[side * 23..(side + 1) * 23].to_vec();
        deck.extend(std::iter::repeat_n(basics[side], 17));
        deck.sort_unstable();
        deck
    })
}

fn caps(max_decisions: u64) -> GameCaps {
    GameCaps {
        max_decisions,
        max_physical_decisions: 16_384,
        max_policy_steps: 32_768,
        max_stack_objects: Some(128),
    }
}

/// The real worker body on an engine-sized stack, with `lines` as its input.
fn serve(root: &Path, lines: Vec<String>) -> (Fallible<()>, Vec<Value>) {
    let progress = root.join("progress");
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let (send, receive) = std::sync::mpsc::channel();
            for line in lines {
                send.send(Ok(line)).unwrap();
            }
            drop(send);
            let mut output = Vec::new();
            let result = d9::serve_d9(&progress, Duration::from_millis(20), receive, &mut output);
            let replies = String::from_utf8(output)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            (result, replies)
        })
        .unwrap()
        .join()
        .unwrap()
}

/// D11.3 item 1, M4 sections 2 and 4: the worker loads exactly its certified
/// export, answers with the loaded pin and config digest, plays real M2 games
/// on Cube decks with the pod runner's attribution and sample, and refuses
/// every other binding before any game.
#[test]
fn d9_worker_loads_its_certified_export_and_refuses_any_other_binding() {
    let root = Scratch::new();
    let (export, config) = d9_export(&root.0);
    let digest = config.canonical_sha256().unwrap();
    let decks = cube_decks();
    let request = |id: u64, seats: [usize; 2], sampled: bool| {
        json!({"id":id,"cards":decks,"seats":seats,"episode":id,"env_seed":0x0d90_0000 + id,
            "action_seed":0x0d91_0000 + id,"caps":caps(30),"sample_pilot_path":sampled})
        .to_string()
    };
    let init = |config: &D9PilotConfig, export: &D9ExportV1| {
        json!({"config":config,"export":export}).to_string()
    };
    let (result, replies) = serve(
        &root.0,
        vec![
            init(&config, &export),
            request(0, [3, 5], true),
            request(1, [5, 3], false),
        ],
    );
    result.unwrap();
    assert_eq!(replies.len(), 3, "{replies:?}");
    assert_eq!(
        replies[0],
        json!({"ready":{"pin":config.pin,"config_sha256":digest}})
    );
    for (reply, seats, sampled) in [(&replies[1], [3, 5], true), (&replies[2], [5, 3], false)] {
        let decisions = reply["decisions"].as_u64().unwrap();
        // The pod contract starts session player 0, reported in pod seats.
        assert_eq!(reply["first_player_seat"], json!(seats[0]), "{reply}");
        match reply["end"]["kind"].as_str().unwrap() {
            "decision_cap" => assert_eq!(decisions, 30, "{reply}"),
            "terminal" => assert!(decisions < 30, "{reply}"),
            other => panic!("unexpected end {other}: {reply}"),
        }
        if decisions > 0 {
            let last = reply["last_acting_seat"].as_u64().unwrap() as usize;
            assert!(seats.contains(&last), "{reply}");
        }
        let sample = &reply["pilot_sample"];
        if sampled {
            let chosen: u64 = sample["chosen_by_card"]
                .as_object()
                .unwrap()
                .values()
                .map(|count| count.as_u64().unwrap())
                .sum();
            assert_eq!(
                chosen + sample["chosen_null"].as_u64().unwrap(),
                sample["decisions"].as_u64().unwrap()
            );
            assert_eq!(sample["decisions"].as_u64().unwrap(), decisions);
        } else {
            assert!(sample.is_null(), "{reply}");
        }
    }

    // Ruling 2 and D11.3 item 1: every other binding is refused before any game.
    let mut negative_zero = config.clone();
    negative_zero.london_keep_offset_bits = 0x8000_0000;
    let mut other_table = config.clone();
    other_table.pin.table_sha256 = "ab".repeat(32);
    let mut other_checkpoint = export.clone();
    other_checkpoint.source.checkpoint.as_mut().unwrap().sha256 = "00".repeat(32);
    let mut unknown_field = json!({"config":config,"export":export});
    unknown_field["host"] = json!("another-host");
    for (case, line, expected) in [
        (
            "negative zero",
            init(&negative_zero, &export),
            "london_keep_offset_bits",
        ),
        ("pin field", init(&other_table, &export), "table_sha256"),
        (
            "checkpoint",
            init(&config, &other_checkpoint),
            "did not load",
        ),
        ("unknown field", unknown_field.to_string(), "unknown field"),
    ] {
        let (result, replies) = serve(&root.0, vec![line, request(2, [0, 1], false)]);
        assert!(result.is_err(), "{case}");
        assert_eq!(replies.len(), 1, "{case}: {replies:?}");
        let refused = replies[0]["refused"].as_str().unwrap();
        assert!(refused.contains(expected), "{case}: {refused}");
    }
}

/// A scripted worker: it checks the binding it receives, then answers per
/// `D9_MODE` and plays fixture games.
const D9_SCRIPT: &str = r#"
import json, os, subprocess, sys, time
def die_mid_line(fragment, code):
    os.write(1, fragment)
    os.close(1)
    time.sleep(1)
    os._exit(code)
def hold_pipes():
    # A descendant that inherits this worker's input and output, uses
    # neither, and outlives a startup bound.
    subprocess.Popen([sys.executable, "-c", "import time; time.sleep(20)"], stdin=0, stdout=1)
mode = os.environ["D9_MODE"]
if mode == "never-read-init":
    time.sleep(600)
if mode == "descendant-holds-pipes":
    hold_pipes()
    time.sleep(600)
if mode == "descendant-holds-pipes-then-exit":
    hold_pipes()
    os._exit(47)
init = json.loads(sys.stdin.readline())
pin = json.loads(os.environ["D9_PIN"])
assert init["config"]["pin"] == pin, "the supervisor sent another binding"
if mode == "refuse":
    print(json.dumps({"refused": "fixture refusal"}), flush=True)
    sys.exit(3)
if mode == "silent-exit":
    sys.exit(42)
if mode == "die-before-ready-mid-line":
    die_mid_line(b'{"ready": {"pin"', 45)
if mode == "die-before-ready-mid-char":
    die_mid_line(b'{"refused": "caf\xc3', 46)
if mode == "close-output-before-ready":
    os.close(1)
    time.sleep(600)
if mode == "other-pin":
    pin["checkpoint_sha256"] = "00" * 32
if mode == "slow-start-refuse":
    time.sleep(2)
digest = "00" * 32 if mode == "other-digest" else os.environ["D9_SHA"]
print(json.dumps({"ready": {"pin": pin, "config_sha256": digest}}), flush=True)
for line in sys.stdin:
    request = json.loads(line)
    seats = request["seats"]
    if mode == "die-in-game":
        sys.exit(41)
    if mode == "die-mid-reply":
        die_mid_line(('{"id": %d, "decisions": 4, "phys' % request["id"]).encode(), 44)
    if mode == "slow-start-refuse":
        time.sleep(2)
        print(json.dumps({"id": request["id"], "decisions": 0, "physical_decisions": None,
            "policy_steps": None, "end": {"kind": "terminal",
            "code": "encoder_refusal:UnsupportedVisibleObservation",
            "classification": "encoder_refusal", "reason": "fixture"},
            "last_action_source": None, "first_player_seat": seats[0],
            "last_acting_seat": None, "pilot_sample": None}), flush=True)
        continue
    # play-sampled: every reply carries null-sourced pilot-path counts, which
    # M5's preselected (1/16) games need (PR5 round 2: K2 plays the gate).
    sample = None
    if mode == "play-sampled":
        sample = {"decisions": 4, "refused_decisions": 0, "offered_decisions_null": 4,
            "offered_actions_null": 8, "chosen_null": 4, "offered_decisions_by_card": {},
            "offered_actions_by_card": {}, "chosen_by_card": {}}
    print(json.dumps({"id": request["id"], "decisions": 4, "physical_decisions": 4,
        "policy_steps": 4, "end": {"kind": "natural", "winner_seat": seats[1],
        "reason": "fixture"}, "last_action_source": None, "first_player_seat": seats[0],
        "last_acting_seat": seats[1], "pilot_sample": sample}), flush=True)
"#;

pub(super) fn scripted(
    pin: &PilotPin,
    digest: &str,
    mode: &'static str,
) -> Box<dyn Fn() -> Command + Send + Sync> {
    let pin = serde_json::to_string(pin).unwrap();
    let digest = digest.to_owned();
    Box::new(move || {
        let mut command = Command::new(if cfg!(windows) { "python" } else { "python3" });
        command
            .args(["-u", "-c", D9_SCRIPT])
            .env("D9_PIN", &pin)
            .env("D9_SHA", &digest)
            .env("D9_MODE", mode);
        command
    })
}

/// The supervisor accepts only a worker that loaded the certified pin and
/// config digest. A refusing or mismatched worker is an I/O failure (no game
/// record). A worker that dies is a process death: before it is ready, during
/// a game, or partway through a reply (Astra on PR3, class A).
#[test]
fn supervised_d9_pilot_accepts_only_its_certified_worker_and_reports_child_death() {
    let root = Scratch::new();
    let (export, config) = d9_export(&root.0);
    let binding = D9Binding::certify(config.clone(), export).unwrap();
    let digest = config.canonical_sha256().unwrap();
    for (mode, expected) in [
        ("play", None),
        ("other-pin", Some((ATTEMPT_WORKER_IO, "another pilot"))),
        ("other-digest", Some((ATTEMPT_WORKER_IO, "another pilot"))),
        (
            "refuse",
            Some((ATTEMPT_WORKER_IO, "refused its binding: fixture refusal")),
        ),
        ("silent-exit", Some((ATTEMPT_PROCESS_DEATH, "42"))),
        (
            "die-before-ready-mid-line",
            Some((ATTEMPT_PROCESS_DEATH, "45")),
        ),
        (
            "die-before-ready-mid-char",
            Some((ATTEMPT_PROCESS_DEATH, "46")),
        ),
        ("die-in-game", Some((ATTEMPT_PROCESS_DEATH, "41"))),
        ("die-mid-reply", Some((ATTEMPT_PROCESS_DEATH, "44"))),
    ] {
        let binding = binding.clone();
        let command = scripted(&config.pin, &digest, mode);
        // Each case has its own thread, so its own worker slot.
        let outcomes = std::thread::spawn(move || {
            let mut pilot = SupervisedD9Pilot::new(Duration::from_secs(30), binding);
            pilot.worker_command = Some(command);
            let decks = cube_decks().map(|cards| canonical_deck(&cards));
            let spec = AttemptSpec {
                decks: [&decks[0], &decks[1]],
                seats: [2, 6],
                episode: 0,
                env_seed: 1,
                action_seed: 2,
            };
            [pilot.play(&spec, &caps(30)), pilot.play(&spec, &caps(30))]
        })
        .join()
        .unwrap();
        match expected {
            None => {
                for outcome in &outcomes {
                    assert_eq!(outcome.decisions, 4, "{mode}");
                    assert_eq!(outcome.first_player_seat, Some(2));
                    assert_eq!(outcome.last_acting_seat, Some(6));
                    assert!(matches!(
                        outcome.end,
                        GameEnd::Natural {
                            winner_seat: Some(6),
                            ..
                        }
                    ));
                }
            }
            Some((code, text)) => {
                let GameEnd::SessionError {
                    code: actual,
                    message,
                } = &outcomes[0].end
                else {
                    panic!("{mode}: {:?}", outcomes[0]);
                };
                assert_eq!(actual, code, "{mode}: {message}");
                if code == ATTEMPT_PROCESS_DEATH {
                    // The typed exit code, never digits of the pid.
                    assert_eq!(
                        failure_exit_code(message),
                        Some(text.parse().unwrap()),
                        "{mode}: {message}"
                    );
                } else {
                    assert!(message.contains(text), "{mode}: {message}");
                }
                assert_eq!(outcomes[0].decisions, 0, "{mode}");
            }
        }
    }
}

/// A provider whose certified D9 worker exits during the first game.
struct DyingD9 {
    binding: D9Binding,
    pin: PilotPin,
    digest: String,
}

impl PilotProvider for DyingD9 {
    fn uniform_pilot(&self) -> Arc<dyn GamePilot + Sync> {
        Arc::new(Fixture)
    }

    fn load_checkpoint(
        &self,
        pin: &PilotPin,
        config: &D9PilotConfig,
    ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError> {
        self.binding.check_load(pin, config)?;
        let mut pilot = SupervisedD9Pilot::new(Duration::from_secs(600), self.binding.clone());
        pilot.worker_command = Some(scripted(&self.pin, &self.digest, "die-in-game"));
        Ok(Arc::new(pilot))
    }
}

/// D11.9 item 1: a D9 worker that exits mid-game stops the batch with a
/// ledgered `process_death` at that game, publishes nothing, and `run.json`
/// binds the checkpoint pilot's pin but never its config or export.
#[test]
fn d9_worker_death_mid_game_is_a_ledgered_process_death_stop() {
    let root = Scratch::new();
    let (mut args, mut spec, _) = fixture(&root.0);
    let (export, config) = d9_export(&root.0);
    let provider = DyingD9 {
        binding: D9Binding::certify(config.clone(), export).unwrap(),
        pin: config.pin.clone(),
        digest: config.canonical_sha256().unwrap(),
    };
    let run = |args: &Args, spec: &Value| -> ResultBox<bool> {
        fs::write(&args.inputs, spec.to_string())?;
        let inputs: Inputs = serde_json::from_slice(&fs::read(&args.inputs)?)?;
        let data = inputs.load()?;
        let mut plan = inputs.config(args, &data)?;
        plan.pilot.initial = PilotSelection::Checkpoint {
            pin: config.pin.clone(),
        };
        plan.pilot_configs = vec![config.clone()];
        execute(args, &inputs, data, plan, &provider, |_| Ok(()))
    };
    assert!(run(&args, &spec).unwrap());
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
    assert!(!run(&args, &spec).unwrap());
    let stop: Value =
        serde_json::from_slice(&fs::read(root.0.join("b1/stops/stop-0000.json")).unwrap()).unwrap();
    assert_eq!(stop["kind"], "process_death");
    assert_eq!(stop["pod"], 0);
    assert_eq!(stop["game"], 0);
    let error = stop["error"].as_str().unwrap();
    assert_eq!(failure_exit_code(error), Some(41), "{error}");
    assert!(!root.0.join("b1/updates/update-0000").exists());
    let run_json = fs::read_to_string(root.0.join("b1/run.json")).unwrap();
    assert!(run_json.contains(&config.pin.checkpoint_sha256));
    assert!(!run_json.contains("london_keep_offset_bits") && !run_json.contains("d9-export"));
}

/// P1 as the certified export's real pin, with the manifest certifying its
/// canonical config.
fn m5_export_fixture(root: &Path) -> (Args, Value, D9ExportV1, D9PilotConfig) {
    let (args, mut spec) = m5_fixture(root);
    let (export, config) = d9_export(root);
    spec["pilot_config"] = write_pin(
        root,
        "p1-config-export.json",
        to_canonical_compact_json(&config).unwrap().as_bytes(),
    );
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    m5_write_manifest(root, &mut spec, json!({}), &state);
    (args, spec, export, config)
}

/// PR2's M5 fixture with P1's certified export pinned as `pilot_export`: the
/// pinned config names the export's real pin. PR2's run-path tests that must
/// reach the driver's open use it, since `m5-run` plays P1 only through a
/// certified export (Astra on f8c8564d8).
pub(super) fn m5_certified_fixture(root: &Path) -> (Args, Value) {
    let (args, mut spec, export, _) = m5_export_fixture(root);
    spec["pilot_export"] = write_pin(
        root,
        "p1-export.json",
        &serde_json::to_vec(&export).unwrap(),
    );
    (args, spec)
}

/// The lead's recovery before B1 is prepared again (PR2's refinement 7):
/// clear b1 and B1's host records. Removing b1 alone leaves the committed
/// host record, and the next preparation is refused as already prepared.
fn m5_clear_b1(root: &Path) {
    let b1 = root.join("b1");
    if b1.exists() {
        fs::remove_dir_all(b1).unwrap();
    }
    for record in [
        m5::prepare_host_path(root, 1),
        m5::provisional_host_path(root, 1),
    ] {
        if record.exists() {
            fs::remove_file(record).unwrap();
        }
    }
}

/// Ruling 2 and D11.3 item 1 in M5: P1's export is certified before b1 opens,
/// and, a host-local locator, it never changes `run.json`.
#[test]
fn m5_prepare_certifies_p1s_export_and_keeps_it_out_of_run_json() {
    let root = Scratch::new();
    let (args, spec, export, _) = m5_export_fixture(&root.0);
    m5_launch(&args, &spec).unwrap();
    let without = fs::read(root.0.join("b1/run.json")).unwrap();
    m5_clear_b1(&root.0);
    let mut with_export = spec.clone();
    with_export["pilot_export"] = write_pin(
        &root.0,
        "p1-export.json",
        &serde_json::to_vec(&export).unwrap(),
    );
    m5_launch(&args, &with_export).unwrap();
    assert_eq!(fs::read(root.0.join("b1/run.json")).unwrap(), without);

    let refuse = |name: &str, export: &D9ExportV1, expected: &str| {
        m5_clear_b1(&root.0);
        let mut wrong = spec.clone();
        wrong["pilot_export"] = write_pin(&root.0, name, &serde_json::to_vec(export).unwrap());
        let error = m5_launch(&args, &wrong).unwrap_err().to_string();
        assert!(error.contains(expected), "{name}: {error}");
        assert!(!root.0.join("b1").exists(), "{name}");
    };
    let mut other_checkpoint = export.clone();
    other_checkpoint.source.checkpoint.as_mut().unwrap().sha256 = "00".repeat(32);
    refuse(
        "p1-export-checkpoint.json",
        &other_checkpoint,
        "did not load",
    );
    let mut other_producer = export.clone();
    other_producer.source_binary_sha256 = "ab".repeat(32);
    refuse(
        "p1-export-producer.json",
        &other_producer,
        "source_binary_sha256",
    );
}

/// Every file under `root`, by path.
fn tree_bytes(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(directory: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(&path, files);
            } else {
                files.insert(path.clone(), fs::read(&path).unwrap());
            }
        }
    }
    let mut files = BTreeMap::new();
    visit(root, &mut files);
    files
}

/// Lead, 2026-12-06: `m5-run` requires P1's certified export at admission, so
/// a run without one is refused before it opens, with every other input
/// certified; `m5-prepare` plays no game and needs none.
#[test]
fn m5_run_without_p1s_export_is_refused_before_the_run_opens() {
    let root = Scratch::new();
    let (args, mut spec, _, _) = m5_export_fixture(&root.0);
    let prepared = m5_launch(&args, &spec).unwrap().pop().unwrap();
    assert_eq!(prepared["status"], "prepared");
    append_training(&mut spec, 6, &prepared);
    let before = tree_bytes(&root.0.join("b1"));
    let error = m5_launch(&m5_args(&root.0, "m5-run", "b1"), &spec).unwrap_err();
    let message = error.to_string();
    // A missing export is an admitted input's failure: restore-or-fix advice
    // that clears nothing (Astra on f8c8564d8).
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::RestoreInput,
        "{message}"
    );
    assert!(message.contains("pilot_export"), "{message}");
    assert!(message.contains("nothing is cleared"), "{message}");
    assert_eq!(tree_bytes(&root.0.join("b1")), before);
    assert!(!root.0.join("b1/runner-active.json").exists());
}

/// Astra on f8c8564d8: P1's export is certified only after PR2's read-only
/// checks, so an export that cannot be certified never masks a damaged run.
/// Here the stored initial checkpoint is truncated and the export is invalid:
/// the refusal is the store damage, with the run's advice. f8c8564d8 certified
/// the export first and reported it instead.
#[test]
fn an_invalid_export_never_masks_a_damaged_run() {
    let root = Scratch::new();
    let (args, mut spec, _, _) = m5_export_fixture(&root.0);
    let prepared = m5_launch(&args, &spec).unwrap().pop().unwrap();
    append_training(&mut spec, 6, &prepared);
    let checkpoint = root.0.join("b1/initial/checkpoint.json");
    let bytes = fs::read(&checkpoint).unwrap();
    fs::write(&checkpoint, &bytes[..bytes.len() / 2]).unwrap();
    spec["pilot_export"] = write_pin(&root.0, "p1-export-invalid.json", b"{}");
    let error = m5_launch(&m5_args(&root.0, "m5-run", "b1"), &spec).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::SignedResume,
        "{message}"
    );
    assert!(message.contains("found damaged store state"), "{message}");
}

/// Astra on f8c8564d8: like P1's config, the pinned export's bytes are
/// host-scanned before they are parsed or certified, since its model paths
/// are host-local. An export naming this run's host is refused, as an
/// admitted input, with nothing written. f8c8564d8 never scanned it.
#[test]
fn the_pinned_export_is_host_scanned_before_certification() {
    let root = Scratch::new();
    let (args, mut spec, export, _) = m5_export_fixture(&root.0);
    m5_set_host(Some("host-q8"));
    let mut named = export.clone();
    named.card_semantics = Some(CardSemanticsConfigV1 {
        table_path: root.0.join("host-q8").join("card-semantics.json"),
        table_sha256: "00".repeat(32),
    });
    spec["pilot_export"] = write_pin(
        &root.0,
        "p1-export-named.json",
        &serde_json::to_vec(&named).unwrap(),
    );
    let error = m5_launch(&args, &spec).unwrap_err();
    let message = error.to_string();
    m5_set_host(None);
    assert_eq!(
        m5_refusal(error.as_ref()).0,
        m5::Recovery::RestoreInput,
        "{message}"
    );
    assert!(message.contains("names this run's host"), "{message}");
    assert!(!root.0.join("b1").exists());
}

/// Ruling 2 at the driver's load: the runtime config must carry the digest
/// `run.json` binds, and M5 plays a checkpoint pilot only through its certified
/// export, under exactly the certified pin and config.
#[test]
fn m5_checkpoint_loads_bind_the_run_digest_and_the_certified_export() {
    let root = Scratch::new();
    let (args, spec, export, config) = m5_export_fixture(&root.0);
    let inputs: m5::M5Inputs = serde_json::from_value(spec).unwrap();
    let admitted = m5::admit(&inputs).unwrap();
    let plan = m5::config(&args, &inputs, &admitted, "b1", OpenIntent::PrepareFresh).unwrap();
    assert_eq!(
        plan.m5.as_ref().unwrap().pilot_config_sha256,
        config.canonical_sha256().unwrap()
    );
    assert_eq!(
        plan.checkpoint_pilot_config(&config.pin, PilotRole::Initial)
            .unwrap(),
        &config
    );
    let mut drifted = plan.clone();
    drifted.pilot_configs[0].london_keep_offset_bits = 0x8000_0000;
    let error = drifted
        .checkpoint_pilot_config(&config.pin, PilotRole::Initial)
        .unwrap_err()
        .to_string();
    assert!(error.contains("binds"), "{error}");
    let mut missing = plan.clone();
    missing.pilot_configs.clear();
    assert!(missing
        .checkpoint_pilot_config(&config.pin, PilotRole::Initial)
        .is_err());

    let pilots = m5::M5Pilots {
        base: &Fixture,
        bound: Some(D9Binding::certify(config.clone(), export).unwrap()),
    };
    assert!(pilots.load_checkpoint(&config.pin, &config).is_ok());
    let mut negative_zero = config.clone();
    negative_zero.london_keep_offset_bits = 0x8000_0000;
    assert!(pilots.load_checkpoint(&config.pin, &negative_zero).is_err());
    let mut other = config.clone();
    other.pin.after_state_sha256 = "ab".repeat(32);
    assert!(pilots.load_checkpoint(&other.pin, &other).is_err());
    assert!(pilots.load_checkpoint(&other.pin, &config).is_err());
    let without = m5::M5Pilots {
        base: &Fixture,
        bound: None,
    };
    assert!(without.load_checkpoint(&config.pin, &config).is_err());
}

/// Native qualification (root-owned, ignored in ordinary runs): the built
/// launcher binary, started by the supervisor as a D9 attempt worker, loads the
/// certified export and plays the same attempts as the in-thread worker, reply
/// for reply. Set `D9_LAUNCHER_EXE` to the built `cube_training_launcher_v1`.
#[test]
#[ignore = "native qualification: needs the built launcher binary in D9_LAUNCHER_EXE"]
fn d9_native_worker_matches_the_in_thread_worker() {
    let exe = std::env::var_os("D9_LAUNCHER_EXE").expect("D9_LAUNCHER_EXE names the launcher");
    let root = Scratch::new();
    let (export, config) = d9_export(&root.0);
    let binding = D9Binding::certify(config.clone(), export.clone()).unwrap();
    let decks = cube_decks();
    let attempts: [(u64, [usize; 2], bool); 4] = [
        (0, [3, 5], true),
        (1, [5, 3], false),
        (2, [0, 7], true),
        (3, [7, 0], false),
    ];
    let mut lines = vec![json!({"config":config,"export":export}).to_string()];
    for (id, seats, sampled) in attempts {
        lines.push(
            json!({"id":id,"cards":decks,"seats":seats,"episode":id,"env_seed":0x0d92_0000 + id,
                "action_seed":0x0d93_0000 + id,"caps":caps(30),"sample_pilot_path":sampled})
            .to_string(),
        );
    }
    let (result, replies) = serve(&root.0, lines);
    result.unwrap();
    let outcomes = std::thread::spawn(move || {
        let mut pilot = SupervisedD9Pilot::new(Duration::from_secs(600), binding);
        pilot.worker_command = Some(Box::new(move || Command::new(&exe)));
        let decks = decks.map(|cards| canonical_deck(&cards));
        attempts
            .iter()
            .map(|(id, seats, sampled)| {
                let spec = AttemptSpec {
                    decks: [&decks[0], &decks[1]],
                    seats: *seats,
                    episode: *id,
                    env_seed: 0x0d92_0000 + id,
                    action_seed: 0x0d93_0000 + id,
                };
                if *sampled {
                    pilot.play_sampled(&spec, &caps(30))
                } else {
                    pilot.play(&spec, &caps(30))
                }
            })
            .collect::<Vec<_>>()
    })
    .join()
    .unwrap();
    assert_eq!(replies.len(), attempts.len() + 1);
    for (outcome, reply) in outcomes.iter().zip(&replies[1..]) {
        let native = json!({"id":reply["id"],"decisions":outcome.decisions,
            "physical_decisions":outcome.physical_decisions,"policy_steps":outcome.policy_steps,
            "end":outcome.end,"last_action_source":outcome.last_action_source,
            "first_player_seat":outcome.first_player_seat,"last_acting_seat":outcome.last_acting_seat,
            "pilot_sample":outcome.pilot_sample});
        assert_eq!(&native, reply);
    }
}

/// A read pod of `games` games of the two Cube decks under the checkpoint
/// pilot `pin`, with the given driver cap and game watchdog.
fn read_plan(pin: &PilotPin, games: u32, max_decisions: u64, watchdog_seconds: u64) -> ReadPlan {
    let cards = cube_decks();
    let decks = (0..2)
        .map(|chair| ReadDeckSpec {
            source: DeckSource::Build,
            chair: Some(chair),
            build: Some(0),
            builder: BuilderRef::uniform(),
            build_seed: Some(0),
            cards: cards[usize::from(chair)].clone(),
            build_rows: None,
            dealt: None,
        })
        .collect();
    let games = (0..games)
        .map(|index| ReadGameSpec {
            group: index,
            role: GameRole::Cross,
            pairing: None,
            decks: [0, 1],
            chairs: [Some(0), Some(1)],
            seats: [0, 1],
            game_seed: 0x0d9_0100 + u64::from(index),
            episode: u64::from(index),
        })
        .collect();
    ReadPlan {
        pod_use: PodUse::Test,
        namespace: "test".to_owned(),
        run: "d9-workers".to_owned(),
        pod_index: 0,
        seeds: PodSeeds::for_read(1, 2, None, "test", "test"),
        pins: Default::default(),
        pilot: PilotInfo {
            kind: PilotKind::Checkpoint,
            pin: Some(pin.checkpoint_sha256.clone()),
            decoding: M3_SAMPLE_TEMP1_WIDE_V1.to_owned(),
        },
        caps: PodCaps {
            max_decisions,
            watchdog_seconds,
            ..PodCaps::read_a2()
        },
        chairs: Vec::new(),
        decks,
        games,
        paired_builds: Vec::new(),
    }
}

/// Synthetic part of D11.9 item 2: a read pod of real D9 games on the
/// certified export gives the same record with one worker and with three.
/// (The receipt itself needs the frozen build, the certified P1 and full
/// training updates.)
#[test]
fn d9_read_pod_records_match_across_worker_counts() {
    let root = Scratch::new();
    let (export, config) = d9_export(&root.0);
    let mut registry = D9PilotRegistry::new();
    registry
        .register_certified_export(config.clone(), &export)
        .unwrap();
    let pilot = registry.load_checkpoint(&config.pin, &config).unwrap();
    let plan = read_plan(&config.pin, 4, 25, PodCaps::read_a2().watchdog_seconds);
    let one = run_read_plan(&plan, pilot.as_ref(), 1).unwrap();
    let three = run_read_plan(&plan, pilot.as_ref(), 3).unwrap();
    assert_eq!(one.games.len(), 4);
    assert!(one.games.iter().all(|game| game.attempts[0].decisions > 0));
    assert_eq!(
        to_canonical_compact_json(&one).unwrap(),
        to_canonical_compact_json(&three).unwrap()
    );
}

/// Astra on PR3 (class A): worker startup never counts against the game
/// watchdog. A cold worker whose load and decision-zero refusal each fit in the
/// watchdog period, but together exceed it, still records the refusal with its
/// kind and attribution in a pod run. When the pod's watchdog also timed the
/// startup, it replaced that refusal with a watchdog stop.
#[test]
fn a_slow_d9_worker_start_keeps_a_decision_zero_refusal() {
    let root = Scratch::new();
    let (export, config) = d9_export(&root.0);
    let binding = D9Binding::certify(config.clone(), export).unwrap();
    // Startup takes 2 s and the refusal comes 2 s into the game, each under
    // the 3 s game watchdog and together over it.
    let mut pilot = SupervisedD9Pilot::new(Duration::from_secs(3), binding);
    pilot.startup_limit = Duration::from_secs(60);
    pilot.worker_command = Some(scripted(
        &config.pin,
        &config.canonical_sha256().unwrap(),
        "slow-start-refuse",
    ));
    let record = run_read_plan(&read_plan(&config.pin, 1, 30, 3), &pilot, 1).unwrap();
    let attempt = &record.games[0].attempts[0];
    assert_eq!(
        attempt.stop_kind.as_deref(),
        Some("terminal:encoder_refusal:UnsupportedVisibleObservation"),
        "{attempt:?}"
    );
    assert_eq!(attempt.decisions, 0);
    assert_eq!(attempt.first_player_seat, Some(0));
    assert_eq!(attempt.last_acting_seat, None);
}

/// An export whose init line is far larger than a pipe buffer, so a worker
/// that never reads it blocks the write itself.
fn huge_init(export: &D9ExportV1) -> D9ExportV1 {
    let mut huge = export.clone();
    huge.card_semantics = Some(CardSemanticsConfigV1 {
        table_path: PathBuf::from("x".repeat(4 << 20)),
        table_sha256: "00".repeat(32),
    });
    huge
}

/// Readies a scripted worker under `startup_limit` on a thread of its own and
/// returns its failure's code and message and how long startup took. A
/// startup still running after 60 s fails the test rather than hang the suite;
/// the tests assert the bound itself.
fn timed_startup(
    binding: D9Binding,
    command: Box<dyn Fn() -> Command + Send + Sync>,
    startup_limit: Duration,
    mode: &str,
) -> (String, String, Duration) {
    let (done, startup) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut pilot = SupervisedD9Pilot::new(Duration::from_secs(30), binding);
        pilot.startup_limit = startup_limit;
        pilot.worker_command = Some(command);
        let started = Instant::now();
        let outcome = pilot.prepare_attempt();
        let _ = done.send((outcome, started.elapsed()));
    });
    let (outcome, elapsed) = startup
        .recv_timeout(Duration::from_secs(60))
        .unwrap_or_else(|_| panic!("{mode}: startup waited without bound"));
    let failure = outcome.unwrap_or_else(|| panic!("{mode}: startup succeeded"));
    let GameEnd::SessionError { code, message } = &failure.end else {
        panic!("{mode}: {failure:?}");
    };
    (code.clone(), message.clone(), elapsed)
}

/// Astra on PR3 (class A): startup has one deadline through the init write,
/// the answer and any wait for exit. A worker that ends its output before it
/// is ready but stays alive, or never takes its init line, is killed at the
/// deadline, without waiting for it to exit, and is an I/O failure. The
/// sweeper reaps it, so no process is left behind. The supervisor used to
/// wait for either without bound.
#[test]
fn d9_startup_is_bounded_and_retires_a_live_worker() {
    // PR4 part B: serialized with every other test that asserts a supervision
    // time bound. The startup bound also covers the worker's launch and, in
    // `never-read-init`, the huge init line's serialization, so it leaves them
    // room before the deadline under load (it was 2 s); what is checked is
    // unchanged.
    let _timing = crate::worker::timing_test_lock();
    let root = Scratch::new();
    let (export, config) = d9_export(&root.0);
    let digest = config.canonical_sha256().unwrap();
    let limit = Duration::from_secs(10);
    for (mode, binding) in [
        (
            "close-output-before-ready",
            D9Binding::certify(config.clone(), export.clone()).unwrap(),
        ),
        (
            "never-read-init",
            D9Binding::unchecked_for_test(config.clone(), huge_init(&export)),
        ),
    ] {
        let (code, message, elapsed) =
            timed_startup(binding, scripted(&config.pin, &digest, mode), limit, mode);
        assert_eq!(code, ATTEMPT_WORKER_IO, "{mode}: {message}");
        assert!(message.contains("killed"), "{mode}: {message}");
        assert!(
            elapsed <= limit + BOUND_SLACK,
            "{mode}: {elapsed:?}: {message}"
        );
        assert!(
            gone_within(failure_pid(&message), Duration::from_secs(10)),
            "{mode}: {message}"
        );
    }
}

/// Astra on 08b8d1567 (class A) and the lead's ruling of 12-06 14:16Z:
/// startup returns by its bound even when a descendant of the worker holds
/// both of its pipes and never uses them, so the worker's kill ends neither
/// the blocked init write nor its output. The supervisor abandons its pipe
/// threads instead of joining them. On 08b8d1567 the scoped init writer was
/// joined, so startup returned only when the descendant exited, about 20 s
/// later.
#[test]
fn d9_startup_returns_by_its_bound_when_a_descendant_holds_the_pipes() {
    // PR4 part B: serialized with every other test that asserts a supervision
    // time bound. The startup bound also covers the worker's launch and the
    // huge init line's serialization, so it leaves them room before the
    // deadline under load (it was 3 s). The descendant (20 s) still outlives
    // the bound and its slack, so a startup that waits for it still fails.
    let _timing = crate::worker::timing_test_lock();
    let root = Scratch::new();
    let (export, config) = d9_export(&root.0);
    let digest = config.canonical_sha256().unwrap();
    let limit = Duration::from_secs(10);
    let mode = "descendant-holds-pipes";
    let (code, message, elapsed) = timed_startup(
        D9Binding::unchecked_for_test(config.clone(), huge_init(&export)),
        scripted(&config.pin, &digest, mode),
        limit,
        mode,
    );
    assert_eq!(code, ATTEMPT_WORKER_IO, "{message}");
    assert!(message.contains("init line"), "{message}");
    assert!(message.contains("killed"), "{message}");
    assert!(elapsed <= limit + BOUND_SLACK, "{elapsed:?}: {message}");
    assert!(
        gone_within(failure_pid(&message), Duration::from_secs(10)),
        "{message}"
    );
}

/// Astra on 08b8d1567 (class A): a worker that has exited by the time its
/// init write times out is a process death with its exit status, never worker
/// I/O. Here a descendant holding its input keeps the write blocked after
/// the worker exits 47. The timeout looks for an exit before it kills; on
/// 08b8d1567 it killed first and reported worker I/O.
#[test]
fn d9_init_write_timeout_keeps_an_observed_exit() {
    // PR4 part B: the startup bound leaves the scripted worker's interpreter,
    // its descendant's spawn and its exit room to happen before the deadline
    // under load (it was 3 s); what is checked is unchanged.
    let _timing = crate::worker::timing_test_lock();
    let root = Scratch::new();
    let (export, config) = d9_export(&root.0);
    let digest = config.canonical_sha256().unwrap();
    let limit = Duration::from_secs(10);
    let mode = "descendant-holds-pipes-then-exit";
    let (code, message, elapsed) = timed_startup(
        D9Binding::unchecked_for_test(config.clone(), huge_init(&export)),
        scripted(&config.pin, &digest, mode),
        limit,
        mode,
    );
    assert_eq!(code, ATTEMPT_PROCESS_DEATH, "{message}");
    assert_eq!(failure_exit_code(&message), Some(47), "{message}");
    assert!(message.contains("init line"), "{message}");
    assert!(elapsed <= limit + BOUND_SLACK, "{elapsed:?}: {message}");
}

/// Astra on PR3 (class B): when the initial and gate roles share a pin, each
/// role's config digest is checked on its own. A missing or corrupted gate
/// digest is refused even though the initial digest matches.
#[test]
fn m5_shared_initial_and_gate_pin_checks_each_role_digest() {
    let root = Scratch::new();
    let (args, spec, _, config) = m5_export_fixture(&root.0);
    let inputs: m5::M5Inputs = serde_json::from_value(spec).unwrap();
    let admitted = m5::admit(&inputs).unwrap();
    let mut plan = m5::config(&args, &inputs, &admitted, "b1", OpenIntent::PrepareFresh).unwrap();
    plan.pilot.switch = Some(PilotSwitch {
        update: 0,
        gate: Some(config.pin.clone()),
    });
    assert_eq!(plan.pilot.role_at(0), PilotRole::Gate);
    let digest = config.canonical_sha256().unwrap();
    let gate = |plan: &RunConfig| {
        plan.checkpoint_pilot_config(&config.pin, PilotRole::Gate)
            .cloned()
            .map_err(|error| error.to_string())
    };
    // No gate digest: the initial role loads, the gate role is refused.
    assert_eq!(
        plan.checkpoint_pilot_config(&config.pin, PilotRole::Initial)
            .unwrap(),
        &config
    );
    assert!(gate(&plan).unwrap_err().contains("binds no"));
    // A corrupted gate digest is refused.
    plan.m5.as_mut().unwrap().gate_config_sha256 = Some("ab".repeat(32));
    assert!(gate(&plan).unwrap_err().contains("binds"));
    // The gate role's own digest admits it.
    plan.m5.as_mut().unwrap().gate_config_sha256 = Some(digest.clone());
    assert_eq!(gate(&plan).unwrap(), config);
    // A corrupted initial digest no longer rides on the gate's.
    plan.m5.as_mut().unwrap().pilot_config_sha256 = "cd".repeat(32);
    assert!(plan
        .checkpoint_pilot_config(&config.pin, PilotRole::Initial)
        .is_err());
    assert_eq!(gate(&plan).unwrap(), config);
    // A role the schedule does not give this pin is refused.
    plan.pilot.switch = Some(PilotSwitch {
        update: 0,
        gate: None,
    });
    assert!(gate(&plan).is_err());
}
