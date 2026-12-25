//! `s4a-paired-serve`: the paired-search entrant's search server.
//!
//! One persistent, single-threaded process per bot. Each search request
//! carries an `x_kernel_infoset_v1` payload, the move the bot's policy has
//! already drawn there (`raw`, a live index), a root id and the simulated
//! transitions this game's searches have used so far. The answer names the
//! move to play: `raw`, or an alternative that led it in a few sampled worlds
//! and then beat it again in fresh ones.
//!
//! Both seats of every simulated game play the loaded policy: the search
//! knows nothing about its real opponent beyond the public deck list. A world
//! is one lawful sample of what the payload leaves hidden (`world.rs`). The
//! compared moves start from the same world with the same policy draws, and a
//! simulation stops at the viewer's first real choice at or after a fixed
//! depth, where the policy's value head scores it. Work is metered in
//! transitions over the whole game and never reads a clock, so a rerun is
//! identical on any host.
//!
//! The rule and its arithmetic are the paired-search study's (`Rule::fourfold`
//! with the `fresh` forecast in `stage4a/paired.rs` and `paired/speed.rs` at
//! kernel ed588cfad; collab LANES/b3-standin-20261223). Two things differ:
//! the live draw comes from the bot, and the deck prior holds only the
//! opponent's public list.

use super::super::labels::{spy_defs, SpyDefs};
use super::super::play::{self, acting, apply, decision, Counters, End, Meter, PlayErr};
use super::super::seeds::{Purpose, RootSeeds};
use super::super::value_leaf::{units, UNIT};
use super::super::world::{DeckPrior, PreparedRootSampler};
use super::{import_at_v1, menu_sha256, opponent_deck_index, point_v1, PointRequestV1};
use crate::expanded_deck_training_v1::{load_expanded_inference_v1, ExpandedModelSourceV1};
use crate::ids::PlayerId;
use crate::infoset_v1::PayloadV1;
use crate::rl::ActionSemanticV1 as Action;
use crate::rl_session::FastActorSessionV1 as Session;
use crate::sideboard_play_policy_v1::FrozenPlayPolicyV1 as Policy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Instant;

pub(crate) mod panel;

pub(crate) const PAIRED_SERVE_MODE: &str = "s4a-paired-serve";
const READY_SCHEMA_V1: &str = "mtg-kernel-paired-search-ready/v1";
/// RootSeeds' namespace for every paired-search entrant.
const SEED_MODEL_V1: &str = "paired-entrant-v1";
/// The rule as JSON, from the entrant's constants file.
const RULE_ENV: &str = "PAIRED_RULE";
/// Scores are thousandths of a win.
const WIN: i32 = 1000;

/// The search's constants. Leads, gains and losses are sums over worlds or
/// pairs, in thousandths of a win.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RuleV1 {
    /// Simulated transitions one game's searches may use.
    pub(crate) cap: u64,
    /// Alternatives compared with the drawn move, best policy score first.
    pub(crate) width: usize,
    /// First stage: sampled worlds, simulation depth, and the mean lead over
    /// the drawn move that sends the best alternative to the second stage.
    pub(crate) worlds: u64,
    pub(crate) probe: u32,
    pub(crate) margin: i32,
    /// Second stage: fresh worlds, each playing both moves, and their depth.
    pub(crate) pairs: u64,
    pub(crate) verify: u32,
    /// The second stage stops when the first `reject_at` pairs give no lead.
    pub(crate) reject_at: u64,
    /// The alternative is played when gain - loss >= net and
    /// gain >= ratio * loss + extra.
    pub(crate) net: i32,
    pub(crate) ratio: i32,
    pub(crate) extra: i32,
}

impl RuleV1 {
    /// A valid rule that searches next to nothing.
    const SMALLEST: Self = Self {
        cap: 1,
        width: 1,
        worlds: 1,
        probe: 1,
        margin: 1,
        pairs: 1,
        verify: 1,
        reject_at: 0,
        net: 1,
        ratio: 1,
        extra: 0,
    };

