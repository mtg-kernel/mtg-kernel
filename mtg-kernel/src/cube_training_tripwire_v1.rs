//! Signed A2.5 training tripwire over the completed census-b summary.

use super::{
    invalid, TrainingDriverError, TripwireFiring, TripwireRule, TRIPWIRE_TAIL_MERGE_GAMES,
    TRIPWIRE_WINDOW_GAMES,
};
use crate::cube_b_census_v1::stop_kind;
use crate::cube_draft_v1::GameEnd;
use crate::cube_pod_runner_v1::{is_sha256_hex, PodPins, PodRecord};
use crate::cube_read_plan_v1::sha256_hex;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const MIN_GAMES: u64 = 5;
const ELIGIBLE_SUMMARY_SCHEMA: &str = "mtg-kernel-census-b-eligible/v2";

#[derive(Debug, Clone, Copy)]
struct Rate {
    games: u64,
    total: u64,
}

impl Rate {
    fn exceeded_by(self, games: u64, total: u64, stop_kind_margin: bool) -> bool {
        if total == 0 {
            return false;
        }
        // A window has at most 2499 games. Integers preserve the strict comparison at equality.
        let observed = u128::from(games) * u128::from(self.total);
        let baseline = u128::from(self.games) * u128::from(total);
        observed > 2 * baseline
            && (!stop_kind_margin
                || observed * 1000 > baseline * 1000 + u128::from(self.total) * u128::from(total))
    }

