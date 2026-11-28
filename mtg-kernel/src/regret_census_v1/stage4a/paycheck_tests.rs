//! The payment measurement's switches and trace (collab
//! LANES/payment-20261128/DECLARATION.md, sections 3, 7 and 12):
//! `least-flexible-v1` ordering, per-seat scoping, strict plain-only
//! parsing, unchanged rows when unset or only tracing, deterministic traces,
//! the manipulation property on real decks, and the matched-prefix rule.
//! Game-level checks are native qualification (run with --release).

use super::bank::{opening_session, BankShared, LondonOpening, SourceSpec};
use super::refresh::{budget_plain_case_opening, budget_plain_case_payment, PaymentSwitch};
use super::*;
use crate::card_def::CARD_DEFS;
use crate::ids::{ObjectId, PlayerId};
use crate::payment_order_v1::PaymentOrderV1::{Battlefield, LeastFlexible};
use crate::priority_action_windows_v1::SeatPriorityWindowsV1::ActionWindowsV1;
use crate::rl_session::pauper_london_v1::PauperMulliganModeV1::Learned;
use crate::runtime_decks::RUNTIME_DECKS;
use crate::state::GameState;
use std::env::VarError::NotPresent;

const LONDON: LondonOpening = LondonOpening {
    modes: [Learned; 2],
    windows: [ActionWindowsV1; 2],
};

fn def_named(name: &str) -> u16 {
    CARD_DEFS
        .iter()
        .position(|c| c.name == name)
        .unwrap_or_else(|| panic!("card {name} is not defined")) as u16
}

fn name_of(state: &GameState, id: ObjectId) -> &'static str {
    CARD_DEFS[state.objects.get(id).card_def as usize].name
}

/// `lands` onto `seat`'s battlefield in order, untapped.
fn board(seat: u8, lands: &[&str]) -> GameState {
    let filler = vec![def_named("Island"); 10];
    let mut lib: Vec<u16> = lands.iter().map(|n| def_named(n)).collect();
    lib.extend(filler.iter().copied());
    let (l0, l1) = if seat == 0 {
        (&lib, &filler)
    } else {
        (&filler, &lib)
    };
    let mut state = GameState::new_from_libraries(l0, l1, |_| "card".into(), 11);
    for _ in lands {
        let id = state.draw_card(PlayerId(seat)).unwrap();
        assert!(state.move_hand_to_battlefield(PlayerId(seat), id));
        state.objects.get_mut(id).tapped = false;
    }
    state
}

fn taps(state: &GameState, seat: u8, card: &str) -> Vec<&'static str> {
    let cost = CARD_DEFS[def_named(card) as usize].cost;
    let plan = crate::mana::can_pay(&cost, 0, PlayerId(seat), state).expect("payable");
    plan.taps
        .iter()
        .map(|(id, _)| name_of(state, *id))
        .collect()
}

#[test]
fn least_flexible_flips_the_report_reproductions() {
    // CawGates: Counterspell {U}{U} with Azorius Guildgate first.
    let mut s = board(0, &["Azorius Guildgate", "Island", "Island"]);
    assert_eq!(taps(&s, 0, "Counterspell"), ["Azorius Guildgate", "Island"]);
    s.payment_scratch_v1.order = [LeastFlexible, Battlefield];
    assert_eq!(taps(&s, 0, "Counterspell"), ["Island", "Island"]);
    // Affinity: Nihil Spellbomb {1} with Drossforge Bridge first.
    let mut s = board(0, &["Drossforge Bridge", "Vault of Whispers"]);
    assert_eq!(taps(&s, 0, "Nihil Spellbomb"), ["Drossforge Bridge"]);
    s.payment_scratch_v1.order = [LeastFlexible, Battlefield];
    assert_eq!(taps(&s, 0, "Nihil Spellbomb"), ["Vault of Whispers"]);
    // Ties keep battlefield order.
    let mut s = board(0, &["Swamp", "Mountain"]);
    s.payment_scratch_v1.order = [LeastFlexible, Battlefield];
    assert_eq!(taps(&s, 0, "Nihil Spellbomb"), ["Swamp"]);
}

