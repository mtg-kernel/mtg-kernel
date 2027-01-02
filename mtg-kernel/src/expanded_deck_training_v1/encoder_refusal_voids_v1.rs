//! T15: opt-in voiding of typed V4 encoder refusals in parallel collection.
//!
//! With `encoder_refusal_voids` absent from a `collect_parallel` command
//! nothing here is reachable and the command, its outputs and its errors are
//! byte-identical to before. With it present:
//!
//! - every typed V4 encoder refusal (`SelectionErrorV1::Encoding`) becomes a
//!   ledgered attempt in `encoder-refusal-voids.json`, eligible or not;
//! - an attempt refused with a kind the command lists (a subset of the two
//!   ruled kinds, `RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1`) is voided and the
//!   slot is retried on the existing seed chain (`derived_retry_seed_v1`),
//!   sharing `NON_NATURAL_RETRY_LIMIT` (3 attempts in total) with ordinary
//!   non-natural halts;
//! - any other refusal, a third failed attempt of either cause, and every
//!   other collection error are fatal;
//! - every slot runs to its end, so the ledgers and the stop do not depend on
//!   the worker count, and the stop is the lowest failing slot's. Only
//!   supervision (`m3_supervision_v1`) ends a batch earlier;
//! - the two ledgers are published first, then exactly one of
//!   `collection-stop.json` or `collection.json`;
//! - caps are separate (ruling on DECISIONS-1 T15 and M3.6): distinct voided
//!   slots per update, the deduplicated union of voided and non-natural slots
//!   per update, and a cumulative voided-slot fraction once the run has
//!   scheduled at least `min_run_slots_for_fraction` slots. The legacy
//!   non-natural fraction keeps its own meaning. Values are configuration;
//!   M3 freezes them.
//!
//! The receipt carries the void ledger pin, the attempt count and a summary
//! with kind-, card- and seat-conditioned void counts and their denominators.
//! Terminal credit is unchanged: only completed games become trajectories.

use super::*;
use crate::encoder_refusal_kind_v1::RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1;
use std::collections::BTreeMap;

pub(crate) const ENCODER_REFUSAL_VOID_LEDGER_SCHEMA_V1: &str =
    "mtg-kernel-encoder-refusal-void-ledger/v1";
pub(crate) const ENCODER_REFUSAL_VOID_LEDGER_FILE_V1: &str = "encoder-refusal-voids.json";
pub(crate) const COLLECTION_STOP_SCHEMA_V1: &str = "mtg-kernel-collection-stop/v1";
pub(crate) const COLLECTION_STOP_FILE_V1: &str = "collection-stop.json";
/// Bound on a run's scheduled slots, so cumulative counts never overflow.
const MAX_RUN_SLOTS_V1: u64 = 1 << 48;

/// The run's declared void policy. Numbers are configuration; M3 freezes them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EncoderRefusalVoidsV1 {
    /// A non-empty, sorted subset of `RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1`.
    pub eligible_kinds: Vec<String>,
    /// Distinct slots with a voided attempt allowed in one update.
    pub max_voided_slots_per_update: u32,
    /// Distinct slots in the union of voided and non-natural slots allowed
    /// in one update (the batch-integrity guard).
    pub max_retry_affected_slots_per_update: u32,
    /// Cumulative voided slots over scheduled slots, in `[0, 1)`, checked
    /// once the run has scheduled `min_run_slots_for_fraction` slots.
    pub max_run_void_fraction: f64,
    pub min_run_slots_for_fraction: u64,
}

/// Where this collection sits in its run, derived by the caller from the
/// pinned void ledgers of the completed prefix.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EncoderRefusalVoidContextV1 {
    pub run_config_sha256: String,
    pub iteration: u64,
    pub prior_voided_slots: u64,
    pub prior_scheduled_slots: u64,
}

/// The `collect_parallel` command's opt-in field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EncoderRefusalVoidsCommandV1 {
    pub config: EncoderRefusalVoidsV1,
    pub context: EncoderRefusalVoidContextV1,
}

