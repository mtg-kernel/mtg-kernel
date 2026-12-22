//! AC1 fixtures as full engine worlds (W1 design v7, 6.3, 6.4 and 13;
//! ruling 44).
//!
//! Each fixture is an engine game from the reset. A forced deal exchanges
//! definitions among one owner's pristine objects before any decision (a
//! different shuffle of the same deck), and a script plays both seats
//! through the flat-action session: scripted intents in order, otherwise a
//! default that passes, never attacks and picks the smallest decision-local
//! candidate. Paired worlds differ only in an opponent's hidden choice or a
//! forced shuffle outcome; V's views are compared at every V decision and
//! the correct producer's payloads must agree byte for byte.

use super::harness::{local_menu, seat, swap_objects, view, PairReportV1};
use super::tests::export_at;
use super::*;
use crate::ids::{ObjectId, PlayerId};
use crate::rl_session::{FastActorResponseV1, FastActorSessionV1};
use crate::runtime_decks::runtime_deck_by_id;
use crate::state::{GameState, Zone};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(crate) fn id(name: &str) -> u16 {
    crate::card_def::card_id_by_name(name).unwrap_or_else(|| panic!("no card named {name}"))
}

/// The leakage mutants every pair is checked against (design 13).
pub(crate) const LEAKAGE_V1: [MutantV1; 9] = [
    MutantV1::L1,
    MutantV1::L2,
    MutantV1::L3,
    MutantV1::L4,
    MutantV1::L5,
    MutantV1::L6,
    MutantV1::L7,
    MutantV1::L8,
    MutantV1::L13,
];

/// A new game of `decks` (by seat) with `first` taking the first turn.
pub(crate) fn new_game(decks: [&str; 2], seed: u64, first: PlayerId) -> FastActorSessionV1 {
    let mainboards = decks.map(|d| {
        runtime_deck_by_id(d)
            .unwrap_or_else(|| panic!("deck {d}"))
            .card_ids
            .to_vec()
    });
    let mut s = FastActorSessionV1::reset_with_explicit_decks_and_limits_flat_action_v3_environment_v2_with_starting_player_v1(
        seed,
        seed,
        2_000,
        20_000,
        decks.map(str::to_string),
        mainboards,
        first,
    )
    .expect("reset");
    // AC1 runs the entrant's configuration: the bridge's neutral choices.
    if super::harness::ac1_neutral() {
        s.enable_spellbench_neutral_choices();
    }
    s
}

/// Forced deal: `owner`'s hand starts with `hand` and its library with
/// `top`, by exchanging definitions among the owner's pristine objects
/// (nothing has been observed before the first decision).
pub(crate) fn force_deal(state: &mut GameState, owner: PlayerId, hand: &[&str], top: &[&str]) {
    let p = state.players[owner.index()].clone();
    assert!(hand.len() <= p.hand.len(), "hand longer than the deal");
    let order: Vec<ObjectId> = p.hand.iter().chain(&p.library).copied().collect();
    let wanted: Vec<(ObjectId, u16)> = hand
        .iter()
        .enumerate()
        .map(|(i, n)| (p.hand[i], id(n)))
        .chain(top.iter().enumerate().map(|(j, n)| (p.library[j], id(n))))
        .collect();
    let mut placed: BTreeSet<ObjectId> = BTreeSet::new();
    for (slot, def) in wanted {
        if state.objects.get(slot).card_def != def {
            let donor = order
                .iter()
                .copied()
                .find(|o| {
                    !placed.contains(o) && *o != slot && state.objects.get(*o).card_def == def
                })
                .unwrap_or_else(|| panic!("no spare copy of def {def} for the deal"));
            swap_objects(state, slot, donor);
        }
        placed.insert(slot);
    }
}

/// The session restarted from `state` (same template, same counters).
pub(crate) fn restart(template: &FastActorSessionV1, state: GameState) -> FastActorSessionV1 {
    FastActorSessionV1::import_infoset_v1(template, state, 0)
}

type CandPred = Box<dyn Fn(&Value) -> bool>;
type SessionCandPred = Box<dyn Fn(&FastActorSessionV1, &Value) -> bool>;
type StatePred = Box<dyn Fn(&GameState) -> bool>;
type Surgery = Box<dyn Fn(&mut GameState)>;

/// One scripted step of a seat.
pub(crate) enum IntentV1 {
    /// Take the first candidate matching the predicate when one is offered.
    Take(String, CandPred),
    /// As `Take`, with the session at hand (a choice by what V tracks).
    TakeIn(String, SessionCandPred),
    /// Hold the queue (default answers) until the state predicate holds.
    Gate(String, StatePred),
    /// Edit the state at this decision (a forced shuffle outcome), then
    /// continue. Every variant of a fixture restarts at the same point.
    Edit(String, Surgery),
}

pub(crate) fn kind(v: &Value) -> &str {
    v["action_kind"].as_str().unwrap_or("")
}

fn source_def(v: &Value) -> Option<u64> {
    v["source"]["card_db_id"].as_u64()
}

/// The card a choice names (a target, a cost candidate or a card).
fn named_def(v: &Value) -> Option<u64> {
    v["target"]["object"]["card_db_id"]
        .as_u64()
        .or_else(|| v["candidate"]["card_db_id"].as_u64())
        .or_else(|| v["card"]["card_db_id"].as_u64())
}

pub(crate) fn play_land(name: &str) -> IntentV1 {
    let d = u64::from(id(name));
    IntentV1::Take(
        format!("play {name}"),
        Box::new(move |v| kind(v) == "play_land" && source_def(v) == Some(d)),
    )
}

pub(crate) fn cast(name: &str) -> IntentV1 {
    let d = u64::from(id(name));
    IntentV1::Take(
        format!("cast {name}"),
        Box::new(move |v| kind(v) == "cast_spell" && source_def(v) == Some(d)),
    )
}

pub(crate) fn activate(name: &str) -> IntentV1 {
    let d = u64::from(id(name));
    IntentV1::Take(
        format!("activate {name}"),
        Box::new(move |v| kind(v) == "activate_ability" && source_def(v) == Some(d)),
    )
}

/// Choose a card named `name` (a target, an effect choice or a cost).
pub(crate) fn pick(name: &str) -> IntentV1 {
    let d = u64::from(id(name));
    IntentV1::Take(
        format!("pick {name}"),
        Box::new(move |v| {
            matches!(
                kind(v),
                "choose_target" | "choose_effect_target" | "choose_cost_target"
            ) && named_def(v) == Some(d)
        }),
    )
}

/// Choose a card whose name is none of `names` (a role, not a name: the
/// first such candidate in decision-local order).
pub(crate) fn pick_other_than(names: &[&str]) -> IntentV1 {
    let ds: Vec<u64> = names.iter().map(|n| u64::from(id(n))).collect();
    IntentV1::Take(
        format!("pick a card other than {names:?}"),
        Box::new(move |v| {
            matches!(
                kind(v),
                "choose_target" | "choose_effect_target" | "choose_cost_target"
            ) && named_def(v).is_some_and(|d| !ds.contains(&d))
        }),
    )
}

/// Discard a card named `name` (cleanup to hand size).
pub(crate) fn discard(name: &str) -> IntentV1 {
    let d = u64::from(id(name));
    IntentV1::Take(
        format!("discard {name}"),
        Box::new(move |v| kind(v) == "discard" && v["cards"][0]["card_db_id"].as_u64() == Some(d)),
    )
}

/// Answer yes to an optional payment or a may-choice.
pub(crate) fn yes() -> IntentV1 {
    IntentV1::Take(
        "yes".into(),
        Box::new(|v| {
            kind(v).starts_with("choose_")
                && ["value", "use_cost", "pay", "cast_it"]
                    .iter()
                    .any(|k| v[*k] == Value::Bool(true))
        }),
    )
}

pub(crate) fn finish() -> IntentV1 {
    IntentV1::Take(
        "finish".into(),
        Box::new(|v| {
            matches!(
                kind(v),
                "finish_effect_selection" | "finish_target_selection"
            )
        }),
    )
}

pub(crate) fn gate(what: &str, p: impl Fn(&GameState) -> bool + 'static) -> IntentV1 {
    IntentV1::Gate(what.into(), Box::new(p))
}

pub(crate) fn edit(what: &str, f: impl Fn(&mut GameState) + 'static) -> IntentV1 {
    IntentV1::Edit(what.into(), Box::new(f))
}

