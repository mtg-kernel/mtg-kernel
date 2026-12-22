//! The Stage 4a lawful sampler (RUNNER.md section 1).
//!
//! One sample of the acting player's information set:
//! 1. the V4 whole-object determinization in `FutureChanceV3` mode: own and
//!    opponent unknown hand/library objects are shuffled within their owner,
//!    a pending library search keeps its offered cards (`plan_future_v3`),
//!    hidden objects referenced by triggers, stack items or other engine
//!    records make the sample fail (it is rejected, never pinned), and the
//!    future engine randomness is replaced by a fresh stream;
//! 2. the public deck prior: the opponent's unknown cards are replaced by a
//!    draw from one registered experiment deck, chosen uniformly among the
//!    decks consistent with the opponent's publicly observed card
//!    multiplicities. The true opponent deck is never read. Own registration
//!    is known, so the actor's own unknown cards keep the true remaining
//!    multiset (step 1). A hidden object whose definition a live stack item
//!    freezes in a public source contract (`contract_pinned`) keeps its
//!    definition and counts as observed (mtg-kernel#380).
//!
//! The V4 sampler then rebuilds the live candidates and fails the sample if
//! anything the actor observes changed. Every failure is a declared
//! rejection: the caller never retries the seed.
//!
//! This is an explicitly approximate sampling convention, not a posterior.

use crate::card_def::CARD_DEFS;
use crate::ids::{ObjectId, PlayerId};
use crate::rl_session::{
    FastActorSessionV1, PreparedV4SearchRootV1, V4BoundaryEncodingFailureV1, V4BoundaryScratchV1,
    V4SearchSampleMode, V4SearchStateErrorV1,
};
use crate::runtime_decks::RUNTIME_DECKS;
use crate::state::{GameState, ObjectStateV4, SplitMix64, Zone};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

pub(crate) const SAMPLER_VERSION: &str =
    "stage4a-sampler-v1: V4 FutureChanceV3 whole-object determinization + uniform public deck prior";

/// The registered experiment decks the prior ranges over.
#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct DeckPrior {
    /// Sorted card-definition multiset per deck.
    decks: Vec<Vec<u16>>,
    ids: Vec<&'static str>,
}

impl DeckPrior {
    /// Condition the approximate public prior on every supplied actor-visible
    /// frame. Handles deduplicate only within a frame; cross-frame card counts use
    /// per-card maxima because hidden shuffle breaks physical-copy continuity.
    /// This uses only transported public/known-card objects, never private state.
    pub(crate) fn with_visible_history(
        mut self,
        history: &[super::e_supported::VisibleFrame],
        actor: PlayerId,
    ) -> Self {
        fn cards(
            v: &serde_json::Value,
            owner: &str,
            out: &mut std::collections::BTreeMap<u64, u16>,
        ) {
            match v {
                serde_json::Value::Object(m) => {
                    if m.contains_key("card_name")
                        && m.get("is_token").and_then(serde_json::Value::as_bool) != Some(true)
                    {
                        if let Some(stable) = m.get("stable") {
                            if stable.get("owner").and_then(serde_json::Value::as_str)
                                == Some(owner)
                            {
                                if let (Some(id), Some(card)) = (
                                    stable.get("arena_id").and_then(serde_json::Value::as_u64),
                                    stable.get("card_db_id").and_then(serde_json::Value::as_u64),
                                ) {
                                    out.insert(id, card as u16);
                                }
                            }
                        }
                    }
                    for value in m.values() {
                        cards(value, owner, out);
                    }
                }
                serde_json::Value::Array(a) => {
                    for value in a {
                        cards(value, owner, out);
                    }
                }
                _ => {}
            }
        }
        let owner = if actor.opponent().index() == 0 {
            "p0"
        } else {
            "p1"
        };
        let mut maxima: std::collections::BTreeMap<u16, usize> = Default::default();
        for frame in history {
            let mut visible = std::collections::BTreeMap::new();
            cards(&frame.observation, owner, &mut visible);
            let mut counts: std::collections::BTreeMap<u16, usize> = Default::default();
            for card in visible.values() {
                *counts.entry(*card).or_default() += 1;
            }
            for (card, count) in counts {
                let maximum = maxima.entry(card).or_default();
                *maximum = (*maximum).max(count);
            }
        }
        let visible: Vec<_> = maxima
            .into_iter()
            .flat_map(|(card, count)| std::iter::repeat_n(card, count))
            .collect();
        let keep: Vec<_> = (0..self.decks.len())
            .filter(|&i| is_submultiset(&visible, &self.decks[i]))
            .collect();
        self.ids = keep.iter().map(|&i| self.ids[i]).collect();
        self.decks = keep.iter().map(|&i| self.decks[i].clone()).collect();
        self
    }
    pub(crate) fn new(deck_indices: &[usize]) -> Self {
        let mut decks = Vec::new();
        let mut ids = Vec::new();
        for &i in deck_indices {
            let mut cards = RUNTIME_DECKS[i].card_ids.to_vec();
            cards.sort_unstable();
            decks.push(cards);
            ids.push(RUNTIME_DECKS[i].id);
        }
        Self { decks, ids }
    }

