//! Explicit by-name games from the pair dealer. Neither a file path nor a
//! marker found in that file can select this mode. Every reader needs both
//! independent file pins. The caller keeps the original deal unchanged.

use super::authorization_v1::Signed;
use super::{
    deck_from_sorted, derive_seed, played_line, seed, DealtEpisode, GameCaps, GameLine,
    ProcessDeath, SeedPart, SeedStream, A2_CAPS, CARD_DEFS,
};
use crate::cube_draft_v1::basic_land_ids;
use crate::cube_worker_liveness_v1::LIVENESS;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::io::{BufWriter, Write};
use std::ops::Range;

const DEALER: &str = "cube_deal_schedule/v1";
const STAMPED: &str = "cube_deal_schedule/v2";
const PROFILE: &str = "cube-hand/v2";
const ROW: &str = "cube_b_census_game/v3";
pub const MODE: &str = "dealt-v2";
pub const RUN: &str = "cube_b_census_run/v3";
/// How each game opens: hands and mulligans come before turn one, so that no
/// opening card counts as drawn in it. The v2 names are older records without
/// this field, and there the opening cards did count.
pub const OPENING: &str = "london-handoff/v1";
/// The signed hand profile and the decision that signs it. SHA-256, listed as
/// `hand-profile` and `hand-profile-signature` in
/// `tools/cube_v1/SURVEY_FORMATS.md`.
const HAND_PROFILE_SHA256: &str =
    "78e89d96791381c9b0737e6824f32e3533d1fa28b1f3b58cc1ff4432aa969296";
const HAND_DECISION_SHA256: &str =
    "2a4a106db58e0672e7f3bb8ccfb13bee3603f76a0fe9672c34ef7b197d24daf9";

