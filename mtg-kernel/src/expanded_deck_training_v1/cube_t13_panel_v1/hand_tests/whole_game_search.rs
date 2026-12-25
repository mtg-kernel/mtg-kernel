//! For a trial run only, not for the pull request. Looks for a short game with
//! every kind of row, plays the best ones through the whole test, and then the
//! first of them through each broken variant of the program (`C_MUTANT`).

use super::*;
use crate::rl::TerminalClassificationV1;
use crate::state::SplitMix64;
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Straight to the log of the run, past the test harness.
fn say(text: &str) {
    let mut log = std::io::stderr().lock();
    log.write_all(text.as_bytes()).unwrap();
    log.write_all(b"\n").unwrap();
}

fn knob(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|text| !text.is_empty())
}

fn number(name: &str) -> Option<u64> {
    knob(name).map(|text| match text.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).unwrap(),
        None => text.parse().unwrap(),
    })
}

/// C_DECK=name:copies;name:copies
fn deck() -> Vec<(&'static str, usize)> {
    let Some(text) = knob("C_DECK") else {
        return DECK.to_vec();
    };
    text.split(';')
        .map(|item| {
            let (name, copies) = item.rsplit_once(':').unwrap();
            let name: &'static str = Box::leak(name.trim().to_owned().into_boxed_str());
            (name, copies.trim().parse().unwrap())
        })
        .collect()
}

#[derive(Debug, Default)]
struct Found {
    seed: u64,
    steps: u64,
    natural: bool,
    trouble: Option<String>,
    differs: Differs,
    first: [[Option<u64>; 2]; 2],
    widest: u32,
    state_bytes: usize,
}

impl Found {
    fn missing(&self) -> usize {
        self.differs.iter().flatten().filter(|&&n| n == 0).count()
    }
}

/// The game of one seed in both modes side by side, without the network.
fn both(deck: &[(&str, usize)], limit: u64, found: &mut Found) {
    let named = request(part("uniform"), deck, found.seed);
    let mut games = [legacy(named.clone()), named].map(|request| {
        let (part, _) = check_part(&bytes(&request)).unwrap();
        trainer::episode_session_for_test_v1(&part.episodes[0]).unwrap()
    });
    let mut streams = paired_policy_seeds_v1(found.seed).map(SplitMix64::seed);
    loop {
        let [a, b] = games.each_ref().map(|game| game.current_response());
        let (a, b) = match (a, b) {
            (FastActorResponseV1::Decision(a), FastActorResponseV1::Decision(b)) => (a, b),
            (FastActorResponseV1::Terminal(a), FastActorResponseV1::Terminal(b)) => {
                found.natural = [&a, &b]
                    .iter()
                    .all(|end| end.terminal_classification == TerminalClassificationV1::Natural);
                if a != b {
                    found.trouble = Some("other end".into());
                }
                break;
            }
            _ => {
                found.trouble = Some("only one game is over".into());
                break;
            }
        };
        found.steps = a.step + 1;
        found.widest = found.widest.max(a.legal_action_count);
        if found.steps > limit {
            found.trouble = Some("too long".into());
            break;
        }
        let menus = games
            .each_ref()
            .map(|game| game.diagnostic_current_action_semantics().unwrap());
        if a != b || menus[0] != menus[1] {
            found.trouble = Some(format!("step {}: other legal actions", a.step));
            break;
        }
        let viewer = usize::from(trainer::seat(a.acting_player));
        let me = crate::ids::PlayerId(viewer as u8);
        let state = games[0].game_state();
        if !state.stack.is_empty() || !state.known_hand_cards(me, me.opponent()).is_empty() {
            let inputs = games.each_ref().map(input);
            if inputs[0] != inputs[1] {
                let known = games.each_ref().map(|game| {
                    game.flat_v9_observation_json_v1(a).unwrap()["known_hand_cards"].take()
                });
                let kind = usize::from(known[0] == known[1]);
                found.differs[viewer][kind] += 1;
                found.first[viewer][kind].get_or_insert(a.step);
            }
        }
        let draw = streams[viewer].next_u64();
        let share = (draw >> 11) as f64 / 9_007_199_254_740_992.0;
        let selected = (share * f64::from(a.legal_action_count)) as u32;
        for game in &mut games {
            game.step(a.episode_id, a.step, selected).unwrap();
        }
    }
    found.state_bytes = serde_json::to_vec(games[1].game_state()).unwrap().len();
}

