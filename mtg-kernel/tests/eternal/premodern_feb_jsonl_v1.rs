use mtg_kernel::{
    card_def::KERNEL_CARDDB_HASH,
    premodern_ordered_public_v1::{
        feb::{PROFILE_V1, PROFILE_V2},
        feb_jsonl::{PROTOCOL, SCHEMA_VERSION},
    },
    rl::PlayerSeatV1,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

struct Process {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    request_id: u64,
}

impl Process {
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kernel_limited_env"))
            .arg("--premodern-feb-v1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            input,
            output,
            request_id: 0,
        }
    }

    fn request(&mut self, mut body: Value) -> Value {
        let id = self.request_id.to_string();
        self.request_id += 1;
        body["request_id"] = json!(id);
        body["schema_version"] = json!(SCHEMA_VERSION);
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{body}").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        assert_ne!(
            self.output.read_line(&mut line).unwrap(),
            0,
            "FEB exited before reply {id}"
        );
        assert!(line.len() <= mtg_kernel::limited_session_v1::MAX_LIMITED_LINE_BYTES_V1);
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["protocol"], PROTOCOL);
        assert_eq!(reply["profile"], PROFILE_V2);
        assert_eq!(reply["card_db_hash"], KERNEL_CARDDB_HASH);
        assert_eq!(reply["request_id"], id);
        reply
    }

    fn finish(mut self) {
        drop(self.input.take());
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn rank(label: &str, ordinal: usize) -> (u8, usize) {
    let attacks = label.starts_with("Attack with ") && label != "Attack with none";
    let rank = if label == "Keep this hand"
        || label.starts_with("Play ")
        || attacks
        || (label.starts_with("Block ") && !label.ends_with(" with none"))
    {
        0
    } else if label.starts_with("Begin casting ") {
        1
    } else if label == "Pass priority" {
        3
    } else if label == "Take a mulligan"
        || label.starts_with("Activate the mana ability")
        || label.contains(": ")
        || label.starts_with("Tap ")
        || label.starts_with("Put a -0/-1 counter")
    {
        4
    } else {
        2
    };
    (
        rank,
        if attacks {
            usize::MAX - ordinal
        } else {
            ordinal
        },
    )
}

type TraceRow = ([u8; 32], usize);

/// The view-sequence pin of the frozen mirror: every numeric and Human view,
/// prompt by prompt, with the chosen ordinal. The catalog hash is folded out,
/// so a registry wave that changes no FEB card (and adds no executable nonland
/// name to Cabal Therapy's chosen `'A'` bucket) leaves the pin alone.
///
/// Measured before #1793, when the views named the profile `PROFILE_V1`. They
/// stay as they were measured: `ViewPin::with_v1_name` compares with them. The
/// views as they are sent now, with `PROFILE_V2`, have no pin yet.
const MIRROR_VIEW_PINS: [(PlayerSeatV1, &str); 2] = [
    (
        PlayerSeatV1::P0,
        "f788127756631f504a922e01b4b5b6f07777c0b7438df2b7d66342ce1c8736cb",
    ),
    (
        PlayerSeatV1::P1,
        "67fbc0a1557a4cac35a133800af3c5332dda489b801bacca794b3c95050f0a36",
    ),
];

fn without_catalog_hash(value: &Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, field)| {
                    let field = if key == "card_db_hash" {
                        json!(0)
                    } else {
                        without_catalog_hash(field)
                    };
                    (key.clone(), field)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_catalog_hash).collect()),
        other => other.clone(),
    }
}

/// Hashes each view as it arrives, so a game's views are never in memory
/// together.
#[derive(Default)]
struct ViewPin {
    as_sent: Sha256,
    /// The same views with the profile name that `MIRROR_VIEW_PINS` was
    /// measured with, and nothing else changed.
    with_v1_name: Sha256,
}

impl ViewPin {
    fn add(&mut self, state: &Value, ordinal: usize) {
        let mut view = ["numeric", "human"].map(|field| without_catalog_hash(&state[field]));
        let ordinal = (ordinal as u64).to_le_bytes();
        self.as_sent.update(serde_json::to_vec(&view).unwrap());
        self.as_sent.update(ordinal);
        for view in &mut view {
            assert_eq!(view["profile"], PROFILE_V2);
            view["profile"] = json!(PROFILE_V1);
        }
        self.with_v1_name.update(serde_json::to_vec(&view).unwrap());
        self.with_v1_name.update(ordinal);
    }

    /// The digests of the views as sent and with the old profile name.
    fn finish(self) -> [String; 2] {
        [self.as_sent, self.with_v1_name].map(|hasher| {
            hasher
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect()
        })
    }
}

fn play(starting: PlayerSeatV1, replay: Option<&[TraceRow]>) -> (Value, Vec<TraceRow>) {
    play_with_pin(starting, replay, None)
}