    pub(crate) fn ids(&self) -> &[&'static str] {
        &self.ids
    }

    /// Decks whose multiset contains `observed` (sorted) and whose size is
    /// `total`.
    fn consistent(&self, observed: &[u16], total: usize) -> Vec<usize> {
        (0..self.decks.len())
            .filter(|&d| self.decks[d].len() == total && is_submultiset(observed, &self.decks[d]))
            .collect()
    }
}

/// Both sorted.
fn is_submultiset(small: &[u16], big: &[u16]) -> bool {
    let mut j = 0;
    for &x in small {
        while j < big.len() && big[j] < x {
            j += 1;
        }
        if j == big.len() || big[j] != x {
            return false;
        }
        j += 1;
    }
    true
}

/// `big` minus `small` (both sorted; `small` must be a submultiset).
fn difference(big: &[u16], small: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(big.len().saturating_sub(small.len()));
    let mut j = 0;
    for &x in big {
        if j < small.len() && small[j] == x {
            j += 1;
        } else {
            out.push(x);
        }
    }
    out
}

/// Unbiased draw in [0, bound), as in the V4 sampler.
fn draw(rng: &mut SplitMix64, bound: u64) -> usize {
    let threshold = bound.wrapping_neg() % bound;
    loop {
        let value = rng.next_u64();
        if value >= threshold {
            return (value % bound) as usize;
        }
    }
}

/// The prior's own stream, separate from the hidden-pool shuffle and the
/// future-chance stream that the V4 sampler derives from the same seed.
fn prior_seed(seed: u64) -> u64 {
    let mut hash = Sha256::new();
    hash.update(b"mtg-kernel/stage4a-deck-prior/v1\0");
    hash.update(seed.to_le_bytes());
    let bytes = hash.finalize();
    u64::from_le_bytes(bytes[..8].try_into().expect("eight digest bytes"))
}

/// Objects whose definition a live stack item, or the pending effect's
/// resolving item, freezes in a public source contract. The observation
/// encoder checks each one's live `card_def` against that contract
/// (`engine.rs` `validate_ability_source_contract` and
/// `validate_historical_ability_source_contract`, `rl.rs` `stack_source_ref`),
/// so the prior must not relabel them: their identity is public even when
/// the object is back in a hidden zone (Lembas shuffling itself into its
/// owner's library while its ability waits, mtg-kernel#380).
fn contract_pinned(state: &GameState) -> HashSet<ObjectId> {
    let mut pinned = HashSet::new();
    let items = state.stack.iter().chain(
        state
            .engine
            .pending_effect
            .as_ref()
            .map(|pending| &pending.resolving_item),
    );
    for item in items {
        let v4 = &item.v4;
        pinned.extend(v4.ability_source_contract.as_ref().map(|c| c.source));
        pinned.extend(v4.source_contract.as_ref().map(|c| c.source));
        pinned.extend(v4.madness_source_contract.as_ref().map(|c| c.source));
        pinned.extend(v4.granted_by.as_ref().map(|c| c.source));
        if let Some(grant) = &v4.cauldron_grant.0 {
            pinned.insert(grant.host.source);
            pinned.insert(grant.donor.source);
        }
    }
    pinned
}