#[test]
fn least_flexible_applies_to_the_named_physical_seat_only() {
    let lands = ["Drossforge Bridge", "Vault of Whispers"];
    for seat in [0u8, 1] {
        for other_only in [false, true] {
            let mut s = board(seat, &lands);
            let mut order = [Battlefield; 2];
            order[usize::from(if other_only { 1 - seat } else { seat })] = LeastFlexible;
            s.payment_scratch_v1.order = order;
            let expected = if other_only {
                ["Drossforge Bridge"]
            } else {
                ["Vault of Whispers"]
            };
            assert_eq!(
                taps(&s, seat, "Nihil Spellbomb"),
                expected,
                "seat {seat}, other only {other_only}"
            );
        }
    }
}

#[test]
fn payment_scratch_is_not_hashed_serialized_or_compared() {
    let a = board(0, &["Drossforge Bridge", "Vault of Whispers"]);
    let mut b = a.clone();
    b.payment_scratch_v1.order = [LeastFlexible; 2];
    b.payment_scratch_v1.trace = Some(Vec::new());
    assert_eq!(a, b);
    assert_eq!(a.diagnostic_state_hash(), b.diagnostic_state_hash());
    assert_eq!(a.state_hash(), b.state_hash());
    assert_eq!(
        serde_json::to_vec(&a).unwrap(),
        serde_json::to_vec(&b).unwrap()
    );
}

#[test]
fn payment_switches_are_strict_and_plain_v1_only() {
    let ok = |v: &str| -> Result<String, std::env::VarError> { Ok(v.into()) };
    assert_eq!(
        parse_payment(Err(NotPresent), Err(NotPresent), true),
        Ok((None, None))
    );
    assert_eq!(
        parse_payment(Err(NotPresent), Err(NotPresent), false),
        Ok((None, None))
    );
    let (switch, path) = parse_payment(
        ok("least-flexible-v1,battlefield-v1"),
        Err(NotPresent),
        true,
    )
    .unwrap();
    assert_eq!(
        switch,
        Some(PaymentSwitch {
            order: Some([LeastFlexible, Battlefield]),
            trace: false
        })
    );
    assert_eq!(path, None);
    let (switch, path) = parse_payment(Err(NotPresent), ok("t.jsonl"), true).unwrap();
    assert_eq!(
        switch,
        Some(PaymentSwitch {
            order: None,
            trace: true
        })
    );
    assert_eq!(path.as_deref(), Some("t.jsonl"));
    for bad in [
        "least-flexible-v1",
        "least-flexible-v1,battlefield-v1,battlefield-v1",
        "least_flexible,battlefield-v1",
        "",
    ] {
        assert!(
            parse_payment(ok(bad), Err(NotPresent), true).is_err(),
            "{bad}"
        );
    }
    assert!(parse_payment(Err(NotPresent), ok(""), true).is_err());
    // Any arm but plain-v1 (search-v1, replay-v1) refuses either switch.
    assert!(parse_payment(ok("battlefield-v1,battlefield-v1"), Err(NotPresent), false).is_err());
    assert!(parse_payment(Err(NotPresent), ok("t.jsonl"), false).is_err());
    // Outside s4a-budget, both are refused with the other game-test switches.
    assert!(GAME_TEST_ENVS.contains(&"S4A_PAYMENT_ORDER"));
    assert!(GAME_TEST_ENVS.contains(&"S4A_PAYMENT_TRACE"));
}

fn on_big_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn_scoped(scope, f)
            .unwrap()
            .join()
            .unwrap()
    })
}

fn deck_index(prefix: &str) -> usize {
    RUNTIME_DECKS
        .iter()
        .position(|d| d.id.starts_with(prefix))
        .unwrap_or_else(|| panic!("no runtime deck {prefix}"))
}

/// The plain-control fixture with a FlatV7 policy on both seats, the London
/// opening and the named decks.
fn fixture(
    own: usize,
    other: usize,
    seat: u8,
    seed: u64,
) -> (FrozenPlayPolicyV1, BankShared, SourceSpec) {
    let (_, mut sh, mut src) =
        super::refresh::tests::plain_control_fixture(seat, 0, 100_000, 200_070);
    let policy = FrozenPlayPolicyV1::training_fixture_v4()
        .into_flat_v7_transfer_v1()
        .unwrap();
    sh.opponents = vec![policy.fork_for_collection_v3().unwrap()];
    src.own = own;
    src.other = other;
    src.seed = seed;
    src.guide_policy_seeds = [seed ^ 0x5a5a, seed ^ 0xa5a5];
    src.id = format!("paycheck-o{own}-v{other}-s{seat}-{seed}");
    src.search_root = "paycheck-fixture".into();
    (policy, sh, src)
}