    pub(crate) fn valid(&self) -> bool {
        (1..=1_000_000_000).contains(&self.cap)
            && (1..=16).contains(&self.width)
            && (1..=256).contains(&self.worlds)
            && (1..=512).contains(&self.probe)
            && (1..=WIN).contains(&self.margin)
            && (1..=4096).contains(&self.pairs)
            && (1..=512).contains(&self.verify)
            && self.reject_at < self.pairs
            && (1..=WIN * self.pairs as i32).contains(&self.net)
            && (1..=8).contains(&self.ratio)
            && (0..=WIN * self.pairs as i32).contains(&self.extra)
    }

    fn accepts(&self, gain: i32, loss: i32) -> bool {
        gain - loss >= self.net && gain >= self.ratio * loss + self.extra
    }

    /// Whether the second stage can stop after `seen` pairs: no lead at
    /// `reject_at`, or no way left to accept even if every remaining pair won.
    fn reject(&self, gain: i32, loss: i32, seen: u64) -> bool {
        let left = (self.pairs - seen) as i32;
        (seen == self.reject_at && gain <= loss) || !self.accepts(gain + WIN * left, loss)
    }
}

/// The kind of choice a menu holds, or None when it is never searched: only
/// passes, lands and mana abilities, or a mulligan. Reads the menu alone.
fn category(menu: &[Action]) -> Option<&'static str> {
    for row in menu {
        match row {
            Action::Pass { .. } | Action::PlayLand { .. } | Action::ActivateManaAbility { .. } => {
                continue
            }
            Action::ChooseBlockerInclusion { .. } | Action::DeclareBlockersForAttacker { .. } => {
                return Some("block")
            }
            Action::ChooseAttackerInclusion { .. } | Action::DeclareAttackers { .. } => {
                return Some("attack")
            }
            Action::CastSpell { .. } | Action::ActivateAbility { .. } => return Some("priority"),
            Action::ChooseTarget { .. } | Action::FinishTargetSelection { .. } => {
                return Some("target")
            }
            Action::ChooseCostTarget { .. } | Action::Discard { .. } => return Some("cost"),
            Action::ChooseLondonMulligan { .. } | Action::ChooseLondonBottom { .. } => return None,
            _ => return Some("effect"),
        }
    }
    None
}

/// The drawn move, then the `width` alternatives the policy scores highest
/// (equal scores in live order; a positive zero ranks above a negative one).
fn candidates(raw: u32, logits: &[f32], width: usize) -> Result<Vec<u32>, String> {
    if raw as usize >= logits.len() || !logits.iter().all(|x| x.is_finite()) {
        return Err("invalid ranking".into());
    }
    let mut others: Vec<u32> = (0..logits.len() as u32).filter(|&a| a != raw).collect();
    others.sort_by(|&a, &b| logits[b as usize].total_cmp(&logits[a as usize]));
    let mut rows = vec![raw];
    rows.extend(others.into_iter().take(width));
    Ok(rows)
}

/// The first candidate with the highest total, unless that is the drawn move.
fn challenger(totals: &[i32]) -> Option<usize> {
    let mut best = 0;
    for j in 1..totals.len() {
        if totals[j] > totals[best] {
            best = j;
        }
    }
    (best != 0).then_some(best)
}

/// Where a search ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StageV1 {
    /// The menu offers nothing to search.
    NotSearched,
    /// The game's transitions were used up before this request.
    Spent,
    /// They ran out inside this search.
    Truncated,
    /// A sampled world was rejected or ended without a natural result.
    NoWorld,
    /// No alternative led the drawn move by the margin.
    NoLead,
    /// The fresh pairs did not confirm the alternative.
    Rejected,
    /// The alternative is played.
    Accepted,
}