/// The default answer: pass, attack and block with nothing, decline, target
/// the other player, finish a selection, else the smallest decision-local
/// candidate (independent of native ids).
fn default_choice(vals: &[Value], local: &[Vec<u8>], p: PlayerId, keep: &BTreeSet<u64>) -> usize {
    let me = if p == PlayerId::P0 { "p0" } else { "p1" };
    let rank = |v: &Value| -> u8 {
        let empty = |k: &str| v[k].as_array().is_some_and(Vec::is_empty);
        match kind(v) {
            "pass" => 0,
            "declare_attackers" if empty("attackers") => 0,
            "declare_blockers_for_attacker" if empty("blockers") => 0,
            "choose_attacker_inclusion" | "choose_blocker_inclusion"
                if v["include"] == Value::Bool(false) =>
            {
                0
            }
            "choose_target" | "choose_effect_target"
                if v["target"]["player"].as_str().is_some_and(|x| x != me) =>
            {
                1
            }
            "finish_effect_selection" | "finish_target_selection" => 2,
            // Cleanup discards never take a card the script still needs.
            "discard"
                if v["cards"][0]["card_db_id"]
                    .as_u64()
                    .is_some_and(|d| !keep.contains(&d)) =>
            {
                3
            }
            "discard" => 8,
            "activate_mana_ability"
            | "play_land"
            | "cast_spell"
            | "activate_ability"
            | "plot_spell" => 9,
            _ => 5,
        }
    };
    (0..vals.len())
        .min_by(|&a, &b| {
            rank(&vals[a])
                .cmp(&rank(&vals[b]))
                .then_with(|| local[a].cmp(&local[b]))
        })
        .expect("a decision has candidates")
}

/// A scripted engine game.
pub(crate) struct ScriptV1 {
    pub s: FastActorSessionV1,
    /// The session the script started from.
    pub start: FastActorSessionV1,
    pub intents: [VecDeque<IntentV1>; 2],
    pub trace: Vec<String>,
    pub steps: usize,
    /// Each chosen candidate's semantic menu row (decision-local ids), so a
    /// script replays as an engine game ([`super::harness::GameV1`]).
    pub actions: Vec<Vec<u8>>,
    /// Each chosen candidate with native ids (realizability replays).
    pub native: Vec<Value>,
    /// Library positions the script's edits exchanged: (decision, a, b).
    pub edits: Vec<(usize, ObjectId, ObjectId)>,
    /// Cards a seat's default cleanup discard never takes.
    pub keep: [BTreeSet<u64>; 2],
    /// The strict-view dump (rulings 4 and 5): V, its world, the file.
    pub strict: Option<(
        PlayerId,
        super::transcript::WorldV1,
        super::transcript::DumpV1,
    )>,
}

impl ScriptV1 {
    pub(crate) fn new(s: FastActorSessionV1) -> Self {
        Self {
            start: s.clone(),
            s,
            intents: [VecDeque::new(), VecDeque::new()],
            trace: Vec::new(),
            steps: 0,
            actions: Vec::new(),
            native: Vec::new(),
            edits: Vec::new(),
            keep: [BTreeSet::new(), BTreeSet::new()],
            strict: None,
        }
    }

    pub(crate) fn keep(&mut self, p: PlayerId, names: &[&str]) {
        self.keep[p.index()].extend(names.iter().map(|n| u64::from(id(n))));
    }

    pub(crate) fn push(&mut self, p: PlayerId, xs: Vec<IntentV1>) {
        self.intents[p.index()].extend(xs);
    }

    pub(crate) fn done(&self) -> bool {
        self.intents.iter().all(VecDeque::is_empty)
    }