/// The opponent's unknown slots from `actor`'s view, in the V4 sampler's
/// canonical order (hand indices, then library indices).
fn unknown_slots(state: &GameState, actor: PlayerId, owner: PlayerId) -> Vec<ObjectId> {
    let mut slots = Vec::new();
    unknown_slots_filtered_into(state, actor, owner, None, &mut slots);
    slots
}

fn unknown_slots_filtered_into(
    state: &GameState,
    actor: PlayerId,
    owner: PlayerId,
    pinned: Option<&HashSet<ObjectId>>,
    slots: &mut Vec<ObjectId>,
) {
    slots.clear();
    let p = &state.players[owner.index()];
    let known_hand = state.known_hand_cards(actor, owner);
    for &id in &p.hand {
        if pinned.is_some_and(|set| set.contains(&id)) {
            continue;
        }
        let generation = state.objects.get(id).zone_change_count;
        if !known_hand
            .iter()
            .any(|k| k.object == id && k.zone_change_count == generation)
        {
            slots.push(id);
        }
    }
    let known_lib = state.known_library_cards(actor, owner);
    for (i, &id) in p.library.iter().enumerate() {
        if pinned.is_some_and(|set| set.contains(&id)) {
            continue;
        }
        let generation = state.objects.get(id).zone_change_count;
        if !known_lib.iter().any(|k| {
            k.position as usize == i && k.object == id && k.zone_change_count == generation
        }) {
            slots.push(id);
        }
    }
}

/// Opponent-owned physical cards outside the unknown slots: public zones and
/// cards the actor knows in the opponent's hand or library (sorted).
fn observed_cards(state: &GameState, owner: PlayerId, unknown: &HashSet<ObjectId>) -> Vec<u16> {
    let mut observed: Vec<u16> = state
        .objects
        .iter()
        .filter(|(id, o)| {
            o.owner == owner
                && !o.v4.is_token
                && o.spell_copy_origin.is_none()
                && !unknown.contains(id)
                // The command zone holds no card of the pool's decks; the W1
                // canonical export (x_kernel_infoset_v1) parks its inert
                // history tombstones there, which are not deck cards.
                && matches!(
                    o.zone,
                    Zone::Hand
                        | Zone::Library
                        | Zone::Battlefield
                        | Zone::Graveyard
                        | Zone::Exile
                        | Zone::Stack
                )
        })
        .map(|(_, o)| o.card_def)
        .collect();
    observed.sort_unstable();
    observed
}

/// The prior step on a sampled state. Returns the chosen deck's index into
/// the prior (diagnostic only; nothing downstream reads it).
pub(crate) fn apply_deck_prior(
    state: &mut GameState,
    actor: PlayerId,
    prior: &DeckPrior,
    seed: u64,
) -> Result<usize, String> {
    let pins = contract_pinned(state);
    apply_prior_with_pins(state, actor, prior, seed, pins)
}