fn play_with_pin(
    starting: PlayerSeatV1,
    replay: Option<&[TraceRow]>,
    mut pin: Option<&mut ViewPin>,
) -> (Value, Vec<TraceRow>) {
    const MAX_ACTIONS: usize = 65_536;
    let mut process = Process::start();
    let reset = json!({"request_type": "reset", "expected_card_db_hash": KERNEL_CARDDB_HASH,
        "expected_profile": PROFILE_V2, "episode_id": 460, "seed": 20261108,
        "starting_player": starting});
    let mut reply = process.request(reset.clone());
    assert_eq!(reply["state"]["prompt"]["actor"], json!(starting));
    assert_eq!(
        process.request(json!({"request_type": "current"}))["state"],
        reply["state"]
    );
    let saved = process.request(json!({"request_type": "snapshot"}));
    assert_eq!(saved["state"], reply["state"]);
    let restore = json!({"request_type": "restore", "snapshot_id": saved["snapshot_id"]});
    let refreshed = process.request(restore.clone());
    assert_ne!(refreshed["state"]["prompt"], reply["state"]["prompt"]);
    for field in ["numeric", "human"] {
        assert_eq!(refreshed["state"][field], reply["state"][field]);
    }
    let stale = process.request(
        json!({"request_type": "step", "prompt": reply["state"]["prompt"],
        "native_ordinal": 0, "submission": "human"}),
    );
    assert_eq!(stale["code"], "stale_decision");
    reply = refreshed;

    let mut trace = Vec::new();
    let mut cast = [false; 2];
    for step in 0..=MAX_ACTIONS {
        let state = &reply["state"];
        if state["state_type"] == "terminal" {
            assert!(cast.into_iter().all(|value| value));
            if let Some(replay) = replay {
                assert_eq!(trace.as_slice(), replay);
            }
            let winner = state["winner"].clone();
            let terminal = process.request(json!({"request_type": "current"}));
            assert_eq!(terminal["state"], *state);
            let _ = process.request(reset);
            assert_eq!(process.request(restore)["code"], "unknown_snapshot");
            process.finish();
            return (winner, trace);
        }
        assert_eq!(
            state["state_type"], "decision",
            "FEB stopped at step {step}: {reply}"
        );
        assert!(step < MAX_ACTIONS, "FEB reached the terminal replay cap");
        let prompt = &state["prompt"];
        assert_eq!(prompt["prompt_seq"], step);
        let human = state["human"]["actions"].as_array().unwrap();
        assert_eq!(
            state["numeric"]["actions"].as_array().unwrap().len(),
            human.len()
        );
        let labels = human
            .iter()
            .enumerate()
            .map(|(ordinal, row)| {
                assert_eq!(row["native_ordinal"], ordinal);
                assert_eq!(
                    row["kind"], "supported",
                    "unsupported FEB meaning at step {step}: {row}"
                );
                row["label"].as_str().unwrap()
            })
            .collect::<Vec<_>>();
        let ordinal = match replay {
            Some(rows) => rows[step].1,
            None => {
                labels
                    .iter()
                    .enumerate()
                    .min_by_key(|&(ordinal, label)| rank(label, ordinal))
                    .unwrap()
                    .0
            }
        };
        let digest =
            Sha256::digest(serde_json::to_vec(&(&state["numeric"], &state["human"])).unwrap())
                .into();
        let row = (digest, ordinal);
        if let Some(replay) = replay {
            assert_eq!(row, replay[step], "FEB replay diverged at step {step}");
        }
        trace.push(row);
        if let Some(pin) = &mut pin {
            pin.add(state, ordinal);
        }
        if labels[ordinal].starts_with("Begin casting ") {
            cast[usize::from(prompt["actor"] == "p1")] = true;
        }
        let action = json!({"request_type": "step", "prompt": prompt,
            "native_ordinal": ordinal, "submission": if replay.is_some() { "numeric" } else { "human" }});
        reply = process.request(action.clone());
        assert_eq!(reply["receipt"]["native_ordinal"], ordinal);
        if step == 0 {
            let retry = process.request(action);
            assert_eq!(retry["receipt"], reply["receipt"]);
            assert_eq!(retry["state"], reply["state"]);
        }
    }
    unreachable!("the loop fails at the action cap")
}

#[test]
fn feb_jsonl_subprocess_reaches_terminal_and_replays_both_starting_seats() {
    for starting in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let (winner, trace) = play(starting, None);
        let (replayed, _) = play(starting, Some(&trace));
        assert_eq!(replayed, winner);
    }
}

/// A recording from before #1793 stops at its reset, and its answers find no
/// game.
#[test]
fn feb_jsonl_subprocess_refuses_a_recorded_v1_reset_both_starting_seats() {
    for starting in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let mut process = Process::start();
        let refused = process.request(json!({"request_type": "reset",
            "expected_card_db_hash": KERNEL_CARDDB_HASH,
            "expected_profile": "mtg-kernel-premodern-feb-ordered/v1",
            "episode_id": 460, "seed": 20261108, "starting_player": starting}));
        assert_eq!(refused["code"], "profile_mismatch");
        let step = process.request(json!({"request_type": "step", "native_ordinal": 0,
            "submission": "human", "prompt": {"episode_id": 460, "authority_generation": 1,
                "actor": starting, "prompt_seq": 0}}));
        assert_eq!(step["code"], "no_session");
        let current = process.request(json!({"request_type": "current"}));
        assert_eq!(current["code"], "no_session");
        process.finish();
    }
}

/// Apart from the profile's name, the mirror's views are the measured ones. If
/// this fails, something else has changed in them, such as an echo question of
/// #1793 inside this game. Explain it before any pin is written anew.
#[test]
fn feb_jsonl_mirror_view_sequence_matches_its_pin_both_starting_seats() {
    let observed = MIRROR_VIEW_PINS.map(|(starting, _)| {
        let mut pin = ViewPin::default();
        play_with_pin(starting, None, Some(&mut pin));
        (starting, pin.finish())
    });
    for ((starting, pinned), (_, [as_sent, with_v1_name])) in MIRROR_VIEW_PINS.iter().zip(&observed)
    {
        assert_ne!(as_sent, pinned, "the views name the new profile");
        assert_eq!(
            with_v1_name, pinned,
            "frozen FEB mirror views changed for {starting:?} beyond the profile's name; \
             observed, as sent and with the old name: {observed:?}"
        );
    }
}