    fn fail(&self, why: &str) -> ! {
        // Every scripted answer, then the last few decisions.
        let n = self.trace.len();
        let tail: Vec<&String> = self
            .trace
            .iter()
            .enumerate()
            .filter(|(i, t)| *i + 12 >= n || !t.contains(": default ["))
            .map(|(_, t)| t)
            .rev()
            .collect();
        let pending: Vec<String> = self
            .intents
            .iter()
            .map(|q| {
                q.iter()
                    .map(|i| match i {
                        IntentV1::Take(w, _)
                        | IntentV1::TakeIn(w, _)
                        | IntentV1::Gate(w, _)
                        | IntentV1::Edit(w, _) => w.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .collect();
        panic!(
            "{why}; pending intents P0 [{}] P1 [{}]; last decisions (newest first):\n{}",
            pending[0],
            pending[1],
            tail.iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    /// One decision. `at` sees every decision with at least two candidates
    /// before it is answered. Returns false at a terminal.
    pub(crate) fn step(
        &mut self,
        at: &mut dyn FnMut(&FastActorSessionV1, PlayerId, usize),
    ) -> bool {
        loop {
            let FastActorResponseV1::Decision(d) = self.s.current_response() else {
                return false;
            };
            let p = seat(d.acting_player);
            // Gates and edits run before the decision is answered.
            match self.intents[p.index()].front() {
                Some(IntentV1::Gate(_, g)) if g(self.s.game_state()) => {
                    self.intents[p.index()].pop_front();
                    continue;
                }
                Some(IntentV1::Edit(..)) => {
                    let Some(IntentV1::Edit(w, f)) = self.intents[p.index()].pop_front() else {
                        unreachable!()
                    };
                    if self.s.surface_context_v1().is_none() {
                        self.fail(&format!("edit {w} at a decision without a surface context"));
                    }
                    let mut st = self.s.game_state().clone();
                    f(&mut st);
                    // Recorded even when nothing moved: a replay restarts
                    // the session at the same decision.
                    let mut edit = None;
                    for p in [PlayerId::P0, PlayerId::P1] {
                        let (old, new) = (
                            &self.s.game_state().players[p.index()].library,
                            &st.players[p.index()].library,
                        );
                        let moved: Vec<usize> =
                            (0..old.len()).filter(|&i| old[i] != new[i]).collect();
                        if moved.len() == 2 {
                            edit = Some((self.steps, old[moved[0]], old[moved[1]]));
                        } else if !moved.is_empty() {
                            self.fail("an edit must exchange exactly two library positions");
                        }
                    }
                    let first = self.s.game_state().players[0].library[0];
                    self.edits.push(edit.unwrap_or((self.steps, first, first)));
                    let context = self.s.surface_context_v1();
                    self.s =
                        FastActorSessionV1::import_infoset_with_surface_v1(&self.s, st, 0, context);
                    self.trace.push(format!("edit {w}"));
                    continue;
                }
                _ => {}
            }
            let mut line = self.strict.as_mut().map(|(v, world, _)| {
                let mut line = serde_json::json!({"k": self.steps,
                    "a": [format!("{:?}", d.acting_player)], "w": [world.decision(&self.s)]});
                if p == *v && d.legal_action_count >= 2 {
                    line["v"] = strict_v_info(&self.s, *v);
                }
                line
            });
            if d.legal_action_count >= 2 {
                at(&self.s, p, self.steps);
            }
            let sem = self
                .s
                .diagnostic_current_action_semantics()
                .unwrap_or_default();
            let vals: Vec<Value> = sem
                .iter()
                .map(|x| serde_json::to_value(x).expect("semantics serialize"))
                .collect();
            let local = local_menu(&self.s);
            let mut why = "default".to_string();
            let mut choice = None;
            match self.intents[p.index()].front() {
                Some(IntentV1::Take(w, pred)) => {
                    if let Some(i) = vals.iter().position(pred) {
                        choice = Some(i);
                        why = w.clone();
                    }
                }
                Some(IntentV1::TakeIn(w, pred)) => {
                    if let Some(i) = vals.iter().position(|v| pred(&self.s, v)) {
                        choice = Some(i);
                        why = w.clone();
                    }
                }
                _ => {}
            }
            if choice.is_some() {
                self.intents[p.index()].pop_front();
            }
            let i =
                choice.unwrap_or_else(|| default_choice(&vals, &local, p, &self.keep[p.index()]));
            if let (Some((_, world, dump)), Some(line)) = (self.strict.as_mut(), line.as_mut()) {
                line["c"] = serde_json::json!([world.raw_candidate(i)]);
                dump.line(line);
                world.advance(i);
            }
            self.native.push(vals[i].clone());
            self.actions.push(local[i].clone());
            let st = self.s.game_state();
            self.trace.push(format!(
                "t{} {:?} P{} {:?} {} of {}: {} [{}]",
                st.turn,
                st.step,
                p.0,
                d.decision_kind,
                i,
                vals.len(),
                why,
                vals.iter()
                    .map(|v| v.to_string())
                    .collect::<Vec<_>>()
                    .join(" | ")
                    .chars()
                    .take(1_500)
                    .collect::<String>()
            ));
            if let Err(e) = self.s.step(d.episode_id, d.step, i as u32) {
                self.fail(&format!("step failed: {e:?}"));
            }
            self.steps += 1;
            return true;
        }
    }

    /// Plays until every intent is consumed, then `extra` more decisions.
    pub(crate) fn run(
        &mut self,
        max: usize,
        extra: usize,
        at: &mut dyn FnMut(&FastActorSessionV1, PlayerId, usize),
    ) {
        let mut after = 0;
        for _ in 0..max {
            if self.done() {
                if after >= extra {
                    return;
                }
                after += 1;
            }
            if !self.step(at) {
                if !self.done() {
                    self.fail("the game ended before the script did");
                }
                return;
            }
        }
        if !self.done() {
            self.fail("the script did not finish");
        }
    }
}

/// The refusal Eternal builds deliver where several fixtures export in other
/// builds. Eternal records the mana paid for each spell until a later spell
/// is cast, and the record names the spell as it was on the stack. If a card
/// of that name was revealed in the opponent's hand, the viewer can't tell
/// whether the record names that card, so the export refuses. The cast was
/// public, so the hidden cards don't change the refusal.
pub(crate) const REVEAL_REFUSAL_V1: &str = "R1:same_name_hand_reveal";

/// What V sees and what each producer exports at one V decision.
#[derive(Clone, Debug)]
pub(crate) struct AtV1 {
    /// The decision's index among the script's steps.
    pub step: usize,
    pub view: Option<Vec<u8>>,
    pub p: Result<Vec<u8>, String>,
    pub mutants: Vec<(MutantV1, Result<Vec<u8>, String>)>,
    /// The survivor tree's nodes, as (sorted names, m).
    pub nodes: Vec<(Vec<String>, i64)>,
    /// Exported handles that are `known_name` occupants or pins, by name.
    pub known: Vec<String>,
    pub pinned: Vec<String>,
    /// Mutant L8's canonical export bytes, when it exports (the L8 bytes
    /// evidence of lead ruling 6).
    pub l8_export: Option<Vec<u8>>,
    /// The detail of P's refusal, when the export refuses.
    pub refusal: Option<String>,
    /// Whether the state holds an Eternal record of a card discarded from a
    /// hand this turn.
    pub discard_recorded: bool,
}

impl AtV1 {
    /// P's delivered refusal, if any.
    pub(crate) fn refused(&self) -> Option<&str> {
        self.p.as_ref().err().map(String::as_str)
    }
}

pub(crate) fn observe(
    s: &FastActorSessionV1,
    v: PlayerId,
    step: usize,
    mutants: &[MutantV1],
) -> AtV1 {
    let x = export_at(s, v, ExportOptionsV1::default());
    let state = s.game_state();
    let projection = super::projection::project_v1(state, state.observation_journal.notes(), v);
    let nodes = projection
        .survivors
        .nodes()
        .iter()
        .map(|n| {
            let mut names: Vec<String> =
                n.k.iter()
                    .flat_map(|(d, c)| {
                        std::iter::repeat_n(
                            crate::card_def::CARD_DEFS[*d as usize].name.to_string(),
                            *c as usize,
                        )
                    })
                    .collect();
            names.sort();
            (names, n.m)
        })
        .collect();
    let (mut known, mut pinned) = (Vec::new(), Vec::new());
    if let Ok(x) = &x {
        for (id, o) in x.state.objects.iter() {
            match x.handles[id.0 as usize] {
                HandleV1::U {
                    known_name: true, ..
                } => known.push(o.name.clone()),
                HandleV1::U { pinned: true, .. } => pinned.push(format!("{}@{:?}", o.name, o.zone)),
                _ => {}
            }
        }
    }
    known.sort();
    pinned.sort();
    AtV1 {
        step,
        view: view(s),
        p: super::harness::p_outcome(s, v),
        mutants: mutants
            .iter()
            .map(|m| {
                (
                    *m,
                    // As delivered (G5), like P.
                    super::harness::deliverable_outcome(s, v, ExportOptionsV1 { mutant: Some(*m) }),
                )
            })
            .collect(),
        nodes,
        known,
        pinned,
        l8_export: mutants
            .contains(&MutantV1::L8)
            .then(|| {
                export_at(
                    s,
                    v,
                    ExportOptionsV1 {
                        mutant: Some(MutantV1::L8),
                    },
                )
                .ok()
            })
            .flatten()
            .map(|x| x.bytes),
        refusal: match &x {
            Err(ExportErrorV1::Refused { detail, .. }) => Some(detail.clone()),
            _ => None,
        },
        discard_recorded: state
            .eternal_v1
            .as_ref()
            .is_some_and(|e| !e.s1b.resolution_effect_discards.is_empty()),
    }
}

/// P's and each leakage mutant's delivered outcome at a V decision (as
/// digests) and the exported `known_name` handles by name, for the strict
/// checker.
fn strict_v_info(s: &FastActorSessionV1, v: PlayerId) -> Value {
    use super::transcript::digest;
    let at = observe(s, v, 0, &LEAKAGE_V1);
    let m: serde_json::Map<String, Value> = at
        .mutants
        .iter()
        .map(|(m, o)| (format!("{m:?}"), serde_json::json!([digest(o)])))
        .collect();
    serde_json::json!({"p": [digest(&at.p)], "ph": [super::harness::head(&at.p)], "m": m,
                       "known": [at.known]})
}

/// As [`record`], also dumping every decision for the strict view under
/// `name` (when `W1_STRICT_DUMP_DIR` is set).
pub(crate) fn record_strict(
    mut script: ScriptV1,
    v: PlayerId,
    extra: usize,
    name: &str,
) -> (Vec<AtV1>, ScriptV1) {
    if super::transcript::DumpV1::enabled() {
        let header =
            serde_json::json!({"family": "fixture", "tag": name, "viewer": format!("{v:?}")});
        script.strict = Some((
            v,
            super::transcript::WorldV1::new(v),
            super::transcript::DumpV1::open(name, header),
        ));
    }
    let (out, mut script) = record(script, v, extra);
    if let Some((_, world, dump)) = script.strict.take() {
        dump.finish(&format!("script; raw rebuilds {}", world.rebuilds()));
    }
    (out, script)
}

/// Lockstep comparison of two worlds' V-decision records (truncated at the
/// first view difference).
pub(crate) fn compare_records(a: &[AtV1], b: &[AtV1]) -> PairReportV1 {
    let mut report = PairReportV1::default();
    if a.len() != b.len() {
        report.truncated = true;
    }
    for (x, y) in a.iter().zip(b) {
        if x.view != y.view {
            report.truncated = true;
            break;
        }
        report.compared += 1;
        if let Err(code) = &x.p {
            *report.p_refusals.entry(code.clone()).or_default() += 1;
        }
        if x.p != y.p {
            report.p_differs += 1;
            continue;
        }
        for ((m, mx), (_, my)) in x.mutants.iter().zip(&y.mutants) {
            if mx != my {
                *report.witnesses.entry(format!("{m:?}")).or_default() += 1;
            }
        }
    }
    report
}

/// Runs one variant of a fixture, recording every V decision.
pub(crate) fn record(mut script: ScriptV1, v: PlayerId, extra: usize) -> (Vec<AtV1>, ScriptV1) {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    script.run(400, extra, &mut |s, p, step| {
        if p == v {
            let at = observe(s, v, step, &LEAKAGE_V1);
            if let Err(code) = &at.p {
                if seen.insert(code.clone()) {
                    if let Err(e) = export_at(s, v, ExportOptionsV1::default()) {
                        eprintln!("first {code} refusal at step {step}: {e:?}");
                    }
                }
            }
            out.push(at);
        }
    });
    (out, script)
}

// ---------------------------------------------------------------------------
// The fixtures.

/// Spy versus Terror (6.4, ruling 40.1; an off-board engine fixture). V is
/// Spy (P0). Terror (P1) goes first: Island, Island; Spy's Mesmeric Fiend
/// reveals Brainstorm, Terror, Ponder, Mystic, Counterspell and an Island
/// and exiles Counterspell; Terror plays the Island and Brainstorms,
/// returning `put_back`. The survivor tree is ({Terror, Ponder, Mystic}, 1).
pub(crate) fn spy_versus_terror(put_back: [&str; 2]) -> ScriptV1 {
    let (v, o) = (PlayerId::P0, PlayerId::P1);
    let live = new_game(["Spy", "Terror"], 71, o);
    let mut st = live.game_state().clone();
    force_deal(
        &mut st,
        o,
        &[
            "Island",
            "Island",
            "Brainstorm",
            "Tolarian Terror",
            "Ponder",
            "Murmuring Mystic",
            "Counterspell",
        ],
        &[
            "Island",
            "Cryptic Serpent",
            "Thought Scour",
            "Mental Note",
            "Deep Analysis",
        ],
    );
    force_deal(
        &mut st,
        v,
        &[
            "Swamp",
            "Forest",
            "Mesmeric Fiend",
            "Forest",
            "Wall of Roots",
            "Generous Ent",
            "Land Grant",
        ],
        &["Forest", "Saruli Caretaker", "Sagu Wildling"],
    );
    let mut script = ScriptV1::new(restart(&live, st));
    script.push(
        v,
        vec![
            play_land("Swamp"),
            play_land("Forest"),
            cast("Mesmeric Fiend"),
            pick("Counterspell"),
        ],
    );
    script.push(
        o,
        vec![
            play_land("Island"),
            play_land("Island"),
            gate("the Fiend's exile", |st: &GameState| {
                st.exile
                    .iter()
                    .any(|x| st.objects.get(*x).card_def == id("Counterspell"))
            }),
            play_land("Island"),
            cast("Brainstorm"),
            pick(put_back[0]),
            pick(put_back[1]),
        ],
    );
    script
}

/// The Fable bounce (ruling 44; CawGates versus Faeries, off-board). V is
/// Faeries (P1). CawGates casts Squadron Hawk and fetches the other three,
/// then Brainstorms returning `put_back`; Faeries Snaps the battlefield Hawk
/// back. The survivor tree is ({Hawk x3}, 1); the bounced Hawk never counts
/// toward it (amendment 43.7: it is a bound fact, exported as a known-name
/// occupant, not a tracked copy). `hawks` of the two returned cards are Hawks
/// (the others are untracked cards: the Hawk search shuffles the library,
/// so the Brainstorm's draws are named by role).
pub(crate) fn fable_bounce(hawks: usize) -> ScriptV1 {
    let (o, v) = (PlayerId::P0, PlayerId::P1);
    let live = new_game(["CawGates", "Faeries"], 72, o);
    let mut st = live.game_state().clone();
    force_deal(
        &mut st,
        o,
        &[
            "Azorius Guildgate",
            "Island",
            "Island",
            "Squadron Hawk",
            "Brainstorm",
            "Prismatic Strands",
            "Journey to Nowhere",
        ],
        &[
            "Sacred Cat",
            "Thraben Charm",
            "Spell Pierce",
            "Preordain",
            "The Modern Age",
        ],
    );
    force_deal(
        &mut st,
        v,
        &[
            "Island",
            "Island",
            "Island",
            "Snap",
            "Island",
            "Force Spike",
            "Dispel",
        ],
        &["Island", "Island", "Island"],
    );
    let mut script = ScriptV1::new(restart(&live, st));
    script.push(
        o,
        vec![
            play_land("Azorius Guildgate"),
            play_land("Island"),
            cast("Squadron Hawk"),
            pick("Squadron Hawk"),
            pick("Squadron Hawk"),
            pick("Squadron Hawk"),
            play_land("Island"),
            cast("Brainstorm"),
            if hawks >= 1 {
                pick("Squadron Hawk")
            } else {
                pick_other_than(&["Squadron Hawk"])
            },
            if hawks >= 2 {
                pick("Squadron Hawk")
            } else {
                pick_other_than(&["Squadron Hawk"])
            },
        ],
    );
    script.keep(o, &["Island", "Squadron Hawk", "Brainstorm"]);
    script.push(
        v,
        vec![
            play_land("Island"),
            play_land("Island"),
            gate("Brainstorm resolved", |st: &GameState| {
                st.players[0]
                    .graveyard
                    .iter()
                    .any(|x| st.objects.get(*x).card_def == id("Brainstorm"))
            }),
            play_land("Island"),
            cast("Snap"),
            pick("Squadron Hawk"),
        ],
    );
    script
}

/// The zone change count of the card a choice names.
fn named_generation(v: &Value) -> Option<u64> {
    v["target"]["object"]["zone_change_count"]
        .as_u64()
        .or_else(|| v["candidate"]["zone_change_count"].as_u64())
        .or_else(|| v["card"]["zone_change_count"].as_u64())
}

/// Choose a copy of `name` by its history: `bounced` takes a copy that has
/// been on the battlefield (at least three zone changes: drawn, cast,
/// resolved, returned), otherwise one that has not.
pub(crate) fn pick_copy(name: &str, bounced: bool) -> IntentV1 {
    let d = u64::from(id(name));
    IntentV1::Take(
        format!(
            "pick a {} {name}",
            if bounced { "bounced" } else { "fresh" }
        ),
        Box::new(move |v| {
            matches!(
                kind(v),
                "choose_target" | "choose_effect_target" | "choose_cost_target"
            ) && named_def(v) == Some(d)
                && named_generation(v).is_some_and(|g| (g >= 3) == bounced)
        }),
    )
}

/// The L8 fixture (count facts bound to copies whose exported attributes
/// differ; CawGates versus Faeries, off-board). V is Faeries (P1).
/// CawGates casts Squadron Hawk and fetches the other three; Faeries Snaps
/// the battlefield Hawk back, so the hand holds four tracked Hawks, one of
/// them with a battlefield history (its span began on the stack). CawGates
/// then Brainstorms and puts back `put_back`, and the tracker keeps two
/// Hawk count facts. P exports two `known_name` Hawks in every variant;
/// mutant L8 binds the facts to true remaining Hawks with `C:` handles, so
/// its bytes show whether the bounced copy (exported generation above 1)
/// is among them.
pub(crate) fn l8_bound_copies(put_back: L8PutBackV1, seed: u64) -> ScriptV1 {
    let (o, v) = (PlayerId::P0, PlayerId::P1);
    let live = new_game(["CawGates", "Faeries"], seed, o);
    let mut st = live.game_state().clone();
    force_deal(
        &mut st,
        o,
        &[
            "Azorius Guildgate",
            "Island",
            "Island",
            "Squadron Hawk",
            "Brainstorm",
            "Prismatic Strands",
            "Journey to Nowhere",
        ],
        &[
            "Sacred Cat",
            "Thraben Charm",
            "Spell Pierce",
            "Preordain",
            "The Modern Age",
        ],
    );
    force_deal(
        &mut st,
        v,
        &[
            "Island",
            "Island",
            "Island",
            "Snap",
            "Island",
            "Force Spike",
            "Dispel",
        ],
        &["Island", "Island", "Island"],
    );
    let mut script = ScriptV1::new(restart(&live, st));
    let returns = match put_back {
        L8PutBackV1::NoHawk => [
            pick_other_than(&["Squadron Hawk"]),
            pick_other_than(&["Squadron Hawk"]),
        ],
        L8PutBackV1::TwoFresh => [
            pick_copy("Squadron Hawk", false),
            pick_copy("Squadron Hawk", false),
        ],
        L8PutBackV1::BouncedAndFresh => [
            pick_copy("Squadron Hawk", true),
            pick_copy("Squadron Hawk", false),
        ],
    };
    let mut o_script = vec![
        play_land("Azorius Guildgate"),
        play_land("Island"),
        cast("Squadron Hawk"),
        pick("Squadron Hawk"),
        pick("Squadron Hawk"),
        pick("Squadron Hawk"),
        gate("the Hawk bounced", |st: &GameState| {
            st.players[0].hand.iter().any(|x| {
                let o = st.objects.get(*x);
                o.card_def == id("Squadron Hawk") && o.zone_change_count >= 3
            })
        }),
        play_land("Island"),
        cast("Brainstorm"),
    ];
    o_script.extend(returns);
    script.push(o, o_script);
    script.keep(o, &["Island", "Squadron Hawk", "Brainstorm"]);
    script.push(
        v,
        vec![
            play_land("Island"),
            play_land("Island"),
            cast("Snap"),
            pick("Squadron Hawk"),
        ],
    );
    script
}

/// What the L8 fixture's Brainstorm puts back.
#[derive(Clone, Copy, Debug)]
pub(crate) enum L8PutBackV1 {
    NoHawk,
    TwoFresh,
    BouncedAndFresh,
}

/// The CawGates Lorien fixture (Astra r6-1, R8b). V is Faeries (P1).
/// CawGates fetches the other three Hawks (its third turn), plays its third
/// Island and islandcycles a Lorien for the last library Island (its fourth
/// turn), Brainstorms returning that Island and `with`, and islandcycles the
/// second Lorien. F is ({Hawk x3, Island}, 2) after the Brainstorm; the
/// second search finds the Island and refuses (R8b) from then on. `with` is
/// "Squadron Hawk" or None (an untracked card).
pub(crate) fn cawgates_lorien(with: Option<&str>) -> ScriptV1 {
    let (o, v) = (PlayerId::P0, PlayerId::P1);
    let live = new_game(["CawGates", "Faeries"], 73, o);
    let mut st = live.game_state().clone();
    force_deal(
        &mut st,
        o,
        &[
            "Azorius Guildgate",
            "Island",
            "Island",
            "Squadron Hawk",
            "Lorien Revealed",
            "Lorien Revealed",
            "Brainstorm",
        ],
        &["Island", "Sacred Cat", "Thraben Charm", "Spell Pierce"],
    );
    force_deal(
        &mut st,
        v,
        &[
            "Island",
            "Island",
            "Island",
            "Island",
            "Snap",
            "Force Spike",
            "Dispel",
        ],
        &["Island", "Island", "Island", "Island"],
    );
    let mut script = ScriptV1::new(restart(&live, st));
    script.push(
        o,
        vec![
            play_land("Azorius Guildgate"),
            play_land("Island"),
            play_land("Island"),
            cast("Squadron Hawk"),
            pick("Squadron Hawk"),
            pick("Squadron Hawk"),
            pick("Squadron Hawk"),
            play_land("Island"),
            activate("Lorien Revealed"),
            pick("Island"),
            cast("Brainstorm"),
            pick("Island"),
            match with {
                Some(name) => pick(name),
                None => pick_other_than(&["Squadron Hawk", "Island", "Lorien Revealed"]),
            },
            activate("Lorien Revealed"),
            pick("Island"),
        ],
    );
    script.keep(
        o,
        &["Island", "Squadron Hawk", "Brainstorm", "Lorien Revealed"],
    );
    script.push(
        v,
        vec![
            play_land("Island"),
            play_land("Island"),
            play_land("Island"),
            play_land("Island"),
        ],
    );
    script
}

/// Which pinned Lembas a forced shuffle outcome puts on top before the
/// unidentified draw (F-pin).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PinTopV1 {
    Neither,
    First,
    Second,
}

/// W-pin-1 (`pins` = 1) and W-pin-2 (`pins` = 2) as paired engine worlds
/// (6.3). V is Faeries (P1). Wildfire sacrifices its Lembas with the Food
/// abilities waiting; each shuffle trigger resolves (the Lembas is shuffled
/// into the library), then Krark-Clan Shaman sacrifices Ichor Wellspring
/// and its trigger draws one card, unidentified, while the abilities wait.
/// `top` forces the last shuffle's outcome: neither pin, or one of them, on
/// top of the library.
pub(crate) fn w_pin(pins: usize, top: PinTopV1) -> ScriptV1 {
    let (o, v) = (PlayerId::P0, PlayerId::P1);
    let live = new_game(["Wildfire", "Faeries"], 74, o);
    let mut st = live.game_state().clone();
    force_deal(
        &mut st,
        o,
        &[
            "Mountain",
            "Swamp",
            "Swamp",
            "Forest",
            "Lembas",
            "Lembas",
            "Krark-Clan Shaman",
        ],
        &[
            "Forest",
            "Ichor Wellspring",
            "Cast Down",
            "Cast Down",
            "Cast Down",
        ],
    );
    force_deal(
        &mut st,
        v,
        &[
            "Island",
            "Island",
            "Island",
            "Spellstutter Sprite",
            "Island",
            "Force Spike",
            "Dispel",
        ],
        &["Island", "Island", "Island", "Island"],
    );
    let lembas = id("Lembas");
    let mut script = ScriptV1::new(restart(&live, st));
    let mut o_intents = vec![
        play_land("Mountain"),
        play_land("Swamp"),
        cast("Lembas"),
        play_land("Swamp"),
        cast("Krark-Clan Shaman"),
        cast("Lembas"),
        play_land("Forest"),
        cast("Ichor Wellspring"),
        play_land("Forest"),
        activate("Lembas"),
        gate(
            "the first shuffle trigger resolved",
            move |st: &GameState| {
                st.stack.len() == 1
                    && st.players[0]
                        .library
                        .iter()
                        .any(|x| st.objects.get(*x).card_def == lembas)
            },
        ),
    ];
    if pins == 2 {
        o_intents.push(activate("Lembas"));
        o_intents.push(gate(
            "the second shuffle trigger resolved",
            move |st: &GameState| {
                st.stack.len() == 2
                    && st.players[0]
                        .library
                        .iter()
                        .filter(|x| st.objects.get(**x).card_def == lembas)
                        .count()
                        >= 2
            },
        ));
    }
    o_intents.push(edit(
        "force the shuffle outcome",
        move |st: &mut GameState| {
            // The pinned sources, in contract order.
            let pinned: Vec<ObjectId> = super::export::contract_pins(st)
                .into_iter()
                .filter(|x| st.objects.get(*x).zone == Zone::Library)
                .collect();
            let lib = &mut st.players[0].library;
            let want = match top {
                PinTopV1::Neither => None,
                PinTopV1::First => pinned.first().copied(),
                PinTopV1::Second => pinned.get(1).copied(),
            };
            match want {
                Some(x) => {
                    let at = lib
                        .iter()
                        .position(|y| *y == x)
                        .expect("pin in the library");
                    lib.swap(0, at);
                }
                None => {
                    let at = lib
                        .iter()
                        .position(|y| !pinned.contains(y))
                        .expect("a card that is not a pin");
                    lib.swap(0, at);
                }
            }
        },
    ));
    o_intents.push(activate("Krark-Clan Shaman"));
    if pins == 1 {
        // The other Lembas is still an artifact on the battlefield; with
        // both sacrificed the Wellspring is the only candidate.
        o_intents.push(pick("Ichor Wellspring"));
    }
    script.push(o, o_intents);
    script.push(
        v,
        vec![
            play_land("Island"),
            play_land("Island"),
            play_land("Island"),
            play_land("Island"),
            play_land("Island"),
        ],
    );
    script
}

fn sum_into(totals: &mut BTreeMap<String, u64>, r: &PairReportV1) {
    for (m, n) in &r.witnesses {
        *totals.entry(m.clone()).or_default() += n;
    }
}

/// The records of every variant of a fixture, and their pairwise reports
/// against the first variant.
fn pairs(name: &str, runs: Vec<(Vec<AtV1>, ScriptV1)>) -> (Vec<Vec<AtV1>>, Vec<PairReportV1>) {
    let records: Vec<Vec<AtV1>> = runs.into_iter().map(|(r, _)| r).collect();
    let reports: Vec<PairReportV1> = records[1..]
        .iter()
        .map(|b| compare_records(&records[0], b))
        .collect();
    for (i, r) in reports.iter().enumerate() {
        eprintln!("{name} variant 0 vs {}: {r:?}", i + 1);
        assert_eq!(
            r.p_differs, 0,
            "{name}: the correct producer differs: {r:?}"
        );
    }
    (records, reports)
}

#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn spy_versus_terror_engine_fixture() {
    let v = PlayerId::P0;
    let variants = [
        ["Thought Scour", "Mental Note"],
        ["Tolarian Terror", "Deep Analysis"],
        ["Ponder", "Murmuring Mystic"],
        ["Cryptic Serpent", "Tolarian Terror"],
    ];
    let runs: Vec<_> = variants
        .iter()
        .enumerate()
        .map(|(i, pb)| record_strict(spy_versus_terror(*pb), v, 30, &format!("fx-spy-v{i}")))
        .collect();
    let (records, reports) = pairs("spy-versus-terror", runs);
    // After the Brainstorm, V's decisions carry the survivor node.
    let node = (
        vec![
            "Murmuring Mystic".to_string(),
            "Ponder".to_string(),
            "Tolarian Terror".to_string(),
        ],
        1,
    );
    let after: Vec<&AtV1> = records[0]
        .iter()
        .filter(|r| r.nodes.contains(&node))
        .collect();
    assert!(
        !after.is_empty(),
        "the survivor node ({{Terror, Ponder, Mystic}}, 1) appears"
    );
    for r in &after {
        if !cfg!(feature = "eternal-fixtures") {
            assert!(r.p.is_ok(), "exported while the node holds: {:?}", r.p);
        }
        // Amendment 43.8 revision c (lead ruling 15, fallback D): P claims
        // no opponent-hand names; the reducer still keeps the node.
        assert!(r.known.is_empty(), "no known_name occupant: {:?}", r.known);
    }
    // Terror's next draw takes a put-back card back: the draw-back
    // amendment to 6.4 undoes that put-back's removal, so the node is
    // ({Terror, Ponder, Mystic}, 2) and two survivors are exported (no R8).
    let restored = (node.0.clone(), 2);
    let back: Vec<&AtV1> = records[0]
        .iter()
        .filter(|r| r.nodes.contains(&restored))
        .collect();
    assert!(
        !back.is_empty(),
        "the restored node appears after the draw-back"
    );
    for r in &back {
        if !cfg!(feature = "eternal-fixtures") {
            assert!(r.p.is_ok(), "exported after the draw-back: {:?}", r.p);
        }
        assert!(r.known.is_empty(), "no known_name occupant: {:?}", r.known);
    }
    // Eternal builds refuse in every world: Terror cast a Brainstorm, a name
    // Spy's Mesmeric Fiend had revealed.
    if cfg!(feature = "eternal-fixtures") {
        for (world, rec) in records.iter().enumerate() {
            for r in rec
                .iter()
                .filter(|r| r.nodes.contains(&node) || r.nodes.contains(&restored))
            {
                assert_eq!(
                    r.refused(),
                    Some(REVEAL_REFUSAL_V1),
                    "world {world}, step {}",
                    r.step
                );
            }
        }
    }
    assert!(
        records[0].iter().all(|r| r.p != Err("R8".to_string())),
        "no R8 after an in-order draw-back"
    );
    eprintln!(
        "spy-versus-terror canonical survivors: {:?}, after the draw-back {:?}",
        after[0].known, back[0].known
    );
    assert!(reports.iter().all(|r| r.compared > 0 && !r.truncated));
}

#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn fable_bounce_engine_fixture() {
    let v = PlayerId::P1;
    let runs: Vec<_> = [0, 2, 1]
        .iter()
        .enumerate()
        .map(|(i, hawks)| record_strict(fable_bounce(*hawks), v, 30, &format!("fx-fable-v{i}")))
        .collect();
    let (records, reports) = pairs("fable-bounce", runs);
    let node = (vec!["Squadron Hawk".to_string(); 3], 1);
    let bounced: Vec<&AtV1> = records[0]
        .iter()
        .filter(|r| r.nodes.contains(&node))
        .collect();
    assert!(
        !bounced.is_empty(),
        "the survivor node ({{Hawk x3}}, 1) appears"
    );
    // The last export while the node holds (after the bounce, before the
    // owner's next draw takes a put-back card back: R8).
    let last = bounced
        .iter()
        .rev()
        .find(|r| r.p.is_ok())
        .expect("an export while the node holds");
    // Amendment 43.8 revision c (lead ruling 15, fallback D): P claims no
    // opponent-hand names. Under 43.7 and 43.8 the bounced Hawk's fact and
    // the survivor node's Hawk were two known-name occupants; before 43.7
    // the bounced Hawk took a `C:` handle.
    assert!(
        last.known.is_empty(),
        "no known-name occupant after the bounce: {:?}",
        last.known
    );
    assert!(reports.iter().all(|r| r.compared > 0));
}

/// Mutant L8's outcome at a decision.
fn l8(r: &AtV1) -> Option<Result<Vec<u8>, String>> {
    r.mutants
        .iter()
        .find(|(m, _)| *m == MutantV1::L8)
        .map(|(_, o)| o.clone())
}

/// The Lorien fixture in Eternal builds, in one world. `i` is the first
/// decision with the node. The Hawk's cast refuses by the reveal rule until
/// the Brainstorm replaces its mana record. Both Loriens are cycled in the
/// Brainstorm's turn, and Eternal records each discarded card until the next
/// untap step. The export has no rule for that record and refuses R2, so L8
/// can't show its R8b. The untap step clears the record: P must then export
/// while the node still lives, and L8 must refuse R8b, as in other builds.
fn lorien_node_in_eternal(rec: &[AtV1], i: usize, node: &(Vec<String>, i64)) {
    assert!(
        rec[..i]
            .iter()
            .any(|r| r.refused() == Some(REVEAL_REFUSAL_V1)),
        "the revealed Hawk's cast refuses before the node"
    );
    // The bridge asks for no export at a decision without a real choice.
    let absent = Ok(b"absent".to_vec());
    let (mut recorded, mut recovered) = (0, 0);
    for r in rec[i..].iter().filter(|r| r.nodes.contains(node)) {
        if r.p == absent {
            continue;
        }
        if !r.discard_recorded {
            assert!(
                r.p.is_ok() || r.refused() == Some("R3"),
                "step {}: exports while the node lives: {:?}",
                r.step,
                r.refused()
            );
            assert_eq!(l8(r), Some(Err("R8b".to_string())), "step {}", r.step);
            recovered += usize::from(recorded > 0 && r.p.is_ok());
        } else {
            recorded += 1;
            assert_eq!(r.refused(), Some("R2"), "step {}", r.step);
            let detail = r.refusal.as_deref().unwrap_or_default();
            assert!(
                detail.contains("`resolution_effect_discards`"),
                "step {}: {detail}",
                r.step
            );
            assert_eq!(l8(r), Some(Err("R2".to_string())), "step {}", r.step);
        }
    }
    assert!(recorded > 0, "a decision follows a cycled Lorien");
    assert!(
        recovered > 0,
        "the next untap step clears the record and P exports with the node"
    );
}

#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn cawgates_lorien_engine_fixture() {
    let v = PlayerId::P1;
    // Both variants return the fetched Island, so the second Lorien finds
    // it in both worlds.
    let runs: Vec<_> = [Some("Squadron Hawk"), None]
        .iter()
        .enumerate()
        .map(|(i, with)| record_strict(cawgates_lorien(*with), v, 20, &format!("fx-lorien-v{i}")))
        .collect();
    let (records, reports) = pairs("cawgates-lorien", runs);
    let node = (
        vec![
            "Island".to_string(),
            "Squadron Hawk".to_string(),
            "Squadron Hawk".to_string(),
            "Squadron Hawk".to_string(),
        ],
        2,
    );
    for rec in &records {
        let i = rec
            .iter()
            .position(|r| r.nodes.contains(&node))
            .expect("the node ({Hawk x3, Island}, 2) appears");
        if cfg!(feature = "eternal-fixtures") {
            lorien_node_in_eternal(rec, i, &node);
            continue;
        }
        // Amendment 43.8 revision c (lead ruling 15, fallback D): R8b
        // guards the survivor tree's claims, which P no longer makes; P
        // exports (or refuses R3) while the node lives, also after the second
        // Lorien finds the Island.
        assert!(
            rec[i..]
                .iter()
                .filter(|r| r.nodes.contains(&node))
                .all(|r| r.p.is_ok() || r.p == Err("R3".into())),
            "exports while the node lives"
        );
        // The search still taints the node: mutant L8 claims the tree's
        // names and refuses R8b from the second Lorien while the node lives.
        let first_refusal = rec[i..]
            .iter()
            .position(|r| l8(r) == Some(Err("R8b".to_string())))
            .map(|k| i + k)
            .expect("L8 refuses R8b once the second Lorien finds the Island");
        assert!(
            rec[i..first_refusal]
                .iter()
                .all(|r| matches!(l8(r), Some(Ok(_))) || l8(r) == Some(Err("R3".into()))),
            "L8 exports up to the second Lorien"
        );
        assert!(
            rec[first_refusal..]
                .iter()
                .all(|r| l8(r) == Some(Err("R8b".into())) || !r.nodes.contains(&node)),
            "L8's R8b holds while the node lives (the node is tainted)"
        );
    }
    // The worlds' hands differ after the Brainstorm, so later default
    // answers may diverge publicly: the pair truncates there.
    assert!(reports
        .iter()
        .all(|r| r.compared > 0 && r.p_refusals.get("R8b").copied().unwrap_or(0) == 0));
}

#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn w_pin_engine_fixtures() {
    let v = PlayerId::P1;
    let mut totals = BTreeMap::new();
    for pins in [1, 2] {
        let tops: &[PinTopV1] = if pins == 1 {
            &[PinTopV1::Neither, PinTopV1::First]
        } else {
            &[PinTopV1::Neither, PinTopV1::First, PinTopV1::Second]
        };
        let runs: Vec<_> = tops
            .iter()
            .enumerate()
            .map(|(i, t)| record_strict(w_pin(pins, *t), v, 12, &format!("fx-wpin{pins}-v{i}")))
            .collect();
        let (records, reports) = pairs(&format!("w-pin-{pins}"), runs);
        // While the abilities wait after the draw, the canonical choice
        // keeps every pin in the library (6.3: zero transfers satisfy C1
        // and capacity allows it).
        let waiting: Vec<&AtV1> = records[0]
            .iter()
            .filter(|r| r.pinned.len() == pins)
            .collect();
        assert!(
            !waiting.is_empty(),
            "w-pin-{pins}: pinned occupants exported"
        );
        for r in &waiting {
            assert!(
                r.pinned.iter().all(|p| p.ends_with("@Library")),
                "w-pin-{pins}: {:?}",
                r.pinned
            );
        }
        for r in &reports {
            assert!(r.compared > 0, "w-pin-{pins}: {r:?}");
            sum_into(&mut totals, r);
        }
    }
    eprintln!("F-pin witnesses: {totals:?}");
    assert!(
        totals.get("L6").copied().unwrap_or(0) > 0,
        "L6 has F-pin witnesses"
    );
}

/// L8 (count-fact binding) under amendment 43.3 (lead ruling 6). V is
/// Faeries; CawGates holds four tracked Hawks (three fetched, one bounced by
/// Snap), then Brainstorms and puts back two cards, so the tracker keeps two
/// Hawk count facts and P exports two `known_name` Hawks in every variant.
/// Mutant L8 binds those facts to the first true remaining Hawks, with `C:`
/// handles and continuity: history made inside a bound copy's last span (its
/// search, or its bounce back to the hand) links to the handle instead of a
/// tombstone. So L8's bytes name which physical copies remain. Both pairs
/// (no Hawk put back vs two fetched Hawks put back, and vs the bounced and a
/// fetched Hawk put back) leave different copies bound in the two worlds,
/// and both count.
///
/// Witness bar (ruling 6): at least 5 compared decisions where L8 differs and
/// P does not, each shown in L8's bytes to differ through the bound copies
/// (`l8_mechanism`).
///
/// Amendment 43.7: P binds no copy in the opponent's hand at all (the
/// bounced Hawk is a known name, not a `C:` copy), while L8 still binds; the
/// history L8 links to a bound copy is a tombstone in P, so the mechanism
/// check masks the epoch stored beside such a reference with the reference.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn l8_bound_copies_engine_fixture() {
    let (mut total, mut equal_copies, mut equal_samples) = (0u64, 0u64, 0u64);
    for seed in [72u64, 73, 74, 75, 76, 77] {
        let (w, e, n) = l8_bound_copies_witnesses(seed);
        total += w;
        equal_copies += e;
        equal_samples += n;
    }
    eprintln!(
        "l8-bound-copies over six seeds: {total} witnesses; of them on the bounced-and-fetched pair {equal_copies} of {equal_samples} compared"
    );
    assert!(
        total >= 5,
        "L8 has at least 5 witnesses (design 13, ruling 6): {total}"
    );
}