/// Spellbench's human-play prior also preserves historical public sources
/// that have left the battlefield. See pauper_play.rs for attribution.
pub(super) fn apply_fast_prior(
    state: &mut GameState,
    actor: PlayerId,
    prior: &DeckPrior,
    seed: u64,
) -> Result<usize, String> {
    let mut pinned = contract_pinned(state);
    // Only objects in unknown hand or library slots can be relabeled.
    // A ceased source has no such slot. Preserve a public trigger source
    // awaiting its target even if it has moved to a hidden zone.
    for trigger in &state.engine.pending_triggers {
        if trigger.controller == actor
            && crate::trigger::pending_trigger_hidden_source_v1(state, trigger)
        {
            pinned.extend(trigger.source_contract.as_ref().map(|c| c.source));
        }
    }
    // Avenging Hunter is the only source of the Initiative in this pool.
    if let Some(c) = state.engine.initiative_source.filter(|c| {
        state.initiative.is_some()
            && c.zone == Zone::Battlefield
            && CARD_DEFS
                .get(c.card_def as usize)
                .is_some_and(|d| d.name == "Avenging Hunter")
    }) {
        pinned.insert(c.source);
    }
    apply_prior_with_pins(state, actor, prior, seed, pinned)
}

fn apply_prior_with_pins(
    state: &mut GameState,
    actor: PlayerId,
    prior: &DeckPrior,
    seed: u64,
    pinned: HashSet<ObjectId>,
) -> Result<usize, String> {
    let opp = actor.opponent();
    // Contract-pinned objects keep their definition and count as observed.
    // With none among the unknown slots this is the original prior, draw for
    // draw; otherwise the remainder (and so every slot's draw) changes.
    let slots: Vec<ObjectId> = unknown_slots(state, actor, opp)
        .into_iter()
        .filter(|id| !pinned.contains(id))
        .collect();
    let unknown: HashSet<ObjectId> = slots.iter().copied().collect();
    if unknown.len() != slots.len() {
        return Err("duplicate unknown slot".into());
    }
    let observed = observed_cards(state, opp, &unknown);
    let total = observed.len() + slots.len();
    let consistent = prior.consistent(&observed, total);
    if consistent.is_empty() {
        return Err(format!(
            "no registered deck is consistent with {} observed of {total} cards",
            observed.len()
        ));
    }
    let mut rng = SplitMix64::seed(prior_seed(seed));
    let chosen = consistent[draw(&mut rng, consistent.len() as u64)];
    let mut remaining = difference(&prior.decks[chosen], &observed);
    if remaining.len() != slots.len() {
        return Err("prior remainder differs from the unknown slot count".into());
    }
    for i in (1..remaining.len()).rev() {
        let j = draw(&mut rng, (i + 1) as u64);
        remaining.swap(i, j);
    }
    for (&id, &def) in slots.iter().zip(&remaining) {
        let obj = state.objects.get_mut(id);
        obj.card_def = def;
        obj.name = CARD_DEFS[def as usize].name.to_string();
        obj.v4 = ObjectStateV4::from_card_def(def);
    }
    Ok(chosen)
}

/// A successful sample: the world and the prior's deck choice.
pub(crate) struct Sample {
    pub(crate) world: FastActorSessionV1,
    pub(crate) prior_deck: usize,
}

/// One lawful sample of the current actor's information set. `Err` is a
/// declared rejection with its kind; never retry the seed.
pub(crate) fn sample(
    session: &FastActorSessionV1,
    seed: u64,
    prior: &DeckPrior,
) -> Result<Sample, String> {
    sample_recorded(session, seed, prior, &mut None)
}

/// `sample`, also handing back the encoder stage and inner error when the
/// sampled world's boundary fails to encode (recording only, mtg-kernel#380).
/// The returned result, including the rejection string, is `sample`'s.
pub(crate) fn sample_recorded(
    session: &FastActorSessionV1,
    seed: u64,
    prior: &DeckPrior,
    encoding_failure: &mut Option<V4BoundaryEncodingFailureV1>,
) -> Result<Sample, String> {
    let mut chosen = None;
    let mut hook_error = None;
    let world = session
        .kernel_search_redeterminized_clone_hooked_v4(
            seed,
            V4SearchSampleMode::FutureChanceV3,
            |state, actor| match apply_deck_prior(state, actor, prior, seed) {
                Ok(d) => {
                    chosen = Some(d);
                    Ok(())
                }
                Err(e) => {
                    hook_error = Some(e);
                    Err(V4SearchStateErrorV1::SampleHookRejected)
                }
            },
            encoding_failure,
        )
        .map_err(|e| match &hook_error {
            Some(h) => format!("{e:?}: {h}"),
            None => format!("{e:?}"),
        })?;
    Ok(Sample {
        world,
        prior_deck: chosen.ok_or("deck prior hook did not run")?,
    })
}