    fn threshold_bits(self, stop_kind_margin: bool) -> u64 {
        let rate = self.games as f64 / self.total as f64;
        if stop_kind_margin {
            (2.0 * rate).max(rate + 0.001).to_bits()
        } else {
            (2.0 * rate).to_bits()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CensusBaselinePin {
    pub run: String,
    pub summary_sha256: String,
    pub manifest_sha256: String,
    pub build_sha256: String,
    pub fence_sha256: String,
    pub authorization_sha256: String,
}

/// Round 23 (audit #8): census rates already read and verified by a plan, so
/// the driver's open uses them instead of reopening the census files.
#[derive(Debug, Clone)]
pub struct CensusEvidence {
    pub(super) rates: CensusRates,
    /// Round 24 finding 3: the complete census pin the rates were verified for.
    pub(super) pin: CensusBaselinePin,
}

/// Local files used to authenticate a full-mode census baseline.
#[derive(Debug, Clone)]
pub struct CensusBaselineFiles {
    pub summary: PathBuf,
    /// JSON with run, summary_sha256, build_sha256, fence_sha256 and
    /// authorization_sha256 linking the three pinned files.
    pub manifest: PathBuf,
    pub authorization: PathBuf,
}

#[derive(Deserialize)]
struct CensusManifest {
    run: String,
    summary_sha256: String,
    build_sha256: String,
    fence_sha256: String,
    authorization_sha256: String,
}

fn pinned_bytes(path: &Path, pin: &str, artifact: &str) -> Result<Vec<u8>, TrainingDriverError> {
    // PR4 round B3 (Neon finding 1): by its own metadata first; a link, a
    // folder or a FIFO is refused before any open.
    let bytes = super::read_regular_file_v1(path)?;
    if sha256_hex(&bytes) != pin {
        return Err(invalid(format!(
            "census-b {artifact} digest differs from its pin"
        )));
    }
    Ok(bytes)
}

/// D11.2 Gate 2 item 2: the confirming census's 15 drafted blocks.
pub const M5_CENSUS_DRAFTED_BLOCKS: u64 = 15;
/// D11.2 Gate 2 item 2: 200,004 drafted games.
pub const M5_CENSUS_DRAFTED_GAMES: u64 = 200_004;
pub const CENSUS_ELIGIBLE_SCHEMA_V2: &str = ELIGIBLE_SUMMARY_SCHEMA;

/// A caller's check over each census file's pinned bytes, run on the single read.
pub type CensusInspect<'a> = dyn FnMut(&str, &[u8]) -> Result<(), TrainingDriverError> + 'a;

impl CensusBaselinePin {
    /// Validate the declared census inputs without opening or mutating a run.
    pub fn verify_files(&self, files: &CensusBaselineFiles) -> Result<(), TrainingDriverError> {
        self.load(files).map(drop)
    }

    /// D11.2 Gate 2 and item 5, for M5 training and M5 read admission alike: the
    /// pin names a confirming drafted census (`census-b-r<k>`) of this build record
    /// and fence, and its pinned summary covers all 200,004 drafted games with
    /// eligible denominators. A dealt, partial or earlier-build census is refused.
    ///
    /// Each census file is read once; `inspect` sees exactly the pinned bytes
    /// that are checked, so a caller's own check (such as M5's host-text rule)
    /// covers the same bytes.
    pub fn verify_m5(
        &self,
        files: &CensusBaselineFiles,
        build_record_sha256: &str,
        fence_sha256: &str,
        inspect: &mut CensusInspect<'_>,
    ) -> Result<CensusEvidence, TrainingDriverError> {
        let confirming = self
            .run
            .strip_prefix("census-b-r")
            .is_some_and(|k| !k.starts_with('0') && k.parse::<u64>().is_ok_and(|k| k > 0));
        if !confirming {
            return Err(invalid(
                "an M5 baseline must be a confirming census-b-r<k> run",
            ));
        }
        if self.build_sha256 != build_record_sha256 || self.fence_sha256 != fence_sha256 {
            return Err(invalid(
                "the census baseline is stale: its build record or fence differs",
            ));
        }
        let (rates, (games, eligible_v2)) = self.load_inspected(files, inspect)?;
        if games != M5_CENSUS_DRAFTED_GAMES || !eligible_v2 {
            return Err(invalid(
                "the census summary is incomplete: it needs all 200,004 drafted games and eligible counts",
            ));
        }
        Ok(CensusEvidence {
            rates,
            pin: self.clone(),
        })
    }

    pub(super) fn matches(&self, pins: &PodPins) -> bool {
        pins.binary.as_deref() == Some(&self.build_sha256)
            && pins.fence_record.as_deref() == Some(&self.fence_sha256)
    }

    pub(super) fn load(
        &self,
        files: &CensusBaselineFiles,
    ) -> Result<CensusRates, TrainingDriverError> {
        self.load_inspected(files, &mut |_, _| Ok(()))
            .map(|(rates, _)| rates)
    }

    /// Reads each census file once, checks it against its pin, hands those bytes
    /// to `inspect`, and returns the rates with the summary's game count and
    /// whether it carries eligible v2 denominators.
    fn load_inspected(
        &self,
        files: &CensusBaselineFiles,
        inspect: &mut CensusInspect<'_>,
    ) -> Result<(CensusRates, (u64, bool)), TrainingDriverError> {
        let valid_run = self.run == "census-b"
            || self
                .run
                .strip_prefix("census-b-r")
                .is_some_and(|n| n.parse::<u64>().is_ok_and(|n| n > 0));
        if !valid_run
            || [
                &self.summary_sha256,
                &self.manifest_sha256,
                &self.build_sha256,
                &self.fence_sha256,
                &self.authorization_sha256,
            ]
            .into_iter()
            .any(|pin| !is_sha256_hex(pin))
        {
            return Err(invalid("invalid census-b baseline pins"));
        }
        let bytes = pinned_bytes(&files.summary, &self.summary_sha256, "summary")?;
        inspect("census summary", &bytes)?;
        let manifest = pinned_bytes(&files.manifest, &self.manifest_sha256, "manifest")?;
        inspect("census manifest", &manifest)?;
        let authorization = pinned_bytes(
            &files.authorization,
            &self.authorization_sha256,
            "authorization",
        )?;
        inspect("census authorization", &authorization)?;
        // Refinements 5 and 6: the one strict reader.
        let manifest: CensusManifest = super::strict_from_slice(&manifest)?;
        if manifest.run != self.run
            || manifest.summary_sha256 != self.summary_sha256
            || manifest.build_sha256 != self.build_sha256
            || manifest.fence_sha256 != self.fence_sha256
            || manifest.authorization_sha256 != self.authorization_sha256
        {
            return Err(invalid(
                "census-b manifest does not bind the summary and its authorization",
            ));
        }
        let summary: CensusSummary = super::strict_from_slice(&bytes)?;
        let shape = (
            summary.games,
            summary
                .tripwire
                .as_ref()
                .is_some_and(|eligible| eligible.schema == CENSUS_ELIGIBLE_SCHEMA_V2),
        );
        Ok((CensusRates::from_summary(summary)?, shape))
    }
}

#[derive(Deserialize)]
struct CensusSummary {
    games: u64,
    completed: u64,
    halted: u64,
    order_errors: Vec<Value>,
    stop_kind_mismatches: Vec<Value>,
    stop_kinds: Vec<CensusStop>,
    cards: Vec<CensusCard>,
    #[serde(default)]
    tripwire: Option<CensusEligible>,
}

#[derive(Deserialize)]
struct CensusStop {
    stop_kind: String,
    games: u64,
}

#[derive(Deserialize)]
struct CensusCard {
    card: u16,
    games_present: u64,
    charged: u64,
}

#[derive(Deserialize)]
struct CensusEligible {
    schema: String,
    games: u64,
    cards: Vec<CensusCard>,
}

#[derive(Debug, Clone)]
pub(super) struct CensusRates {
    stop_kinds: BTreeMap<String, Rate>,
    cards: BTreeMap<u16, Rate>,
}

fn excluded_slot(kind: &str) -> bool {
    kind.starts_with("process dies:") || matches!(kind, "lost" | "unrun")
}

impl CensusRates {
    fn from_summary(summary: CensusSummary) -> Result<Self, TrainingDriverError> {
        if summary.completed.checked_add(summary.halted) != Some(summary.games)
            || !summary.order_errors.is_empty()
            || !summary.stop_kind_mismatches.is_empty()
        {
            return Err(invalid(
                "census-b summary contains inconsistent games or checks",
            ));
        }
        let mut all_stops = BTreeMap::new();
        let mut halted = 0u64;
        let mut excluded = 0u64;
        for row in summary.stop_kinds {
            if row.stop_kind.is_empty()
                || row.games == 0
                || all_stops.insert(row.stop_kind.clone(), row.games).is_some()
            {
                return Err(invalid("invalid or duplicate census-b stop kind"));
            }
            halted = halted
                .checked_add(row.games)
                .ok_or_else(|| invalid("census-b halt count overflow"))?;
            if excluded_slot(&row.stop_kind) {
                excluded = excluded
                    .checked_add(row.games)
                    .ok_or_else(|| invalid("census-b excluded count overflow"))?;
            }
        }
        if halted != summary.halted || excluded >= summary.games {
            return Err(invalid(
                "census-b stop total or eligible denominator is invalid",
            ));
        }
        let total = summary.games - excluded;
        let card_rows = match summary.tripwire {
            Some(rates) if rates.schema == ELIGIBLE_SUMMARY_SCHEMA && rates.games == total => {
                rates.cards
            }
            None if excluded == 0 => summary.cards,
            _ => return Err(invalid("census-b summary lacks eligible card denominators")),
        };
        let mut cards = BTreeMap::new();
        for row in card_rows {
            // Count-only zero baselines also cover cards never present in the census.
            if row.games_present == 0
                || row.games_present > total
                || row.charged > total
                || cards
                    .insert(
                        row.card,
                        Rate {
                            games: row.charged,
                            total: row.games_present,
                        },
                    )
                    .is_some()
            {
                return Err(invalid("invalid or duplicate census-b card rate"));
            }
        }
        let stop_kinds = all_stops
            .into_iter()
            .filter(|(kind, _)| !excluded_slot(kind))
            .map(|(kind, games)| (kind, Rate { games, total }))
            .collect();
        Ok(Self { stop_kinds, cards })
    }
}

#[derive(Debug, Clone, Default)]
struct Window {
    games: u64,
    stop_games: BTreeMap<String, u64>,
    card_games: BTreeMap<u16, u64>,
    card_denominator: BTreeMap<u16, u64>,
}

#[derive(Debug, Clone)]
pub(super) struct TripwireTracker {
    window_sizes: Vec<u64>,
    closed_games: u64,
    closed_windows: usize,
    open: Window,
    pub(super) firing: Option<TripwireFiring>,
}

pub(super) fn tripwire_window_sizes(games: u64) -> Vec<u64> {
    let windows = games / TRIPWIRE_WINDOW_GAMES;
    let tail = games % TRIPWIRE_WINDOW_GAMES;
    let mut sizes = vec![TRIPWIRE_WINDOW_GAMES; windows as usize];
    if tail > 0 {
        match sizes.last_mut() {
            Some(last) if tail < TRIPWIRE_TAIL_MERGE_GAMES => *last += tail,
            _ => sizes.push(tail),
        }
    }
    sizes
}

#[derive(Deserialize)]
struct ReplayAttempt {
    end: GameEnd,
    halted: bool,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    last_action_source: Option<u16>,
}

impl TripwireTracker {
    pub(super) fn new(window_sizes: Vec<u64>) -> Self {
        Self {
            window_sizes,
            closed_games: 0,
            closed_windows: 0,
            open: Window::default(),
            firing: None,
        }
    }

    pub(super) fn games(&self) -> u64 {
        self.closed_games + self.open.games
    }

    fn record(&self, rule: TripwireRule, games: u64, denominator: u64) -> TripwireFiring {
        TripwireFiring {
            window: Some(self.closed_windows as u64),
            rule,
            games,
            denominator,
            observed_rate_bits: (denominator != 0)
                .then(|| (games as f64 / denominator as f64).to_bits()),
        }
    }

    fn firing(&self, baseline: &CensusRates, closed: bool) -> Option<TripwireFiring> {
        for (kind, &games) in &self.open.stop_games {
            let total = self.open.games;
            let threshold = baseline.stop_kinds.get(kind);
            if games >= MIN_GAMES
                && match threshold {
                    None => true,
                    Some(rate) => closed && rate.exceeded_by(games, total, true),
                }
            {
                return Some(self.record(
                    TripwireRule::StopKind {
                        stop_kind: kind.clone(),
                        min_games: MIN_GAMES,
                        rate_threshold_bits: threshold.map(|rate| rate.threshold_bits(true)),
                    },
                    games,
                    total,
                ));
            }
        }
        for (&card, &games) in &self.open.card_games {
            let total = self.open.card_denominator.get(&card).copied().unwrap_or(0);
            let threshold = baseline.cards.get(&card).filter(|rate| rate.games != 0);
            if games >= MIN_GAMES
                && match threshold {
                    None => true,
                    Some(rate) => closed && rate.exceeded_by(games, total, false),
                }
            {
                return Some(self.record(
                    TripwireRule::Card {
                        card,
                        min_games: MIN_GAMES,
                        rate_threshold_bits: threshold.map(|rate| rate.threshold_bits(false)),
                    },
                    games,
                    total,
                ));
            }
        }
        None
    }

    fn add_game<'a>(
        &mut self,
        cards: impl IntoIterator<Item = u16>,
        halted: impl IntoIterator<Item = (&'a GameEnd, Option<u16>)>,
        baseline: Option<&CensusRates>,
    ) {
        self.open.games += 1;
        let closed = self.window_sizes.get(self.closed_windows) == Some(&self.open.games);
        if let Some(baseline) = baseline {
            let mut kinds = BTreeSet::new();
            let mut sources = BTreeSet::new();
            for (end, source) in halted {
                if let Some(kind) = stop_kind(end) {
                    kinds.insert(kind);
                    if !matches!(end, GameEnd::Panic { .. }) {
                        sources.extend(source);
                    }
                }
            }
            for kind in kinds {
                *self.open.stop_games.entry(kind).or_default() += 1;
            }
            for card in sources {
                *self.open.card_games.entry(card).or_default() += 1;
            }
            for card in cards.into_iter().collect::<BTreeSet<_>>() {
                *self.open.card_denominator.entry(card).or_default() += 1;
            }
            if self.firing.is_none() {
                self.firing = self.firing(baseline, closed);
            }
        }
        if closed {
            self.closed_windows += 1;
            self.closed_games += std::mem::take(&mut self.open).games;
        }
    }

    pub(super) fn add_pod(&mut self, pod: &PodRecord, baseline: Option<&CensusRates>) {
        for game in &pod.games {
            let cards = game
                .decks
                .iter()
                .flat_map(|&id| pod.decks[id as usize].cards.iter().copied());
            let halts = game
                .attempts
                .iter()
                .filter(|attempt| attempt.halted)
                .map(|attempt| (&attempt.end, attempt.last_action_source));
            self.add_game(cards, halts, baseline);
        }
    }

    pub(super) fn add_pod_json(
        &mut self,
        pod: Value,
        baseline: Option<&CensusRates>,
    ) -> Result<(), TrainingDriverError> {
        #[derive(Deserialize)]
        struct Deck {
            cards: Vec<u16>,
        }
        #[derive(Deserialize)]
        struct Game {
            decks: [usize; 2],
            attempts: Vec<ReplayAttempt>,
        }
        #[derive(Deserialize)]
        struct ReplayPod {
            schema: String,
            decks: Vec<Deck>,
            games: Vec<Game>,
        }

        let mut pod: ReplayPod = serde_json::from_value(pod)?;
        if (pod.schema != crate::cube_pod_runner_v1::POD_RECORD_SCHEMA
            && pod.schema != crate::cube_pod_runner_v1::POD_RECORD_SCHEMA_V3)
            || pod.games.len() != crate::cube_pod_runner_v1::TRAINING_POD_GAMES
        {
            return Err(invalid(
                "published pod schema or training game count differs",
            ));
        }
        // #1161 finding 5: a v3 pod's ends through the one reduction, so a
        // rebuilt tracker reads the live tracker's stop kinds.
        if pod.schema == crate::cube_pod_runner_v1::POD_RECORD_SCHEMA_V3 {
            for attempt in pod
                .games
                .iter_mut()
                .flat_map(|game| game.attempts.iter_mut())
            {
                attempt.end = super::host_free_end_v1(&attempt.end);
            }
        }
        for game in pod.games {
            let [a, b] = game.decks;
            let decks = [pod.decks.get(a), pod.decks.get(b)];
            let [Some(a), Some(b)] = decks else {
                return Err(invalid("game names a missing deck"));
            };
            if game.attempts.is_empty()
                || game
                    .attempts
                    .iter()
                    .any(|attempt| attempt.halted == matches!(attempt.end, GameEnd::Natural { .. }))
            {
                return Err(invalid("game has missing or inconsistent attempt records"));
            }
            self.add_game(
                a.cards.iter().chain(&b.cards).copied(),
                game.attempts
                    .iter()
                    .filter(|attempt| attempt.halted)
                    .map(|attempt| (&attempt.end, attempt.last_action_source)),
                baseline,
            );
        }
        Ok(())
    }
}

/// An M5 read's Full-mode A2.5 window (D0.17 "Reads, each with its own pinned
/// mode"; M5 rulings, 2026-12-08 02:11Z item 4). A read is one window of its
/// planned games in logical order, decided after the execution's games end,
/// with the training update's own tracker: a count rule fires at the game
/// where its count is met, and a rate rule only when the window closes, on the
/// read's last planned game. Ends are reduced with [`super::host_free_end_v1`]
/// first, so a read's stop kinds are the v3 census kinds. No game is cancelled
/// early; a firing voids the read.
#[derive(Debug, Clone)]
pub struct ReadWindow {
    tracker: TripwireTracker,
    rates: CensusRates,
    planned: u64,
    /// The logical game (zero-based, within the read) whose addition fired.
    firing_game: Option<u64>,
}

/// A read window's firing: the training rule record and the logical game of
/// the read at which it fired.
#[derive(Debug, Clone)]
pub struct ReadFiring {
    pub game: u64,
    pub firing: TripwireFiring,
}

impl ReadWindow {
    /// A Full-mode window of `planned_games` games against the verified census.
    pub fn full(
        evidence: &CensusEvidence,
        planned_games: u64,
    ) -> Result<Self, TrainingDriverError> {
        if planned_games == 0 {
            return Err(invalid("a read window plans at least one game"));
        }
        Ok(Self {
            tracker: TripwireTracker::new(vec![planned_games]),
            rates: evidence.rates.clone(),
            planned: planned_games,
            firing_game: None,
        })
    }

    /// The games added so far.
    pub fn games(&self) -> u64 {
        self.tracker.games()
    }

    /// The read's planned games: the window's size.
    pub fn planned(&self) -> u64 {
        self.planned
    }

    /// Adds every game of a read pod record read back from its bytes (its
    /// decks' cards and its attempts' ends, halts and sources), as
    /// [`TripwireTracker::add_pod_json`] does for a published training pod.
    pub fn add_pod_json(&mut self, pod: &Value) -> Result<(), TrainingDriverError> {
        #[derive(Deserialize)]
        struct Deck {
            cards: Vec<u16>,
        }
        #[derive(Deserialize)]
        struct Game {
            decks: [usize; 2],
            attempts: Vec<ReplayAttempt>,
        }
        #[derive(Deserialize)]
        struct ReadPod {
            schema: String,
            decks: Vec<Deck>,
            games: Vec<Game>,
        }
        let pod: ReadPod = serde_json::from_value(pod.clone())?;
        if pod.schema != crate::cube_pod_runner_v1::POD_RECORD_SCHEMA_V3 {
            return Err(invalid("an M5 read window takes v3 pod records only"));
        }
        for game in pod.games {
            let [a, b] = game.decks;
            let (Some(a), Some(b)) = (pod.decks.get(a), pod.decks.get(b)) else {
                return Err(invalid("a read game names a missing deck"));
            };
            if game.attempts.is_empty()
                || game
                    .attempts
                    .iter()
                    .any(|attempt| attempt.halted == matches!(attempt.end, GameEnd::Natural { .. }))
            {
                return Err(invalid(
                    "a read game has missing or inconsistent attempt records",
                ));
            }
            self.add_game(
                a.cards.iter().chain(&b.cards).copied(),
                game.attempts
                    .iter()
                    .filter(|attempt| attempt.halted)
                    .map(|attempt| (&attempt.end, attempt.last_action_source)),
            )?;
        }
        Ok(())
    }

    /// Adds the next game in logical order: the cards of both its decks, and
    /// each halted attempt's end and source card.
    pub fn add_game<'a>(
        &mut self,
        cards: impl IntoIterator<Item = u16>,
        halted: impl IntoIterator<Item = (&'a GameEnd, Option<u16>)>,
    ) -> Result<(), TrainingDriverError> {
        if self.tracker.games() >= self.planned {
            return Err(invalid("a read window takes no game beyond its plan"));
        }
        let reduced: Vec<(GameEnd, Option<u16>)> = halted
            .into_iter()
            .map(|(end, source)| (super::host_free_end_v1(end), source))
            .collect();
        let fired = self.tracker.firing.is_some();
        self.tracker.add_game(
            cards,
            reduced.iter().map(|(end, source)| (end, *source)),
            Some(&self.rates),
        );
        if !fired && self.tracker.firing.is_some() {
            self.firing_game = Some(self.tracker.games() - 1);
        }
        Ok(())
    }

    /// Adds every game of a read pod record, in its order.
    pub fn add_pod(&mut self, pod: &PodRecord) -> Result<(), TrainingDriverError> {
        for game in &pod.games {
            let mut cards = Vec::new();
            for &deck in &game.decks {
                let deck = pod
                    .decks
                    .get(deck as usize)
                    .ok_or_else(|| invalid("a read game names a missing deck"))?;
                cards.extend(deck.cards.iter().copied());
            }
            self.add_game(
                cards,
                game.attempts
                    .iter()
                    .filter(|attempt| attempt.halted)
                    .map(|attempt| (&attempt.end, attempt.last_action_source)),
            )?;
        }
        Ok(())
    }

    /// Unit tests across the crate: a Full-mode window against fixture stop-kind
    /// rates `(kind, games, total)`, without census files.
    #[cfg(test)]
    pub(crate) fn for_test(planned_games: u64, stop_kinds: &[(&str, u64, u64)]) -> Self {
        Self {
            tracker: TripwireTracker::new(vec![planned_games]),
            rates: CensusRates {
                stop_kinds: stop_kinds
                    .iter()
                    .map(|&(kind, games, total)| (kind.to_owned(), Rate { games, total }))
                    .collect(),
                cards: BTreeMap::new(),
            },
            planned: planned_games,
            firing_game: None,
        }
    }

    /// The first firing, if any, with the logical game it fired at.
    pub fn firing(&self) -> Option<ReadFiring> {
        let firing = self.tracker.firing.clone()?;
        Some(ReadFiring {
            game: self.firing_game?,
            firing,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn baseline() -> CensusRates {
        CensusRates::from_summary(
            serde_json::from_value(json!({
                "games": 2000, "completed": 1794, "halted": 206,
                "order_errors": [], "stop_kind_mismatches": [],
                "stop_kinds": [
                    {"stop_kind": "known", "games": 5},
                    {"stop_kind": "rare", "games": 1},
                    {"stop_kind": "driver_decision_cap", "games": 200}
                ],
                "cards": [
                    {"card": 1, "games_present": 200, "charged": 10},
                    {"card": 2, "games_present": 100, "charged": 0}
                ]
            }))
            .unwrap(),
        )
        .unwrap()
    }

    fn terminal(reason: &str) -> GameEnd {
        GameEnd::Terminal {
            code: "halt".into(),
            classification: "engine_halted".into(),
            reason: reason.into(),
        }
    }

    fn add(
        tracker: &mut TripwireTracker,
        baseline: Option<&CensusRates>,
        games: u64,
        halt_games: u64,
        end: &GameEnd,
        source: Option<u16>,
        cards: &[u16],
    ) {
        for i in 0..games {
            // Repeat a halted attempt in the same game to exercise per-game deduplication.
            let attempts = (i < halt_games).then_some([(end, source); 2]);
            tracker.add_game(
                cards.iter().copied(),
                attempts.into_iter().flatten(),
                baseline,
            );
        }
    }

    #[test]
    fn panic_has_a_stop_kind_but_charges_no_card() {
        let mut tracker = TripwireTracker::new(vec![2000]);
        let baseline = baseline();
        let panic = GameEnd::Panic {
            message: "fixture".into(),
        };
        add(&mut tracker, Some(&baseline), 3, 3, &panic, Some(2), &[2]);
        add(
            &mut tracker,
            Some(&baseline),
            2,
            2,
            &GameEnd::DecisionCap,
            Some(2),
            &[2],
        );
        assert_eq!(tracker.open.stop_games["panic: fixture"], 3);
        assert_eq!(tracker.open.card_games[&2], 2);
        assert!(tracker.firing.is_none());
    }

    #[test]
    fn known_stop_requires_five_and_strictly_exceeds_both_thresholds_at_close() {
        let rates = baseline();
        for (size, halts, expected) in [(100, 4, false), (2000, 10, false), (2000, 11, true)] {
            let mut tracker = TripwireTracker::new(vec![size]);
            add(
                &mut tracker,
                Some(&rates),
                size - 1,
                halts,
                &terminal("known"),
                None,
                &[],
            );
            assert!(tracker.firing.is_none());
            add(
                &mut tracker,
                Some(&rates),
                1,
                0,
                &terminal("known"),
                None,
                &[],
            );
            assert_eq!(tracker.firing.is_some(), expected);
        }
        let rare = rates.stop_kinds["rare"];
        assert!(!rare.exceeded_by(3, 2000, true)); // Exactly 0.05% + 0.1 percentage points.
        assert!(rare.exceeded_by(4, 2000, true));
    }

    #[test]
    fn unseen_stop_counts_games_once_and_normalizes_sources() {
        let rates = baseline();
        let mut tracker = TripwireTracker::new(vec![2000]);
        add(
            &mut tracker,
            Some(&rates),
            4,
            4,
            &terminal("new:source:12"),
            None,
            &[],
        );
        assert!(tracker.firing.is_none());
        add(
            &mut tracker,
            Some(&rates),
            1,
            1,
            &terminal("new:source:27"),
            None,
            &[],
        );
        let firing = tracker.firing.unwrap();
        assert_eq!(firing.games, 5);
        assert_eq!(
            firing.rule,
            TripwireRule::StopKind {
                stop_kind: "new:source:*".into(),
                min_games: 5,
                rate_threshold_bits: None,
            }
        );
    }

    #[test]
    fn card_rate_uses_games_present_and_needs_five_charges() {
        let rates = baseline();
        for (halts, expected) in [(4, false), (5, false), (6, true)] {
            // 50 games have the card, 100 games count in the stop-kind denominator.
            let mut tracker = TripwireTracker::new(vec![100]);
            add(
                &mut tracker,
                Some(&rates),
                50,
                halts,
                &GameEnd::DecisionCap,
                Some(1),
                &[1, 1],
            );
            assert!(tracker.firing.is_none());
            add(
                &mut tracker,
                Some(&rates),
                50,
                0,
                &GameEnd::DecisionCap,
                None,
                &[],
            );
            assert_eq!(tracker.firing.is_some(), expected);
            if let Some(firing) = tracker.firing {
                assert!(matches!(firing.rule, TripwireRule::Card { card: 1, .. }));
                assert_eq!((firing.games, firing.denominator), (6, 50));
            }
        }
        let mut tracker = TripwireTracker::new(vec![100]);
        add(
            &mut tracker,
            Some(&rates),
            20,
            4,
            &GameEnd::DecisionCap,
            Some(1),
            &[1],
        );
        add(
            &mut tracker,
            Some(&rates),
            80,
            0,
            &GameEnd::DecisionCap,
            None,
            &[],
        );
        assert!(tracker.firing.is_none()); // A rate above the threshold still needs five charges.
    }

    #[test]
    fn zero_and_absent_card_baselines_fire_at_five_with_any_rate() {
        let rates = baseline();
        for card in [2, 3] {
            let mut tracker = TripwireTracker::new(vec![2000]);
            add(
                &mut tracker,
                Some(&rates),
                4,
                4,
                &GameEnd::DecisionCap,
                Some(card),
                &[],
            );
            assert!(tracker.firing.is_none());
            add(
                &mut tracker,
                Some(&rates),
                1,
                1,
                &GameEnd::DecisionCap,
                None,
                &[],
            );
            assert!(tracker.firing.is_none());
            add(
                &mut tracker,
                Some(&rates),
                1,
                1,
                &GameEnd::DecisionCap,
                Some(card),
                &[],
            );
            let firing = tracker.firing.unwrap();
            assert_eq!(firing.games, 5);
            assert_eq!(firing.denominator, 0);
            assert_eq!(
                firing.rule,
                TripwireRule::Card {
                    card,
                    min_games: 5,
                    rate_threshold_bits: None
                }
            );
        }
    }

    #[test]
    fn windows_are_disjoint_and_only_tails_under_500_merge() {
        let rates = baseline();
        let end = terminal("unseen");
        for (total, sizes, fires) in [(2499, vec![2499], true), (2500, vec![2000, 500], false)] {
            assert_eq!(tripwire_window_sizes(total), sizes);
            let mut tracker = TripwireTracker::new(sizes);
            add(&mut tracker, Some(&rates), 1996, 0, &end, None, &[]);
            add(&mut tracker, Some(&rates), 5, 5, &end, None, &[]);
            assert_eq!(tracker.firing.is_some(), fires);
        }
        assert_eq!(tripwire_window_sizes(4000), [2000, 2000]);
        assert_eq!(tripwire_window_sizes(1), [1]);
    }

    #[test]
    fn q9_ignores_the_ordinary_halt_and_card_rates() {
        let mut tracker = TripwireTracker::new(vec![2000]);
        add(
            &mut tracker,
            None,
            2000,
            100,
            &terminal("unseen"),
            Some(2),
            &[2],
        );
        assert_eq!(tracker.games(), 2000);
        assert!(tracker.firing.is_none());
    }

    #[test]
    fn pinned_r1_summary_reproduces_stop_and_card_denominators() {
        let bytes = include_bytes!("../tests/fixtures/cube_v1/census-b-r1-summary.json");
        assert_eq!(
            sha256_hex(bytes),
            "f624a5c0edb87fadf988aba6f7d3800777aeb9a5778729bea469f5bd705425dd"
        );
        let summary: CensusSummary = serde_json::from_slice(bytes).unwrap();
        assert!(summary.tripwire.is_none());
        assert_eq!((summary.completed, summary.halted), (199_632, 372));
        let rates = CensusRates::from_summary(summary).unwrap();
        assert_eq!(rates.stop_kinds.len(), 8);
        assert!(rates.stop_kinds.values().all(|rate| rate.total == 200_004));
        let ranked_stop = rates.stop_kinds["engine_halted:InvalidEffectContinuation:source:*"];
        assert_eq!(ranked_stop.games, 255);
        assert_eq!(rates.cards.len(), 530);
        let card = rates.cards[&1584];
        assert_eq!((card.games, card.total), (87, 20_153));
    }

    #[test]
    fn summary_uses_eligible_rates_and_checks_denominators() {
        let mut summary = json!({
            "games": 105, "completed": 98, "halted": 7,
            "order_errors": [], "stop_kind_mismatches": [],
            "stop_kinds": [
                {"stop_kind": "hang", "games": 1},
                {"stop_kind": "ordinary", "games": 1},
                {"stop_kind": "process dies: exit 1", "games": 1},
                {"stop_kind": "lost", "games": 2},
                {"stop_kind": "unrun", "games": 2}
            ],
            "cards": [{"card": 1, "games_present": 60, "charged": 1}],
        });
        let parse = |value| CensusRates::from_summary(serde_json::from_value(value).unwrap());
        assert!(parse(summary.clone()).is_err());
        summary["tripwire"] = json!({
            "schema": ELIGIBLE_SUMMARY_SCHEMA,
            "games": 100,
            "cards": [{"card": 1, "games_present": 55, "charged": 1}]
        });
        let rates = parse(summary.clone()).unwrap();
        assert_eq!(rates.stop_kinds["ordinary"].total, 100);
        assert_eq!(rates.stop_kinds["hang"].total, 100);
        assert_eq!(rates.stop_kinds.len(), 2);
        assert_eq!(rates.cards[&1].total, 55);
        summary["tripwire"]["games"] = json!(105);
        assert!(parse(summary.clone()).is_err());
        summary["tripwire"]["games"] = json!(100);
        summary["tripwire"]["schema"] = json!("unknown");
        assert!(parse(summary).is_err());
    }
    #[test]
    fn rebuild_refuses_pods_without_game_data_even_in_q9() {
        let mut tracker = TripwireTracker::new(vec![2000]);
        let schema = crate::cube_pod_runner_v1::POD_RECORD_SCHEMA;
        assert!(tracker
            .add_pod_json(json!({"schema":schema,"decks":[]}), None)
            .is_err());
        let game =
            json!({"decks":[0,1],"attempts":[{"end":{"kind":"decision_cap"},"halted":true}]});
        let mut pod = json!({
            "schema":schema, "decks":[{"cards":[1]},{"cards":[2]}],
            "games": vec![game; crate::cube_pod_runner_v1::TRAINING_POD_GAMES]
        });
        assert!(tracker.add_pod_json(pod.clone(), None).is_err());
        for game in pod["games"].as_array_mut().unwrap() {
            game["attempts"][0]["last_action_source"] = Value::Null;
        }
        tracker.add_pod_json(pod, None).unwrap();
        assert_eq!(
            tracker.games(),
            crate::cube_pod_runner_v1::TRAINING_POD_GAMES as u64
        );
    }

    fn read_window(planned: u64) -> ReadWindow {
        let rates = baseline();
        ReadWindow {
            tracker: TripwireTracker::new(vec![planned]),
            rates,
            planned,
            firing_game: None,
        }
    }

    fn read_games(
        window: &mut ReadWindow,
        games: u64,
        halt_games: u64,
        end: &GameEnd,
        source: Option<u16>,
    ) {
        for i in 0..games {
            let halts = (i < halt_games).then_some((end, source));
            window.add_game([], halts).unwrap();
        }
    }

    #[test]
    fn a_read_window_fires_a_count_rule_at_the_game_that_meets_it() {
        // M5 rulings 2026-12-08 item 4: an unseen stop kind fires at its fifth
        // game, wherever that falls in the read; the read is not cut short.
        let mut window = read_window(1024);
        read_games(&mut window, 10, 0, &GameEnd::DecisionCap, None);
        read_games(&mut window, 5, 5, &terminal("unseen"), None);
        let firing = window.firing().unwrap();
        assert_eq!(firing.game, 14);
        assert_eq!(firing.firing.games, 5);
        read_games(&mut window, 1009, 0, &GameEnd::DecisionCap, None);
        assert_eq!(window.games(), 1024);
        assert_eq!(window.firing().unwrap().game, 14);
        assert!(window.add_game([], []).is_err());
    }

    #[test]
    fn a_read_window_decides_rate_rules_on_its_last_planned_game() {
        // A3: a rate rule closes with the window, so a firing can leave every
        // planned game observed. "known" has baseline 5/2000; 11 of 1,024
        // halted games exceed both thresholds only once the window closes.
        let mut window = read_window(1024);
        read_games(&mut window, 1023, 11, &terminal("known"), None);
        assert!(window.firing().is_none());
        read_games(&mut window, 1, 0, &terminal("known"), None);
        let firing = window.firing().unwrap();
        assert_eq!(firing.game, 1023);
        assert_eq!(window.games(), 1024);
        assert!(matches!(
            firing.firing.rule,
            TripwireRule::StopKind { ref stop_kind, rate_threshold_bits: Some(_), .. } if stop_kind == "known"
        ));
        // A window that never closes decides no rate rule.
        let mut short = read_window(1024);
        read_games(&mut short, 1000, 11, &terminal("known"), None);
        assert!(short.firing().is_none());
    }

    #[test]
    fn a_read_window_reduces_v3_ends_before_its_stop_kinds() {
        // #1161 ruling 5: every v3 panic is one kind, whatever its message.
        let mut window = read_window(1024);
        for message in ["at C:\\Users\\a.rs", "at /home/b.rs", "x", "y", "z"] {
            let panic = GameEnd::Panic {
                message: message.into(),
            };
            window.add_game([], [(&panic, None)]).unwrap();
        }
        let firing = window.firing().unwrap();
        assert_eq!(firing.game, 4);
        assert_eq!(
            firing.firing.rule,
            TripwireRule::StopKind {
                stop_kind: "panic: panic".into(),
                min_games: 5,
                rate_threshold_bits: None,
            }
        );
    }
}
