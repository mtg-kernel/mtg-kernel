//! The player of a development read (issue #1342, M3): a finished checkpoint
//! against one opponent, over the games of a pinned request.
//!
//! `play_read_v1` works in a folder that belongs to one start, under the
//! trainer's own watchdog (`m3_supervision_v1`, which also names the files).
//! The launcher puts `start.json` and `read.json` (`Order`) into it.
//!
//! - The request is one JSON document for one opponent. Its decks and names
//!   are taken as given. Everything that follows from them is derived again
//!   here and compared: episode IDs, game numbers, policy seeds, seats, rules.
//! - A game is an ordinary collection episode with the same session, prompts
//!   and checks, and every physical seat draws from its own stream. The
//!   candidate sits at the slot's parity. A frozen opponent plays its own
//!   checkpoint at the other seat. The uniform opponent draws from the menu
//!   with `cube_draft_v1::uniform_index`, also when it has a single action.
//! - Every game has one attempt. A natural end leaves `game-U-S.json`, and so
//!   does an ordinary halt, which has no winner. The driver's own limit of
//!   decisions is such a halt. A refused encoding, a failed check, an error or
//!   a panic is fatal for the whole read and stays on file as
//!   `fatal-U-S.json`. A game that the stop of the read cuts off has
//!   neither of the two files.
//!
//! Nothing here learns, scores, repeats a read or decides whether one is due.

use super::cube_d9_collector_v1::{D9ExportV1, M2FastSessionCollectorV1};
use super::encoder_refusal_voids_v1::{
    panic_if_injected_v1, panic_message_v1, CollectionStopReasonV1, SlotFailureV1,
};
use super::m3_halt_charge_v1::LastActionV1;
use super::m3_progress_v1::{self, typed_failure, End, Observer};
use super::m3_supervision_v1::{
    check_schedule_v1, read_input, SupervisionV1, CANCELLED, WATCHDOG, WATCHDOG_SECONDS,
};
use super::phase1_parallel_collection::{ordered_parallel_jobs_v1, validate_collection_workers_v1};
use super::{
    collect_episode_hooked_with_options_v1, ensure, err, explicit_deck_hash_v1, hex,
    paired_policy_seeds_v1, read_pinned_shared_v1, seat, trajectory_contract_v1,
    validate_behavior_shape_v1, validate_episode_records_with_seeds_v1, validate_opening_record_v1,
    CollectEpisodeErrorV1, CollectionEpisodeOptionsV1, CollectionPlayHookV1, DecisionRecordV1,
    ExpandedEpisodeV1, ExpandedTrajectoryV1, LoadedOpponentV1, PauperMulliganModeV1,
    PauperOpeningV1, PinnedFileV1, SeatRowDrawV1,
};
use crate::card_def::KERNEL_CARDDB_HASH;
use crate::cube_pilot_adapter_v1::M3_SAMPLE_TEMP1_WIDE_V1;
use crate::cube_training_driver_v1::PilotPin;
use crate::priority_action_windows_v1::SeatPriorityWindowsV1;
use crate::rl::StrictJsonValue;
use crate::rl_session::{FastActorDecisionV1, FastActorSessionV1};
use crate::sideboard::DeckFormatV1;
use crate::training_math_v1::PORTABLE_MATH_IDENTITY_V1;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

/// The uniform player's rule, and the sampler that its rows name.
pub(super) const UNIFORM_INDEX_V1: &str = "cube_draft_v1::uniform_index";
/// The driver's own limit for one game, substeps included.
const MAX_DECISIONS: u64 = 16_384;

/// Every member of a request besides `slots`.
const HEAD: [&str; 24] = [
    "bootstrap_ns",
    "candidate",
    "certification_games",
    "chain",
    "cube_hand_profile",
    "freeze_sha256",
    "generation",
    "hand_knowledge_by_name_v2",
    "kind",
    "limits",
    "lineage",
    "liveness",
    "mark_sha256",
    "opp_tag",
    "opponent",
    "panel",
    "purpose",
    "role",
    "run",
    "runtime",
    "schedule_sha256",
    "schema",
    "update",
    "watchdog_seconds",
];

/// `read.json`: what the launcher orders for this start.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    schema: String,
    request: PinnedFileV1,
    /// 0, or 1 for the repeat after a gap. There is no third one.
    execution: u32,
    workers: usize,
    /// Where the request's checkpoints are on this machine.
    candidate: D9ExportV1,
    opponent: Option<D9ExportV1>,
}