fn without(mut row: Value, keys: &[&str]) -> Value {
    for k in keys {
        row.as_object_mut().unwrap().remove(*k);
        if let Some(game) = row.get_mut("game").and_then(|g| g.as_object_mut()) {
            game.remove(*k);
        }
    }
    row
}

fn trace_without_arm(lines: &[String]) -> Vec<Value> {
    lines
        .iter()
        .map(|l| {
            let mut v: Value = serde_json::from_str(l).unwrap();
            v.as_object_mut().unwrap().remove("arm");
            v
        })
        .collect()
}

/// Declaration section 7 check 1: a focal payment is dominated when a tapped
/// source s produced c and an untapped source t has a strict subset of s's
/// colors that includes c.
fn dominated_focal_payments(lines: &[String], focal: u8) -> (usize, usize) {
    let (mut with_taps, mut dominated) = (0, 0);
    for line in lines {
        let v: Value = serde_json::from_str(line).unwrap();
        if v["kind"] != "payment" || v["payment"]["payer"] != json!(focal) {
            continue;
        }
        let p = &v["payment"];
        let taps = p["taps"].as_array().unwrap();
        if taps.is_empty() {
            continue;
        }
        with_taps += 1;
        let choices = |list: &Value, object: &Value| -> Option<Vec<Value>> {
            list.as_array()?
                .iter()
                .find(|s| &s["object"] == object)
                .map(|s| s["choices"].as_array().unwrap().clone())
        };
        let is_dominated = taps.iter().any(|tap| {
            let (object, color) = (&tap[0], &tap[2]);
            let Some(s) = choices(&p["pre_sources"], object) else {
                return false;
            };
            p["post_untapped"].as_array().unwrap().iter().any(|t| {
                let t = t["choices"].as_array().unwrap();
                t.len() < s.len() && t.iter().all(|c| s.contains(c)) && t.contains(color)
            })
        });
        dominated += usize::from(is_dominated);
    }
    (with_taps, dominated)
}

/// Declaration section 7 check 2 on one pair of traces: identical decision
/// records up to and including the decision of the first focal payment whose
/// taps differ, with equal pre-payment state hashes there. Returns the step
/// of that payment (None when no payment differs: then both traces must be
/// identical apart from `arm`).
fn matched_prefix(c: &[String], l: &[String], focal: u8) -> Result<Option<u64>, String> {
    let (c, l) = (trace_without_arm(c), trace_without_arm(l));
    let focal_payment = |v: &Value| v["kind"] == "payment" && v["payment"]["payer"] == json!(focal);
    for (i, (a, b)) in c.iter().zip(&l).enumerate() {
        if a == b {
            continue;
        }
        if focal_payment(a) && focal_payment(b) {
            if a["step"] != b["step"]
                || a["payment"]["pre_state_hash"] != b["payment"]["pre_state_hash"]
                || a["payment"]["taps"] == b["payment"]["taps"]
            {
                return Err(format!("record {i}: payments differ before their taps do"));
            }
            return Ok(a["step"].as_u64());
        }
        return Err(format!(
            "record {i} differs before any focal payment: {a} / {b}"
        ));
    }
    if c.len() != l.len() {
        return Err("one trace is a strict prefix of the other".into());
    }
    Ok(None)
}