/// One side of a canonical export: its handle labels and its state, with
/// every object reference typed (serialized under id tagging, so a reference
/// is found by its type, never by its value).
struct ExportSideV1 {
    labels: Vec<String>,
    state: Value,
    /// Labels of L8's bound copies: `C:` Squadron Hawks in the opponent's
    /// exported hand (P exports none tracked there after the Brainstorm).
    bound: BTreeSet<String>,
}

impl ExportSideV1 {
    fn parse(b: &[u8], opp: PlayerId) -> Self {
        let text = std::str::from_utf8(b).expect("utf-8 export");
        let mut parts = text.splitn(3, '\n');
        let _schema = parts.next();
        let labels: Vec<String> =
            serde_json::from_str(parts.next().expect("labels")).expect("labels");
        let state: GameState = serde_json::from_str(parts.next().expect("state")).expect("state");
        let hawk = id("Squadron Hawk");
        let bound = state.players[opp.index()]
            .hand
            .iter()
            .filter(|h| {
                state.objects.get(**h).card_def == hawk && labels[h.0 as usize].starts_with("C:")
            })
            .map(|h| labels[h.0 as usize].clone())
            .collect();
        let state = super::rewrite::tagged_value(&state);
        Self {
            labels,
            state,
            bound,
        }
    }