/// One search's answer and receipt: no clocks, equal on every rerun.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct AnswerV1 {
    pub(crate) root_id: String,
    pub(crate) payload_sha256: String,
    pub(crate) menu_sha256: String,
    pub(crate) raw: u32,
    /// The move to play: `raw` at every stage but `accepted`.
    pub(crate) pick: u32,
    pub(crate) kind: Option<&'static str>,
    pub(crate) stage: StageV1,
    /// The compared moves, `raw` first, and their first-stage totals.
    pub(crate) candidates: Vec<u32>,
    pub(crate) totals: Vec<i32>,
    /// Second stage: finished pairs, and what the alternative gained and lost.
    pub(crate) pairs: u64,
    pub(crate) gain: i32,
    pub(crate) loss: i32,
    /// The game's transitions used, this search included.
    pub(crate) spent: u64,
    pub(crate) worlds: u64,
    pub(crate) rollouts: u64,
    pub(crate) leaves: u64,
    pub(crate) inference: u64,
    pub(crate) rejections: u64,
    pub(crate) nonnatural: u64,
}

/// The loaded policy in its three roles. Each role is reset before use, so an
/// answer depends on its request alone.
pub(crate) struct SearcherV1 {
    rule: RuleV1,
    /// The game's transitions, kept here so they are still known after a panic.
    meter: Meter,
    /// Whether the request in hand has set the meter. Until then it holds the
    /// count of an earlier request, perhaps of another game.
    metered: bool,
    rank: Policy,
    us: Policy,
    them: Policy,
    defs: SpyDefs,
}

impl SearcherV1 {
    pub(crate) fn new(policy: &Policy, rule: RuleV1) -> Result<Self, String> {
        if !rule.valid() {
            return Err("invalid search rule".into());
        }
        Ok(Self {
            rule,
            meter: Meter {
                cap: rule.cap,
                spent: 0,
            },
            metered: false,
            rank: policy.fork_for_search_v1()?,
            us: policy.fork_for_search_v1()?,
            them: policy.fork_for_search_v1()?,
            defs: spy_defs(),
        })
    }

    /// Takes another rule. The policies stay: they are reset before each use.
    fn set_rule(&mut self, rule: RuleV1) -> Result<(), String> {
        if !rule.valid() {
            return Err("invalid search rule".into());
        }
        self.rule = rule;
        self.meter = Meter::new(rule.cap);
        Ok(())
    }

    /// Searches the viewer's decision at `root`, the payload's own position or
    /// a later point of its group. A fault is an error with the transitions
    /// used; the caller plays its drawn move.
    pub(crate) fn search(
        &mut self,
        root: &Session,
        payload: &PayloadV1,
        root_id: &str,
        raw: u32,
        spent: u64,
    ) -> Result<AnswerV1, (String, u64)> {
        let early = |e: String| (e, spent);
        let prior = DeckPrior::new(&[opponent_deck_index(payload).map_err(early)?]);
        let named = [payload.sha256.clone(), menu_sha256(root).map_err(early)?];
        let focal = PlayerId(payload.viewer);
        self.search_at(root, focal, &prior, named, root_id, raw, spent)
    }

    /// [`Self::search`] for any session. `named` is the receipt's payload and
    /// menu digest.
    #[allow(clippy::too_many_arguments, reason = "explicit root coordinates")]
    fn search_at(
        &mut self,
        root: &Session,
        focal: PlayerId,
        prior: &DeckPrior,
        named: [String; 2],
        root_id: &str,
        raw: u32,
        spent: u64,
    ) -> Result<AnswerV1, (String, u64)> {
        if spent > self.rule.cap {
            return Err(("the game is past its cap".into(), spent));
        }
        self.meter.spent = spent;
        let [payload_sha256, menu_sha256] = named;
        let mut search = Search {
            focal,
            prior,
            seeds: RootSeeds {
                model: SEED_MODEL_V1.into(),
                root: root_id.into(),
            },
            trials: Counters::default(),
            answer: AnswerV1 {
                root_id: root_id.into(),
                payload_sha256,
                menu_sha256,
                raw,
                pick: raw,
                kind: None,
                stage: StageV1::NotSearched,
                candidates: vec![raw],
                totals: Vec::new(),
                pairs: 0,
                gain: 0,
                loss: 0,
                spent,
                worlds: 0,
                rollouts: 0,
                leaves: 0,
                inference: 0,
                rejections: 0,
                nonnatural: 0,
            },
            policies: self,
        };
        let stage = match search.run(root, raw) {
            Ok(stage) => stage,
            Err(PlayErr::Truncated) => StageV1::Truncated,
            Err(PlayErr::Fault(e)) => return Err((e, search.policies.meter.spent)),
        };
        let mut answer = search.answer;
        if stage != StageV1::Accepted {
            answer.pick = raw;
        }
        answer.stage = stage;
        answer.spent = search.policies.meter.spent;
        answer.inference = search.trials.inference;
        Ok(answer)
    }
}