impl EncoderRefusalVoidsV1 {
    pub(crate) fn validate_v1(&self) -> Result<(), String> {
        ensure(
            !self.eligible_kinds.is_empty(),
            "encoder_refusal_voids.eligible_kinds is empty",
        )?;
        ensure(
            self.eligible_kinds.windows(2).all(|pair| pair[0] < pair[1]),
            "encoder_refusal_voids.eligible_kinds must be sorted and distinct",
        )?;
        for kind in &self.eligible_kinds {
            ensure(
                RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1.contains(&kind.as_str()),
                &format!("encoder_refusal_voids: kind {kind} is not retry-eligible"),
            )?;
        }
        ensure(
            self.max_run_void_fraction.is_finite()
                && (0.0..1.0).contains(&self.max_run_void_fraction),
            "encoder_refusal_voids.max_run_void_fraction must be in [0.0, 1.0)",
        )?;
        ensure(
            self.min_run_slots_for_fraction >= 1,
            "encoder_refusal_voids.min_run_slots_for_fraction must be at least 1",
        )
    }

    pub(crate) fn lists_kind_v1(&self, kind: &str) -> bool {
        self.eligible_kinds.iter().any(|listed| listed == kind)
    }
}

impl EncoderRefusalVoidContextV1 {
    pub(crate) fn validate_v1(&self) -> Result<(), String> {
        ensure(
            self.run_config_sha256.len() == 64
                && self
                    .run_config_sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "encoder_refusal_voids.context.run_config_sha256 is not a sha256",
        )?;
        ensure(
            self.prior_voided_slots <= self.prior_scheduled_slots,
            "encoder_refusal_voids.context has more voided than scheduled slots",
        )?;
        ensure(
            self.prior_scheduled_slots <= MAX_RUN_SLOTS_V1,
            "encoder_refusal_voids.context.prior_scheduled_slots is out of range",
        )?;
        ensure(
            (self.iteration == 0) == (self.prior_scheduled_slots == 0),
            "encoder_refusal_voids.context priors are zero exactly at iteration 0",
        )
    }
}

impl EncoderRefusalVoidsCommandV1 {
    pub(crate) fn validate_v1(&self) -> Result<(), String> {
        self.config.validate_v1()?;
        self.context.validate_v1()
    }
}

/// One typed encoder refusal, as the collector saw it. Built only after the
/// refusal, from typed values (never from diagnostic text).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EncoderRefusalV1 {
    /// `encoder_refusal_kind_v1` of the typed error.
    pub kind: String,
    /// Retry-eligible by the ruled table, independent of the command.
    pub eligible: bool,
    /// Today's diagnostic text, byte for byte.
    pub text: String,
    pub step: u64,
    pub physical_decision_id: u64,
    pub substep_index: u32,
    pub decision_kind: String,
    pub acting_seat: u8,
    pub acting_is_learner: bool,
    /// Actions submitted before the refusal (0 at a first-decision refusal).
    pub submitted_actions: u64,
    /// Source card of the last submitted action, if it had one.
    pub last_action_source: Option<String>,
    /// Seat of the last submitted action; null with no submitted action.
    pub last_acting_seat: Option<u8>,
    /// Sorted, deduplicated source cards of the refused decision's actions.
    pub menu_cards: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VoidOutcomeV1 {
    /// Voided; the slot continued on its seed chain.
    Retried,
    /// An eligible refusal on the slot's last attempt.
    Exhausted,
    /// A kind the command does not list.
    Fatal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EncoderRefusalVoidEntryV1 {
    pub slot: usize,
    /// 1-based, shared with the slot's non-natural attempts.
    pub attempt: u32,
    pub episode_id: String,
    pub scheduled_seed: u64,
    pub attempt_seed: u64,
    pub decks: [String; 2],
    pub configuration_sha256: [String; 2],
    pub starting_player: u8,
    pub learner_seat: u8,
    pub outcome: VoidOutcomeV1,
    pub refusal: EncoderRefusalV1,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EncoderRefusalVoidLedgerV1 {
    pub schema: String,
    pub entries: Vec<EncoderRefusalVoidEntryV1>,
}

/// Why a collection stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CollectionStopReasonV1 {
    PerUpdateCap,
    RetryAffectedUnionCap,
    RunCap,
    NonNaturalCap,
    RetryExhausted,
    FatalRefusal,
    OtherFatal,
}

/// One slot's fatal outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SlotFailureV1 {
    pub reason: CollectionStopReasonV1,
    pub text: String,
}