fn look(deck: &[(&str, usize)], seed: u64, limit: u64) -> Found {
    let mut found = Found {
        seed,
        ..Found::default()
    };
    if catch_unwind(AssertUnwindSafe(|| both(deck, limit, &mut found))).is_err() {
        found.natural = false;
        found.trouble = Some("panic".into());
    }
    found
}

/// The seeds of the shortest natural games with every kind of row.
fn search(deck: &[(&str, usize)]) -> Vec<u64> {
    let first = number("C_FIRST").unwrap_or(0x1342_0001);
    let limit = number("C_LIMIT").unwrap_or(1_500);
    let budget = Duration::from_secs(number("C_SECONDS").unwrap_or(240));
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    let threads = number("C_THREADS").unwrap_or(cores as u64);
    let next = AtomicU64::new(first);
    let rows = std::sync::Mutex::new(Vec::new());
    let began = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            std::thread::Builder::new()
                .stack_size(16 << 20)
                .spawn_scoped(scope, || {
                    while began.elapsed() < budget {
                        let seed = next.fetch_add(1, Ordering::Relaxed);
                        let found = look(deck, seed, limit);
                        rows.lock().unwrap().push(found);
                    }
                })
                .unwrap();
        }
    });
    let mut rows = rows.into_inner().unwrap();
    rows.sort_by_key(|row| {
        (
            !row.natural,
            row.trouble.is_some(),
            row.missing(),
            row.steps,
        )
    });
    let good = |row: &&Found| row.natural && row.trouble.is_none() && row.missing() == 0;
    say(&format!(
        "{} games with {} steps in {:.0?} on {threads} threads: {} natural, {} with every kind of row",
        rows.len(),
        rows.iter().map(|row| row.steps).sum::<u64>(),
        began.elapsed(),
        rows.iter().filter(|row| row.natural).count(),
        rows.iter().filter(good).count(),
    ));
    let mut lengths: Vec<u64> = rows
        .iter()
        .filter(|row| row.natural)
        .map(|row| row.steps)
        .collect();
    lengths.sort_unstable();
    if let (Some(least), Some(most)) = (lengths.first(), lengths.last()) {
        let middle = lengths[lengths.len() / 2];
        say(&format!(
            "natural games: {least} to {most} steps, median {middle}"
        ));
    }
    let mut troubles = std::collections::BTreeMap::<String, Vec<u64>>::new();
    for row in &rows {
        if let Some(trouble) = &row.trouble {
            troubles.entry(trouble.clone()).or_default().push(row.seed);
        }
    }
    for (trouble, seeds) in troubles {
        say(&format!(
            "{trouble}: {} games, first {:#x}",
            seeds.len(),
            seeds[0]
        ));
    }
    for row in rows.iter().take(25) {
        say(&format!(
            "seed {:#x} steps {} natural {} differs {:?} first {:?} widest {} state {} {}",
            row.seed,
            row.steps,
            row.natural,
            row.differs,
            row.first,
            row.widest,
            row.state_bytes,
            row.trouble.as_deref().unwrap_or("")
        ));
    }
    let best = number("C_BEST").unwrap_or(3) as usize;
    let good = rows.iter().filter(good).take(best);
    let mut chosen: Vec<u64> = good.map(|row| row.seed).collect();
    if chosen.is_empty() {
        // The other checks are worth a look all the same.
        chosen.extend(rows.iter().take(2).map(|row| row.seed));
    }
    chosen
}