// Order follows deal.py's standalone file, including its nested maps.
// Re-encoding both projections also rejects positional forms that serde's
// derived struct decoders would otherwise accept. No Value tree of the
// entire schedule is retained in each worker.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    schema: String,
    namespace: String,
    run: String,
    update_start: u64,
    update_end: u64,
    kernel_carddb_hash: String,
    constants: Constants,
    iterations: Vec<Iteration>,
    pool_sha256: String,
    constants_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cube_hand_profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hand_knowledge_by_name_v2: Option<bool>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Constants {
    deck_size: usize,
    colours_per_seat: usize,
    nonland_spells: usize,
    nonbasic_lands: usize,
    basic_split: String,
    pairs_per_update: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Iteration {
    episodes: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    episode: Episode,
    opponent: Opponent,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Opponent {
    kind: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Episode {
    id: String,
    seed: u64,
    starting_player: u8,
    learner_seat: u8,
    registered: [List; 2],
    selected: [List; 2],
    postboard: bool,
    max_physical_decisions: u64,
    max_policy_steps: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    hand_knowledge_by_name_v2: Option<bool>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct List {
    label: String,
    mainboard: Vec<u16>,
    sideboard: Vec<u16>,
}

struct HashWriter(Sha256);

impl Write for HashWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Wire {
    fn digest(&self, dealer: bool) -> Result<String, String> {
        let mut writer = BufWriter::new(HashWriter(Sha256::new()));
        if dealer {
            serde_json::to_writer_pretty(&mut writer, self).map_err(|e| e.to_string())?;
        } else {
            serde_json::to_writer(&mut writer, self).map_err(|e| e.to_string())?;
        }
        writer.write_all(b"\n").map_err(|e| e.to_string())?;
        let HashWriter(hash) = writer.into_inner().map_err(|e| e.to_string())?;
        Ok(format!("{:x}", hash.finalize()))
    }

    fn read(bytes: &[u8], expected: &str, dealer: &str) -> Result<Self, String> {
        if format!("{:x}", Sha256::digest(bytes)) != expected {
            return Err("changed census schedule bytes".into());
        }
        let mut wire: Self =
            serde_json::from_slice(bytes).map_err(|e| format!("census schedule: {e}"))?;
        if wire.schema != STAMPED
            || wire.cube_hand_profile.as_deref() != Some(PROFILE)
            || wire.hand_knowledge_by_name_v2 != Some(true)
            || wire
                .iterations
                .iter()
                .flat_map(|it| &it.episodes)
                .any(|game| game.episode.hand_knowledge_by_name_v2 != Some(true))
        {
            return Err("missing or mixed census hand profile".into());
        }
        if wire.digest(false)? != expected {
            return Err("expected the compact named v2 schedule".into());
        }
        // Undo only the writer's additions to check the original file
        // independently. This projection is never passed to the v1 reader.
        wire.schema = DEALER.into();
        wire.cube_hand_profile = None;
        wire.hand_knowledge_by_name_v2 = None;
        for game in wire.iterations.iter_mut().flat_map(|it| &mut it.episodes) {
            game.episode.hand_knowledge_by_name_v2 = None;
        }
        if wire.digest(true)? != dealer {
            return Err("census does not reproduce the pinned dealer bytes".into());
        }
        Ok(wire)
    }
}

fn hex_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Wire {
    fn validate(&self, card_db: &str, caps: &GameCaps) -> Result<(), String> {
        let c = &self.constants;
        if self.kernel_carddb_hash != card_db
            || self.namespace.trim().is_empty()
            || self.run.trim().is_empty()
            || !hex_digest(&self.pool_sha256)
            || !hex_digest(&self.constants_sha256)
            || self.iterations.is_empty()
            || self.update_end.checked_sub(self.update_start) != Some(self.iterations.len() as u64)
            || c.deck_size != 40
            || !(1..=5).contains(&c.colours_per_seat)
            || c.nonland_spells > 40
            || c.nonbasic_lands > 40 - c.nonland_spells
            || c.basic_split != "even_first_colour_extra"
            || c.pairs_per_update == 0
            || !c.pairs_per_update.is_multiple_of(2)
            || caps.max_physical_decisions != A2_CAPS.max_physical_decisions
            || caps.max_policy_steps != A2_CAPS.max_policy_steps
        {
            return Err("invalid census schedule metadata, constants or caps".into());
        }
        let basics = basic_land_ids().map_err(|e| e.to_string())?;
        let ns = &self.namespace;
        let run = &self.run;
        for (offset, it) in self.iterations.iter().enumerate() {
            let update = self.update_start + offset as u64;
            if c.pairs_per_update.checked_mul(2) != Some(it.episodes.len()) {
                return Err(format!("update {update}: incomplete pair schedule"));
            }
            for (slot, entry) in it.episodes.iter().enumerate() {
                let ep = &entry.episode;
                let seat = slot % 2;
                let id = format!(
                    "{}:{ns}/{}:{run}/u{update}/j{slot}/s{seat}",
                    ns.len(),
                    run.len()
                );
                let expected = seed(&[
                    SeedPart::Str(ns),
                    SeedPart::Str(run),
                    SeedPart::Int(update),
                    SeedPart::Int(slot as u64),
                ]);
                if ep.id != id
                    || ep.id.len() > 128
                    || ep.seed != expected
                    || ep.starting_player != 0
                    || ep.learner_seat as usize != seat
                    || ep.postboard
                    || entry.opponent.kind != "current"
                    || ep.selected != ep.registered
                    || ep.max_physical_decisions != caps.max_physical_decisions
                    || ep.max_policy_steps != caps.max_policy_steps
                {
                    return Err(format!("{id}: inconsistent dealer episode"));
                }
                if seat == 1 {
                    let first = &it.episodes[slot - 1].episode.selected;
                    if ep.selected[0] != first[1] || ep.selected[1] != first[0] {
                        return Err(format!("{id}: pair does not swap the two decks"));
                    }
                    continue;
                }
                let mut seen = std::collections::BTreeSet::new();
                for (side, deck) in ep.selected.iter().enumerate() {
                    let pair = slot / 2;
                    let draw = side ^ (pair % 2);
                    let prefix = format!("cube-u{update}-p{pair}-d{draw}-");
                    let colours = deck.label.strip_prefix(&prefix).unwrap_or_default();
                    if colours.len() != c.colours_per_seat
                        || !colours.bytes().all(|b| b"WUBRG".contains(&b))
                        || colours
                            .bytes()
                            .collect::<std::collections::BTreeSet<_>>()
                            .len()
                            != colours.len()
                        || deck.mainboard.len() != 40
                        || !deck.sideboard.is_empty()
                        || !deck.mainboard.is_sorted()
                        || deck.mainboard.iter().any(|&card| {
                            usize::from(card) >= CARD_DEFS.len()
                                || (!basics.contains(&card) && !seen.insert(card))
                        })
                    {
                        return Err(format!("{id}: invalid dealt deck {side}"));
                    }
                }
            }
        }
        Ok(())
    }
}

// Retain packed card IDs, not a new owned copy of every card name for
// every slot in every worker. Build registry decks only for the current game.
struct BoundGame {
    update: u64,
    slot: u64,
    id: String,
    seed: u64,
    cards: [Vec<u16>; 2],
}

impl BoundGame {
    fn episode(&self) -> DealtEpisode {
        DealtEpisode {
            iteration: self.update,
            slot: self.slot,
            id: self.id.clone(),
            seed: self.seed,
            starting_player: Some(0),
            learner_seat: Some(self.slot % 2),
            decks: self.cards.each_ref().map(|ids| deck_from_sorted(ids)),
        }
    }
}

/// A fully checked schedule. Only the profiled driver may consume its games.
pub struct Census {
    games: Vec<BoundGame>,
    caps: GameCaps,
    schedule: String,
    dealer: String,
    metadata: Value,
    signed: Option<Signed>,
}

impl Census {
    /// The pins must come from the caller, never from the file being read.
    pub fn read(
        bytes: &[u8],
        schedule: &str,
        dealer: &str,
        card_db: &str,
        caps: GameCaps,
    ) -> Result<Self, String> {
        let doc = Wire::read(bytes, schedule, dealer)?;
        doc.validate(card_db, &caps)?;
        let metadata = json!({
            "schema": STAMPED, "namespace": doc.namespace, "run": doc.run,
            "update_start": doc.update_start, "update_end": doc.update_end,
            "kernel_carddb_hash": doc.kernel_carddb_hash, "pool_sha256": doc.pool_sha256,
            "constants_sha256": doc.constants_sha256, "constants": doc.constants,
        });
        let mut games = Vec::new();
        for (offset, it) in doc.iterations.into_iter().enumerate() {
            for (slot, entry) in it.episodes.into_iter().enumerate() {
                games.push(BoundGame {
                    update: doc.update_start + offset as u64,
                    slot: slot as u64,
                    id: entry.episode.id,
                    seed: entry.episode.seed,
                    cards: entry.episode.selected.map(|deck| deck.mainboard),
                });
            }
        }
        Ok(Self {
            games,
            caps,
            schedule: schedule.into(),
            dealer: dealer.into(),
            metadata,
            signed: None,
        })
    }

    /// Admits `games` by the signed file `file`, whose digest the caller
    /// brings. `binary` is the program's own entry in the run record.
    pub fn authorize(
        &mut self,
        file: &[u8],
        sha256: &str,
        games: &Range<u64>,
        binary: &Value,
        watchdog_seconds: u64,
    ) -> Result<(), String> {
        if binary["git_clean"] != "true" {
            return Err("this program wasn't built from a clean source".into());
        }
        let (doc, caps) = (&self.metadata, &self.caps);
        let here = json!({
            "namespace": doc["namespace"], "run": doc["run"],
            "update_start": doc["update_start"], "update_end": doc["update_end"],
            "cube_hand_profile": PROFILE, "hand_knowledge_by_name_v2": true,
            "hand_profile_sha256": HAND_PROFILE_SHA256,
            "hand_decision_sha256": HAND_DECISION_SHA256,
            "opening": OPENING, "run_record": RUN, "game_record": ROW,
            "max_driver_decisions": caps.max_decisions,
            "max_physical_decisions": caps.max_physical_decisions,
            "max_policy_steps": caps.max_policy_steps,
            "max_stack_objects": caps.max_stack_objects,
            "liveness": LIVENESS, "watchdog_seconds": watchdog_seconds,
            "git_commit": binary["git_commit"], "git_tree": binary["git_tree"],
            "executable_sha256": binary["executable_sha256"],
            "card_db_hash": doc["kernel_carddb_hash"], "pool_sha256": doc["pool_sha256"],
            "constants_sha256": doc["constants_sha256"],
            "dealer_sha256": self.dealer, "schedule_sha256": self.schedule,
        });
        let here = here.as_object().expect("written as an object");
        self.signed = Some(Signed::read(file, sha256, here, games, self.game_count())?);
        Ok(())
    }

    /// Only a signed file for the confirming census lets a run count.
    pub fn qualifies(&self) -> bool {
        self.signed.as_ref().is_some_and(Signed::qualifies)
    }

    /// The signed entry that is the run, and the values in the file that
    /// nobody checks here.
    pub fn signed_parts(&self) -> Option<(&Value, &Map<String, Value>)> {
        let signed = self.signed.as_ref()?;
        Some((&signed.range, &signed.starter))
    }

    pub fn game_count(&self) -> u64 {
        self.games.len() as u64
    }

    fn game(&self, index: u64) -> Result<&BoundGame, String> {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.games.get(i))
            .ok_or_else(|| format!("game {index} is outside the pinned schedule"))
    }

    pub fn card_ids(&self, start: u64, end: u64) -> impl Iterator<Item = u16> + '_ {
        self.games
            .iter()
            .take(end as usize)
            .skip(start as usize)
            .flat_map(|game| game.cards.iter().flatten().copied())
    }

    pub fn metadata(&self) -> Value {
        let mut value = self.metadata.clone();
        value["episodes"] = json!(self.game_count());
        value
    }

    /// These fields describe admission alone. Only a worker's completed
    /// reset can supply the separate applied status below.
    pub fn binding(&self) -> Value {
        let mut binding = json!({
            "cube_hand_profile": PROFILE, "hand_knowledge_by_name_v2": true,
            "opening": OPENING,
            "schedule_sha256": self.schedule, "dealer_sha256": self.dealer,
            "caps": self.caps, "qualification": self.qualifies(),
        });
        if let Some(signed) = &self.signed {
            binding["authorization_sha256"] = json!(signed.sha256);
            binding["authorization_scope"] = json!(signed.scope);
        }
        binding
    }

    /// Written only after the worker admitted the same byte streams.
    pub fn progress(&self, index: u64) -> String {
        let caps = serde_json::to_string(&self.caps).expect("caps are plain data");
        let signed = self.signed.as_ref();
        let signed = signed.map_or(String::new(), |signed| format!(" {}", signed.sha256));
        format!("{index} {} {} {caps}{signed}", self.schedule, self.dealer)
    }

    fn row(&self, mut line: GameLine, reset: &str) -> Value {
        line.schema = ROW;
        line.mode = MODE;
        let mut row = serde_json::to_value(line).expect("census data is serializable");
        row["admission"] = self.binding();
        row["worker_verified"] = json!(true);
        row["reset_status"] = json!(reset);
        row
    }

    /// Keep a failed reset as evidence. Such a row cannot pass final reconciliation.
    pub fn play(&self, index: u64) -> Result<Value, String> {
        let episode = self.game(index)?.episode();
        let decks = [&episode.decks[0], &episode.decks[1]];
        use crate::cube_draft_v1::CubeDealtResetV2;
        let (record, tally, evidence) = crate::cube_draft_v1::play_strict_dealt_game_tallied_v2(
            decks,
            episode.seed,
            index as usize,
            &self.caps,
        );
        let line = played_line(episode.placement(index), decks, &record, &tally);
        let status = match evidence {
            CubeDealtResetV2::ConfirmedByNameV2 => "applied",
            CubeDealtResetV2::OpeningWorkBound => "opening_work_bound",
            CubeDealtResetV2::Unconfirmed => "unconfirmed",
        };
        Ok(self.row(line, status))
    }

    /// A matching progress record binds the worker and the next slot, never
    /// the applied rule. A process loss cannot produce a completed run.
    pub fn death(&self, index: u64, death: ProcessDeath, progress: &str) -> Result<Value, String> {
        if progress != self.progress(index) {
            return Err("no matching worker admission for census death".into());
        }
        let line = self.game(index)?.episode().death(index, death);
        Ok(self.row(line, "unknown"))
    }

    /// Validate the actual row against the supervisor's slot before publishing
    /// anything. A valid digest on another worker or slot is insufficient.
    pub fn verify_played(&self, index: u64, raw: &str) -> Result<(), String> {
        let game = self.game(index)?;
        let row =
            crate::rl::parse_strict_json_value(raw).map_err(|e| format!("game {index}: {e}"))?;
        if row["schema"] != ROW
            || row["mode"] != MODE
            || row["admission"] != self.binding()
            || row["worker_verified"] != true
            || row["reset_status"] != "applied"
            || row["index"] != index
            || row["iteration"] != game.update
            || row["game"] != game.slot
            || row["episode_id"] != game.id
            || row["game_seed"] != game.seed
            || row["env_seed"] != derive_seed(game.seed, SeedStream::GameEnv, 0)
            || row["starting_player"] != 0
            || row["learner_seat"] != game.slot % 2
            || row["seats"] != json!([0, 1])
            || row["decks"] != json!(game.cards)
            || row["driver_decisions"]
                .as_u64()
                .is_none_or(|n| n > self.caps.max_decisions)
        {
            return Err(format!(
                "game {index}: unverified reset or wrong census binding"
            ));
        }
        let end: super::GameEnd = serde_json::from_value(row["end"].clone())
            .map_err(|e| format!("game {index}: invalid end: {e}"))?;
        let natural = matches!(end, super::GameEnd::Natural { .. });
        let winner = match &end {
            super::GameEnd::Natural { winner_seat, .. } => *winner_seat,
            _ => None,
        };
        if row["end"] != json!(end)
            || row["completed"] != natural
            || row.get("stop_kind") != Some(&json!(super::stop_kind(&end)))
            || winner.is_some_and(|seat| seat > 1)
            || row.get("winner_seat") != Some(&json!(winner))
            || row.get("winner_player") != Some(&json!(winner))
            || row["draw"] != (natural && winner.is_none())
            || ["draft", "pod", "draft_seed", "pod_seed"]
                .iter()
                .any(|key| row.get(*key) != Some(&Value::Null))
        {
            return Err(format!("game {index}: contradictory census result"));
        }
        Ok(())
    }
}