/// One slot's collection under the void policy: a trajectory or a fatal
/// outcome, and every failed attempt's ledger entries.
pub(crate) struct VoidingSlotV1 {
    pub result: Result<ExpandedTrajectoryV1, SlotFailureV1>,
    pub non_natural: Vec<NonNaturalLedgerEntryV1>,
    pub voids: Vec<EncoderRefusalVoidEntryV1>,
    /// An attempt panicked: the worker's policies must be replaced.
    pub panicked: bool,
}

/// The text of a caught panic payload.
pub(crate) fn panic_message_v1(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".to_owned())
}

pub(crate) fn void_entry_v1(
    episode: &ExpandedEpisodeV1,
    slot: usize,
    attempt: u32,
    attempt_seed: u64,
    outcome: VoidOutcomeV1,
    refusal: EncoderRefusalV1,
) -> Result<EncoderRefusalVoidEntryV1, String> {
    let configs = episode.configurations()?;
    Ok(EncoderRefusalVoidEntryV1 {
        slot,
        attempt,
        episode_id: episode.id.clone(),
        scheduled_seed: episode.seed,
        attempt_seed,
        decks: episode.selected.each_ref().map(|deck| deck.label.clone()),
        configuration_sha256: configs.each_ref().map(|c| hex(&c.mainboard_sha256_v1())),
        starting_player: episode.starting_player,
        learner_seat: episode.learner_seat,
        outcome,
        refusal,
    })
}

/// Refuses what the void path cannot replay: EX1 hooks and reset starts.
pub(crate) fn validate_voiding_batch_v1(
    episodes: &[ExpandedEpisodeV1],
    ex1: bool,
) -> Result<(), String> {
    ensure(!ex1, "encoder_refusal_voids refuses EX1 collection")?;
    ensure(
        episodes.iter().all(|episode| episode.reset.is_none()),
        "encoder_refusal_voids refuses reset episodes: a retry would replay the same deal",
    )
}

/// The card name of registry id `id`.
pub(crate) fn card_name_v1(id: u16) -> Option<String> {
    crate::card_def::CARD_DEFS
        .get(usize::from(id))
        .map(|def| def.name.to_owned())
}