/// Where two JSON values differ, at most eight places.
fn diff(path: &str, a: &Value, b: &Value, out: &mut Vec<String>) {
    if a == b || out.len() >= 8 {
        return;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let keys: std::collections::BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            for key in keys {
                let none = Value::Null;
                let (x, y) = (x.get(key).unwrap_or(&none), y.get(key).unwrap_or(&none));
                diff(&format!("{path}/{key}"), x, y, out);
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (at, (x, y)) in x.iter().zip(y).enumerate() {
                diff(&format!("{path}/{at}"), x, y, out);
            }
        }
        _ => {
            let short = |value: &Value| value.to_string().chars().take(100).collect::<String>();
            out.push(format!("{path}: {} | {}", short(a), short(b)));
        }
    }
}

fn differences(a: &Value, b: &Value) -> String {
    let mut out = Vec::new();
    diff("", a, b, &mut out);
    out.join("; ")
}

/// What the viewer and the network get at a decision, as JSON.
fn view(game: &FastActorSessionV1) -> Value {
    let FastActorResponseV1::Decision(d) = game.current_response() else {
        return json!("the game is over");
    };
    json!({
        "observation": game.flat_v9_observation_json_v1(d).unwrap(),
        "menu": format!("{:?}", game.diagnostic_current_action_semantics().unwrap()),
        "input": input(game),
    })
}

/// After a failed comparison: the first places where the modes differ in more
/// than known cards.
fn explain_modes(old: &Game, new: &Game) {
    say(&format!(
        "decisions: {} old, {} by name",
        old.rows.len(),
        new.rows.len()
    ));
    let template = recorded_template_v1(SESSION_T13_V1).unwrap();
    let mut left = 6;
    let lines = record(&old.record).zip(record(&new.record));
    for ((a, b), (x, y)) in old.rows.iter().zip(&new.rows).zip(lines) {
        let same = a.seen.menu == b.seen.menu
            && a.seen.selected == b.seen.selected
            && a.seen.rest == b.seen.rest;
        if same || left == 0 {
            continue;
        }
        left -= 1;
        let [x, y] = [(a, x), (b, y)].map(|(row, line)| {
            let visit = serde_json::from_str(&line).unwrap();
            view(&reload(&template, &row.seen, visit))
        });
        say(&format!(
            "step {}, old | by name: {}",
            a.seen.decision.step,
            differences(&x, &y)
        ));
    }
}

/// After a failed reload: what differs, at the first places of each kind.
fn explain_reloads(game: &Game) {
    let template = recorded_template_v1(SESSION_T13_V1).unwrap();
    let mut played_on: Option<FastActorSessionV1> = None;
    let (mut states, mut inputs, mut refused) = (0, 0, 0);
    for (row, line) in game.rows.iter().zip(record(&game.record)) {
        let step = row.seen.decision.step;
        let visit: Visit = serde_json::from_str(&line).unwrap();
        if let Some(before) = played_on.take() {
            if before.game_state() != &visit.state {
                states += 1;
                if states <= 6 {
                    let [a, b] = [before.game_state(), &visit.state]
                        .map(|state| serde_json::to_value(state).unwrap());
                    say(&format!(
                        "step {step}, state played on | recorded: {}",
                        differences(&a, &b)
                    ));
                }
            }
        }
        let substeps = visit.substeps.clone();
        let done = catch_unwind(AssertUnwindSafe(|| {
            let mut again = reload(&template, &row.seen, visit);
            let given = input(&again);
            if given != row.input {
                inputs += 1;
                if inputs <= 6 {
                    let [a, b] =
                        [&given, &row.input].map(|input| serde_json::to_value(input).unwrap());
                    say(&format!(
                        "step {step} after {substeps:?}, input reloaded | live: {}",
                        differences(&a, &b)
                    ));
                }
            }
            let FastActorResponseV1::Decision(d) = again.current_response() else {
                panic!("step {step}: no decision after the reload");
            };
            again.step(d.episode_id, d.step, row.seen.selected).unwrap();
            again
        }));
        match done {
            Ok(again) => played_on = Some(again),
            Err(_) => {
                refused += 1;
                if refused <= 6 {
                    say(&format!("step {step} after {substeps:?}: not reloaded"));
                }
            }
        }
    }
    say(&format!(
        "of {} decisions: {states} other states, {inputs} other inputs, {refused} not reloaded",
        game.rows.len()
    ));
}