/// One game of the request.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Slot {
    pair: usize,
    slot: usize,
    dealer_seed: u64,
    episode: ExpandedEpisodeV1,
    environment_seed: u64,
    policy_seeds: [u64; 2],
    policies: [String; 2],
}

struct Game {
    episode: ExpandedEpisodeV1,
    policy_seeds: [u64; 2],
    /// What the reset has to select.
    start: Value,
}

/// A checked request, before any model is open.
struct Read {
    /// The request without its games. With its digest and the number of the
    /// execution it is the identity in every file.
    head: Value,
    update: u64,
    games: Vec<Game>,
    /// `MAX_DECISIONS`, except in tests.
    max_decisions: u64,
}

/// One loaded checkpoint. Every worker plays its own fork.
type Model = LoadedOpponentV1;

/// Plays the read that `folder` orders. When this returns without an error,
/// every game has its result on file.
pub fn play_read_v1(folder: &Path) -> Result<(), String> {
    play_supervised(SupervisionV1::open_v1(folder)?, folder)
}

/// Plays the read under `supervision` and finishes that with the result.
fn play_supervised(supervision: SupervisionV1, folder: &Path) -> Result<(), String> {
    let result = play_order(&supervision, folder);
    supervision.finish_v1(result.as_ref().err().map(String::as_str));
    result
}

fn play_order(supervision: &SupervisionV1, folder: &Path) -> Result<(), String> {
    let order: Order = read_input(&folder.join("read.json"))
        .and_then(|input| input.ok_or_else(|| "missing".into()))
        .and_then(|input| serde_json::from_slice(&input).map_err(err))
        .map_err(|error| format!("read.json: {error}"))?;
    ensure(
        order.schema == "mtg-kernel-m3-read/v1",
        "read.json has another schema",
    )?;
    ensure(order.execution <= 1, "a read is repeated at most once")?;
    validate_collection_workers_v1(order.workers)?;
    let request = read_pinned_shared_v1(&order.request)?;
    let mut read = Read::check(&request)?;
    let frozen = read.frozen_opponent();
    ensure(
        order.opponent.is_some() == frozen.is_some(),
        "read.json and the request name different kinds of opponents",
    )?;
    let candidate = load(&order.candidate, &read.head, &read.head["candidate"])?;
    let opponent = match (&order.opponent, frozen) {
        (Some(export), Some(row)) => Some(load(export, &read.head, row)?),
        _ => None,
    };
    let identity = json!({
        "request_sha256": order.request.sha256,
        "execution": order.execution,
        "request": read.head,
    });
    read.play(
        supervision,
        identity,
        &candidate,
        opponent.as_ref(),
        order.workers,
    )
}

/// The dealer's rule for a game number (`seed` in `tools/cube_v1/deal.py`).
fn dealer_seed(parts: Value) -> u64 {
    let digest: [u8; 32] = Sha256::digest(parts.to_string()).into();
    let [a, b, c, d, e, f, g, h, ..] = digest;
    u64::from_le_bytes([a, b, c, d, e, f, g, h]) & (u64::MAX >> 1)
}