/// The collection-level decision after every slot finished: the lowest
/// failing slot's outcome first, then the caps. `None` publishes.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collection_stop_v1(
    command: &EncoderRefusalVoidsCommandV1,
    scheduled_slots: usize,
    slot_failures: &BTreeMap<usize, SlotFailureV1>,
    voids: &[EncoderRefusalVoidEntryV1],
    non_natural: &[NonNaturalLedgerEntryV1],
    max_non_natural_episode_fraction: f32,
) -> Option<(CollectionStopReasonV1, Option<usize>, String)> {
    if let Some((&slot, failure)) = slot_failures.iter().next() {
        return Some((failure.reason, Some(slot), failure.text.clone()));
    }
    let config = &command.config;
    let context = &command.context;
    let voided = voided_slots_v1(voids);
    let halted: BTreeSet<usize> = non_natural.iter().map(|entry| entry.slot).collect();
    let union = voided.union(&halted).count();
    if max_non_natural_episode_fraction > 0.0 {
        let fraction = halted.len() as f32 / scheduled_slots as f32;
        if fraction > max_non_natural_episode_fraction {
            return Some((
                CollectionStopReasonV1::NonNaturalCap,
                None,
                format!(
                    "non-natural episode fraction {fraction} exceeds the configured maximum \
                     {max_non_natural_episode_fraction}"
                ),
            ));
        }
    }
    if voided.len() as u64 > u64::from(config.max_voided_slots_per_update) {
        return Some((
            CollectionStopReasonV1::PerUpdateCap,
            None,
            format!(
                "{} voided slots exceed max_voided_slots_per_update {}",
                voided.len(),
                config.max_voided_slots_per_update
            ),
        ));
    }
    if union as u64 > u64::from(config.max_retry_affected_slots_per_update) {
        return Some((
            CollectionStopReasonV1::RetryAffectedUnionCap,
            None,
            format!(
                "{union} retry-affected slots exceed max_retry_affected_slots_per_update {}",
                config.max_retry_affected_slots_per_update
            ),
        ));
    }
    let run_scheduled = context
        .prior_scheduled_slots
        .saturating_add(scheduled_slots as u64);
    let run_voided = context
        .prior_voided_slots
        .saturating_add(voided.len() as u64);
    if run_scheduled >= config.min_run_slots_for_fraction {
        let fraction = run_voided as f64 / run_scheduled as f64;
        if fraction > config.max_run_void_fraction {
            return Some((
                CollectionStopReasonV1::RunCap,
                None,
                format!(
                    "cumulative voided-slot fraction {fraction} ({run_voided}/{run_scheduled}) \
                     exceeds max_run_void_fraction {}",
                    config.max_run_void_fraction
                ),
            ));
        }
    }
    None
}

/// Slots with an attempt voided under an eligible, listed kind (`retried` or
/// `exhausted`); a `fatal` refusal stops the slot without voiding it.
pub(crate) fn voided_slots_v1(voids: &[EncoderRefusalVoidEntryV1]) -> BTreeSet<usize> {
    voids
        .iter()
        .filter(|entry| entry.outcome != VoidOutcomeV1::Fatal)
        .map(|entry| entry.slot)
        .collect()
}