    /// A stats source has a bare epoch, so generation_partner cannot find
    /// it by prefix. Pair it only with a change of reference in this row.
    fn mask_stats_source_epochs(x: &mut Self, y: &mut Self) {
        fn source<'a>(
            row: &'a mut Value,
            labels: &'a [String],
            bound: &BTreeSet<String>,
        ) -> Option<(&'a str, &'a mut Value)> {
            let link = row.get_mut("source")?.as_object_mut()?;
            if link.len() != 2 {
                return None;
            }
            let id = super::rewrite::parse_tag(link.get("object")?)?;
            let label = labels.get(id.0 as usize)?;
            let epoch = link.get_mut("zone_change_count")?;
            u32::try_from(epoch.as_u64()?).ok()?;
            // As in the apart pass, all tombstones have one name and
            // each bound Hawk has its own. Unequal names require a Hawk.
            let name = if bound.contains(label) {
                label.as_str()
            } else {
                label.starts_with("H:").then_some("tombstone")?
            };
            Some((name, epoch))
        }
        fn rows(state: &mut Value) -> Option<&mut Vec<Value>> {
            state.get_mut("creature_stats_lki_v1")?.as_array_mut()
        }
        let (Some(xs), Some(ys)) = (rows(&mut x.state), rows(&mut y.state)) else {
            return;
        };
        if xs.len() != ys.len() {
            return;
        }
        for (a, b) in xs.iter_mut().zip(ys) {
            let (Some((left, ex)), Some((right, ey))) = (
                source(a, &x.labels, &x.bound),
                source(b, &y.labels, &y.bound),
            ) else {
                continue;
            };
            if left != right {
                *ex = Value::String("epoch of a masked reference".into());
                ey.clone_from(ex);
            }
        }
    }

    /// The state with every object reference replaced by `name(label)`, and
    /// tombstone arena items dropped (they carry only what a record showed).
    fn named(&self, name: &dyn Fn(&str) -> String) -> Value {
        fn walk(v: &Value, labels: &[String], name: &dyn Fn(&str) -> String) -> Value {
            let label = |s: &str| {
                s.strip_prefix(crate::ids::OBJECT_ID_TAG_PREFIX_V1)
                    .and_then(|n| n.parse::<usize>().ok())
                    .map(|n| name(&labels[n]))
            };
            match v {
                Value::String(s) => label(s).map_or_else(|| v.clone(), Value::String),
                Value::Array(xs) => {
                    Value::Array(xs.iter().map(|x| walk(x, labels, name)).collect())
                }
                Value::Object(m) => Value::Object(
                    m.iter()
                        .map(|(k, x)| {
                            (label(k).unwrap_or_else(|| k.clone()), walk(x, labels, name))
                        })
                        .collect(),
                ),
                _ => v.clone(),
            }
        }
        let mut out = walk(&self.state, &self.labels, name);
        if let Some(items) = out["objects"]["items"].as_array_mut() {
            let keep: Vec<Value> = items
                .iter()
                .zip(&self.labels)
                .filter(|(_, l)| !l.starts_with("H:"))
                .map(|(x, _)| x.clone())
                .collect();
            *items = keep;
        }
        out
    }
}