impl Read {
    fn check(request: &[u8]) -> Result<Self, String> {
        let mut head = serde_json::from_slice::<StrictJsonValue>(request)
            .map_err(err)?
            .0;
        let members = head.as_object_mut().ok_or("the request is not a map")?;
        let slots = members.remove("slots").ok_or("the request has no slots")?;
        let slots: Vec<Slot> = serde_json::from_value(slots).map_err(err)?;
        let names: BTreeSet<&str> = members.keys().map(String::as_str).collect();
        ensure(
            names == BTreeSet::from(HEAD),
            "the request has other members",
        )?;
        let profile = json!({
            "cube_hand_profile": "cube-hand/v2",
            "hand_knowledge_by_name_v2": true,
        });
        let limits = json!({
            "max_decisions": MAX_DECISIONS,
            "max_physical_decisions": 16_384,
            "max_policy_steps": 32_768,
            "max_stack_objects": 128,
            "max_replays": 0,
        });
        for (place, expected) in [
            ("/schema", json!("cube-m3-dev-panel/v1")),
            ("/kind", json!("read")),
            ("/limits", limits),
            ("/liveness", json!(WATCHDOG)),
            ("/watchdog_seconds", json!(WATCHDOG_SECONDS)),
            ("/cube_hand_profile", profile["cube_hand_profile"].clone()),
            ("/hand_knowledge_by_name_v2", json!(true)),
            ("/runtime/profile", profile),
            (
                "/runtime/card_db_hash",
                json!(format!("{KERNEL_CARDDB_HASH:016x}")),
            ),
            ("/runtime/training_math", json!(PORTABLE_MATH_IDENTITY_V1)),
            ("/runtime/decoder", json!(M3_SAMPLE_TEMP1_WIDE_V1)),
        ] {
            if head.pointer(place) != Some(&expected) {
                return Err(format!("the request's {place} is not {expected}"));
            }
        }
        let update = head["update"].as_u64().ok_or("the request has no update")?;
        // The dealer's JSON escapes every other character and this program's
        // doesn't, so their game numbers would differ.
        let text = |member: &str| {
            let text = head[member].as_str().filter(|text| {
                !text.is_empty() && text.bytes().all(|byte| (b' '..=b'~').contains(&byte))
            });
            text.ok_or_else(|| format!("the request's {member} is not a name in printable ASCII"))
        };
        let (panel, run, tag) = (text("panel")?, text("run")?, text("opp_tag")?);
        let opponent = match tag {
            "uniform" => json!({"kind": "UniformPilot", "selector": UNIFORM_INDEX_V1}),
            _ => json!({"kind": "frozen", "checkpoint": head["opponent"]["checkpoint"]}),
        };
        ensure(
            head["opponent"] == opponent,
            "the opponent differs from its tag",
        )?;

        let mut games: Vec<Game> = Vec::with_capacity(slots.len());
        for (index, slot) in slots.into_iter().enumerate() {
            let focal = index % 2;
            let seed = dealer_seed(json!([panel, "game", run, update, index, tag]));
            let mut policies = ["candidate", "opponent"];
            policies.rotate_left(focal);
            let selected = slot.episode.selected.clone();
            let expected = ExpandedEpisodeV1 {
                id: format!(
                    "{}:{panel}/{}:{run}/u{update}/j{index}/s{focal}",
                    panel.len(),
                    run.len()
                ),
                seed,
                starting_player: 0,
                learner_seat: focal as u8,
                opponent: None,
                opponent_search: None,
                opponent_kind: None,
                registered: selected.clone(),
                selected,
                postboard: false,
                max_physical_decisions: 16_384,
                max_policy_steps: 32_768,
                runtime_rules: None,
                reset: None,
                opening: Some(PauperOpeningV1::LondonV1),
                mulligan_modes: Some([PauperMulliganModeV1::Learned; 2]),
                priority_windows: Some([SeatPriorityWindowsV1::EngineWindowsV1; 2]),
                london_keep_offset: None,
                deck_format: Some(DeckFormatV1::Limited40V1),
                max_stack_objects: Some(128),
                cube_flat_action_contract: true,
                flat_v9: true,
                hand_knowledge_by_name_v2: true,
            };
            let [first, second] = &slot.episode.selected;
            let swapped = games.last().filter(|_| focal == 1);
            for (what, right) in [
                ("place", (slot.pair, slot.slot) == (index / 2, index)),
                (
                    "dealer_seed",
                    slot.dealer_seed == dealer_seed(json!([panel, run, update, index])),
                ),
                ("environment_seed", slot.environment_seed == seed),
                (
                    "policy_seeds",
                    slot.policy_seeds == paired_policy_seeds_v1(seed),
                ),
                ("policies", slot.policies == policies),
                ("episode", slot.episode == expected),
                (
                    "sideboard",
                    first.sideboard.is_empty() && second.sideboard.is_empty(),
                ),
                (
                    "pair of decks",
                    swapped.is_none_or(|game| game.episode.selected.iter().eq([second, first])),
                ),
            ] {
                if !right {
                    return Err(format!("slot {index}: wrong {what}"));
                }
            }
            let decks = slot.episode.configurations()?;
            let hashes = decks.map(|deck| explicit_deck_hash_v1(deck.mainboard()));
            games.push(Game {
                start: json!({
                    "starting_player": 0,
                    "hand_knowledge_by_name_v2": true,
                    "hand_departures_by_name_v1": false,
                    "deck_hashes": hashes,
                }),
                episode: slot.episode,
                policy_seeds: slot.policy_seeds,
            });
        }
        check_schedule_v1(games.iter().map(|game| &game.episode))?;
        Ok(Self {
            head,
            update,
            games,
            max_decisions: MAX_DECISIONS,
        })
    }

