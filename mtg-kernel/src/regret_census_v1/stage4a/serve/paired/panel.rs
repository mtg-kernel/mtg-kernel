//! `s4a-paired-panel`: native games that measure paired-search rules.
//!
//! One seat plays the loaded policy with the entrant's search
//! ([`SearcherV1`]), the other seat plays a second policy and never searches.
//! The games are the Pauper ladder's: its eight decks in every ordered
//! pairing, seven-card hands kept, the engine's default rules. A deal is
//! played with the searching policy in either seat, and by every arm with the
//! same cards and the same policy draws, so two arms' games are equal up to
//! the first move their searches choose differently.
//!
//! One thing differs from the entrant: the search starts from the live
//! session instead of an exported view. It keeps the opponent's revealed hand
//! cards, and no position is without a view.

use super::*;
use crate::runtime_decks::RUNTIME_DECKS;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub(crate) const PAIRED_PANEL_MODE: &str = "s4a-paired-panel";
const PANEL_SCHEMA_V1: &str = "mtg-kernel-paired-panel/v1";
/// The panel as JSON ([`PanelV1`]).
const PANEL_ENV: &str = "PAIRED_PANEL";
/// The ladder's deck pool, in its order.
const POOL: [&str; 8] = [
    "Wildfire", "Rally", "Affinity", "Elves", "Spy", "Burn", "CawGates", "Faeries",
];
/// The training panels' game limits.
const MAX_PHYSICAL: u64 = 100_000;
const MAX_STEPS: u64 = 200_000;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ArmV1 {
    name: String,
    /// None plays the policy's own draws.
    rule: Option<RuleV1>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PanelV1 {
    /// Names the deals and every random stream.
    namespace: String,
    /// Scorer config of the policy in the other seat.
    opponent: String,
    arms: Vec<ArmV1>,
}

impl PanelV1 {
    fn validate(&self) -> Result<(), String> {
        let mut names: Vec<&str> = self.arms.iter().map(|a| a.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        if self.namespace.is_empty() || names.is_empty() || names.len() != self.arms.len() {
            return Err("a panel needs a namespace and arms with different names".into());
        }
        match self
            .arms
            .iter()
            .find(|a| a.rule.is_some_and(|r| !r.valid()))
        {
            Some(a) => Err(format!("arm {}: invalid search rule", a.name)),
            None => Ok(()),
        }
    }
}

/// One deal: the decks by seat (indices into [`RUNTIME_DECKS`]), the seed of
/// its shuffles and chance, and both seats' policy streams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DealV1 {
    decks: [usize; 2],
    seed: u64,
    streams: [u64; 2],
}

fn deal(namespace: &str, i: u64) -> DealV1 {
    let draw = |domain: &str| {
        let digest = Sha256::digest(format!("paired-panel-v1/{namespace}/{i}/{domain}"));
        u64::from_le_bytes(digest[..8].try_into().expect("eight bytes"))
    };
    let n = POOL.len() as u64;
    let deck = |k: u64| {
        let id = POOL[k as usize];
        let at = RUNTIME_DECKS.iter().position(|d| d.id == id);
        at.expect("a registered deck")
    };
    DealV1 {
        decks: [deck(i / n % n), deck(i % n)],
        seed: draw("deal"),
        streams: [draw("p0"), draw("p1")],
    }
}

fn open(deal: &DealV1, max_steps: u64) -> Result<Session, String> {
    Session::reset_with_explicit_decks_and_limits_flat_action_v3_environment_v2_with_starting_player_v1(
        1,
        deal.seed,
        MAX_PHYSICAL,
        max_steps,
        deal.decks.map(|k| RUNTIME_DECKS[k].id.to_string()),
        deal.decks.map(|k| RUNTIME_DECKS[k].card_ids.to_vec()),
        PlayerId(0),
    )
    .map_err(|e| format!("{e:?}"))
}

/// A search that chose another move: position in the game, the drawn move,
/// the played move, and what the fresh pairs gained and lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
struct ChangeV1(usize, u32, u32, i32, i32);

/// One game's record. Everything but the two times repeats exactly.
#[derive(Clone, Debug, PartialEq, Serialize)]
struct GameV1 {
    deal: u64,
    arm: String,
    /// The searching policy's seat.
    seat: u8,
    decks: [&'static str; 2],
    end: &'static str,
    actions: usize,
    actions_sha256: String,
    changes: Vec<ChangeV1>,
    /// Decisions by the stage their search ended in.
    stages: BTreeMap<String, u32>,
    faults: Vec<String>,
    spent: u64,
    worlds: u64,
    rollouts: u64,
    inference: u64,
    rejections: u64,
    nonnatural: u64,
    /// Most transitions one decision used.
    largest: u64,
    search_us: u64,
    slowest_us: u64,
}

struct TableV1 {
    ours: Policy,
    theirs: Policy,
    searcher: SearcherV1,
}

impl TableV1 {
    fn new(policy: &Policy, opponent: &Policy) -> Result<Self, String> {
        Ok(Self {
            ours: policy.fork_for_collection_v3()?,
            theirs: opponent.fork_for_collection_v3()?,
            searcher: SearcherV1::new(policy, RuleV1::SMALLEST)?,
        })
    }

    /// One game, and its moves.
    fn play(
        &mut self,
        namespace: &str,
        index: u64,
        seat: u8,
        arm: &ArmV1,
    ) -> Result<(GameV1, Vec<u32>), String> {
        let deal = deal(namespace, index);
        let mut s = open(&deal, MAX_STEPS)?;
        let focal = PlayerId(seat);
        let prior = DeckPrior::new(&[deal.decks[1 - usize::from(seat)]]);
        for p in [&mut self.ours, &mut self.theirs] {
            p.reset_sampling_v1(deal.streams);
        }
        if let Some(rule) = arm.rule {
            self.searcher.set_rule(rule)?;
        }
        let mut game = GameV1 {
            deal: index,
            arm: arm.name.clone(),
            seat,
            decks: deal.decks.map(|k| RUNTIME_DECKS[k].id),
            end: "",
            actions: 0,
            actions_sha256: String::new(),
            changes: Vec::new(),
            stages: BTreeMap::new(),
            faults: Vec::new(),
            spent: 0,
            worlds: 0,
            rollouts: 0,
            inference: 0,
            rejections: 0,
            nonnatural: 0,
            largest: 0,
            search_us: 0,
            slowest_us: 0,
        };
        let (mut meter, mut calls) = (Meter::new(u64::MAX), Counters::default());
        let defs = spy_defs();
        let mut actions = Vec::new();
        while let Some(d) = decision(&s) {
            let mine = acting(&d) == focal;
            let actor = if mine {
                &mut self.ours
            } else {
                &mut self.theirs
            };
            let raw = play::act(actor, &s, &d, &mut calls).map_err(|e| format!("{e:?}"))?;
            let mut chosen = raw;
            if mine && d.legal_action_count >= 2 && arm.rule.is_some() {
                let id = format!("{namespace}/{index}/p{seat}/{}", actions.len());
                chosen = self.think(&s, &prior, &id, raw, actions.len(), &mut game);
            }
            apply(&mut s, &d, chosen, &mut meter, focal, None, &defs)
                .map_err(|e| format!("{e:?}"))?;
            actions.push(chosen);
        }
        game.end = match play::terminal(&s, focal).ok_or("the game did not end")? {
            End::Natural { win: true, .. } => "win",
            End::Natural { draw: true, .. } => "draw",
            End::Natural { .. } => "loss",
            End::NonNatural => "nonnatural",
        };
        game.actions = actions.len();
        let mut digest = Sha256::new();
        for a in &actions {
            digest.update(a.to_le_bytes());
        }
        game.actions_sha256 = digest
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Ok((game, actions))
    }

    /// The move to play here. A search that faults leaves the drawn move, as
    /// the entrant does, and is counted.
    fn think(
        &mut self,
        s: &Session,
        prior: &DeckPrior,
        id: &str,
        raw: u32,
        at: usize,
        game: &mut GameV1,
    ) -> u32 {
        let (before, started) = (game.spent, Instant::now());
        let found = self.searcher.search_at(
            s,
            PlayerId(game.seat),
            prior,
            [String::new(), String::new()],
            id,
            raw,
            before,
        );
        let took = started.elapsed().as_micros() as u64;
        game.search_us += took;
        game.slowest_us = game.slowest_us.max(took);
        let (stage, pick) = match found {
            Ok(a) => {
                game.spent = a.spent;
                game.worlds += a.worlds;
                game.rollouts += a.rollouts;
                game.inference += a.inference;
                game.rejections += a.rejections;
                game.nonnatural += a.nonnatural;
                if a.pick != raw {
                    game.changes.push(ChangeV1(at, raw, a.pick, a.gain, a.loss));
                }
                (format!("{:?}", a.stage), a.pick)
            }
            Err((e, spent)) => {
                game.spent = spent;
                game.faults.push(format!("{at}: {e}"));
                ("Fault".into(), raw)
            }
        };
        game.largest = game.largest.max(game.spent - before);
        *game.stages.entry(stage).or_default() += 1;
        pick
    }
}

/// `source=<scorer config> mode=s4a-paired-panel first_game=<deal>
/// games=<deals> out=<new file>`, `PAIRED_PANEL` set. Writes a header line,
/// then one line per game: every deal, both seats, all arms.
pub(crate) fn run(cfg: &crate::regret_census_v1::CensusConfigV1) -> Result<(), String> {
    let panel: PanelV1 = serde_json::from_str(
        &std::env::var(PANEL_ENV).map_err(|_| format!("{PANEL_ENV} is required"))?,
    )
    .map_err(|e| format!("{PANEL_ENV}: {e}"))?;
    panel.validate()?;
    if cfg.workers != 1 || cfg.games == 0 {
        return Err("a panel process plays at least one deal with one worker".into());
    }
    let end = cfg.first_game.checked_add(cfg.games);
    let deals = cfg.first_game..end.ok_or("the last deal has no number")?;
    let (policy, named) = load(&cfg.source)?;
    let (opponent, other) = load(&panel.opponent)?;
    let mut table = TableV1::new(&policy, &opponent)?;
    let file = std::fs::File::create_new(&cfg.out).map_err(|e| format!("{}: {e}", cfg.out))?;
    let mut out = std::io::BufWriter::new(file);
    let head = json!({"schema": PANEL_SCHEMA_V1, "namespace": panel.namespace,
        "arms": panel.arms, "model": named, "opponent": other,
        "first_deal": cfg.first_game, "deals": cfg.games});
    send(&mut out, &head)?;
    for i in deals {
        for seat in 0..2 {
            for arm in &panel.arms {
                let (game, _) = table
                    .play(&panel.namespace, i, seat, arm)
                    .map_err(|e| format!("deal {i} seat {seat} arm {}: {e}", arm.name))?;
                let row = serde_json::to_value(&game).map_err(|e| e.to_string())?;
                send(&mut out, &row)?;
            }
        }
    }
    let file = out.into_inner().map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "panel_tests.rs"]
mod tests;