#[test]
#[ignore = "native qualification: plain fixture games under the payment switches"]
fn payment_switch_rows_traces_manipulation_and_matched_prefix() {
    on_big_stack(|| {
        let focal_decks = [
            deck_index("Wildfire"),
            deck_index("CawGates"),
            deck_index("Affinity"),
        ];
        let null_deck = deck_index("Burn");
        // London where the process CPU clock exists (Windows, Linux), else
        // keep-seven: the payment switch code is the same in both.
        let london = super::process_cpu::seconds().is_ok().then_some(LONDON);
        eprintln!(
            "opening: {}",
            if london.is_some() {
                "london-v1"
            } else {
                "keep-seven"
            }
        );
        let mut diverged = 0;
        let mut checked = 0;
        for (n, &own) in focal_decks.iter().chain([&null_deck]).enumerate() {
            for seat in [0u8, 1] {
                for seed in [1u64, 2, 3] {
                    let other = (own + 1 + n) % RUNTIME_DECKS.len();
                    let (policy, mut sh, src) = fixture(own, other, seat, 1000 * own as u64 + seed);
                    let policy = if london.is_some() {
                        policy
                    } else {
                        let p = FrozenPlayPolicyV1::training_fixture_v3();
                        sh.opponents = vec![p.fork_for_collection_v3().unwrap()];
                        p
                    };
                    let binding = "paycheck-fixture";
                    let base =
                        budget_plain_case_opening(&sh, &policy, &src, binding, london).unwrap();
                    let run = |switch: PaymentSwitch| {
                        budget_plain_case_payment(&sh, &policy, &src, binding, london, Some(switch))
                            .unwrap()
                    };
                    let strip = |row: Value| without(row, &["wall", "cpu", "payment_order"]);
                    // Trace only: rows unchanged apart from wall and cpu.
                    let (row_t, trace_t) = run(PaymentSwitch {
                        order: None,
                        trace: true,
                    });
                    assert_eq!(
                        without(row_t.clone(), &["wall", "cpu"]),
                        without(base.clone(), &["wall", "cpu"])
                    );
                    assert!(row_t.get("payment_order").is_none());
                    // Same arm twice: traces byte-identical.
                    let (_, trace_t2) = run(PaymentSwitch {
                        order: None,
                        trace: true,
                    });
                    assert_eq!(trace_t, trace_t2);
                    // Control set explicitly: rows gain only payment_order;
                    // the trace equals the trace-only one.
                    let (row_c, trace_c) = run(PaymentSwitch {
                        order: Some([Battlefield; 2]),
                        trace: true,
                    });
                    assert_eq!(
                        row_c["payment_order"],
                        json!(["battlefield-v1", "battlefield-v1"])
                    );
                    assert_eq!(strip(row_c), strip(base.clone()));
                    assert_eq!(trace_c, trace_t);
                    // Treatment: focal physical seat least-flexible.
                    let mut order = [Battlefield; 2];
                    order[usize::from(seat)] = LeastFlexible;
                    let (row_l, trace_l) = run(PaymentSwitch {
                        order: Some(order),
                        trace: true,
                    });
                    let (_, trace_l2) = run(PaymentSwitch {
                        order: Some(order),
                        trace: true,
                    });
                    assert_eq!(trace_l, trace_l2, "treatment trace is deterministic");
                    let (_, dom_l) = dominated_focal_payments(&trace_l, seat);
                    assert_eq!(
                        dom_l, 0,
                        "{}: dominated focal payment under least-flexible",
                        src.id
                    );
                    let first = matched_prefix(&trace_c, &trace_l, seat)
                        .unwrap_or_else(|e| panic!("{}: {e}", src.id));
                    checked += 1;
                    if own == null_deck {
                        assert_eq!(first, None, "{}: null deck diverged", src.id);
                        assert_eq!(strip(row_l.clone()), strip(base.clone()));
                    }
                    if first.is_some() {
                        diverged += 1;
                    } else {
                        assert_eq!(strip(row_l), strip(base));
                    }
                    let (with_c, dom_c) = dominated_focal_payments(&trace_c, seat);
                    eprintln!(
                        "{}: focal payments {with_c}, dominated C {dom_c}, first difference {first:?}",
                        src.id
                    );
                }
            }
        }
        eprintln!("pairs {checked}, diverged {diverged}");
        assert!(
            diverged > 0,
            "least-flexible never changed a payment on the focal decks"
        );
    });
}