    /// The request's row for the opponent's checkpoint, or `None` for the
    /// uniform one.
    fn frozen_opponent(&self) -> Option<&Value> {
        self.head["opponent"].get("checkpoint")
    }

    fn play(
        &mut self,
        supervision: &SupervisionV1,
        identity: Value,
        candidate: &Model,
        opponent: Option<&Model>,
        workers: usize,
    ) -> Result<(), String> {
        for game in &mut self.games {
            game.episode.opponent = opponent.map(|model| model.behavior.source.clone());
        }
        let episodes: Vec<_> = self.games.iter().map(|game| game.episode.clone()).collect();
        let fork = |model: &Model| {
            let policy = model.policy.fork_for_collection_v3()?;
            let behavior = model.behavior.clone();
            Ok::<_, String>(Model { policy, behavior })
        };
        let players = (0..workers.min(episodes.len()))
            .map(|_| Ok((fork(candidate)?, opponent.map(fork).transpose()?)))
            .collect::<Result<Vec<_>, String>>()?;
        supervision.panel_v1(self.update, identity, &episodes, |observer| {
            ordered_parallel_jobs_v1(
                players,
                episodes.len(),
                |(candidate, opponent), slot| {
                    self.play_slot(observer, slot, candidate, opponent.as_mut())
                },
                || {},
            )
            .map(|_| ())
        })
    }

    /// Plays one game and keeps its result. Without an error the game may also
    /// be cut off or not have played, because the batch has stopped. Then it
    /// has no result and no file of its own.
    fn play_slot(
        &self,
        observer: &Observer,
        slot: usize,
        candidate: &mut Model,
        opponent: Option<&mut Model>,
    ) -> Result<(), String> {
        let batch = observer.batch().ok_or("a read needs its supervision")?;
        let Some(_job) = batch.job(slot) else {
            return Ok(());
        };
        let game = &self.games[slot];
        let episode = &game.episode;
        let observer = Some(observer);
        let Some(mut active) = m3_progress_v1::begin(observer, slot, episode, 1, episode.seed)
        else {
            return Ok(());
        };
        let mut account = Account {
            policy_seeds: game.policy_seeds,
            max_decisions: self.max_decisions,
            start: Value::Null,
            counts: Counts::default(),
            submitted: None,
            capped: false,
        };
        let last_action = Cell::new(None);
        let uniform_chair = opponent.is_none().then_some(1 - episode.learner_seat);
        let played = catch_unwind(AssertUnwindSafe(|| {
            panic_if_injected_v1(episode.seed);
            collect_episode_hooked_with_options_v1(
                &mut candidate.policy,
                &candidate.behavior,
                opponent,
                episode,
                None,
                CollectionEpisodeOptionsV1 {
                    omit_opponent_tensors: true,
                    typed_refusals: true,
                    physical_progress: Some(&mut active),
                    last_submission: Some(&last_action),
                    uniform_chair,
                    play: Some(&mut account as &mut dyn CollectionPlayHookV1),
                    ..Default::default()
                },
            )
        }));
        let (terminal, typed) = match &played {
            Ok(Ok(trajectory)) => (Some(&trajectory.terminal), None),
            Ok(Err(error)) => {
                let terminal = match error {
                    CollectEpisodeErrorV1::NonNatural(terminal) => Some(&**terminal),
                    _ => None,
                };
                (terminal, Some(typed_failure(error)))
            }
            Err(_) => (None, None),
        };
        // The game's own words against what the player read and counted.
        let counts = &account.counts;
        let consistent = account.start == game.start
            && terminal.is_none_or(|terminal| {
                terminal.policy_step_count == counts.policy_steps
                    && terminal.physical_decision_count == counts.physical_decisions
            });
        // From here on nothing starts until the batch knows how this one ended,
        // unless it is a natural end in good order.
        active.returned(consistent && matches!(played, Ok(Ok(_))));
        if matches!(&played, Ok(Err(CollectEpisodeErrorV1::Other(text))) if text == CANCELLED) {
            active.classify(End::Cancelled, None, None);
            return Ok(());
        }
        let mut result = json!({
            "focal_seat": episode.learner_seat,
            "policy_seeds": game.policy_seeds,
            "start": account.start,
            "terminal": terminal,
            "winner": null,
            "last_action": LastActionV1::of(last_action.get()),
            "driver_decisions": counts.decisions.iter().sum::<u64>(),
            "driver_decisions_by_seat": counts.decisions,
            "policy_steps": counts.policy_steps,
            "physical_decisions": counts.physical_decisions,
            "actions_sha256": hex(&counts.actions.clone().finalize()),
        });
        let failed = |reason, text| Some(SlotFailureV1 { reason, text });
        let (mut end, code, mut failure) = match played {
            Ok(Ok(trajectory)) => {
                let winner = trajectory.terminal.winner.map(seat);
                result["winner"] = winner.map_or(json!("draw"), |winner| json!(winner));
                (End::Natural, "natural", None)
            }
            Ok(Err(CollectEpisodeErrorV1::NonNatural(_))) => (End::NonNatural, "terminal", None),
            Ok(Err(CollectEpisodeErrorV1::EncoderRefusal(refusal))) => {
                result["refusal"] = json!(refusal);
                let failure = failed(CollectionStopReasonV1::FatalRefusal, refusal.text);
                (End::EncoderRefusal, "encoder_refusal", failure)
            }
            Ok(Err(CollectEpisodeErrorV1::Other(_))) if account.capped => {
                (End::NonNatural, "driver_decision_cap", None)
            }
            Ok(Err(CollectEpisodeErrorV1::Other(text))) => {
                let failure = failed(CollectionStopReasonV1::OtherFatal, text);
                (End::Error, "error", failure)
            }
            Err(payload) => {
                let text = format!("the game panicked: {}", panic_message_v1(payload.as_ref()));
                let failure = failed(CollectionStopReasonV1::OtherFatal, text);
                (End::Panicked, "panic", failure)
            }
        };
        result["end"] = json!(code);
        if failure.is_none() && !consistent {
            end = End::Error;
            failure = failed(
                CollectionStopReasonV1::OtherFatal,
                "the game's start or counts differ from its result".into(),
            );
        }
        let told = failure.as_ref();
        let typed = typed.or_else(|| told.map(|failure| json!({"error": failure.text})));
        active.classify(end, typed, failure);
        batch.keep_result(active, &result)
    }
}