/// Reusable root preparation and scratch buffers for sampling many lawful
/// worlds from one immutable root `FastActorSessionV1`.
pub(crate) struct PreparedRootSampler {
    v4_root: PreparedV4SearchRootV1,
    boundary_scratch: V4BoundaryScratchV1,
    prior: Result<PreparedRootPriorOk, String>,
    slots_scratch: Vec<ObjectId>,
    remaining_scratch: Vec<u16>,
}

struct PreparedRootPriorOk {
    pinned: HashSet<ObjectId>,
    slot_count: usize,
    consistent: Vec<(usize, Vec<u16>)>,
}

impl PreparedRootSampler {
    pub(crate) fn new(session: &FastActorSessionV1, prior: &DeckPrior) -> Self {
        let v4_root = session.prepare_v4_search_root_v1(V4SearchSampleMode::FutureChanceV3);
        let prepared_prior = (|| -> Result<PreparedRootPriorOk, String> {
            let Some(d) = super::play::decision(session) else {
                return Err("no live decision".into());
            };
            let actor = super::play::acting(&d);
            let opp = actor.opponent();
            let state = session.game_state();
            let pinned = contract_pinned(state);
            let mut slots = Vec::new();
            unknown_slots_filtered_into(state, actor, opp, Some(&pinned), &mut slots);
            let unknown: HashSet<ObjectId> = slots.iter().copied().collect();
            if unknown.len() != slots.len() {
                return Err("duplicate unknown slot".into());
            }
            let observed = observed_cards(state, opp, &unknown);
            let total = observed.len() + slots.len();
            let indices = prior.consistent(&observed, total);
            if indices.is_empty() {
                return Err(format!(
                    "no registered deck is consistent with {} observed of {total} cards",
                    observed.len()
                ));
            }
            let consistent = indices
                .into_iter()
                .map(|idx| (idx, difference(&prior.decks[idx], &observed)))
                .collect();
            Ok(PreparedRootPriorOk {
                pinned,
                slot_count: slots.len(),
                consistent,
            })
        })();
        Self {
            v4_root,
            boundary_scratch: V4BoundaryScratchV1::default(),
            prior: prepared_prior,
            slots_scratch: Vec::new(),
            remaining_scratch: Vec::new(),
        }
    }