/// Declaration section 12, checks 4 and 5, read-only on recorded games.
/// PAYCHECK_ROWS=<sealed rows jsonl> PAYCHECK_BANK=<bank spec> PAYCHECK_OUT=<json>.
#[test]
#[ignore = "audit on recorded games; needs PAYCHECK_* inputs"]
fn paycheck_audit_payability_and_sources() {
    use std::collections::{BTreeMap, BTreeSet};
    on_big_stack(|| {
        let rows = std::env::var("PAYCHECK_ROWS").expect("PAYCHECK_ROWS");
        let bank = std::env::var("PAYCHECK_BANK").expect("PAYCHECK_BANK");
        let out = std::env::var("PAYCHECK_OUT").expect("PAYCHECK_OUT");
        let spec: super::bank::BankSpec =
            serde_json::from_slice(&std::fs::read(bank).unwrap()).unwrap();
        let mut seen = BTreeSet::new();
        let mut sources: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let (mut games, mut decisions, mut states_checked) = (0u64, 0u64, 0u64);
        let (mut decision_mismatch, mut can_pay_mismatch, mut panics) = (0u64, 0u64, 0u64);
        let mut examples = Vec::new();
        for line in std::fs::read_to_string(rows).unwrap().lines() {
            let r: Value = serde_json::from_str(line).unwrap();
            let rr = &r["raw_row"];
            let key = (
                r["case_id"].as_str().unwrap().to_string(),
                r["arm"].as_str().unwrap().to_string(),
            );
            if r["arm"].as_str().unwrap().contains("replay") || !seen.insert(key) {
                continue;
            }
            let seeds = rr["live_policy_seeds"].as_array().unwrap();
            let src = SourceSpec {
                id: rr["id"].as_str().unwrap().into(),
                own: rr["own"].as_u64().unwrap() as usize,
                other: rr["other"].as_u64().unwrap() as usize,
                seat: rr["seat"].as_u64().unwrap() as u8,
                opp: "SELF".into(),
                seed: rr["seed"].as_u64().unwrap(),
                starting_player: rr["starting_player"].as_u64().unwrap() as u8,
                source_policy_seeds: [0, 0],
                anchor_draw: 0,
                guide_policy_seeds: [seeds[0].as_u64().unwrap(), seeds[1].as_u64().unwrap()],
                search_root: String::new(),
            };
            let deck_of = |p: usize| -> String {
                let d = if p == usize::from(src.seat) {
                    src.own
                } else {
                    src.other
                };
                spec.decks[d].label.split('/').next().unwrap().to_string()
            };
            let mut s = opening_session(&spec, &src, Some(LONDON)).unwrap();
            games += 1;
            for a in rr["game"]["actions"].as_array().unwrap() {
                let d = decision(&s).expect("terminal early");
                decisions += 1;
                let gs = s.game_state();
                for p in 0..2u8 {
                    for src_ in crate::mana::gather_sources(PlayerId(p), gs) {
                        let mut c: Vec<String> =
                            src_.choices.iter().map(|x| format!("{x:?}")).collect();
                        c.sort();
                        sources
                            .entry(deck_of(usize::from(p)))
                            .or_default()
                            .insert(format!("{}[{}]", name_of(gs, src_.id), c.join(",")));
                    }
                }
                let mut a_state = gs.clone();
                let mut b_state = gs.clone();
                a_state.payment_scratch_v1.order = [Battlefield; 2];
                b_state.payment_scratch_v1.order = [LeastFlexible; 2];
                for p in 0..2u8 {
                    for &h in &gs.players[usize::from(p)].hand {
                        let cost = CARD_DEFS[gs.objects.get(h).card_def as usize].cost;
                        let x = crate::mana::can_pay(&cost, 0, PlayerId(p), &a_state).is_some();
                        let y = crate::mana::can_pay(&cost, 0, PlayerId(p), &b_state).is_some();
                        if x != y {
                            can_pay_mismatch += 1;
                        }
                    }
                }
                let decided = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let da = crate::engine::advance_until_decision(&mut a_state);
                    let db = crate::engine::advance_until_decision(&mut b_state);
                    (da, db)
                }));
                match decided {
                    Ok((da, db)) => {
                        states_checked += 1;
                        if da != db {
                            decision_mismatch += 1;
                            if examples.len() < 5 {
                                examples
                                    .push(format!("{} step {}: {da:?} / {db:?}", src.id, d.step));
                            }
                        }
                    }
                    Err(_) => panics += 1,
                }
                s.step(d.episode_id, d.step, a.as_u64().unwrap() as u32)
                    .unwrap();
            }
        }
        let multi: BTreeMap<&String, Vec<&String>> = sources
            .iter()
            .map(|(deck, set)| (deck, set.iter().filter(|x| x.contains(',')).collect()))
            .collect();
        let report = json!({"games":games,"decisions":decisions,
            "decision_states_compared":states_checked,"decision_mismatches":decision_mismatch,
            "advance_panics":panics,"hand_can_pay_mismatches":can_pay_mismatch,
            "mismatch_examples":examples,"sources_by_deck":sources,
            "multi_color_sources_by_deck":multi});
        std::fs::write(out, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        assert_eq!(decision_mismatch, 0);
        assert_eq!(can_pay_mismatch, 0);
    });
}

