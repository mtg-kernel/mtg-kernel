use super::super::super::world::sample_recorded;
use super::*;
use crate::infoset_v1::{export_v1, ExportInputV1, ExportOptionsV1};
use crate::runtime_decks::RUNTIME_DECKS;
use crate::state::SplitMix64;
use std::collections::BTreeMap;

/// The study's larger rule, in the entrant file's form.
fn fourfold() -> RuleV1 {
    serde_json::from_str(
        r#"{"cap":64000,"width":3,"worlds":4,"probe":8,"margin":6,"pairs":24,"verify":16,
            "reject_at":8,"net":120,"ratio":1,"extra":60}"#,
    )
    .unwrap()
}

/// A short rule that changes moves often, for the fixture policy.
fn eager() -> RuleV1 {
    RuleV1 {
        cap: 50_000,
        width: 3,
        worlds: 2,
        probe: 4,
        margin: 1,
        pairs: 4,
        verify: 6,
        reject_at: 0,
        net: 1,
        ratio: 1,
        extra: 0,
    }
}

/// A rule whose ratio and extra lead matter.
fn strict() -> RuleV1 {
    RuleV1 {
        net: 90,
        ratio: 2,
        extra: 45,
        ..fourfold()
    }
}

fn fixture() -> Policy {
    Policy::training_fixture_v4()
}