    pub(crate) fn sample_recorded(
        &mut self,
        session: &FastActorSessionV1,
        seed: u64,
        prior: &DeckPrior,
        encoding_failure: &mut Option<V4BoundaryEncodingFailureV1>,
    ) -> Result<Sample, String> {
        let mut chosen = None;
        let mut hook_error = None;
        let PreparedRootSampler {
            v4_root,
            boundary_scratch,
            prior: prepared_prior,
            slots_scratch,
            remaining_scratch,
        } = self;
        let world = session
            .kernel_search_redeterminized_clone_prepared_hooked_v4(
                v4_root,
                boundary_scratch,
                seed,
                |state, actor| {
                    let result = match prepared_prior {
                        Err(msg) => Err(msg.clone()),
                        Ok(prep) => {
                            unknown_slots_filtered_into(
                                state,
                                actor,
                                actor.opponent(),
                                Some(&prep.pinned),
                                slots_scratch,
                            );
                            if slots_scratch.len() != prep.slot_count {
                                apply_deck_prior(state, actor, prior, seed)
                            } else {
                                let mut rng = SplitMix64::seed(prior_seed(seed));
                                let pos = draw(&mut rng, prep.consistent.len() as u64);
                                let (deck_idx, ref base_rem) = prep.consistent[pos];
                                if base_rem.len() != slots_scratch.len() {
                                    Err("prior remainder differs from the unknown slot count"
                                        .into())
                                } else {
                                    remaining_scratch.clear();
                                    remaining_scratch.extend_from_slice(base_rem);
                                    for i in (1..remaining_scratch.len()).rev() {
                                        let j = draw(&mut rng, (i + 1) as u64);
                                        remaining_scratch.swap(i, j);
                                    }
                                    for (&id, &def) in slots_scratch.iter().zip(&*remaining_scratch)
                                    {
                                        let obj = state.objects.get_mut(id);
                                        obj.card_def = def;
                                        obj.name = CARD_DEFS[def as usize].name.to_string();
                                        obj.v4 = ObjectStateV4::from_card_def(def);
                                    }
                                    Ok(deck_idx)
                                }
                            }
                        }
                    };
                    match result {
                        Ok(d) => {
                            chosen = Some(d);
                            Ok(())
                        }
                        Err(e) => {
                            hook_error = Some(e);
                            Err(V4SearchStateErrorV1::SampleHookRejected)
                        }
                    }
                },
                encoding_failure,
                None,
            )
            .map_err(|e| match &hook_error {
                Some(h) => format!("{e:?}: {h}"),
                None => format!("{e:?}"),
            })?;
        Ok(Sample {
            world,
            prior_deck: chosen.ok_or("deck prior hook did not run")?,
        })
    }
}

/// SD1's opt-in world lifecycle for E's selection simulations (collab
/// LANES/search-diagnostic-20261108/DESIGN.md v4 section 3.1, E1). Every mode
/// installs fresh future engine randomness per simulation, derived from the
/// simulation's seed exactly as `FutureChanceV3` derives it; they differ only
/// in the hidden state each simulation starts from.
///
/// - `Fresh` (unset, the default): one lawful sample per simulation
///   (`sample_recorded`), byte for byte the existing behavior.
/// - `TrueV1` (`true-v1`, omniscient diagnostic, never deployable): the
///   realized root state with no redeterminization (both libraries keep their
///   realized order, the opponent's hand and deck are the real ones).
/// - `PinnedV1` (`pinned-v1`): one lawful `FutureChanceV3` sample per tree
///   (the first accepted sample among the tree's pinned seed ordinals) pins
///   the opponent's hidden state and both library orders, our own draws
///   included; each simulation replaces the future randomness only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum WorldMode {
    #[default]
    Fresh,
    TrueV1,
    PinnedV1,
    /// `true-hand-v1` (SD1's TH probe, E5; diagnostic only): per simulation,
    /// the opponent's realized hand and deck (no deck prior, no hand
    /// redeterminization), each owner's unknown library slots reshuffled
    /// within owner, fresh future randomness.
    TrueHandV1,
    /// `true-own-library-v1` (SD1's TL probe, E5; diagnostic only): per
    /// simulation, the opponent sampled as in `Fresh` (whole-object shuffle of
    /// its unknown slots and the deck prior), the actor's own library left in
    /// its realized order, fresh future randomness.
    TrueOwnLibraryV1,
    /// `census-v1` (collab LANES/searchprobe-20261111; measurement only):
    /// per simulation, the root resampled for the acting seat's information
    /// by `census_redeterminized_clone_v1` (the world model the pricing
    /// lane scores in), then fresh future randomness. Never parsed from the
    /// environment; constructed only by `search_probe.rs` (CUDA feature).
    #[cfg_attr(
        not(feature = "experimental-burn-net8-packed-cuda-v1"),
        allow(dead_code)
    )]
    CensusV1,
}

/// The environment switch of the s4a-budget runner (SD1's game harness);
/// every other mode refuses it, and searches never read it themselves.
pub(crate) const WORLD_ENV: &str = "S4A_WORLD";