/// Kind-, card- and seat-conditioned void counts with their denominators,
/// and the deduplicated union of voided and non-natural slots. Every rate
/// counts slots: `voided_slots` over `scheduled_slots`. A card's denominator
/// is the scheduled slots whose two decks contain it; a charged card no deck
/// contains (a token) and the no-source bucket `(none)` use every scheduled
/// slot.
pub(crate) fn void_summary_v1(
    command: &EncoderRefusalVoidsCommandV1,
    episodes: &[ExpandedEpisodeV1],
    voids: &[EncoderRefusalVoidEntryV1],
    non_natural: &[NonNaturalLedgerEntryV1],
) -> Result<Value, String> {
    let voided = voided_slots_v1(voids);
    let halted: BTreeSet<usize> = non_natural.iter().map(|entry| entry.slot).collect();
    let union: BTreeSet<usize> = voided.union(&halted).copied().collect();
    let scheduled = episodes.len() as u64;
    let rates = |groups: BTreeMap<String, BTreeSet<usize>>,
                 denominator: &dyn Fn(&str) -> u64|
     -> BTreeMap<String, Value> {
        groups
            .into_iter()
            .map(|(key, slots)| {
                let rate = json!({
                    "voided_slots": slots.len(),
                    "scheduled_slots": denominator(&key),
                });
                (key, rate)
            })
            .collect()
    };
    let mut kinds: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut kind_attempts: BTreeMap<String, u64> = BTreeMap::new();
    let mut roles: BTreeMap<String, BTreeSet<usize>> = ["learner", "opponent"]
        .into_iter()
        .map(|role| (role.to_owned(), BTreeSet::new()))
        .collect();
    let mut seats: BTreeMap<String, BTreeSet<usize>> = ["0", "1"]
        .into_iter()
        .map(|seat| (seat.to_owned(), BTreeSet::new()))
        .collect();
    let mut charged: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    for entry in voids
        .iter()
        .filter(|entry| entry.outcome != VoidOutcomeV1::Fatal)
    {
        let refusal = &entry.refusal;
        kinds
            .entry(refusal.kind.clone())
            .or_default()
            .insert(entry.slot);
        *kind_attempts.entry(refusal.kind.clone()).or_default() += 1;
        let role = if refusal.acting_is_learner {
            "learner"
        } else {
            "opponent"
        };
        roles.entry(role.to_owned()).or_default().insert(entry.slot);
        seats
            .entry(refusal.acting_seat.to_string())
            .or_default()
            .insert(entry.slot);
        let card = refusal
            .last_action_source
            .clone()
            .unwrap_or_else(|| "(none)".to_owned());
        charged.entry(card).or_default().insert(entry.slot);
    }
    // Count every scheduled exposure, including clean slots and updates.
    let mut exposures = BTreeMap::<String, u64>::new();
    let mut in_deck = BTreeMap::<String, BTreeSet<usize>>::new();
    for (slot, episode) in episodes.iter().enumerate() {
        let mut cards = BTreeSet::new();
        for config in episode.configurations()? {
            for &id in config.mainboard() {
                if let Some(name) = card_name_v1(id) {
                    cards.insert(name);
                }
            }
        }
        for card in cards {
            *exposures.entry(card.clone()).or_default() += 1;
            let affected = in_deck.entry(card).or_default();
            if voided.contains(&slot) {
                affected.insert(slot);
            }
        }
    }
    let slots_with = |card: &str| exposures.get(card).copied().unwrap_or_default();
    let mut by_kind = rates(kinds, &|_| scheduled);
    for (kind, value) in &mut by_kind {
        value["attempts"] = json!(kind_attempts[kind]);
    }
    let context = &command.context;
    Ok(json!({
        "scheduled_slots": scheduled,
        "voided_slots": voided,
        "non_natural_slots": halted,
        "retry_affected_union_slots": union,
        "cumulative": {
            "prior_voided_slots": context.prior_voided_slots,
            "prior_scheduled_slots": context.prior_scheduled_slots,
            "voided_slots": context.prior_voided_slots.saturating_add(voided.len() as u64),
            "scheduled_slots": context.prior_scheduled_slots.saturating_add(scheduled),
        },
        "by_kind": by_kind,
        "by_acting_role": rates(roles, &|_| scheduled),
        "by_acting_seat": rates(seats, &|_| scheduled),
        "by_deck_card": rates(in_deck, &slots_with),
        "by_charged_card": rates(charged, &|card| match slots_with(card) {
            0 => scheduled,
            slots => slots,
        }),
    }))
}

/// Writes `collection-stop.json` (after the ledgers) and returns the error.
#[allow(clippy::too_many_arguments)]
pub(crate) fn publish_stop_v1(
    output_directory: &Path,
    command: &EncoderRefusalVoidsCommandV1,
    reason: CollectionStopReasonV1,
    failing_slot: Option<usize>,
    text: String,
    scheduled_slots: usize,
    voids: &[EncoderRefusalVoidEntryV1],
    non_natural: &[NonNaturalLedgerEntryV1],
    void_ledger: &PinnedFileV1,
    non_natural_ledger: Option<&PinnedFileV1>,
) -> String {
    let voided = voided_slots_v1(voids);
    let refused: BTreeSet<usize> = voids.iter().map(|entry| entry.slot).collect();
    let halted: BTreeSet<usize> = non_natural.iter().map(|entry| entry.slot).collect();
    let union: BTreeSet<usize> = voided.union(&halted).copied().collect();
    let record = json!({
        "schema": COLLECTION_STOP_SCHEMA_V1,
        "run_config_sha256": command.context.run_config_sha256,
        "iteration": command.context.iteration,
        "reason": reason,
        "failing_slot": failing_slot,
        "error": text,
        "counts": {
            "scheduled_slots": scheduled_slots,
            "voided_slots": voided,
            "refused_slots": refused,
            "non_natural_slots": halted,
            "retry_affected_union_slots": union,
            "refusal_attempts": voids.len(),
            "non_natural_attempts": non_natural.len(),
            "prior_voided_slots": command.context.prior_voided_slots,
            "prior_scheduled_slots": command.context.prior_scheduled_slots,
        },
        "caps": command.config,
        "encoder_refusal_void_ledger": void_ledger,
        "non_natural_ledger": non_natural_ledger,
    });
    match publish_json(output_directory, COLLECTION_STOP_FILE_V1, &record) {
        Ok(_) => text,
        Err(error) => format!("{text}; collection stop record not written: {error}"),
    }
}