struct Search<'a> {
    policies: &'a mut SearcherV1,
    focal: PlayerId,
    prior: &'a DeckPrior,
    seeds: RootSeeds,
    trials: Counters,
    answer: AnswerV1,
}

impl Search<'_> {
    fn run(&mut self, root: &Session, raw: u32) -> Result<StageV1, PlayErr> {
        let rule = self.policies.rule;
        let d = decision(root)
            .filter(|d| acting(d) == self.focal)
            .ok_or_else(|| PlayErr::Fault("not the viewer's decision".into()))?;
        let menu = root
            .diagnostic_current_action_semantics()
            .filter(|m| m.len() == d.legal_action_count as usize)
            .ok_or_else(|| PlayErr::Fault("incomplete action semantics".into()))?;
        if raw >= d.legal_action_count {
            return Err(PlayErr::Fault("the drawn move is outside the menu".into()));
        }
        self.answer.kind = category(&menu).filter(|_| menu.len() >= 2);
        if self.answer.kind.is_none() {
            return Ok(StageV1::NotSearched);
        }
        if self.policies.meter.spent >= rule.cap {
            return Ok(StageV1::Spent);
        }
        self.policies
            .rank
            .reset_sampling_v1(self.seeds.policy("rank", 0, "unused"));
        let scores = self
            .policies
            .rank
            .score_fast_session_v1(root)
            .map_err(PlayErr::Fault)?;
        self.trials.inference += 1;
        if scores.logits.len() != menu.len() || !scores.value.is_finite() {
            return Err(PlayErr::Fault("invalid ranking".into()));
        }
        let rows = candidates(raw, &scores.logits, rule.width).map_err(PlayErr::Fault)?;
        self.answer.candidates.clone_from(&rows);
        let mut worlds = PreparedRootSampler::new(root, self.prior);
        let mut totals = vec![0; rows.len()];
        for i in 0..rule.worlds {
            let Some(v) = self.evaluate(root, &mut worlds, "proposal", i, &rows, rule.probe)?
            else {
                return Ok(StageV1::NoWorld);
            };
            for (x, y) in totals.iter_mut().zip(v) {
                *x += y;
            }
        }
        self.answer.totals.clone_from(&totals);
        let Some(j) = challenger(&totals)
            .filter(|&j| totals[j] - totals[0] >= rule.margin * rule.worlds as i32)
        else {
            return Ok(StageV1::NoLead);
        };
        let pick = rows[j];
        self.answer.pick = pick;
        for i in 0..rule.pairs {
            let Some(v) =
                self.evaluate(root, &mut worlds, "check", i, &[raw, pick], rule.verify)?
            else {
                return Ok(StageV1::NoWorld);
            };
            self.answer.pairs = i + 1;
            self.answer.gain += (v[1] - v[0]).max(0);
            self.answer.loss += (v[0] - v[1]).max(0);
            if i + 1 < rule.pairs && rule.reject(self.answer.gain, self.answer.loss, i + 1) {
                return Ok(StageV1::Rejected);
            }
        }
        Ok(if rule.accepts(self.answer.gain, self.answer.loss) {
            StageV1::Accepted
        } else {
            StageV1::Rejected
        })
    }

    /// Every action's score in one sampled world, all from the same world and
    /// the same policy draws; None when the world cannot be used.
    fn evaluate(
        &mut self,
        root: &Session,
        worlds: &mut PreparedRootSampler,
        phase: &str,
        index: u64,
        actions: &[u32],
        depth: u32,
    ) -> Result<Option<Vec<i32>>, PlayErr> {
        let world_seed = self.seeds.get(Purpose::Select, phase, index, b"world");
        let world = match worlds.sample_recorded(root, world_seed, self.prior, &mut None) {
            Ok(sample) => sample.world,
            Err(_) => {
                self.answer.rejections += 1;
                return Ok(None);
            }
        };
        self.answer.worlds += 1;
        let d =
            decision(&world).ok_or_else(|| PlayErr::Fault("sample lost its decision".into()))?;
        if acting(&d) != self.focal || decision(root) != Some(d) {
            return Err(PlayErr::Fault("sample changed the live decision".into()));
        }
        let ours = self.seeds.policy(phase, index, "us");
        let theirs = self.seeds.policy(phase, index, "them");
        let mut scores = Vec::with_capacity(actions.len());
        for &a in actions {
            let mut s = world.clone();
            self.policies.us.reset_sampling_v1(ours);
            self.policies.them.reset_sampling_v1(theirs);
            self.step(&mut s, &d, a)?;
            let value = self.play_out(&mut s, depth)?;
            self.answer.rollouts += 1;
            let Some(value) = value else {
                return Ok(None);
            };
            scores.push(value);
        }
        Ok(Some(scores))
    }

    fn step(
        &mut self,
        s: &mut Session,
        d: &crate::rl_session::FastActorDecisionV1,
        a: u32,
    ) -> Result<(), PlayErr> {
        apply(
            s,
            d,
            a,
            &mut self.policies.meter,
            self.focal,
            None,
            &self.policies.defs,
        )
    }

    /// Plays on from the forced action, which counts as transition one. A
    /// natural ending always comes before the cut-off, and only the viewer's
    /// own view is ever scored.
    fn play_out(&mut self, s: &mut Session, cut: u32) -> Result<Option<i32>, PlayErr> {
        let mut depth = 1;
        loop {
            match play::terminal(s, self.focal) {
                Some(End::Natural { win: true, .. }) => return Ok(Some(WIN)),
                Some(End::Natural { draw: true, .. }) => return Ok(Some(WIN / 2)),
                Some(End::Natural { .. }) => return Ok(Some(0)),
                Some(End::NonNatural) => {
                    self.answer.nonnatural += 1;
                    return Ok(None);
                }
                None => {}
            }
            let d = decision(s).expect("an unfinished game has a decision");
            let ours = acting(&d) == self.focal;
            if depth >= cut && ours && d.legal_action_count >= 2 {
                self.trials.inference += 1;
                let scores = self
                    .policies
                    .us
                    .score_fast_session_v1(s)
                    .map_err(PlayErr::Fault)?;
                let value = u64::from(units(scores.value).map_err(PlayErr::Fault)?);
                self.answer.leaves += 1;
                return Ok(Some(((value * WIN as u64 + UNIT / 2) / UNIT) as i32));
            }
            let actor = if ours {
                &mut self.policies.us
            } else {
                &mut self.policies.them
            };
            let a = play::act(actor, s, &d, &mut self.trials)?;
            self.step(s, &d, a)?;
            depth += 1;
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchRequestV1 {
    op: String,
    root_id: String,
    raw: u32,
    spent: u64,
    payload: PayloadV1,
    /// Live indices applied to the imported root first: a buffered group's
    /// later native points. Empty for the payload's own decision.
    #[serde(default)]
    path: Vec<u32>,
}

/// One request line's answer. Every failure is an answer: `ok` false, with
/// the transitions the game has now used when they are known.
pub(crate) fn answer_line(searcher: &mut SearcherV1, line: &str) -> Value {
    let started = Instant::now();
    let failed = |e: String, spent: Option<u64>| json!({"ok": false, "error": e, "spent": spent});
    let op = serde_json::from_str::<Value>(line)
        .ok()
        .and_then(|v| v["op"].as_str().map(str::to_owned));
    match op.as_deref() {
        Some("point") => {
            let point = serde_json::from_str::<PointRequestV1>(line)
                .map_err(|e| format!("request: {e}"))
                .and_then(|req| point_v1(&req));
            match point {
                Ok(p) => json!({"ok": true, "point": p,
                    "wall_seconds": started.elapsed().as_secs_f64()}),
                Err(e) => failed(e, None),
            }
        }
        Some("paired") => {
            let req: SearchRequestV1 = match serde_json::from_str(line) {
                Ok(req) => req,
                Err(e) => return failed(format!("request: {e}"), None),
            };
            debug_assert_eq!(req.op, "paired");
            searcher.meter.spent = req.spent;
            searcher.metered = true;
            let root = match import_at_v1(&req.payload, &req.path) {
                Ok(root) => root,
                Err(e) => return failed(e, Some(req.spent)),
            };
            match searcher.search(&root, &req.payload, &req.root_id, req.raw, req.spent) {
                Ok(a) => json!({"ok": true, "paired": a,
                    "wall_seconds": started.elapsed().as_secs_f64()}),
                Err((e, spent)) => failed(e, Some(spent)),
            }
        }
        _ => failed("request: op must be point or paired".into(), None),
    }
}

/// Loads the scorer config's own checkpoint and names what it loaded.
fn load(path: &str) -> Result<(Policy, Value), String> {
    let raw: Value = serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if raw.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !matches!(k.as_str(), "schema" | "selection" | "source"))
    }) {
        return Err("source must be a plain scorer config (schema, selection, source)".into());
    }
    let source: ExpandedModelSourceV1 =
        serde_json::from_value(raw["source"].clone()).map_err(|e| e.to_string())?;
    let (policy, identity) = load_expanded_inference_v1(&source)?;
    let named = json!({"model_state_sha256": identity.state_sha256,
        "checkpoint_sha256": identity.checkpoint_sha256, "adam_step": identity.adam_step});
    Ok((policy, named))
}