/// The differing leaves of two JSON values: (path, left, right).
fn json_differences(a: &Value, b: &Value, path: String, out: &mut Vec<(String, Value, Value)>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for k in x.keys().chain(y.keys()).collect::<BTreeSet<_>>() {
                json_differences(
                    x.get(k).unwrap_or(&Value::Null),
                    y.get(k).unwrap_or(&Value::Null),
                    format!("{path}.{k}"),
                    out,
                );
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (u, v)) in x.iter().zip(y).enumerate() {
                json_differences(u, v, format!("{path}[{i}]"), out);
            }
        }
        _ if a != b => out.push((path, a.clone(), b.clone())),
        _ => {}
    }
}

/// Checks that L8's two exports differ only through its bound copies (lead
/// ruling 6, Sol review). Object references are typed and named by label.
/// (1) With every bound-copy label and every tombstone label renamed to one
/// token, the two states are equal: every difference is a reference that
/// names a bound copy or a tombstone (which history L8's continuity links)
/// or a bound copy itself. (2) With bound copies kept apart, the states
/// differ, and every differing leaf names a bound copy on at least one side.
/// Returns the differing leaves of (2).
///
/// Amendment 43.7: P never binds a copy in the opponent's hand, so the
/// history L8's continuity links to a bound copy (the Snap's `Targeted`
/// event, the search) is a tombstone in the other world, and the epoch the
/// record stores beside the reference differs with it (a linked epoch
/// against a tombstone's 0). That epoch is part of the reference: both
/// checks mask prefixed partners of bound copies and tombstones. A bare
/// stats source epoch is masked only when its own reference differs in
/// the apart pass and names a bound copy on at least one side.
fn l8_differing_leaves(
    mut sx: ExportSideV1,
    mut sy: ExportSideV1,
) -> Result<Vec<(String, Value, Value)>, String> {
    if sx.bound.is_empty() || sy.bound.is_empty() {
        return Err("L8 binds no Hawk".into());
    }
    ExportSideV1::mask_stats_source_epochs(&mut sx, &mut sy);
    fn mask_epochs(v: &mut Value, masked: &dyn Fn(&Value) -> bool) {
        match v {
            Value::Object(m) => {
                let partners: Vec<String> = m
                    .iter()
                    .filter(|(_, x)| masked(x))
                    .filter_map(|(k, _)| super::rewrite::generation_partner(k, m))
                    .collect();
                for p in partners {
                    m.insert(p, Value::String("epoch of a masked reference".into()));
                }
                m.values_mut().for_each(|x| mask_epochs(x, masked));
            }
            Value::Array(xs) => xs.iter_mut().for_each(|x| mask_epochs(x, masked)),
            _ => {}
        }
    }
    let merged = |side: &ExportSideV1| {
        let mut v = side.named(&|l: &str| {
            if side.bound.contains(l) || l.starts_with("H:") {
                "bound-or-tombstone".to_string()
            } else {
                l.to_string()
            }
        });
        mask_epochs(&mut v, &|x| x.as_str() == Some("bound-or-tombstone"));
        v
    };
    let mut rest = Vec::new();
    json_differences(&merged(&sx), &merged(&sy), "state".into(), &mut rest);
    if let Some((p, l, r)) = rest.first() {
        return Err(format!(
            "L8's exports differ outside its bound copies at {p}: {l} vs {r}"
        ));
    }
    let apart = |side: &ExportSideV1| {
        let mut v = side.named(&|l: &str| {
            if side.bound.contains(l) {
                format!("bound {l}")
            } else if l.starts_with("H:") {
                "tombstone".to_string()
            } else {
                l.to_string()
            }
        });
        mask_epochs(&mut v, &|x| {
            x.as_str()
                .is_some_and(|s| s.starts_with("bound ") || s == "tombstone")
        });
        v
    };
    let mut diffs = Vec::new();
    json_differences(&apart(&sx), &apart(&sy), "state".into(), &mut diffs);
    if diffs.is_empty() {
        return Err("no difference names a bound copy".into());
    }
    let names_bound = |v: &Value| v.as_str().is_some_and(|s| s.starts_with("bound "));
    // Arena items are aligned with the labels that are not tombstones.
    let kept = |side: &ExportSideV1| -> Vec<String> {
        side.labels
            .iter()
            .filter(|l| !l.starts_with("H:"))
            .cloned()
            .collect()
    };
    let (kx, ky) = (kept(&sx), kept(&sy));
    let in_bound_item = |p: &str| {
        p.strip_prefix("state.objects.items[")
            .and_then(|r| r.split(']').next())
            .and_then(|i| i.parse::<usize>().ok())
            .is_some_and(|i| {
                kx.get(i).is_some_and(|l| sx.bound.contains(l))
                    || ky.get(i).is_some_and(|l| sy.bound.contains(l))
            })
    };
    if let Some((p, l, r)) = diffs
        .iter()
        .find(|(p, l, r)| !(names_bound(l) || names_bound(r) || in_bound_item(p)))
    {
        return Err(format!(
            "a differing leaf names no bound copy at {p}: {l} vs {r}"
        ));
    }
    Ok(diffs)
}