/// Writes C and L rows and traces for fixture games (keep-seven unless
/// PAYCHECK_FIXTURE_LONDON=1, which needs a process CPU clock), plus the bank
/// spec, for the first-difference checker. PAYCHECK_FIXTURE_OUT=<dir>.
#[test]
#[ignore = "writes fixture pair files; needs PAYCHECK_FIXTURE_OUT"]
fn paycheck_fixture_pair_files() {
    on_big_stack(|| {
        let dir = std::path::PathBuf::from(std::env::var("PAYCHECK_FIXTURE_OUT").unwrap());
        let london =
            (std::env::var("PAYCHECK_FIXTURE_LONDON").as_deref() == Ok("1")).then_some(LONDON);
        std::fs::create_dir_all(&dir).unwrap();
        let mut files: [Vec<String>; 4] = Default::default();
        let mut spec = None;
        for prefix in ["Wildfire", "CawGates", "Affinity", "Burn"] {
            let own = deck_index(prefix);
            for seat in [0u8, 1] {
                for seed in [11u64, 12, 13, 14] {
                    let other = (own + 2 + seed as usize) % RUNTIME_DECKS.len();
                    let (policy, sh, src) = fixture(own, other, seat, 1000 * own as u64 + seed);
                    let policy = if london.is_some() {
                        policy
                    } else {
                        FrozenPlayPolicyV1::training_fixture_v3()
                    };
                    let mut sh = sh;
                    if london.is_none() {
                        sh.opponents = vec![policy.fork_for_collection_v3().unwrap()];
                    }
                    let mut order = [Battlefield; 2];
                    order[usize::from(seat)] = LeastFlexible;
                    for (arm, order) in [(0usize, [Battlefield; 2]), (1, order)] {
                        let (row, trace) = budget_plain_case_payment(
                            &sh,
                            &policy,
                            &src,
                            "paycheck-fixture",
                            london,
                            Some(PaymentSwitch {
                                order: Some(order),
                                trace: true,
                            }),
                        )
                        .unwrap();
                        files[arm].push(row.to_string());
                        files[2 + arm].extend(trace);
                    }
                    spec.get_or_insert(sh.spec.clone());
                }
            }
        }
        for (name, lines) in [
            "rows-C.jsonl",
            "rows-L.jsonl",
            "trace-C.jsonl",
            "trace-L.jsonl",
        ]
        .iter()
        .zip(&files)
        {
            std::fs::write(dir.join(name), lines.join("\n") + "\n").unwrap();
        }
        std::fs::write(
            dir.join("bank.json"),
            serde_json::to_vec(&spec.unwrap()).unwrap(),
        )
        .unwrap();
    });
}

/// JSON paths where two values differ (objects by key, arrays by index).
fn json_diff(a: &Value, b: &Value, path: &mut String, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for k in x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))) {
                let n = path.len();
                path.push('.');
                path.push_str(k);
                json_diff(
                    x.get(k).unwrap_or(&Value::Null),
                    y.get(k).unwrap_or(&Value::Null),
                    path,
                    out,
                );
                path.truncate(n);
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                let n = path.len();
                path.push_str(&format!("[{i}]"));
                json_diff(p, q, path, out);
                path.truncate(n);
            }
        }
        _ if a != b => out.push(path.clone()),
        _ => {}
    }
}