/// Update-side verification over the union of both ledgers: the seed each
/// slot's trajectory must carry. Re-verifies the pinned void ledger against
/// the schedule and the run's eligible kinds, then the attempt numbering
/// across both ledgers; a completed collection holds only `retried` voids and
/// at most `NON_NATURAL_RETRY_LIMIT - 1` failures per slot.
pub fn voided_retry_seed_overrides_v1(
    void_pin: &PinnedFileV1,
    void_attempts: u64,
    non_natural_pin: Option<&PinnedFileV1>,
    eligible_kinds: &[String],
    episodes: &[ExpandedEpisodeV1],
) -> Result<Vec<Option<u64>>, String> {
    let ledger: EncoderRefusalVoidLedgerV1 =
        serde_json::from_slice(&read_pinned_bytes(void_pin)?).map_err(err)?;
    let non_natural = match non_natural_pin {
        Some(pin) => {
            let ledger: NonNaturalLedgerV1 =
                serde_json::from_slice(&read_pinned_bytes(pin)?).map_err(err)?;
            ensure(
                ledger.schema == NON_NATURAL_LEDGER_SCHEMA_V1,
                "non-natural ledger schema differs",
            )?;
            ledger.entries
        }
        None => Vec::new(),
    };
    verify_retry_seed_overrides_v1(
        &ledger,
        void_attempts,
        &non_natural,
        eligible_kinds,
        episodes,
    )
}