/// A parameter's name, and what each of its weights becomes.
type WeightsV1 = (&'static str, fn(f32) -> f32);

/// The fixture's network with some of its weights changed.
pub(super) fn altered(changes: &[WeightsV1]) -> Policy {
    let mut policy = fixture();
    let mut parameters = policy.training_parameters_v3();
    for (name, change) in changes {
        let found = parameters.iter_mut().find(|p| p.name == *name);
        for weight in &mut found.unwrap().values {
            *weight = change(*weight);
        }
    }
    policy.replace_training_parameters_v3(&parameters).unwrap();
    policy
}

/// A network that fails at every position, because its scores are infinite.
pub(super) fn endless() -> Policy {
    altered(&[
        ("scorer.0.weight", |_| 0.0),
        ("scorer.0.bias", |_| 20.0),
        ("scorer.2.weight", |_| f32::MAX),
    ])
}

#[test]
fn the_rule_is_parsed_strictly_and_its_limits_are_checked() {
    assert!(fourfold().valid() && eager().valid());
    assert!(serde_json::from_str::<RuleV1>(r#"{"cap":64000}"#).is_err());
    let mut v = serde_json::to_value(fourfold()).unwrap();
    v["permute"] = json!(false);
    assert!(serde_json::from_value::<RuleV1>(v).is_err(), "unknown key");
    let largest = RuleV1 {
        cap: 1_000_000_000,
        width: 16,
        worlds: 256,
        probe: 512,
        margin: 1_000,
        pairs: 4_096,
        verify: 512,
        reject_at: 4_095,
        net: 4_096_000,
        ratio: 8,
        extra: 4_096_000,
    };
    assert!(largest.valid());
    assert!(largest.accepts(4_096_000, 0) && !largest.accepts(4_096_000, 4_096_000));
    let policy = fixture();
    let broken: [fn(&mut RuleV1); 21] = [
        |r| r.cap = 0,
        |r| r.cap = u64::MAX,
        |r| r.width = 0,
        |r| r.worlds = 0,
        |r| r.probe = 0,
        |r| r.margin = 0,
        |r| r.pairs = 0,
        |r| r.verify = 0,
        |r| r.reject_at = r.pairs,
        |r| r.net = 0,
        |r| r.ratio = 0,
        |r| r.width = 17,
        |r| r.worlds = 257,
        |r| r.probe = 513,
        |r| r.margin = 1_001,
        |r| r.pairs = 4_097,
        |r| r.verify = 513,
        |r| r.net = 1_000 * r.pairs as i32 + 1,
        |r| r.ratio = 9,
        |r| r.extra = -1,
        |r| r.extra = 1_000 * r.pairs as i32 + 1,
    ];
    for (i, change) in broken.iter().enumerate() {
        let mut rule = fourfold();
        change(&mut rule);
        assert!(!rule.valid(), "case {i}");
        assert!(SearcherV1::new(&policy, rule).is_err());
    }
}

#[test]
fn an_alternative_needs_both_the_net_lead_and_the_ratio() {
    let r = fourfold();
    assert!(!r.accepts(0, 0));
    assert!(!r.accepts(119, 0));
    assert!(r.accepts(120, 0));
    assert!(r.accepts(620, 500) && !r.accepts(619, 500));
    assert!(strict().accepts(145, 50) && !strict().accepts(144, 50));
}

/// Stopping early is only a saving: whenever `reject` stops for want of
/// remaining pairs, playing them all could not have accepted.
#[test]
fn stopping_early_gives_up_only_what_could_not_be_accepted() {
    let r = fourfold();
    // No lead after the first eight fresh pairs.
    assert!(r.reject(500, 500, 8) && r.reject(0, 0, 8));
    assert!(!r.reject(501, 500, 8) && !r.reject(500, 500, 7));
    // One pair left: it can add at most one win.
    assert!(!r.reject(0, 880, 23) && r.reject(0, 881, 23));
    // The net lead is still within reach here, the ratio is not.
    assert!(!strict().reject(1_045, 1_000, 23) && strict().reject(1_044, 1_000, 23));
    let mut rng = SplitMix64::seed(11);
    let mut stopped = 0;
    for r in [r, strict()].repeat(2_000) {
        let steps: Vec<i32> = (0..r.pairs)
            .map(|_| (rng.next_u64() % 2_001) as i32 - 1_000)
            .collect();
        let total = |n: usize| {
            steps[..n]
                .iter()
                .fold((0, 0), |(g, l), &x| (g + x.max(0), l + (-x).max(0)))
        };
        let (gain, loss) = total(steps.len());
        for seen in 1..r.pairs {
            let (g, l) = total(seen as usize);
            if seen != r.reject_at && r.reject(g, l, seen) {
                assert!(!r.accepts(gain, loss));
                stopped += 1;
                break;
            }
        }
    }
    assert!(stopped > 100, "{stopped}");
}

#[test]
fn candidates_start_with_the_drawn_move_and_follow_the_policy() {
    let p = [0., 9., 7., 8., 2., 7.];
    assert_eq!(candidates(0, &p, 3).unwrap(), vec![0, 1, 3, 2]);
    assert_eq!(candidates(3, &p, 3).unwrap(), vec![3, 1, 2, 5]);
    assert_eq!(candidates(1, &p[..2], 3).unwrap(), vec![1, 0]);
    assert_eq!(candidates(0, &[1., -0., 0.], 3).unwrap(), vec![0, 2, 1]);
    assert!(candidates(6, &p, 3).is_err());
    assert!(candidates(0, &[0., f32::NAN], 3).is_err());
}

#[test]
fn lands_mana_and_mulligans_are_never_searched() {
    let actor = crate::rl::PlayerSeatV1::P0;
    let mulligan = |mulligan| Action::ChooseLondonMulligan {
        actor,
        mulligan_count: 0,
        mulligan,
    };
    assert_eq!(category(&[mulligan(false), mulligan(true)]), None);
    assert_eq!(category(&[Action::Pass { actor }]), None);
}

#[test]
fn only_a_strictly_better_first_stage_total_challenges() {
    assert_eq!(challenger(&[3, 3, 0]), None);
    assert_eq!(challenger(&[1, 3, 3]), Some(1));
    assert_eq!(challenger(&[0, 3, 4]), Some(2));
    assert_eq!(challenger(&[4]), None);
}

/// Payloads from one seeded random game, each with a drawn move.
fn payloads(decks: [&str; 2], seed: u64, every: u64) -> Vec<(PayloadV1, u32)> {
    let mut s = Session::reset_with_decks_and_limits_flat_action_v3(
        seed,
        seed,
        2_000,
        20_000,
        decks.map(str::to_string),
    )
    .expect("reset");
    let lists = decks.map(|d| {
        let deck = RUNTIME_DECKS.iter().find(|x| x.id == d).expect("deck");
        deck.card_ids.to_vec()
    });
    let mut rng = SplitMix64::seed(seed);
    let mut found = Vec::new();
    for step in 0..260u64 {
        let Some(d) = decision(&s) else { break };
        let draw = (rng.next_u64() % u64::from(d.legal_action_count)) as u32;
        if d.legal_action_count >= 2 && step % every == 0 {
            let viewer = acting(&d);
            let st = s.game_state();
            let export = export_v1(
                &ExportInputV1 {
                    state: st,
                    journal: st.observation_journal.notes(),
                    viewer,
                    decklists: [&lists[0], &lists[1]],
                    marks: Some(&s.infoset_marks_v1(viewer)),
                },
                ExportOptionsV1::default(),
            );
            if let Some(p) = export
                .ok()
                .and_then(|x| PayloadV1::new(&x, &s, viewer, step))
            {
                found.push((p, draw));
            }
        }
        s.step(d.episode_id, d.step, draw).expect("step");
    }
    found
}

fn search(
    searcher: &mut SearcherV1,
    payload: &PayloadV1,
    id: &str,
    raw: u32,
    spent: u64,
) -> AnswerV1 {
    let root = import_at_v1(payload, &[]).expect("imports");
    searcher
        .search(&root, payload, id, raw, spent)
        .expect("search")
}

/// A payload whose search simulates games, and its drawn move.
fn searched(policy: &Policy) -> (PayloadV1, u32) {
    let mut searcher = SearcherV1::new(policy, eager()).unwrap();
    payloads(["CawGates", "Faeries"], 3, 7)
        .into_iter()
        .find(|(p, raw)| search(&mut searcher, p, "r", *raw, 0).spent > 0)
        .expect("a searched payload")
}

/// What a new process answers to these lines.
fn served(input: &[u8], respond: impl Fn(&mut SearcherV1, &str) -> Value) -> Vec<Value> {
    let policy = fixture();
    let mut searcher = SearcherV1::new(&policy, eager()).unwrap();
    let mut out = Vec::new();
    serve(&mut searcher, &policy, input, &mut out, respond).unwrap();
    let text = String::from_utf8(out).unwrap();
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// An answer depends on its request alone: not on earlier searches, not on
/// the process, and on the game's used transitions only through the cap.
#[test]
fn searches_repeat_exactly_and_respect_the_games_cap() {
    let policy = fixture();
    let mut used = SearcherV1::new(&policy, eager()).unwrap();
    let mut stages: BTreeMap<String, u32> = BTreeMap::new();
    let mut requests = Vec::new();
    for (decks, seed) in [(["CawGates", "Faeries"], 3), (["Wildfire", "Burn"], 5)] {
        for (i, (payload, raw)) in payloads(decks, seed, 7).into_iter().enumerate() {
            let id = format!("g{seed}/p0/{i}/0");
            let a = search(&mut used, &payload, &id, raw, 0);
            *stages.entry(format!("{:?}", a.stage)).or_default() += 1;
            let menu = import_at_v1(&payload, &[])
                .unwrap()
                .diagnostic_current_action_semantics()
                .unwrap();
            let quiet = menu.iter().all(|m| {
                matches!(
                    m,
                    Action::Pass { .. }
                        | Action::PlayLand { .. }
                        | Action::ActivateManaAbility { .. }
                )
            });
            assert_eq!(a.stage == StageV1::NotSearched, quiet);
            assert_eq!(a.kind.is_none(), quiet);
            assert_eq!(a.candidates[0], raw);
            assert_eq!(a.payload_sha256, payload.sha256);
            if a.stage == StageV1::Accepted {
                assert!(a.pick != raw && a.candidates.contains(&a.pick));
                assert!(eager().accepts(a.gain, a.loss) && a.pairs == eager().pairs);
            } else {
                assert_eq!(a.pick, raw);
            }
            requests.push((payload, id, raw, a));
        }
    }
    eprintln!("stages {stages:?} over {} payloads", requests.len());
    for stage in ["Accepted", "NoLead", "NotSearched"] {
        assert!(stages.contains_key(stage), "no {stage} in {stages:?}");
    }
    assert!(stages.contains_key("Rejected"), "{stages:?}");
    // The same requests in reverse, on the used searcher and on a new one.
    let mut fresh = SearcherV1::new(&policy, eager()).unwrap();
    for (payload, id, raw, a) in requests.iter().rev() {
        assert_eq!(&search(&mut used, payload, id, *raw, 0), a);
        assert_eq!(&search(&mut fresh, payload, id, *raw, 0), a);
    }
    let mut truncated = 0;
    for (payload, id, raw, a) in &requests {
        // Earlier use moves the meter and nothing else.
        let later = search(&mut fresh, payload, id, *raw, 1_000);
        let moved = AnswerV1 {
            spent: a.spent + 1_000,
            ..a.clone()
        };
        assert_eq!(later, moved);
        // Used up before the request, and one transition short of enough.
        let cap = eager().cap;
        let none = search(&mut fresh, payload, id, *raw, cap);
        assert_eq!((none.pick, none.spent), (*raw, cap));
        assert_eq!(none.stage == StageV1::Spent, a.kind.is_some());
        if a.spent > 0 {
            let short = search(&mut fresh, payload, id, *raw, cap + 1 - a.spent);
            assert_eq!(short.stage, StageV1::Truncated);
            assert_eq!((short.pick, short.spent), (*raw, cap));
            truncated += 1;
        }
    }
    assert!(truncated > 10, "{truncated}");
    // Another root id draws other worlds.
    let moved = requests
        .iter()
        .filter(|(p, id, raw, a)| {
            let other = search(&mut fresh, p, &format!("{id}x"), *raw, 0);
            (other.totals, other.gain, other.loss) != (a.totals.clone(), a.gain, a.loss)
        })
        .count();
    assert!(moved > 10, "{moved}");
}

/// The study's rule written out again (`short_search`, `evaluate` and
/// `finish_leaf` at kernel ed588cfad), on the engine and policy alone: every
/// simulated game starts from its own newly drawn world.
struct ByHand {
    pick: u32,
    candidates: Vec<u32>,
    totals: Vec<i32>,
    gain: i32,
    loss: i32,
    pairs: u64,
    spent: u64,
}

fn by_hand(
    policy: &Policy,
    rule: RuleV1,
    payload: &PayloadV1,
    id: &str,
    raw: u32,
) -> Option<ByHand> {
    let root = import_at_v1(payload, &[]).unwrap();
    let focal = PlayerId(payload.viewer);
    let list = payload.deck_ids[usize::from(1 - payload.viewer)].as_str();
    let prior = DeckPrior::new(&[RUNTIME_DECKS.iter().position(|d| d.id == list).unwrap()]);
    let seeds = RootSeeds {
        model: "paired-entrant-v1".into(),
        root: id.into(),
    };
    let mut us = policy.fork_for_search_v1().unwrap();
    let mut them = policy.fork_for_search_v1().unwrap();
    us.reset_sampling_v1(seeds.policy("rank", 0, "unused"));
    let logits = us.score_fast_session_v1(&root).unwrap().logits;
    let (mut meter, mut calls, defs) = (Meter::new(1 << 40), Counters::default(), spy_defs());
    let mut score = |phase: &str, index: u64, first: u32, cut: u32| -> Option<i32> {
        let seed = seeds.get(Purpose::Select, phase, index, b"world");
        let mut s = sample_recorded(&root, seed, &prior, &mut None).ok()?.world;
        us.reset_sampling_v1(seeds.policy(phase, index, "us"));
        them.reset_sampling_v1(seeds.policy(phase, index, "them"));
        let (mut action, mut depth) = (first, 0);
        loop {
            let d = decision(&s).unwrap();
            apply(&mut s, &d, action, &mut meter, focal, None, &defs).unwrap();
            depth += 1;
            match play::terminal(&s, focal) {
                Some(End::Natural { win, draw }) => {
                    return Some(1_000 * i32::from(win) + 500 * i32::from(draw))
                }
                Some(End::NonNatural) => return None,
                None => {}
            }
            let d = decision(&s).unwrap();
            let mine = acting(&d) == focal;
            if mine && d.legal_action_count > 1 && depth >= cut {
                let value = us.score_fast_session_v1(&s).unwrap().value;
                let twice = 2_000 * u64::from(units(value).unwrap()) + UNIT;
                return Some((twice / (2 * UNIT)) as i32);
            }
            let actor = if mine { &mut us } else { &mut them };
            action = play::act(actor, &s, &d, &mut calls).unwrap();
        }
    };
    let mut rest: Vec<u32> = (0..logits.len() as u32).filter(|&a| a != raw).collect();
    rest.sort_by(|&a, &b| logits[b as usize].partial_cmp(&logits[a as usize]).unwrap());
    rest.truncate(rule.width);
    let candidates = [vec![raw], rest].concat();
    let mut totals = vec![0; candidates.len()];
    for i in 0..rule.worlds {
        for (total, &a) in totals.iter_mut().zip(&candidates) {
            *total += score("proposal", i, a, rule.probe)?;
        }
    }
    let top = *totals.iter().max().unwrap();
    let best = totals.iter().position(|&t| t == top).unwrap();
    let (mut pick, mut gain, mut loss, mut pairs) = (raw, 0, 0, 0);
    if best > 0 && top - totals[0] >= rule.margin * rule.worlds as i32 {
        let mut dropped = false;
        while pairs < rule.pairs && !dropped {
            let lead = score("check", pairs, candidates[best], rule.verify)?
                - score("check", pairs, raw, rule.verify)?;
            pairs += 1;
            gain += lead.max(0);
            loss += (-lead).max(0);
            let most = gain + 1_000 * (rule.pairs - pairs) as i32;
            dropped = (pairs == rule.reject_at && gain <= loss)
                || most - loss < rule.net
                || most < rule.ratio * loss + rule.extra;
        }
        if !dropped {
            pick = candidates[best];
        }
    }
    Some(ByHand {
        pick,
        candidates,
        totals,
        gain,
        loss,
        pairs,
        spent: meter.spent,
    })
}

#[test]
fn searches_follow_the_studys_rule_written_out_again() {
    let policy = fixture();
    let (mut checked, mut paired, mut changed) = (0, 0, 0);
    for rule in [fourfold(), strict(), eager()] {
        let mut searcher = SearcherV1::new(&policy, rule).unwrap();
        for (decks, seed) in [(["CawGates", "Faeries"], 3), (["Wildfire", "Burn"], 5)] {
            for (i, (payload, raw)) in payloads(decks, seed, 13).into_iter().enumerate() {
                let id = format!("h{seed}/p0/{i}/0");
                let a = search(&mut searcher, &payload, &id, raw, 0);
                if a.stage == StageV1::NotSearched {
                    continue;
                }
                let Some(b) = by_hand(&policy, rule, &payload, &id, raw) else {
                    assert_eq!(a.stage, StageV1::NoWorld);
                    continue;
                };
                assert_eq!((a.pick, a.pairs), (b.pick, b.pairs), "{id}");
                assert_eq!((a.candidates, a.totals), (b.candidates, b.totals), "{id}");
                assert_eq!((a.gain, a.loss, a.spent), (b.gain, b.loss, b.spent), "{id}");
                checked += 1;
                paired += u32::from(b.pairs > 0);
                changed += u32::from(b.pick != raw);
            }
        }
    }
    eprintln!("{checked} searches, {paired} with a second stage, {changed} changed moves");
    assert!(checked > 15 && paired > 5 && changed > 2);
}

#[test]
fn serving_goes_on_after_a_line_it_cannot_read() {
    let answers = served(b"\xff\xfe\n\r\n{\"op\":\"search\"}\n", answer_line);
    assert_eq!(answers.len(), 2);
    assert!(answers.iter().all(|a| a["ok"] == json!(false)));
}

/// A panic is answered like any other failure. It names the count only if its
/// own request had set it, and the next request is answered as by a new
/// process, whatever state the panic left behind.
#[test]
fn a_panic_never_names_another_requests_count() {
    let (payload, raw) = searched(&fixture());
    let request = json!({"op": "paired", "root_id": "r", "raw": raw, "spent": 40,
        "payload": payload});
    let request = request.to_string();
    let respond = |s: &mut SearcherV1, line: &str| match line {
        "early" => panic!("a test's panic, before the count is known"),
        "late" => {
            answer_line(s, &request);
            [s.rank, s.us, s.them] = std::array::from_fn(|_| endless());
            panic!("a test's panic, inside a search")
        }
        _ => answer_line(s, line),
    };
    let lines = [request.as_str(), "early", &request, "late", &request].join("\n");
    let answers = served(lines.as_bytes(), respond);
    let [first, early, second, late, third] = &answers[..] else {
        panic!("{} answers", answers.len());
    };
    let spent = &first["paired"]["spent"];
    assert!(spent.as_u64() > Some(40), "{first}");
    let panicked = |spent: &Value| json!({"ok": false, "error": "search panicked", "spent": spent});
    assert_eq!(*early, panicked(&Value::Null));
    assert_eq!(*late, panicked(spent));
    assert_eq!(second["paired"], first["paired"]);
    assert_eq!(third["paired"], first["paired"]);
}

#[test]
fn request_lines_answer_searches_points_and_errors() {
    let policy = fixture();
    let mut searcher = SearcherV1::new(&policy, eager()).unwrap();
    let (payload, raw) = searched(&policy);
    let mut line = |v: Value| answer_line(&mut searcher, &v.to_string());
    let request = json!({"op": "paired", "root_id": "r", "raw": raw, "spent": 40,
        "payload": payload, "path": []});
    let direct = search(
        &mut SearcherV1::new(&policy, eager()).unwrap(),
        &payload,
        "r",
        raw,
        40,
    );
    let answer = line(request.clone());
    assert_eq!(answer["ok"], json!(true));
    assert_eq!(answer["paired"], serde_json::to_value(&direct).unwrap());

    let point = line(json!({"op": "point", "payload": payload, "path": []}));
    assert_eq!(point["point"]["viewer_decision"], json!(true));

    let width = decision(&import_at_v1(&payload, &[]).unwrap())
        .unwrap()
        .legal_action_count;
    let mut outside = request.clone();
    outside["raw"] = json!(width);
    let mut off_menu = request.clone();
    off_menu["path"] = json!([width]);
    let mut past = request.clone();
    past["spent"] = json!(eager().cap + 1);
    for (bad, spent) in [
        (outside, json!(40)),
        (past, json!(eager().cap + 1)),
        (off_menu, json!(40)),
        (json!({"op": "search"}), Value::Null),
        (json!({"op": "paired", "root_id": "r"}), Value::Null),
    ] {
        let answer = line(bad);
        assert_eq!(answer["ok"], json!(false));
        assert_eq!(answer["spent"], spent);
        assert!(answer["error"].is_string());
    }
    assert_eq!(line(request)["paired"], answer["paired"], "still serving");
}