/// Declaration section 7 check 2, every pair: matched prefix on the traces,
/// then a deterministic replay of both arms' recorded actions to the first
/// differing focal payment with full state capture. The replayed hashes must
/// equal the traced ones, the pre-payment states must be byte-identical, and
/// the post-payment difference is reported path by path, split into paths in
/// the differently tapped sources' object records or in event and payment
/// history, and anything else (which fails). Inputs: PAYCHECK_FD_DIR with
/// rows-C.jsonl, rows-L.jsonl, trace-C.jsonl, trace-L.jsonl and bank.json;
/// writes first-difference.json there.
#[test]
#[ignore = "first-difference replay; needs PAYCHECK_FD_DIR"]
fn paycheck_first_difference_states() {
    use std::collections::BTreeMap;
    on_big_stack(|| {
        let dir = std::path::PathBuf::from(std::env::var("PAYCHECK_FD_DIR").unwrap());
        let read_lines = |name: &str| -> Vec<String> {
            std::fs::read_to_string(dir.join(name))
                .unwrap()
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(str::to_owned)
                .collect()
        };
        let spec: super::bank::BankSpec =
            serde_json::from_slice(&std::fs::read(dir.join("bank.json")).unwrap()).unwrap();
        let by_case = |lines: Vec<String>| {
            let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for l in lines {
                let v: Value = serde_json::from_str(&l).unwrap();
                m.entry(v["case"].as_str().unwrap().to_owned())
                    .or_default()
                    .push(l);
            }
            m
        };
        let rows_l: BTreeMap<String, Value> = read_lines("rows-L.jsonl")
            .into_iter()
            .map(|l| {
                let v: Value = serde_json::from_str(&l).unwrap();
                (v["id"].as_str().unwrap().to_owned(), v)
            })
            .collect();
        let (trace_c, trace_l) = (
            by_case(read_lines("trace-C.jsonl")),
            by_case(read_lines("trace-L.jsonl")),
        );
        let mut cases = Vec::new();
        let (mut failures, mut diverged, mut identical) = (0u64, 0u64, 0u64);
        for line in read_lines("rows-C.jsonl") {
            let row_c: Value = serde_json::from_str(&line).unwrap();
            let id = row_c["id"].as_str().unwrap().to_owned();
            let row_l = &rows_l[&id];
            let focal = row_c["seat"].as_u64().unwrap() as u8;
            let empty = Vec::new();
            let (tc, tl) = (
                trace_c.get(&id).unwrap_or(&empty),
                trace_l.get(&id).unwrap_or(&empty),
            );
            let mut record = json!({"case": id});
            let outcome = (|| -> Result<Value, String> {
                let Some(step) = matched_prefix(tc, tl, focal)? else {
                    let strip = |r: &Value| without(r.clone(), &["wall", "cpu", "payment_order"]);
                    if strip(&row_c) != strip(row_l) {
                        return Err("traces identical but rows differ".into());
                    }
                    return Ok(json!({"status": "identical"}));
                };
                // Replay each arm to that step with state capture.
                let replay = |row: &Value| -> Result<
                    Vec<crate::payment_order_v1::PaymentTraceRecordV1>,
                    String,
                > {
                    let seeds = row["live_policy_seeds"].as_array().ok_or("seeds")?;
                    let src = SourceSpec {
                        id: id.clone(),
                        own: row["own"].as_u64().unwrap() as usize,
                        other: row["other"].as_u64().unwrap() as usize,
                        seat: focal,
                        opp: row["opp"].as_str().unwrap_or("SELF").into(),
                        seed: row["seed"].as_u64().unwrap(),
                        starting_player: row["starting_player"].as_u64().unwrap() as u8,
                        source_policy_seeds: [0, 0],
                        anchor_draw: 0,
                        guide_policy_seeds: [
                            seeds[0].as_u64().unwrap(),
                            seeds[1].as_u64().unwrap(),
                        ],
                        search_root: String::new(),
                    };
                    let london = (row["opening"] == "london-v1").then_some(LONDON);
                    let mut s = opening_session(&spec, &src, london)?;
                    let order: [crate::payment_order_v1::PaymentOrderV1; 2] =
                        serde_json::from_value(row["payment_order"].clone()).unwrap_or_default();
                    s.set_payment_order_v1(order);
                    s.enable_payment_trace_v1();
                    s.enable_payment_state_capture_v1();
                    let actions = row["game"]["actions"].as_array().ok_or("actions")?;
                    for (i, a) in actions.iter().enumerate().take(step as usize + 1) {
                        let d = decision(&s).ok_or("terminal before the step")?;
                        let _ = s.take_payment_trace_v1();
                        s.step(d.episode_id, d.step, a.as_u64().unwrap() as u32)
                            .map_err(|e| format!("replay step {i}: {e:?}"))?;
                    }
                    Ok(s.take_payment_trace_v1()
                        .into_iter()
                        .filter(|p| p.payer == focal)
                        .collect())
                };
                let (pc, pl) = (replay(&row_c)?, replay(row_l)?);
                let k = pc
                    .iter()
                    .zip(&pl)
                    .position(|(a, b)| a.taps != b.taps)
                    .ok_or("replay found no differing focal payment at the step")?;
                let (a, b) = (&pc[k], &pl[k]);
                // The replay reproduces the traced hashes.
                let traced = |lines: &[String]| -> Vec<(String, String)> {
                    lines
                        .iter()
                        .map(|l| serde_json::from_str::<Value>(l).unwrap())
                        .filter(|v| {
                            v["kind"] == "payment"
                                && v["step"] == json!(step)
                                && v["payment"]["payer"] == json!(focal)
                        })
                        .map(|v| {
                            (
                                v["payment"]["pre_state_hash"].as_str().unwrap().to_owned(),
                                v["payment"]["post_state_hash"].as_str().unwrap().to_owned(),
                            )
                        })
                        .collect()
                };
                let (hc, hl) = (traced(tc), traced(tl));
                if hc.get(k) != Some(&(a.pre_state_hash.clone(), a.post_state_hash.clone()))
                    || hl.get(k) != Some(&(b.pre_state_hash.clone(), b.post_state_hash.clone()))
                {
                    return Err("replayed payment hashes differ from the trace".into());
                }
                let (pre_a, pre_b) = (a.pre_state.as_ref().unwrap(), b.pre_state.as_ref().unwrap());
                if pre_a != pre_b {
                    return Err("pre-payment states differ".into());
                }
                let parse = |x: &String| serde_json::from_str::<Value>(x).unwrap();
                let mut paths = Vec::new();
                json_diff(
                    &parse(a.post_state.as_ref().unwrap()),
                    &parse(b.post_state.as_ref().unwrap()),
                    &mut String::new(),
                    &mut paths,
                );
                // Sources tapped by exactly one arm.
                let ta: Vec<u32> = a.taps.iter().map(|t| t.0).collect();
                let tb: Vec<u32> = b.taps.iter().map(|t| t.0).collect();
                let swapped: Vec<u32> = ta
                    .iter()
                    .chain(&tb)
                    .copied()
                    .filter(|x| !(ta.contains(x) && tb.contains(x)))
                    .collect();
                // Declaration section 7 check 2: only the tapped flags of the
                // sources the two plans tapped differently, and the payment's
                // tap and mana events, may differ.
                let allowed = |p: &str| -> bool {
                    let event = ["event_history[", "event_log["]
                        .iter()
                        .any(|k| p.contains(k))
                        && [".Tap.", ".ManaAdded."].iter().any(|k| p.contains(k));
                    let tapped = p.starts_with(".state.objects.items[")
                        && p.ends_with("].tapped")
                        && p[".state.objects.items[".len()..p.len() - "].tapped".len()]
                            .parse::<u32>()
                            .is_ok_and(|i| swapped.contains(&i));
                    event || tapped
                };
                let disallowed: Vec<&String> = paths.iter().filter(|p| !allowed(p)).collect();
                if !disallowed.is_empty() {
                    return Err(format!(
                        "post-payment states differ outside the taps: {disallowed:?}"
                    ));
                }
                Ok(json!({"status":"diverged","step":step,"payment_index":k,
                    "taps_C":a.taps,"taps_L":b.taps,"swapped_sources":swapped,
                    "post_diff_paths":paths}))
            })();
            match outcome {
                Ok(v) => {
                    if v["status"] == "identical" {
                        identical += 1;
                    } else {
                        diverged += 1;
                    }
                    record["result"] = v;
                }
                Err(e) => {
                    failures += 1;
                    record["error"] = json!(e);
                }
            }
            cases.push(record);
        }
        let report = json!({"pairs": cases.len(), "identical": identical, "diverged": diverged,
            "failures": failures, "cases": cases});
        std::fs::write(
            dir.join("first-difference.json"),
            serde_json::to_vec_pretty(&report).unwrap(),
        )
        .unwrap();
        assert_eq!(failures, 0, "see first-difference.json");
    });
}