/// Show the named differences alongside the first raw byte difference.
fn l8_mechanism(x: &[u8], y: &[u8], opp: PlayerId) -> Result<(Vec<String>, String), String> {
    let diffs = l8_differing_leaves(ExportSideV1::parse(x, opp), ExportSideV1::parse(y, opp))?;
    let at = x
        .iter()
        .zip(y)
        .position(|(u, v)| u != v)
        .unwrap_or(x.len().min(y.len()));
    let window = |b: &[u8]| {
        String::from_utf8_lossy(&b[at.saturating_sub(120)..(at + 80).min(b.len())]).to_string()
    };
    let paths: Vec<String> = diffs
        .iter()
        .take(8)
        .map(|(p, l, r)| format!("{p}: {l} vs {r}"))
        .collect();
    Ok((
        paths,
        format!(
            "{} differing leaves; first raw difference at byte {at}:\n  W  ...{}...\n  W' ...{}...",
            diffs.len(),
            window(x),
            window(y)
        ),
    ))
}

fn l8_stats_side(rows: &[(u32, u32)]) -> ExportSideV1 {
    use crate::state::{CreatureStatsLkiV1, ObjectLinkV4};
    use serde_json::json;

    let stats: Vec<_> = rows
        .iter()
        .map(|&(object, zone_change_count)| CreatureStatsLkiV1 {
            source: ObjectLinkV4 {
                object: ObjectId(object),
                zone_change_count,
            },
            power: 1,
            toughness: 1,
        })
        .collect();
    ExportSideV1 {
        labels: ["C:hawk", "H:history", "C:other", "H:older", "C:second-hawk"]
            .map(String::from)
            .into(),
        state: json!({
            "objects": {"items": [{}, {}, {}, {}, {}]},
            "creature_stats_lki_v1": super::rewrite::tagged_value(&stats),
        }),
        bound: BTreeSet::from(["C:hawk".into(), "C:second-hawk".into()]),
    }
}