fn verify_retry_seed_overrides_v1(
    ledger: &EncoderRefusalVoidLedgerV1,
    void_attempts: u64,
    non_natural: &[NonNaturalLedgerEntryV1],
    eligible_kinds: &[String],
    episodes: &[ExpandedEpisodeV1],
) -> Result<Vec<Option<u64>>, String> {
    ensure(
        !eligible_kinds.is_empty()
            && eligible_kinds.windows(2).all(|pair| pair[0] < pair[1])
            && eligible_kinds
                .iter()
                .all(|kind| RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1.contains(&kind.as_str())),
        "the run's eligible encoder refusal kinds are not a sorted subset of the ruled kinds",
    )?;
    ensure(
        episodes.iter().all(|episode| episode.reset.is_none()),
        "a voided collection cannot hold reset episodes",
    )?;
    ensure(
        ledger.schema == ENCODER_REFUSAL_VOID_LEDGER_SCHEMA_V1,
        "encoder refusal void ledger schema differs",
    )?;
    ensure(
        ledger.entries.len() as u64 == void_attempts,
        "encoder refusal void attempt count differs from its ledger",
    )?;
    // (slot, attempt) -> attempt seed, from both ledgers.
    let mut attempts: BTreeMap<(usize, u32), u64> = BTreeMap::new();
    for entry in &ledger.entries {
        let episode = episodes
            .get(entry.slot)
            .ok_or("encoder refusal void slot is outside the schedule")?;
        let configs = episode.configurations()?;
        ensure(
            entry.episode_id == episode.id
                && entry.decks == episode.selected.each_ref().map(|deck| deck.label.clone())
                && entry.configuration_sha256
                    == configs.each_ref().map(|c| hex(&c.mainboard_sha256_v1()))
                && entry.starting_player == episode.starting_player
                && entry.learner_seat == episode.learner_seat
                && entry.scheduled_seed == episode.seed,
            "encoder refusal void entry does not match the scheduled episode",
        )?;
        ensure(
            entry.outcome == VoidOutcomeV1::Retried,
            "a completed collection holds a fatal or exhausted encoder refusal",
        )?;
        ensure(
            entry.refusal.eligible
                && RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1.contains(&entry.refusal.kind.as_str())
                && eligible_kinds.contains(&entry.refusal.kind),
            "encoder refusal void kind is not listed by the run",
        )?;
        ensure(
            attempts
                .insert((entry.slot, entry.attempt), entry.attempt_seed)
                .is_none(),
            "encoder refusal void ledger repeats a slot attempt",
        )?;
    }
    for entry in non_natural {
        let episode = episodes
            .get(entry.slot)
            .ok_or("non-natural ledger slot is outside the schedule")?;
        ensure(
            entry.episode_id == episode.id
                && entry.decks == episode.selected.each_ref().map(|deck| deck.label.clone())
                && entry.starting_player == episode.starting_player,
            "non-natural ledger entry does not match the scheduled episode",
        )?;
        #[cfg(feature = "eternal-fixtures")]
        m3_halt_charge_v1::check(
            entry.charge.as_ref(),
            episode.hand_knowledge_by_name_v2,
            entry.step,
        )?;
        ensure(
            attempts
                .insert((entry.slot, entry.attempt), entry.seed)
                .is_none(),
            "a slot attempt appears in both ledgers",
        )?;
    }
    let mut failed = vec![0u32; episodes.len()];
    for (&(slot, attempt), &seed) in &attempts {
        let episode = &episodes[slot];
        ensure(
            attempt == failed[slot] + 1,
            "ledgered attempts are not contiguous from the first attempt",
        )?;
        let expected = if attempt == 1 {
            episode.seed
        } else {
            derived_retry_seed_v1(&episode.id, episode.seed, attempt - 1)
        };
        ensure(
            seed == expected,
            "ledgered attempt seed does not re-derive from the schedule",
        )?;
        failed[slot] += 1;
        ensure(
            failed[slot] < NON_NATURAL_RETRY_LIMIT,
            "ledgers record a slot that exhausted its retry budget",
        )?;
    }
    Ok(failed
        .iter()
        .zip(episodes)
        .map(|(failed, episode)| {
            (*failed > 0).then(|| derived_retry_seed_v1(&episode.id, episode.seed, *failed))
        })
        .collect())
}

/// Re-derive both the shared retry chain and the cumulative counts before
/// accepting a saved collection or reusing it across a restart.
pub(crate) fn validate_completed_void_collection_v1(
    document: &Value,
    command: &EncoderRefusalVoidsCommandV1,
    episodes: &[ExpandedEpisodeV1],
    max_non_natural_episode_fraction: f32,
) -> Result<Vec<Option<u64>>, String> {
    ensure(
        document.get("encoder_refusal_voids") == Some(&json!(command)),
        "collection encoder refusal void context differs from the run",
    )?;
    let void_pin: PinnedFileV1 =
        serde_json::from_value(document["encoder_refusal_void_ledger"].clone()).map_err(err)?;
    let voids: EncoderRefusalVoidLedgerV1 =
        serde_json::from_slice(&read_pinned_bytes(&void_pin)?).map_err(err)?;
    let attempts = document["encoder_refusal_attempts"]
        .as_u64()
        .ok_or("collection encoder refusal attempt count is missing")?;
    let non_natural = match document.get("non_natural_ledger") {
        None | Some(Value::Null) => Vec::new(),
        Some(pin) => {
            let pin: PinnedFileV1 = serde_json::from_value(pin.clone()).map_err(err)?;
            let ledger: NonNaturalLedgerV1 =
                serde_json::from_slice(&read_pinned_bytes(&pin)?).map_err(err)?;
            ensure(
                ledger.schema == NON_NATURAL_LEDGER_SCHEMA_V1,
                "non-natural ledger schema differs",
            )?;
            ledger.entries
        }
    };
    let seeds = verify_retry_seed_overrides_v1(
        &voids,
        attempts,
        &non_natural,
        &command.config.eligible_kinds,
        episodes,
    )?;
    ensure(
        max_non_natural_episode_fraction > 0.0 || non_natural.is_empty(),
        "void collection has undeclared non-natural retries",
    )?;
    ensure(
        collection_stop_v1(
            command,
            episodes.len(),
            &BTreeMap::new(),
            &voids.entries,
            &non_natural,
            max_non_natural_episode_fraction,
        )
        .is_none(),
        "saved collection exceeded its retry limits",
    )?;
    let summary = void_summary_v1(command, episodes, &voids.entries, &non_natural)?;
    ensure(
        document.get("encoder_refusal_void_summary") == Some(&summary),
        "collection encoder refusal void summary differs from its ledger",
    )?;
    Ok(seeds)
}