/// Loads one checkpoint and compares it with the request's row for it.
fn load(export: &D9ExportV1, head: &Value, row: &Value) -> Result<Model, String> {
    let (pin, behavior, policy) = M2FastSessionCollectorV1::load_v1(export)?.into_parts_v1()?;
    let descriptor = &behavior.identity.feature_descriptor_sha256;
    // D9 has compared this with the checkpoint.
    let has_table = export.card_semantics.is_some();
    check_model(&pin, descriptor, has_table, &head["runtime"], row)?;
    Ok(Model { policy, behavior })
}

fn check_model(
    pin: &PilotPin,
    descriptor: &str,
    has_table: bool,
    runtime: &Value,
    row: &Value,
) -> Result<(), String> {
    let pins = &runtime["pins"];
    // Without the card table, D9's pin holds the feature descriptor instead.
    // The digests alone therefore can't tell the arms apart.
    let (needs_table, table) = match runtime["arm"].as_str() {
        Some("E") => (true, &pins["table"]),
        Some("ID") => (false, &pins["descriptor"]),
        _ => return Err("the request names an unknown arm".into()),
    };
    ensure(
        has_table == needs_table,
        "arm E needs a checkpoint with the card table, and arm ID one without",
    )?;
    for (what, loaded, asked) in [
        (
            "checkpoint",
            pin.checkpoint_sha256.as_str(),
            &row["artifacts"]["checkpoint"],
        ),
        (
            "after-state",
            &pin.after_state_sha256,
            &row["artifacts"]["after_state"],
        ),
        ("trainer", &pin.source_binary_sha256, &row["trainer_sha256"]),
        ("trainer", &pin.source_binary_sha256, &pins["trainer"]),
        ("feature descriptor", descriptor, &pins["descriptor"]),
        ("card table", &pin.table_sha256, table),
    ] {
        if asked.as_str() != Some(loaded) {
            return Err(format!("the loaded {what} differs from the request"));
        }
    }
    Ok(())
}