#[test]
fn l8_bound_copies_only_pairs_the_marked_stats_source_epoch() {
    use serde_json::json;

    let side = |object, epoch| l8_stats_side(&[(object, epoch)]);
    // The linked Hawk vs its tombstone must still be a real witness.
    let diffs = l8_differing_leaves(side(0, 1), side(1, 0)).unwrap();
    assert_eq!(
        diffs,
        vec![(
            "state.creature_stats_lki_v1[0].source.object".to_owned(),
            json!("bound C:hawk"),
            json!("tombstone"),
        )]
    );
    assert_eq!(
        l8_differing_leaves(side(0, 1), side(0, 1)).unwrap_err(),
        "no difference names a bound copy"
    );
    let rejects = |x, y, path: &str| {
        let error = l8_differing_leaves(x, y).unwrap_err();
        assert!(error.contains(path), "{path}: {error}");
    };
    let epoch = "creature_stats_lki_v1[0].source.zone_change_count";
    rejects(side(0, 1), side(0, 2), epoch);
    rejects(side(2, 1), side(2, 0), epoch);
    let (mut x, mut y) = (side(0, 1), side(1, 0));
    for s in [&mut x, &mut y] {
        s.state["creature_stats_lki_v1"][0]["source"]["object"] = json!("C:hawk");
    }
    rejects(x, y, epoch);
    let (mut x, mut y) = (side(0, 1), side(1, 0));
    for s in [&mut x, &mut y] {
        s.state["creature_stats_lki_v1"][0]["source"]["other"] =
            super::rewrite::tagged_value(&ObjectId(2));
    }
    rejects(x, y, epoch);
    let (mut x, mut y) = (side(0, 1), side(1, 0));
    for s in [&mut x, &mut y] {
        s.state["other"] = s.state["creature_stats_lki_v1"][0]["source"].clone();
    }
    rejects(x, y, "other.zone_change_count");
    for stat in ["power", "toughness"] {
        let mut y = side(1, 0);
        y.state["creature_stats_lki_v1"][0][stat] = json!(2);
        rejects(side(0, 1), y, &format!("creature_stats_lki_v1[0].{stat}"));
    }
}

#[test]
fn l8_bound_copies_keep_unrelated_stats_epochs_visible_across_rows() {
    // A Hawk vs a tombstone and two distinct bound Hawks are both witnesses.
    let x = [(0, 1), (0, 1)];
    let y = [(1, 0), (4, 2)];
    for (a, b) in [(x, y), (y, x)] {
        let diffs = l8_differing_leaves(l8_stats_side(&a), l8_stats_side(&b)).unwrap();
        assert_eq!(diffs.len(), 2);
        for (i, (path, _, _)) in diffs.iter().enumerate() {
            assert_eq!(
                path,
                &format!("state.creature_stats_lki_v1[{i}].source.object")
            );
        }
    }

    // Keep a real witness alongside an epoch change on the same Hawk,
    // the same tombstone or two different tombstones. Reverse both the
    // exports and the row order so neither can determine what is masked.
    for (left, right) in [((0, 1), (0, 2)), ((1, 1), (1, 0)), ((1, 1), (3, 0))] {
        let x = [(0, 1), left];
        let y = [(1, 0), right];
        for (mut a, mut b) in [(x, y), (y, x)] {
            for i in [1, 0] {
                a.swap(1, i);
                b.swap(1, i);
                let error = l8_differing_leaves(l8_stats_side(&a), l8_stats_side(&b)).unwrap_err();
                let path = format!("state.creature_stats_lki_v1[{i}].source.zone_change_count");
                assert!(error.contains(&path), "{path}: {error}");
            }
        }
    }
}

/// One seed of the L8 fixture: (witnesses, L8 differences on the
/// bounced-and-fetched pair, its samples).
fn l8_bound_copies_witnesses(seed: u64) -> (u64, u64, u64) {
    let v = PlayerId::P1;
    let runs: Vec<_> = [
        L8PutBackV1::NoHawk,
        L8PutBackV1::TwoFresh,
        L8PutBackV1::BouncedAndFresh,
    ]
    .iter()
    .map(|p| {
        record_strict(
            l8_bound_copies(*p, seed),
            v,
            30,
            &format!("l8-seed{seed}-{p:?}"),
        )
    })
    .collect();
    let (records, reports) = pairs(&format!("l8-bound-copies seed {seed}"), runs);
    let mut shown = false;
    // Compared decisions after the Brainstorm (P exports two `known_name`
    // Hawks, equal bytes, in both worlds): (L8 differs, L8 agrees).
    let mut after_brainstorm = |b: &[AtV1], check: bool| -> (u64, u64) {
        let (mut differ, mut agree) = (0, 0);
        for (x, y) in records[0].iter().zip(b) {
            if x.view != y.view {
                break;
            }
            // Revision c: P claims no hand names (before it, two Hawks).
            if !(x.p.is_ok() && x.p == y.p && x.known.is_empty() && y.known.is_empty()) {
                continue;
            }
            let l8 = |r: &AtV1| {
                r.mutants
                    .iter()
                    .find(|(m, _)| *m == MutantV1::L8)
                    .map(|(_, o)| o.clone())
            };
            if l8(x) == l8(y) {
                agree += 1;
                continue;
            }
            differ += 1;
            if check {
                // Equal successful P outcomes above must be payloads, not
                // two ineligible decisions for which the bridge sent nothing.
                assert!(
                    x.p.as_deref().is_ok_and(|bytes| bytes != b"absent"),
                    "seed {seed} step {}",
                    x.step
                );
                let (Some(bx), Some(by)) = (&x.l8_export, &y.l8_export) else {
                    panic!(
                        "seed {seed} step {}: an L8 witness without L8 exports",
                        x.step
                    );
                };
                match l8_mechanism(bx, by, v.opponent()) {
                    Ok((paths, window)) => {
                        if !shown {
                            eprintln!(
                                "L8 witness bytes, seed {seed} script step {}: equal P payloads, differing paths {paths:?}; {window}",
                                x.step
                            );
                            shown = true;
                        }
                    }
                    Err(e) => panic!("seed {seed} step {}: {e}", x.step),
                }
            }
        }
        (differ, agree)
    };
    let (two_fetched, _) = after_brainstorm(&records[1], true);
    let (bounced, bounced_agree) = after_brainstorm(&records[2], true);
    let witnesses = two_fetched + bounced;
    eprintln!(
        "l8-bound-copies seed {seed}: witnesses {witnesses} (no Hawk vs two fetched put back {two_fetched}; vs the bounced and a fetched put back {bounced}, L8 equal at {bounced_agree})"
    );
    let (equal_differ, equal_agree) = (bounced, bounced_agree);
    assert!(
        reports.iter().all(|r| r.compared > 0),
        "both pairs compare decisions: {reports:?}"
    );
    (witnesses, equal_differ, equal_differ + equal_agree)
}

/// Diagnostic (run by name): the first `same_name_hand` refusal on the
/// fable-bounce and Lorien fixtures, with the references behind it.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
#[ignore = "diagnostic"]
fn diag_hand_epoch_refs() {
    let v = PlayerId::P1;
    for (name, mut script) in [
        ("fable", fable_bounce(0)),
        ("lorien", cawgates_lorien(Some("Squadron Hawk"))),
    ] {
        let mut shown = 0;
        script.run(400, 30, &mut |s, who, step| {
            if who != v || shown >= 2 {
                return;
            }
            if let Err(e) = export_at(s, v, ExportOptionsV1::default()) {
                if format!("{e:?}").contains("same-name copies") {
                    shown += 1;
                    eprintln!(
                        "{name} step {step}: {:#?}",
                        super::export::seam_refs_v1(s.game_state(), v)
                    );
                }
            }
        });
    }
}