fn send(out: &mut impl Write, v: &Value) -> Result<(), String> {
    writeln!(out, "{v}").map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())
}

/// One request's answer. A panic is an answer too: it names the game's
/// transitions only if this request had set them, and the policies are built
/// anew, because a panic may leave their caches half written.
fn guarded(
    searcher: &mut SearcherV1,
    policy: &Policy,
    request: impl FnOnce(&mut SearcherV1) -> Value,
) -> Result<Value, String> {
    searcher.metered = false;
    if let Ok(answer) = catch_unwind(AssertUnwindSafe(|| request(searcher))) {
        return Ok(answer);
    }
    let spent = searcher.metered.then_some(searcher.meter.spent);
    *searcher = SearcherV1::new(policy, searcher.rule)?;
    Ok(json!({"ok": false, "error": "search panicked", "spent": spent}))
}

/// One answer line per request line, until the input ends.
fn serve(
    searcher: &mut SearcherV1,
    policy: &Policy,
    input: impl BufRead,
    out: &mut impl Write,
) -> Result<(), String> {
    for line in input.split(b'\n') {
        let line = line.map_err(|e| e.to_string())?;
        let line = String::from_utf8_lossy(&line);
        if line.trim().is_empty() {
            continue;
        }
        send(out, &guarded(searcher, policy, |s| answer_line(s, &line))?)?;
    }
    Ok(())
}

/// `source=<scorer config> mode=s4a-paired-serve out=-`, `PAIRED_RULE` set.
/// Writes one ready line, then serves. The binary runs every mode on a thread
/// with a 256 MiB stack, so this one starts none.
pub(crate) fn run(cfg: &super::super::super::CensusConfigV1) -> Result<(), String> {
    let rule: RuleV1 = serde_json::from_str(
        &std::env::var(RULE_ENV).map_err(|_| format!("{RULE_ENV} is required"))?,
    )
    .map_err(|e| format!("{RULE_ENV}: {e}"))?;
    let (policy, named) = load(&cfg.source)?;
    let mut searcher = SearcherV1::new(&policy, rule)?;
    let mut out = std::io::stdout().lock();
    let ready = json!({"schema": READY_SCHEMA_V1, "rule": rule, "seed_model": SEED_MODEL_V1,
        "model": named});
    send(&mut out, &ready)?;
    serve(&mut searcher, &policy, std::io::stdin().lock(), &mut out)
}

#[cfg(test)]
#[path = "paired_tests.rs"]
mod tests;