/// What the player itself counts and reads in one game, whatever its end.
struct Account {
    policy_seeds: [u64; 2],
    max_decisions: u64,
    /// Read from the game after its reset, `null` before.
    start: Value,
    counts: Counts,
    /// `counts` as they will be once the game accepts the submitted action.
    submitted: Option<Counts>,
    capped: bool,
}

/// The decisions that a game has accepted, substeps included.
#[derive(Clone, Default)]
struct Counts {
    /// Those of each physical seat.
    decisions: [u64; 2],
    policy_steps: u64,
    physical_decisions: u64,
    /// Over each one: its numbers, the source card of every action of its menu
    /// in order, and the choice.
    actions: Sha256,
}

impl CollectionPlayHookV1 for Account {
    fn started_v1(&mut self, session: &FastActorSessionV1) -> [u64; 2] {
        let state = session.game_state();
        self.start = json!({
            "starting_player": state.starting_player.0,
            "hand_knowledge_by_name_v2": state.hand_knowledge_by_name_v2,
            "hand_departures_by_name_v1": state.hand_departures_by_name_v1,
            "deck_hashes": session.native_full_trajectory_deck_hashes_v1(),
        });
        self.policy_seeds
    }

    fn before_decision_v1(&mut self) -> Result<(), String> {
        self.capped = self.counts.decisions.iter().sum::<u64>() >= self.max_decisions;
        ensure(!self.capped, "the driver's limit of decisions")
    }

    fn submitted_v1(
        &mut self,
        session: &FastActorSessionV1,
        d: &FastActorDecisionV1,
        selected: u32,
    ) {
        let actor = seat(d.acting_player);
        let mut counts = self.counts.clone();
        counts.decisions[usize::from(actor)] += 1;
        counts.policy_steps = d.step + 1;
        counts.physical_decisions =
            d.physical_decision_id + u64::from(d.substep_index + 1 == d.substep_count);
        let numbers = [
            d.step,
            d.physical_decision_id,
            d.substep_index.into(),
            d.substep_count.into(),
            actor.into(),
            d.legal_action_count.into(),
        ];
        let menu = (0..d.legal_action_count).map(|index| {
            let source = session.current_action_source_card_v1(index);
            source.map_or(u64::MAX, u64::from)
        });
        for number in numbers.into_iter().chain(menu).chain([selected.into()]) {
            counts.actions.update(number.to_le_bytes());
        }
        self.submitted = Some(counts);
    }

    fn accepted_v1(&mut self) {
        if let Some(counts) = self.submitted.take() {
            self.counts = counts;
        }
    }
}

/// The collector's check of a finished game whose `chair` was the uniform
/// player. The chair's rows are replayed by their own rule. Every other row
/// gets the ordinary replay, from its own stream.
pub(super) fn check_uniform_game_v1(
    t: &ExpandedTrajectoryV1,
    chair: u8,
    seeds: [u64; 2],
) -> Result<(), String> {
    validate_behavior_shape_v1(t)?;
    validate_opening_record_v1(&t.episode, t.opening_record.as_ref())?;
    let contract = trajectory_contract_v1(t)?;
    ensure(
        contract.input_contract_digest_v1().is_none()
            && t.learner_sampler.is_none()
            && t.search_played.is_none()
            && chair != t.episode.learner_seat,
        "a uniform chair faces an ordinary FlatV9 learner",
    )?;
    ensure(
        t.decisions.iter().all(|row| {
            row.tensor.is_empty_v1() == (t.opponent_tensors_omitted && row.actor == chair)
        }),
        "a game with a uniform chair violates seat tensor presence",
    )?;
    let mut uniform = |row: &DecisionRecordV1| {
        ensure(
            row.sampler_identity.as_deref() == Some(UNIFORM_INDEX_V1),
            "a uniform chair's row names another sampler",
        )?;
        Ok(SeatRowDrawV1::UniformIndex)
    };
    validate_episode_records_with_seeds_v1(
        t.episode.configurations()?,
        &t.episode,
        &t.configuration_sha256,
        &t.decisions,
        &t.terminal,
        None,
        Some((chair, &mut uniform)),
        seeds,
    )
}

#[cfg(test)]
mod tests;