/// The whole test for one seed, with the time of each part.
fn attempt(deck: &[(&str, usize)], seed: u64, show: bool) -> bool {
    let began = Instant::now();
    let lap = |what: &str| say(&format!("{:>8.2?} {what}", began.elapsed()));
    say(&format!("-- seed {seed:#x}"));
    let ended = catch_unwind(AssertUnwindSafe(|| {
        with_genesis(|root, source| {
            let named = request(source, deck, seed);
            lap("model made");
            let old = play(root, &legacy(named.clone()), false);
            lap("old rule played");
            let new = play(root, &named, true);
            lap("by name played");
            let sizes = [&old, &new].map(|game| std::fs::metadata(&game.record).unwrap().len());
            let opening = old.rows.iter().filter(|row| row.seen.opening.is_some());
            say(&format!(
                "old rows {} of {} decisions, {} in the opening, records of {sizes:?} bytes",
                rows_sha256(&old.rows),
                old.rows.len(),
                opening.count(),
            ));
            let compared = catch_unwind(AssertUnwindSafe(|| compare(&old.rows, &new.rows)));
            let (differs, switched) = match compared {
                Ok(found) => found,
                Err(reason) => {
                    explain_modes(&old, &new);
                    std::panic::resume_unwind(reason);
                }
            };
            lap("compared");
            say(&format!(
                "differs {differs:?}, switch alone at {switched:?}"
            ));
            let every_kind = differs.iter().flatten().all(|&rows| rows > 0);
            if !every_kind {
                say("the test stops here: a kind of row is missing");
            }
            let reloads = AssertUnwindSafe(|| check_reloads(&old, &new, &switched));
            if let Err(reason) = catch_unwind(reloads) {
                if show {
                    explain_reloads(&old);
                    explain_reloads(&new);
                }
                std::panic::resume_unwind(reason);
            }
            lap("reloaded");
            assert!(every_kind, "{differs:?}");
            if show {
                for row in &old.rows {
                    say(&format!("row {}", row_text(row).trim_end()));
                }
            }
        });
    }));
    lap(if ended.is_ok() { "passed" } else { "FAILED" });
    ended.is_ok()
}

#[test]
fn trial1342_all() {
    let panics = AtomicU64::new(0);
    std::panic::set_hook(Box::new(move |info| {
        if panics.fetch_add(1, Ordering::Relaxed) < 40 {
            say(&format!("panic: {info}"));
        }
    }));
    let deck = deck();
    let seeds = match number("C_SEED") {
        Some(seed) => vec![seed],
        None => search(&deck),
    };
    let mut passed = Vec::new();
    for &seed in &seeds {
        if attempt(&deck, seed, passed.is_empty()) {
            passed.push(seed);
        }
    }
    say(&format!("passed: {passed:#x?} of {seeds:#x?}"));
    if let Some(&seed) = passed.first() {
        for variant in ["encoder-old", "encoder-by-name", "panel-old", "list"] {
            say(&format!("== {variant}"));
            std::env::set_var("C_MUTANT", variant);
            let noticed = !attempt(&deck, seed, false);
            std::env::remove_var("C_MUTANT");
            say(&format!("== {variant} noticed: {noticed}"));
        }
    }
    assert!(!seeds.is_empty() && passed.len() == seeds.len());
}