impl WorldMode {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        match text {
            "fresh" => Ok(Self::Fresh),
            "true-v1" => Ok(Self::TrueV1),
            "pinned-v1" => Ok(Self::PinnedV1),
            "true-hand-v1" => Ok(Self::TrueHandV1),
            "true-own-library-v1" => Ok(Self::TrueOwnLibraryV1),
            other => Err(format!(
                "{WORLD_ENV}: unknown world mode {other:?} (fresh, true-v1, pinned-v1, \
                 true-hand-v1, true-own-library-v1)"
            )),
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::TrueV1 => "true-v1",
            Self::PinnedV1 => "pinned-v1",
            Self::TrueHandV1 => "true-hand-v1",
            Self::TrueOwnLibraryV1 => "true-own-library-v1",
            Self::CensusV1 => "census-v1",
        }
    }

    /// The process setting: `S4A_WORLD` unset is `Fresh`.
    pub(crate) fn from_env() -> Result<Self, String> {
        match std::env::var(WORLD_ENV) {
            Err(std::env::VarError::NotPresent) => Ok(Self::Fresh),
            Err(e) => Err(format!("{WORLD_ENV}: {e}")),
            Ok(v) => Self::parse(&v),
        }
    }
}

/// One simulation's world under a non-default mode: a clone of `base` (the
/// realized root for `TrueV1`, the tree's pinned sample for `PinnedV1`) with
/// the future randomness `FutureChanceV3` would derive from `seed`.
pub(crate) fn fresh_future_world(base: &FastActorSessionV1, seed: u64) -> FastActorSessionV1 {
    base.kernel_clone_with_future_randomness_v1(crate::rl_session::future_chance_seed_v3(seed))
}

/// One partial-information sample (SD1's TH and TL probes): `FutureChanceV3`
/// with the whole-object shuffle restricted by `filter`, the deck prior
/// applied only when `prior_on` (TL), and the same rejection rules (a
/// rejection is declared and never retried). `TH` keeps the opponent's real
/// cards, so it never reads the prior.
pub(crate) fn sample_partial_recorded(
    session: &FastActorSessionV1,
    seed: u64,
    prior: &DeckPrior,
    filter: crate::rl_session::SlotFilterV1,
    prior_on: bool,
    encoding_failure: &mut Option<V4BoundaryEncodingFailureV1>,
) -> Result<FastActorSessionV1, String> {
    let mut hook_error = None;
    session
        .kernel_search_partial_clone_hooked_v1(
            seed,
            filter,
            |state, actor| {
                if !prior_on {
                    return Ok(());
                }
                match apply_deck_prior(state, actor, prior, seed) {
                    Ok(_) => Ok(()),
                    Err(e) => {
                        hook_error = Some(e);
                        Err(V4SearchStateErrorV1::SampleHookRejected)
                    }
                }
            },
            encoding_failure,
        )
        .map_err(|e| match &hook_error {
            Some(h) => format!("{e:?}: {h}"),
            None => format!("{e:?}"),
        })
}