// ---- Test-only injection ------------------------------------------------------
//
// A process-wide set of (attempt seed, policy step) at which the V4 encode is
// replaced by a typed refusal, and of attempt seeds whose collection panics.
// Distinct seeds per test keep concurrent tests apart, as for
// `FORCE_NON_NATURAL_SEEDS_FOR_TEST_V1`.

#[cfg(test)]
type InjectedRefusalsV1 =
    std::collections::BTreeMap<(u64, u64), crate::flat_policy_v2::FlatDecisionErrorV2>;

#[cfg(test)]
static INJECTED_REFUSALS_FOR_TEST_V1: std::sync::Mutex<InjectedRefusalsV1> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

#[cfg(test)]
static INJECTED_PANICS_FOR_TEST_V1: std::sync::Mutex<BTreeSet<u64>> =
    std::sync::Mutex::new(BTreeSet::new());

#[cfg(test)]
thread_local! {
    /// How many refusals this thread has recorded, or begun to.
    pub(super) static RECORDED_FOR_TEST_V1: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn inject_refusal_for_test_v1(
    seed: u64,
    step: u64,
    error: crate::flat_policy_v2::FlatDecisionErrorV2,
) {
    INJECTED_REFUSALS_FOR_TEST_V1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert((seed, step), error);
}

#[cfg(test)]
pub(crate) fn inject_panic_for_test_v1(seed: u64) {
    INJECTED_PANICS_FOR_TEST_V1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(seed);
}

#[cfg(test)]
pub(crate) fn injected_refusal_v1(
    seed: u64,
    step: u64,
) -> Option<crate::flat_policy_v2::FlatDecisionErrorV2> {
    INJECTED_REFUSALS_FOR_TEST_V1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(seed, step))
        .copied()
}

#[cfg(not(test))]
pub(crate) fn injected_refusal_v1(
    _seed: u64,
    _step: u64,
) -> Option<crate::flat_policy_v2::FlatDecisionErrorV2> {
    None
}

#[cfg(test)]
pub(crate) fn panic_if_injected_v1(seed: u64) {
    let injected = INJECTED_PANICS_FOR_TEST_V1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&seed);
    if injected {
        panic!("injected collection panic at seed {seed}");
    }
}

#[cfg(not(test))]
pub(crate) fn panic_if_injected_v1(_seed: u64) {}

#[cfg(test)]
static FAIL_AFTER_LEDGERS_FOR_TEST_V1: std::sync::Mutex<BTreeSet<PathBuf>> =
    std::sync::Mutex::new(BTreeSet::new());

/// Tests: models a process killed after the ledgers are written and before
/// either final record, for the output directory `directory`.
#[cfg(test)]
pub(crate) fn inject_failure_after_ledgers_for_test_v1(directory: &Path) {
    FAIL_AFTER_LEDGERS_FOR_TEST_V1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(directory.to_path_buf());
}

#[cfg(test)]
pub(crate) fn fail_after_ledgers_for_test_v1(directory: &Path) -> Result<(), String> {
    let injected = FAIL_AFTER_LEDGERS_FOR_TEST_V1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(directory);
    ensure(!injected, "injected failure after the ledgers")
}

#[cfg(not(test))]
pub(crate) fn fail_after_ledgers_for_test_v1(_directory: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
pub(super) mod tests;