#[cfg(test)]
pub(crate) mod lembas_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn e_supported_prior_uses_visible_multiplicity_without_hidden_copy_identity() {
        use super::super::e_supported::VisibleFrame;
        let prior = DeckPrior::new(&[0]);
        let card = prior.decks[0][0];
        let count = prior.decks[0].iter().filter(|&&c| c == card).count();
        let object = |id| {
            serde_json::json!({"card_name":"visible","stable":{
            "arena_id":id,"owner":"p1","card_db_id":card}})
        };
        let frame = |cards: Vec<serde_json::Value>| VisibleFrame {
            observation: serde_json::json!({"known_hand_cards":[[],cards]}),
            menu: vec![],
            selected: 0,
        };
        // Separate one-card reveals cannot establish distinct physical copies.
        let sequential: Vec<_> = (0..count + 1)
            .map(|i| frame(vec![object(i as u64)]))
            .collect();
        assert_eq!(
            prior
                .clone()
                .with_visible_history(&sequential, PlayerId(0))
                .ids()
                .len(),
            1
        );
        let repeated: Vec<_> = (0..count + 1).map(|_| frame(vec![object(1)])).collect();
        assert_eq!(
            prior
                .clone()
                .with_visible_history(&repeated, PlayerId(0))
                .ids(),
            prior
                .clone()
                .with_visible_history(&sequential, PlayerId(0))
                .ids()
        );
        // Simultaneously visible distinct copies do establish multiplicity.
        let simultaneous = vec![frame((0..count + 1).map(|i| object(i as u64)).collect())];
        assert!(prior
            .clone()
            .with_visible_history(&simultaneous, PlayerId(0))
            .ids()
            .is_empty());
        // Two representations of one visible object never count twice.
        let duplicate = vec![frame(vec![object(1); count + 1])];
        assert_eq!(
            prior
                .with_visible_history(&duplicate, PlayerId(0))
                .ids()
                .len(),
            1
        );
    }

    #[test]
    fn multiset_helpers() {
        assert!(is_submultiset(&[1, 2, 2], &[1, 2, 2, 3]));
        assert!(!is_submultiset(&[1, 2, 2, 2], &[1, 2, 2, 3]));
        assert!(!is_submultiset(&[4], &[1, 2, 3]));
        assert!(is_submultiset(&[], &[1]));
        assert_eq!(difference(&[1, 2, 2, 3, 5], &[2, 5]), vec![1, 2, 3]);
    }

    #[test]
    fn every_registered_experiment_deck_is_a_prior_member() {
        let prior = DeckPrior::new(&(0..9).collect::<Vec<_>>());
        assert_eq!(prior.ids().len(), 9);
        for d in 0..9 {
            // An empty observation is consistent with every deck of its size.
            let total = prior.decks[d].len();
            assert!(prior.consistent(&[], total).contains(&d));
            // A deck's own full list is consistent with itself.
            assert!(prior.consistent(&prior.decks[d], total).contains(&d));
        }
    }

    #[test]
    fn prepared_root_sampler_matches_unprepared_world_for_world() {
        use crate::rl_session::FastActorResponseV1;
        let prior = DeckPrior::new(&(0..9).collect::<Vec<_>>());
        let mut session = FastActorSessionV1::reset_with_decks_and_limits_flat_action_v3(
            9991,
            20_261_113,
            400,
            40_000,
            ["Rally".to_string(), "Burn".to_string()],
        )
        .unwrap();
        let mut roots = Vec::new();
        for _ in 0..24 {
            let FastActorResponseV1::Decision(d) = session.current_response() else {
                break;
            };
            if d.legal_action_count >= 2 {
                roots.push(session.clone());
                if roots.len() >= 4 {
                    break;
                }
            }
            session.step(d.episode_id, d.step, 0).unwrap();
        }
        assert!(!roots.is_empty());
        for root in &roots {
            let mut prepared = PreparedRootSampler::new(root, &prior);
            for seed in 1..=32 {
                let mut f_a = None;
                let mut f_b = None;
                let a = sample_recorded(root, seed, &prior, &mut f_a);
                let b = prepared.sample_recorded(root, seed, &prior, &mut f_b);
                assert_eq!(f_a, f_b, "seed {seed}");
                match (a, b) {
                    (Ok(sa), Ok(sb)) => {
                        assert_eq!(sa.prior_deck, sb.prior_deck, "seed {seed}");
                        assert_eq!(
                            serde_json::to_vec(sa.world.game_state()).unwrap(),
                            serde_json::to_vec(sb.world.game_state()).unwrap(),
                            "seed {seed}"
                        );
                    }
                    (Err(ea), Err(eb)) => assert_eq!(ea, eb, "seed {seed}"),
                    (ra, rb) => panic!(
                        "prepared sampler mismatch at seed {seed}: {:?} vs {:?}",
                        ra.err(),
                        rb.err()
                    ),
                }
            }
        }
    }
}
