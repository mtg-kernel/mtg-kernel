//! The canonical export (W1 design v7, 6.2 steps 1 to 11).

use super::ledger::{AllocationErrorV1, NameKeyV1, NamesV1};
use super::past_rows;
use super::pins::{allocate_pins, allocate_pins_independent_v4, PinCapacityV1, PinV1};
use super::projection::waiting_ward_v1;
use super::projection::{
    ceased_copy_v1, is_public, known_own_card_v1, live_outside_pool_v1, own_card_v1,
    project_for_export, project_v1, ProjectionV1, SpanV1,
};
use super::rewrite::{has_tag, tagged_value, ClassV1, RefV1, ResolvedV1, WalkerV1};
use super::{ExportErrorV1, FaultCodeV1, HandleV1, RefusalCodeV1, INFOSET_SCHEMA_V1};
use crate::ids::{ObjectId, PlayerId, StackItemId};
use crate::state::{
    AbilitySourceContractV4, Counters, GameObject, GameState, HandKnowledgeEntry,
    LibraryKnowledgeEntry, ObjectStateV4, ObservationNoteV1, StackItemKind, StackTargetContractV4,
    Target, Zone,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The seed every exported state's future random stream starts from.
pub const INFOSET_RNG_SEED_V1: u64 = 0x5731_5f69_6e66_6f73;

const OPTIONAL_COST_OFFER_V1: &str = "SpellResolutionOptionalCostOfferedV1";

/// The isolated mutants of AC1 (design v7, section 13). Each changes
/// exactly one rule; the harness runs them on both worlds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize)]
pub enum MutantV1 {
    /// No refill: unknown slots keep their true definitions.
    L1,
    /// Unknown-slot occupants keep their true incarnation.
    L2,
    /// Public objects ordered by their raw native ids.
    L3,
    /// Raw history references: no tombstones for objects that have a handle.
    L4,
    /// Alpha-renaming only: references link across spans.
    L5,
    /// Pinned objects at their true slot, zone and generation.
    L6,
    /// Synthetic refusal that reads the opponent's true hand.
    L7,
    /// Count facts bound to the true remaining copies.
    L8,
    /// v4's independent per-pin placement.
    L9,
    /// v4's creation-time incarnation formula.
    L10,
    /// Tracker-rule facts only, no survivor tree (v5's refill).
    L11,
    /// v6's allocator: tracked cards and pins count toward nodes.
    L12,
    /// v6's true-identity join test instead of R1b.
    L13,
    /// The rule before amendment 43.4 (harness only, lead ruling 7 (b)):
    /// tracked objects in the opponent's hand take `C:` handles by span
    /// start and the hand lists them in fact order. Its witnesses are the
    /// pairs that differed before the fix.
    L14,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ExportOptionsV1 {
    pub mutant: Option<MutantV1>,
}

pub struct ExportInputV1<'a> {
    pub state: &'a GameState,
    pub journal: &'a [ObservationNoteV1],
    pub viewer: PlayerId,
    /// The public decklists (card definitions), indexed by owner.
    pub decklists: [&'a [u16]; 2],
    /// Where V's decisions fell in the committed stream (event-history
    /// length, journal length), oldest first: the bounds of the batches V's
    /// bot-facing transcript receives (lead ruling 7 (a)). `None` when the
    /// caller has no session: the whole stream is one batch (fail closed).
    pub marks: Option<&'a [(usize, usize)]>,
}

/// The export: the canonical state, its bytes and its handle table.
#[derive(Clone, Debug)]
pub struct InfosetV1 {
    pub schema: &'static str,
    pub state: GameState,
    pub bytes: Vec<u8>,
    pub sha256: String,
    /// One handle per canonical arena index.
    pub handles: Vec<HandleV1>,
    /// Harness diagnostics only, never in the payload: the native object
    /// behind each `C:` handle, in handle order.
    pub(crate) tracked_natives: Vec<ObjectId>,
}

/// R3's detail when the opponent's library-search plan is pending (design
/// 6.7): the bridge's wire subclass `opponent`.
pub(crate) const R3_OPPONENT_DETAIL: &str = "opponent library-search plan pending";
/// R3b's detail (amendment 43.2): V's own pending library search, decided
/// by the pending effect's owner and chooser; the wire subclass
/// `own_library_search`.
pub(crate) const R3B_OWN_DETAIL: &str = "own library-search plan pending";
/// R3's detail when a pending library search is neither the opponent's plan
/// nor V's own readable one (fail closed: the wire subclass `plan_error`,
/// a C5 fault on the entrant side).
pub(crate) const R3_UNREADABLE_DETAIL: &str = "library-search plan unreadable";

/// R1's detail for a live reference to one of two or more same-name objects
/// that left together in one batch of V's transcript (lead ruling 7 (a)):
/// the bridge's wire subclass `same_name_batch`, a C5 fault.
pub(crate) const R1_SAME_NAME_BATCH_DETAIL: &str =
    "a live reference names one of two same-name objects that left in one batch V cannot order";

/// R1's detail for a live reference that crosses the opponent's hand seam
/// (amendment 43.8, lead ruling 13): a card of its object's name entered or
/// left the opponent's hand in V's transcript after the reference's
/// creation bound, so V cannot tell which copy it names. The wire subclass
/// `same_name_hand`, a C5 fault.
pub(crate) const R1_SAME_NAME_HAND_DETAIL: &str =
    "a live reference names one of two same-name copies in the opponent's hand that V cannot tell apart";

/// R1's detail for a delayed trigger that is due or waits, if a spell in its
/// history rows has since been in a hidden zone (#1691).
pub(crate) const R1_DELAYED_TRIGGER_DETAIL: &str =
    "the history of a delayed trigger names a card that went to a hidden zone";

/// R2's detail for Arcane Denial's trigger if it countered a spell copy. Its
/// rows also name the copy's parent, and no export links that (#1691).
pub(crate) const R2_DELAYED_TRIGGER_COPY_DETAIL: &str =
    "the history of a delayed trigger names the parent of a spell copy";

/// R1's detail for a permanent that has left the battlefield for a place where
/// the viewer can't follow it, if a trigger that the engine hasn't collected
/// yet reads it (#1731).
pub(crate) const R1_UNREAD_DEPARTURE_DETAIL: &str =
    "a trigger that waits reads a permanent that left the viewer's sight";

/// R2's detail for an event that waits to be read and that the event history
/// doesn't hold (#1731).
pub(crate) const R2_UNREAD_EVENT_DETAIL: &str = "an unread event is not in the event history";

/// R1's detail when the reveal-triggered moves-without-events rule
/// (amendment 43.8 sections 7 and 8) is the sole test refusing the unit:
/// the wire subclass `same_name_hand_reveal`, ineligible by definition, not
/// a C5 fault (lead ruling 19). Any other refusing test keeps the unit C5.
pub(crate) const R1_SAME_NAME_HAND_REVEAL_DETAIL: &str =
    "a live reference names an earlier incarnation of a revealed name in the opponent's hand (reveal rule only)";

/// R2's detail when an export of a game with a copy on a permanent, or with
/// life paid for a spell ([`unseen_or_waiting_payment_v1`]), could tell two
/// equal cards apart ([`lost_equal_card_v1`]).
pub(crate) const R2_LOST_EQUAL_CARD_DETAIL: &str =
    "one of two equal cards has left the viewer's sight in a game with a copy on a permanent \
     or with life paid for a spell";

fn refuse(code: RefusalCodeV1, detail: impl Into<String>) -> ExportErrorV1 {
    ExportErrorV1::refuse(code, detail)
}

fn fault(code: FaultCodeV1, detail: impl Into<String>) -> ExportErrorV1 {
    ExportErrorV1::fault(code, detail)
}

fn card_name(def: u16) -> &'static str {
    crate::card_def::CARD_DEFS
        .get(def as usize)
        .map_or("", |c| c.name)
}

/// The pristine object every export writes for a tombstone, a placeholder
/// or a fresh occupant: printing `def`'s name, owned and controlled by
/// `owner`, in `zone` at generation `zcc`, with default counters and the
/// card definition's default `ObjectStateV4`. The engine's cast-receipt
/// validator compares an infoset receipt placeholder with this template
/// (`authenticated_spell_cast_receipt`), so both read the one definition.
pub(crate) fn template_object_v1(owner: PlayerId, def: u16, zone: Zone, zcc: u32) -> GameObject {
    GameObject {
        card_def: def,
        name: card_name(def).to_string(),
        owner,
        controller: owner,
        zone,
        tapped: false,
        summoning_sick: false,
        damage: 0,
        counters: Counters::default(),
        attachments: Vec::new(),
        v4: ObjectStateV4::from_card_def(def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: zcc,
    }
}

fn name_key(def: u16) -> NameKeyV1 {
    (card_name(def), def)
}

fn multiset(defs: impl IntoIterator<Item = u16>) -> NamesV1 {
    let mut m = NamesV1::new();
    for d in defs {
        *m.entry(d).or_default() += 1;
    }
    m
}

fn subtract(pool: &mut NamesV1, defs: impl IntoIterator<Item = u16>) -> Result<(), u16> {
    for d in defs {
        match pool.get_mut(&d) {
            Some(c) if *c > 0 => {
                *c -= 1;
                if *c == 0 {
                    pool.remove(&d);
                }
            }
            _ => return Err(d),
        }
    }
    Ok(())
}

/// The incarnations named by waiting contracts, bottom to top and then
/// the resolving item. One card may be named at more than one generation.
pub(super) fn contract_incarnations(
    state: &GameState,
) -> impl Iterator<Item = (ObjectId, u32)> + '_ {
    waiting_rows_v1(state).flat_map(|item| {
        let v4 = &item.v4;
        let grant = v4.cauldron_grant.0.as_ref();
        let ability = |c: &crate::state::AbilitySourceContractV4| (c.source, c.zone_change_count);
        [
            v4.ability_source_contract.as_ref().map(ability),
            v4.source_contract
                .as_ref()
                .map(|c| (c.source, c.zone_change_count)),
            v4.madness_source_contract
                .as_ref()
                .map(|c| (c.source, c.zone_change_count)),
            v4.granted_by.as_ref().map(ability),
            grant.map(|g| ability(&g.host)),
            grant.map(|g| ability(&g.donor)),
        ]
        .into_iter()
        .flatten()
    })
}

/// Distinct physical objects in order of their first contract.
pub(crate) fn contract_pins(state: &GameState) -> Vec<ObjectId> {
    let mut out = Vec::new();
    for (id, _) in contract_incarnations(state) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// Amendment 43.5 (lead ruling 8): whether a waiting stack item's
/// resolution reads none of its paid-cost objects. Fail closed: only an
/// activated ability whose whole effect is one generic op that never
/// consults the paid-cost record (in `effect.rs` only
/// `GainLifeEqualToPaidCostManaValue` and
/// `DealDamageToTargetEqualToChosenCostCreaturePower` read it), with no
/// captured last-known power, no payment by its own source, no grant and
/// no catalog-owned payment record (`fixed_source_damage_v3`).
fn paid_cost_effect_unread_v1(state: &GameState, item: &crate::state::StackItem) -> bool {
    use crate::effect::EffectOp;
    let source = item.v4.ability_source_contract.map(|c| c.source);
    item.kind == crate::state::StackItemKind::ActivatedAbility
        && source == Some(item.source)
        && item.v4.granted_by.is_none()
        && item.v4.cauldron_grant.0.is_none()
        && matches!(
            item.inline_effect,
            Some(
                EffectOp::GainLife { .. }
                    | EffectOp::DamageAllCreatures { .. }
                    | EffectOp::DealDamage { .. }
            )
        )
        && !crate::fixed_source_damage_v3::tracked(state, item)
}

fn paid_costs_unread_v1(state: &GameState, item: &crate::state::StackItem) -> bool {
    paid_cost_effect_unread_v1(state, item)
        && item
            .v4
            .paid_cost_refs
            .iter()
            .all(|p| p.power_lki.is_none() && p.object != item.source)
}

/// Mark each independently unread public receipt by its containing stack
/// position. A pending reader with the same raw object cannot change this
/// occurrence's eligibility. The marker is consumed by the rewrite walker.
pub(super) fn mark_detached_receipts_v4(
    state: &GameState,
    tagged: &mut Value,
    viewer: PlayerId,
) -> Result<Vec<(PlayerId, u16)>, ExportErrorV1> {
    let bit = 1 << viewer.index();
    let mut detached = Vec::new();
    for (index, item) in state.stack.iter().enumerate() {
        // Goblin Bombardment keeps its payment twice, and both have to name
        // the same card.
        if !paid_cost_effect_unread_v1(state, item) || !item.v4.bombardment_lki_v1.is_empty() {
            continue;
        }
        let Some(source) = item.v4.ability_source_contract else {
            continue;
        };
        for (position, receipt) in item.v4.paid_cost_refs.iter().enumerate() {
            // A payment with the source's printing might be self-payment.
            // Exclude it by public name in every copy assignment.
            if receipt.visible_to_mask & bit == 0
                || receipt.power_lki.is_some()
                || receipt.card_def == source.card_def
            {
                continue;
            }
            let row = tagged["stack"][index]["v4"]["paid_cost_refs"][position]
                .as_object_mut()
                .ok_or_else(|| refuse(RefusalCodeV1::R2, "public paid-cost receipt shape"))?;
            row.insert(
                super::rewrite::DETACHED_PAID_V4.into(),
                json!(detached.len()),
            );
            detached.push((receipt.owner, receipt.card_def));
        }
    }
    Ok(detached)
}

/// Amendment 43.5: the paid-cost records (object, epoch) whose live
/// references may become 6.9 tombstones for viewer `v`. Every live
/// occurrence of the record (anywhere outside the event history and the
/// history-like records) must sit in a waiting stack item whose resolution
/// reads none of its paid objects ([`paid_costs_unread_v1`]), with the
/// payment public to V. Any other occurrence (a pending resolution's
/// context, a pending trigger, a nested record) keeps R1.
pub(crate) fn unread_paid_costs_v1(
    state: &GameState,
    tagged: &Value,
    v: PlayerId,
) -> BTreeSet<(ObjectId, u32)> {
    type OccurrenceV1 = (String, Option<ObjectId>, Option<u64>);
    fn scan(value: &Value, path: &str, out: &mut Vec<OccurrenceV1>) {
        match value {
            Value::Object(m) => {
                for (k, x) in m {
                    let at = format!("{path}.{k}");
                    if k == "paid_cost_refs" {
                        for e in x.as_array().into_iter().flatten() {
                            out.push((
                                at.clone(),
                                super::rewrite::parse_tag(&e["object"]),
                                e["zone_change_count"].as_u64(),
                            ));
                        }
                    }
                    scan(x, &at, out);
                }
            }
            Value::Array(xs) => {
                for (i, x) in xs.iter().enumerate() {
                    scan(x, &format!("{path}.{i}"), out);
                }
            }
            _ => {}
        }
    }
    let mut occurrences = Vec::new();
    if let Some(map) = tagged.as_object() {
        for (k, x) in map {
            if HISTORY_RECORDS_V1.contains(&k.as_str()) {
                continue;
            }
            if k == "engine" {
                for (ek, ex) in x.as_object().into_iter().flatten() {
                    if ek != "event_history" && ek != "event_log" {
                        scan(ex, &format!("engine.{ek}"), &mut occurrences);
                    }
                }
                continue;
            }
            scan(x, k, &mut occurrences);
        }
    }
    let bit = 1u8 << v.index();
    let unread_at = |path: &str, object: ObjectId, g: u64| -> bool {
        let Some(i) = path
            .strip_prefix("stack.")
            .and_then(|rest| rest.strip_suffix(".v4.paid_cost_refs"))
            .and_then(|i| i.parse::<usize>().ok())
        else {
            return false;
        };
        state.stack.get(i).is_some_and(|item| {
            paid_costs_unread_v1(state, item)
                && item.v4.paid_cost_refs.iter().any(|p| {
                    p.object == object
                        && u64::from(p.zone_change_count) == g
                        && p.visible_to_mask & bit != 0
                })
        })
    };
    let mut keys: BTreeMap<(ObjectId, u32), bool> = BTreeMap::new();
    for (path, object, g) in occurrences {
        // A record the scan cannot read: nothing becomes a tombstone.
        let (Some(object), Some(g)) = (object, g.and_then(|g| u32::try_from(g).ok())) else {
            return BTreeSet::new();
        };
        let ok = unread_at(&path, object, u64::from(g));
        *keys.entry((object, g)).or_insert(true) &= ok;
    }
    keys.into_iter()
        .filter_map(|(k, ok)| ok.then_some(k))
        .collect()
}

/// The number of history-like records `rewrite_state` numbers (the
/// transient event log's entries, then one per history record present):
/// amendment 43.5's paid-cost tombstones are numbered after them.
fn record_count_v1(tagged: &Value) -> usize {
    let log = tagged["engine"]["event_log"].as_array().map_or(0, Vec::len);
    let records = tagged.as_object().map_or(0, |m| {
        m.keys()
            .filter(|k| HISTORY_RECORDS_V1.contains(&k.as_str()))
            .count()
    });
    log + records
}

/// The number of the copy records ([`COPY_RECORDS_V1`]) among the history-like
/// records: after the paid-cost tombstones, so no other tombstone moves.
fn copy_record_v1(tagged: &Value) -> usize {
    record_count_v1(tagged) + 1
}

/// The number of the creatures' last stats among the history-like records, in
/// the order in which `rewrite_state` counts them.
fn stats_record_v1(tagged: &Value) -> Option<usize> {
    let log = tagged["engine"]["event_log"].as_array().map_or(0, Vec::len);
    let mut record = 0;
    for key in tagged.as_object()?.keys().map(String::as_str) {
        match key {
            "creature_stats_lki_v1" => return Some(record),
            "engine" => record += log,
            _ => record += usize::from(HISTORY_RECORDS_V1.contains(&key)),
        }
    }
    None
}

/// An unknown hidden slot (step 3).
#[derive(Clone, Copy, Debug)]
struct SlotV1 {
    owner: PlayerId,
    zone: Zone,
    /// Index in the exported zone vector.
    index: usize,
    /// The true occupant (mutants and invariants only).
    native: ObjectId,
}

/// What fills an unknown slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FillV1 {
    Pin { object: ObjectId, h: u32 },
    KnownName(u16),
    Refill(u16),
}

/// Step 1: invariants on S. A failure is an engine fault.
fn invariants(
    state: &GameState,
    projection: &ProjectionV1,
    decklists: [&[u16]; 2],
) -> Result<(), ExportErrorV1> {
    // I3: card-pool predicates, constant false on the board's eight decks.
    if crate::bloodthirsty_conqueror_v49::has_history(state)
        || crate::soul_counters_v1::has_history(state)
        || state.extra_turn_v1.is_some()
        || crate::linked_aura_operation_v1::pending_original_operation(state).is_some()
        || crate::engine::time_stop_v1::sampler_conflicts_v68(state, &[]).unwrap_or(true)
        || crate::engine::muldrotha_v1::sampler_conflicts_v71(state, &[]).unwrap_or(true)
        || crate::engine::tinybones_v72::sampler_conflicts_v72(state, &[]).unwrap_or(true)
        || crate::effect::liliana_dreadhorde_v1::sampler_conflicts_v73(state, &[]).unwrap_or(true)
        || crate::effect::chandra_flameshaper_v1::sampler_conflicts_v74(state, &[]).unwrap_or(true)
        || crate::effect::kaito_cunning_v75::sampler_conflicts_v75(state, &[]).unwrap_or(true)
    {
        return Err(fault(FaultCodeV1::I3, "a card-pool predicate holds"));
    }
    for owner in [PlayerId::P0, PlayerId::P1] {
        let p = &state.players[owner.index()];
        let mut seen = BTreeSet::new();
        for &id in p.hand.iter().chain(&p.library) {
            // I2: no duplicate ids among hidden positions.
            if !seen.insert(id) {
                return Err(fault(
                    FaultCodeV1::I2,
                    format!("object {} appears twice", id.0),
                ));
            }
            if projection.tracked(id) {
                continue;
            }
            // I1: the pool is pristine (sampler.rs:662-680).
            let obj = state.objects.get(id);
            if obj.owner != owner
                || obj.spell_copy_origin.is_some()
                || !obj.attachments.is_empty()
                || obj.v4.attached_to.is_some()
                || obj.controller != owner
                || obj.tapped
                || obj.summoning_sick
                || obj.damage != 0
                || obj.counters != Counters::default()
                || obj.plotted_turn.is_some()
                || obj.v4.is_token
                || obj.v4 != ObjectStateV4::from_card_def(obj.card_def)
            {
                return Err(fault(
                    FaultCodeV1::I1,
                    format!("hidden object {} is not pristine", id.0),
                ));
            }
        }
        // I4: observed multiplicities within the public decklist.
        let observed = state
            .objects
            .iter()
            .filter(|(id, o)| {
                o.owner == owner
                    && !o.v4.is_token
                    && o.spell_copy_origin.is_none()
                    && projection.tracked(*id)
            })
            .map(|(id, _)| own_card_v1(state, id));
        let mut deck = multiset(decklists[owner.index()].iter().copied());
        if let Err(d) = subtract(&mut deck, observed) {
            return Err(fault(
                FaultCodeV1::I4,
                format!(
                    "{} copies of {} observed exceed the decklist",
                    owner.0,
                    card_name(d)
                ),
            ));
        }
    }
    Ok(())
}

/// R5: physical facts against the native V-observer rows, both ways.
fn knowledge_check(
    state: &GameState,
    projection: &ProjectionV1,
    hand_claims: bool,
) -> Result<(), ExportErrorV1> {
    let v = projection.viewer;
    let opp = v.opponent();
    if !projection.inconsistencies.is_empty() {
        return Err(refuse(
            RefusalCodeV1::R5,
            projection.inconsistencies.join("; "),
        ));
    }
    // Amendment 43.8: V's facts about the opponent's hand are names, never
    // copies; the check is soundness by name (L and C within the true hand),
    // which only a projection defect can fail. The engine's copy-level rows
    // may claim more than V's conservative readings.
    // Revision c (lead ruling 15, fallback D): P claims no hand facts, so
    // only the validity mutants that claim them check them.
    if hand_claims {
        let mut hand = multiset(
            state.players[opp.index()]
                .hand
                .iter()
                .map(|id| state.objects.get(*id).card_def),
        );
        if subtract(&mut hand, projection.hand_facts.iter().map(|f| f.card_def)).is_err() {
            return Err(refuse(
                RefusalCodeV1::R5,
                "hand facts claim a card the hand does not hold",
            ));
        }
    }
    for owner in [PlayerId::P0, PlayerId::P1] {
        let projected: BTreeSet<(u32, u32, u32)> = projection.library[owner.index()]
            .iter()
            .map(|(p, id)| (*p, id.0, state.objects.get(*id).zone_change_count))
            .collect();
        let native: BTreeSet<(u32, u32, u32)> = state
            .known_library_cards(v, owner)
            .iter()
            .map(|k| (k.position, k.object.0, k.zone_change_count))
            .collect();
        if projected != native {
            return Err(refuse(
                RefusalCodeV1::R5,
                format!("library facts of {} differ from native rows", owner.0),
            ));
        }
    }
    Ok(())
}

/// The R2 detail of a handle-order collision (`tracked_order`).
pub(crate) const R2_ORDER_DETAIL_V1: &str =
    "two tracked objects start their spans in one record without a V-presented order";

/// Canonical order of tracked objects (6.2 step 7).
/// The tracked objects in `C:` handle order (design 6.2 steps 2 and 7;
/// ruling 3): by the start of their current span in V's transcript, keyed
/// (record index, position within that record as presented to V). Nothing
/// here reads S's zone-list, arena or id order. Two spans that start in the
/// same record without a V-presented position cannot be ordered from V's
/// transcript: the export refuses (R2, fail closed) rather than guess.
///
/// Amendment 43.4 (lead ruling 7 (b)): the tracked objects in the
/// opponent's hand (`opp_hand`, already in their 43.4 order) are not keyed by
/// span start. The bot-facing transcript gives them no id, so which of two
/// same-name copies remains after one leaves is not V's information; they
/// follow every other tracked object, in the order given.
fn tracked_order(
    state: &GameState,
    projection: &ProjectionV1,
    l3: bool,
    opp_hand: Option<&[ObjectId]>,
    recovery_v3: bool,
) -> Result<Vec<ObjectId>, ExportErrorV1> {
    let mut keyed: Vec<((usize, u32), ObjectId)> = state
        .objects
        .iter()
        .filter(|(id, _)| projection.tracked(*id))
        .filter(|(id, _)| l3 || opp_hand.is_none_or(|h| !h.contains(id)))
        .map(|(id, _)| {
            let key = projection
                .current_span(id)
                .map_or((usize::MAX, u32::MAX), |s| (s.start_item, s.start_pos));
            (key, id)
        })
        .collect();
    if l3 {
        // Mutant L3: raw native ids order the public objects.
        let mut out: Vec<ObjectId> = keyed.into_iter().map(|(_, id)| id).collect();
        out.sort();
        return Ok(out);
    }
    keyed.sort_by_key(|(key, _)| *key);
    let mut start = 0;
    while start < keyed.len() {
        let mut end = start + 1;
        while end < keyed.len() && keyed[end].0 == keyed[start].0 {
            end += 1;
        }
        if end - start > 1 {
            let owners: BTreeSet<_> = keyed[start..end]
                .iter()
                .map(|(_, id)| state.objects.get(*id).owner.index())
                .collect();
            let public_rollbacks = keyed[start..end].iter().all(|(_, id)| {
                is_public(state.objects.get(*id).zone)
                    && projection.current_span(*id).is_some_and(|span| {
                        span.start_pos == u32::MAX
                            && span.start_event == state.engine.event_history.len()
                    })
            });
            if !recovery_v3 || !public_rollbacks || owners.len() != end - start {
                return Err(refuse(RefusalCodeV1::R2, R2_ORDER_DETAIL_V1));
            }
            // Only public owner seats break this synthetic rollback tie.
            // Equal-owner copies still refuse; no native order is consulted.
            keyed[start..end].sort_by_key(|(_, id)| state.objects.get(*id).owner.index());
        }
        start = end;
    }
    let mut out: Vec<ObjectId> = keyed.into_iter().map(|(_, id)| id).collect();
    out.extend(opp_hand.unwrap_or(&[]).iter().copied());
    Ok(out)
}

/// Amendment 43.8 (lead ruling 13, rule 2): whether a live reference to an
/// opponent-owned object crosses the hand seam, and if so its creation
/// bound, a stream item. A reference with epochs, every one of which V
/// tracked its object at, does not cross (43.3's spans, R1b and R1 decide
/// it). For an epoch V did not track: the object's own cast receipt, or a
/// reference inside an item the object activated from the hand and paid
/// with itself, is a record its departure wrote, bounded by that departure
/// when V saw it; a paid-cost record, by the payment's move into the epoch
/// when V saw it; every other such epoch is bounded by game start (which hidden copy it names, and
/// when that copy entered the hand, is not V's information). With no
/// epoch: the stack item it sits in bounds it, from the span at which V
/// tracked the item's source at the epoch the item records (or the source's
/// current span when the item records none; a self-paid item: its
/// departure), inside a pending resolution its item's, inside this turn's
/// combat state the turn's start; else game start. The item's own `source`
/// field, when V tracked the source there, does not cross; nor does a
/// reference whose object's current span began at or before the bound. A
/// zone's membership list never crosses. Several epochs take the earliest
/// bound.
pub(crate) fn seam_bound_v1(projection: &ProjectionV1, r: &RefV1) -> Option<usize> {
    if r.membership {
        return None;
    }
    if r.generations.is_empty() {
        let bound = match r.container {
            Some((source, g)) => {
                let span = match g {
                    Some(g) => projection.tracked_at(source, g),
                    None => projection.current_span(source),
                };
                match (span, g) {
                    // The item's own `source` field names the object at the
                    // epoch the item records, which V tracked: as a reference
                    // to that epoch, it does not cross.
                    (Some(_), _) if source == r.object => return None,
                    (Some(s), _) => s.start_item,
                    // An item its source activated from the hand and paid
                    // with itself: bounded by that departure, its receipt.
                    (None, Some(g)) if r.item_self_paid == Some((source, g)) => {
                        projection.left_seen(source, g).unwrap_or(0)
                    }
                    _ => 0,
                }
            }
            // This turn's until-end-of-turn effects: the turn's start.
            None if r.turn_scoped => projection.turn_starts.last().copied().unwrap_or(0),
            // The announcement in progress: made after the stream so far,
            // except its own cost payments.
            None if r.announcing => projection.items,
            None => 0,
        };
        // V has followed the object's current incarnation (its current
        // span, a transcript entity; no chain through splits, Sol design
        // review 2) since before the reference could exist.
        if projection
            .current_span(r.object)
            .is_some_and(|s| s.start_item <= bound)
        {
            return None;
        }
        return Some(bound);
    }
    let mut bound: Option<usize> = None;
    for &g in &r.generations {
        if projection.tracked_at(r.object, g).is_some() {
            continue;
        }
        let receipt = r.cast_receipt || r.item_self_paid == Some((r.object, g));
        let b = if receipt {
            projection.left_seen(r.object, g)
        } else if r.paid_cost {
            // A paid-cost record stores the epoch the payment moved its
            // object into: when V saw that move (a permanent V followed,
            // returned to the hand as a cost), the record is the move's own,
            // bounded by it; a later departure of the name still counts.
            projection.entered_seen(r.object, g)
        } else {
            None
        }
        .unwrap_or(0);
        bound = Some(bound.map_or(b, |x: usize| x.min(b)));
    }
    bound
}

/// An epochless reference beside a reference to the same object at an epoch
/// V tracked, in the same item (a target and its target contract): it names
/// that tracked incarnation, so the seam test skips it.
fn companion_exempt_v1(
    projection: &ProjectionV1,
    refs: &[(RefV1, &'static str)],
    r: &RefV1,
) -> bool {
    r.generations.is_empty()
        && r.container_seq.is_some()
        && refs.iter().any(|(t, reg)| {
            *reg == "live"
                && t.object == r.object
                && t.container_seq == r.container_seq
                && !t.generations.is_empty()
                && t.generations
                    .iter()
                    .all(|&g| projection.tracked_at(t.object, g).is_some())
        })
}

/// In the older modes keep the reveal guard except for a public producer
/// return whose name the viewer's transcript clears of eventless moves.
/// A missing transcript, or an aborted cast of any copy, keeps the guard.
fn public_producer_returns(input: &ExportInputV1<'_>, projection: &mut ProjectionV1) {
    let producer = |def| {
        matches!(
            card_name(def),
            "Recurring Nightmare" | "Oath of Druids" | "Animate Dead"
        )
    };
    if !projection.revealed.iter().copied().any(producer) {
        return;
    }
    let Ok(evidence) = reveal_evidence_v4(input, RevealSourceV4::State) else {
        return;
    };
    let history = &input.state.engine.event_history;
    let returns: BTreeSet<_> = history
        .of_kinds_v2(&[crate::event_history_v1::EventKindV1::ZoneChange])
        .filter_map(|(at, event)| {
            let crate::event::CommittedEvent::ZoneChange {
                object,
                from: Zone::Battlefield,
                to: Zone::Hand,
                ..
            } = event
            else {
                return None;
            };
            if !projection.event_observed[at].contains(object) {
                return None;
            }
            let def = own_card_v1(input.state, *object);
            projection
                .entries
                .contains(&(projection.event_items[at], def))
                .then_some(def)
        })
        .collect();
    projection.revealed.retain(|&def| {
        !producer(def)
            || evidence
                .possible_eventless_moves
                .iter()
                .any(|&other| card_name(other) == card_name(def))
            || !returns.contains(&def)
    });
}

/// An aborted cast advances the native generation twice without a committed
/// move. If a card of that name returns to hand and a copy leaves it again,
/// the opponent cannot tell which copy's generations are ahead of the walk.
/// A hand reveal alone (Duress) does not move a card.
fn uncertain_returns_v1(
    input: &ExportInputV1<'_>,
    projection: &ProjectionV1,
    evidence: Option<&RevealEvidenceV4>,
) -> Result<BTreeSet<&'static str>, ExportErrorV1> {
    let deck = input.decklists[input.viewer.opponent().index()];
    let mut names = BTreeSet::new();
    let mut departures = BTreeMap::new();
    for &def in &projection.revealed {
        let name = card_name(def);
        let same = |&&(_, d): &&(usize, u16)| card_name(d) == name;
        let Some(&(left, _)) = projection.departures.iter().rev().find(same) else {
            continue;
        };
        departures.insert(name, left);
        let mut equal = deck.iter().filter(|&&d| card_name(d) == name);
        if equal.nth(1).is_some() {
            names.insert(name);
        }
    }
    if names.is_empty() {
        return Ok(names);
    }
    if let Some(returns) = unmatched_returns_v1(input, projection, evidence) {
        let withdrawn = |name: &str| returns.iter().any(|(&d, &n)| n > 0 && card_name(d) == name);
        // A departure before the first reveal cannot be a recast of a
        // withdrawn copy. The note and departure use the same stream clock.
        let first_reveal = |name: &str| {
            projection
                .first_hand_reveals
                .iter()
                .find_map(|&(at, d)| (card_name(d) == name).then_some(at))
                .unwrap_or(usize::MAX)
        };
        departures.retain(|&name, left| withdrawn(name) && first_reveal(name) < *left);
        names.retain(|name| departures.contains_key(name));
        if names.is_empty() {
            return Ok(names);
        }
        // Two withdrawn spells can start unordered spans together. Checking
        // the actual tie would reveal which copy left the opponent's hand.
        // Only the transcript distinguishes withdrawals from ordinary reveals.
        let repeated = returns.iter().any(|(&def, &count)| {
            let name = card_name(def);
            let first = first_reveal(name);
            let mut left = projection
                .departures
                .iter()
                .filter(|&&(at, d)| first < at && card_name(d) == name);
            count > 1 && names.contains(name) && left.nth(1).is_some()
        });
        if departures.len() > 1 || repeated {
            return Err(refuse(RefusalCodeV1::R2, R2_ORDER_DETAIL_V1));
        }
        // Even one withdrawal changes the history link of the copy used.
        // Refuse before an unrelated failed cast can make just that copy
        // tie in tracked_order and give the viewer a different reason.
        return Err(refuse(
            RefusalCodeV1::R2,
            "a withdrawn cast makes the history of equal cards ambiguous",
        ));
    }
    // Without a transcript keep the existing guard on saved rows.
    names.retain(|&name| {
        let left = departures[name];
        projection
            .entries
            .iter()
            .any(|&(entered, d)| left > entered && card_name(d) == name)
    });
    Ok(names)
}

fn unmatched_returns_v1(
    input: &ExportInputV1<'_>,
    projection: &ProjectionV1,
    evidence: Option<&RevealEvidenceV4>,
) -> Option<BTreeMap<u16, usize>> {
    // Compare the viewer's stack returns with the committed ones by name,
    // never by hidden object. Remand has a move, a withdrawn cast has none.
    // Without a transcript we cannot rule out a withdrawal.
    let mut returns = match evidence {
        Some(proof) => proof.stack_returns.clone(),
        None => {
            reveal_evidence_v4(input, RevealSourceV4::State)
                .ok()?
                .stack_returns
        }
    };
    if returns.is_empty() {
        return Some(returns);
    }
    let history = &input.state.engine.event_history;
    for (at, event) in history.of_kinds_v2(&[crate::event_history_v1::EventKindV1::ZoneChange]) {
        let crate::event::CommittedEvent::ZoneChange {
            object,
            from: Zone::Stack,
            to: Zone::Hand,
            ..
        } = event
        else {
            continue;
        };
        if !projection.event_observed[at].contains(object) {
            continue;
        }
        // The reveal journal never counts tokens or returned spell copies.
        let card = input.state.objects.get(*object);
        if card.owner != input.viewer.opponent() || !card.is_physical_card() {
            continue;
        }
        // The reducer uses the first definition with this exact public name.
        let name = card_name(own_card_v1(input.state, *object));
        let printing = crate::card_def::card_id_by_name(name);
        if let Some(count) = printing.and_then(|def| returns.get_mut(&def)) {
            *count = count.saturating_sub(1);
        }
    }
    Some(returns)
}

/// The public return of a waiting source supplies one name in hand.
/// A later unidentified put-back or same-name departure breaks this
/// proof. Never consult the actual occupants of the hidden hand.
fn returned_source_in_hand(
    state: &GameState,
    projection: &ProjectionV1,
    id: ObjectId,
) -> Option<u32> {
    let end = projection.last_span(id)?.end?;
    let def = own_card_v1(state, id);
    (end.entered
        && end.from == Zone::Battlefield
        && end.zone == Zone::Hand
        && projection.entries.contains(&(end.item, def))
        && !projection
            .departures
            .iter()
            .any(|&(item, other)| item > end.item && card_name(other) == card_name(def))
        && !projection.transfers.iter().any(|t| {
            t.item > end.item
                && t.owner == state.objects.get(id).owner
                && t.dir == super::projection::TransferDirV1::PutBack
        })
        && waiting_rows_v1(state)
            .filter_map(|row| row.v4.ability_source_contract)
            .any(|source| {
                source.source == id
                    && source.zone_change_count.checked_add(1) == Some(end.last_gen)
                    && source.card_def == def
                    && matches!(card_name(def), "Recurring Nightmare" | "Oath of Druids")
            }))
    .then_some(end.last_gen)
}

/// The outcome of amendment 43.8's `same_name_hand` tests over the live
/// references (amendment 43.10 and lead ruling 19).
#[derive(Debug, Default)]
pub(crate) struct SameNameHandV1<'a> {
    /// The first reference the seam test refuses ([`seam_bound_v1`]): the
    /// unit refuses `same_name_hand`, a C5 fault.
    pub seam: Option<&'a RefV1>,
    /// The references the reveal-triggered rule refuses, in the export's
    /// order, with their same-item companions (an epochless reference beside
    /// a refused one names the same incarnation). Lead ruling 19: when no
    /// other test refuses the unit, it refuses `same_name_hand_reveal`,
    /// ineligible by definition.
    pub reveal: Vec<&'a RefV1>,
}

impl SameNameHandV1<'_> {
    /// Whether the reveal-triggered rule refuses this reference.
    pub(crate) fn reveal_refuses(&self, r: &RefV1) -> bool {
        self.reveal.contains(&r)
    }
}

/// Amendment 43.8's reveal-triggered rule for one live reference to an
/// opponent-owned object.
fn reveal_rule_v1(state: &GameState, projection: &ProjectionV1, r: &RefV1) -> bool {
    // Moves without committed events (an aborted cast back to the hand)
    // put a copy's native epochs ahead of the walk's, so a reference to
    // an earlier incarnation of it cannot be placed by the spans. The
    // engine reveals such a card in the hand; any reveal of a card of
    // the name in the opponent's hand that is not a search outcome may
    // be one (the wire cannot tell), so by name, after one, a live
    // reference to an incarnation of an opponent object of that name
    // before its current span (or with none) refuses alike (43.7's
    // desync rule, triggered from V's transcript; Sol design review 1,
    // finding 2).
    let name = card_name(own_card_v1(state, r.object));
    !r.membership
        && projection.revealed.iter().any(|d| card_name(*d) == name)
        && r.generations.iter().any(|&g| {
            projection
                .current_span(r.object)
                .is_none_or(|s| g < s.start_gen)
        })
}

/// Amendment 43.8's `same_name_hand` tests over the live references. First
/// the reveal-triggered rule flags every reference it refuses, then their
/// same-item epochless companions (an epochless reference beside a flagged
/// one in the same item names that incarnation); a flagged reference takes
/// no later test that reads its spans (the rule exists because such a
/// reference cannot be placed by them). Then every other reference takes
/// the seam test, in the export's order. Flagging comes first so that no
/// companion meets the seam test before its flag (Sol code review on lead
/// ruling 19, finding 1). The export refuses `same_name_hand` on a seam
/// refusal; the refusal log reads the same function (amendment 43.10).
pub(crate) fn same_name_hand_v1<'a>(
    state: &GameState,
    projection: &ProjectionV1,
    refs: &'a [(RefV1, &'static str)],
    opp: PlayerId,
) -> SameNameHandV1<'a> {
    let mut out = SameNameHandV1::default();
    let opp_live =
        |r: &RefV1, region: &str| region == "live" && state.objects.get(r.object).owner == opp;
    for (r, region) in refs {
        if opp_live(r, region) && reveal_rule_v1(state, projection, r) {
            out.reveal.push(r);
        }
    }
    let flagged: Vec<&RefV1> = out.reveal.clone();
    for (r, region) in refs {
        if *region == "live"
            && r.generations.is_empty()
            && r.container_seq.is_some()
            && !out.reveal_refuses(r)
            && flagged
                .iter()
                .any(|t| t.object == r.object && t.container_seq == r.container_seq)
        {
            out.reveal.push(r);
        }
    }
    for (r, region) in refs {
        if !opp_live(r, region) || out.reveal_refuses(r) {
            continue;
        }
        let name = card_name(own_card_v1(state, r.object));
        // An epochless reference beside a reference to the same object at
        // an epoch V tracked, in the same item (a target and its target
        // contract), names that tracked incarnation: as that reference. The
        // same item, not another item of the same source (Sol code review
        // 1 on 43.8, finding 2).
        if companion_exempt_v1(projection, refs, r) {
            continue;
        }
        if let Some(b) = seam_bound_v1(projection, r) {
            if projection
                .seams
                .iter()
                .any(|(item, d)| *item > b && card_name(*d) == name)
            {
                out.seam = Some(r);
                return out;
            }
        }
    }
    out
}

/// A waiting Storm trigger already names both its source and the exact cast
/// event. Preserve that public link across the observed stack departure, even
/// though the move starts a new span. A lapse, another move or a finished
/// trigger gives no such link. The cast's origin stays subject to the usual
/// projection, including the hidden-hand receipt placeholder.
fn live_storm_markers_v1(
    state: &GameState,
    projection: &ProjectionV1,
) -> Result<BTreeSet<(usize, ObjectId)>, ExportErrorV1> {
    let mut markers = BTreeSet::new();
    for row in &state.stack {
        let Some(crate::effect::EffectOp::CreateStormCopies { binding }) = &row.inline_effect
        else {
            continue;
        };
        let contract = binding.source_contract;
        let spell = contract.source;
        let at = binding.spell_cast_event_index as usize;
        let Some(cast) = projection.tracked_at(spell, contract.zone_change_count) else {
            continue;
        };
        let Some(end) = cast.end else {
            continue;
        };
        if end.split
            && end.from == Zone::Stack
            && projection
                .current_span(spell)
                .is_some_and(|s| s.start_item == end.item)
            && projection
                .event_observed
                .get(at)
                .is_some_and(|seen| seen.contains(&spell))
            && state.engine.event_history.get(at)
                == Some(&crate::event::CommittedEvent::SpellCast {
                    spell,
                    controller: contract.controller,
                })
        {
            markers.insert((at, spell));
        }
    }
    if !markers.is_empty() {
        crate::engine::validate_storm_cast_receipts_v1(state)
            .map_err(stack_continuation_refusal_v1)?;
    }
    Ok(markers)
}

/// The rows on the stack and the one that resolves.
pub(super) fn waiting_rows_v1(
    state: &GameState,
) -> impl Iterator<Item = &crate::state::StackItem> + '_ {
    let resolving = state.engine.pending_effect.iter();
    state
        .stack
        .iter()
        .chain(resolving.map(|p| &p.resolving_item))
}

/// The effects of triggers on the stack, resolving, or waiting to go there. A
/// trigger can also wait behind another choice, such as one of the legend rule.
fn waiting_effects_v1(state: &GameState) -> impl Iterator<Item = &crate::effect::EffectOp> + '_ {
    waiting_rows_v1(state)
        .filter_map(|row| row.inline_effect.as_ref())
        .chain(crate::engine::queued_triggers_v1(state).map(|t| &t.effect))
}

/// The waiting ability of a Bonder's Ornament is checked against its payment
/// and its tap, and both name the Ornament. It may have left since. The waiting
/// ability already shows everything these links show.
fn live_ornament_markers_v1(state: &GameState) -> impl Iterator<Item = (usize, ObjectId)> + '_ {
    use crate::eternal_cards_v1::owned_draws_v1::bonder::payment_rows;
    waiting_rows_v1(state)
        .filter_map(|row| payment_rows(state, row))
        .flat_map(|(rows, ornament)| rows.map(|at| (at, ornament)))
}

/// A waiting Arcane Denial is checked against its last history row, and both
/// name its target. The target may have left since. The waiting spell already
/// shows everything these links show. If the viewer didn't follow the card when
/// the row was written, there is no link. It was back in a hidden hand, and a
/// link would show whether that card or an equal one was cast from there.
fn live_denial_markers_v1<'a>(
    state: &'a GameState,
    projection: &'a ProjectionV1,
) -> impl Iterator<Item = (usize, ObjectId)> + 'a {
    use crate::eternal_cards_v1::owned_draws_v1::denial::target_rows;
    waiting_rows_v1(state)
        .flat_map(|row| target_rows(state, row))
        .filter(|&(at, id)| projection.tracked_across(id, at))
}

/// A spell cast from a graveyard is checked against the costs that its player
/// could choose from, both while they choose and while the spell waits. The
/// spell names the same card in the same graveyard as that history row, so the
/// link shows nothing more (#1734).
fn live_route_markers_v1<'a>(
    state: &'a GameState,
    projection: &'a ProjectionV1,
) -> impl Iterator<Item = (usize, ObjectId)> + 'a {
    use crate::event::CommittedEvent::{SphinxLoreCastOptionsV1, SphinxLoreCastSelectedV1};
    let history = &state.engine.event_history;
    let chosen = waiting_rows_v1(state)
        .filter(|row| !row.is_copy)
        .filter_map(move |row| {
            let binding = row.v4.source_contract?.finalized_cast_binding?;
            let at = usize::try_from(binding.sphinx_lore_cast_v1?).ok()?;
            match history.get(at) {
                Some(SphinxLoreCastSelectedV1 { choice, .. }) => Some(*choice),
                _ => None,
            }
        });
    let open = state.engine.pending_cast.iter();
    let open = open.filter_map(|cast| cast.sphinx_lore_v1);
    chosen.chain(open).filter_map(move |choice| {
        let at = usize::try_from(choice.options_history_index).ok()?;
        let Some(SphinxLoreCastOptionsV1 { options }) = history.get(at) else {
            return None;
        };
        projection.span_of(options.spell, options.graveyard_generation)?;
        Some((at, options.spell))
    })
}

/// A waiting trigger of the monarch or the initiative names both its source and
/// its exact history row, and that row holds the same binding once more. The
/// source may have left since. Keep it in the row, or the two no longer agree
/// after an import. The waiting trigger already shows everything this link shows.
/// A binding could also name what its source is attached to, but no card makes
/// a player the monarch from an attached permanent. The sources are creatures,
/// Forth Eorlingas! and combat damage.
fn live_designation_markers_v1(state: &GameState) -> impl Iterator<Item = (usize, ObjectId)> + '_ {
    use crate::effect::EffectOp::{ResolveInitiativeTrigger, ResolveMonarchTrigger};
    use crate::event::CommittedEvent::{InitiativeTrigger, MonarchTrigger};
    let history = &state.engine.event_history;
    waiting_effects_v1(state).filter_map(move |effect| {
        let (at, source, row) = match *effect {
            ResolveMonarchTrigger { binding } => (
                binding.history_index,
                binding.source,
                MonarchTrigger { binding },
            ),
            ResolveInitiativeTrigger { binding } => (
                binding.history_index,
                binding.source,
                InitiativeTrigger { binding },
            ),
            _ => return None,
        };
        let at = at as usize;
        (history.get(at) == Some(&row)).then_some((at, source.source))
    })
}

/// A card named by a history row that a delayed trigger is checked against.
pub(crate) struct TriggerRowV1 {
    at: usize,
    object: ObjectId,
    /// The card's generation on the stack. `None` if the waiting trigger names
    /// the card itself.
    spell: Option<u32>,
}

/// The history rows that the triggers of Portent, Arcane Denial and Standstill
/// are checked against, from the moment a trigger is due until it is done. The
/// rules compare the cards in these rows with each other and with the trigger.
/// Refuses if they don't agree in this game: an export must not repair that.
pub(crate) fn delayed_trigger_rows_v1(
    state: &GameState,
) -> Result<Vec<TriggerRowV1>, ExportErrorV1> {
    use crate::eternal_cards_v1::owned_draws_v1::{denial, portent, standstill, JournalV1};
    use crate::event::CommittedEvent as E;
    use denial::JournalV1 as D;
    use portent::JournalV1 as P;
    use JournalV1::{DenialV1, PortentV1, StandstillV1};
    let history = &state.engine.event_history;
    let journal = |at: usize| match history.get(at) {
        Some(E::EternalOwnedDrawV1 { journal }) => Some(&**journal),
        _ => None,
    };
    let rows: Vec<(usize, &JournalV1)> = history
        .of_kinds_v2(&[crate::event_history_v1::EventKindV1::EternalOwnedDrawV1])
        .filter_map(|(at, _)| journal(at).map(|row| (at, row)))
        .collect();
    let published = |queued: usize| {
        rows.iter().any(|(_, row)| {
            matches!(row,
                PortentV1(P::Published { queued_at, .. }) | DenialV1(D::Published { queued_at, .. })
                    if *queued_at == queued)
        })
    };
    let waits = |queued: usize| {
        waiting_effects_v1(state)
            .any(|e| portent::bound(e).or_else(|| denial::bound(e)) == Some(queued))
    };
    // A scheduled trigger is due until the next upkeep queued it and each of
    // its abilities has left the stack.
    let due = |scheduled: usize| {
        let mut queued = rows
            .iter()
            .filter(|(_, row)| {
                matches!(row,
                    PortentV1(P::Queued { scheduled_at, .. }) | DenialV1(D::Queued { scheduled_at, .. })
                        if *scheduled_at == scheduled)
            })
            .map(|(at, _)| *at)
            .peekable();
        queued.peek().is_none() || queued.any(|at| !published(at) || waits(at))
    };
    let disagree = || {
        refuse(
            RefusalCodeV1::R2,
            "the history rows of a delayed trigger disagree",
        )
    };
    let spell = |at: usize, source: &crate::state::StackSourceContractV4| TriggerRowV1 {
        at,
        object: source.source,
        spell: Some(source.zone_change_count),
    };
    let mut out = Vec::new();
    for &(at, row) in &rows {
        match row {
            PortentV1(P::Scheduled {
                paid_at, source, ..
            }) if due(at) => {
                match journal(*paid_at) {
                    Some(PortentV1(P::Paid { source: paid, .. })) if paid == source => {}
                    _ => return Err(disagree()),
                }
                out.extend([spell(at, source), spell(*paid_at, source)]);
            }
            DenialV1(D::Scheduled {
                paid_at,
                target_at,
                source,
                ..
            }) if due(at) => {
                let (root, paid, target) = match journal(*paid_at) {
                    Some(DenialV1(D::Paid { source, target, .. })) => (paid_at, source, target),
                    Some(DenialV1(D::Rebound {
                        paid_at: root,
                        source,
                        target,
                        ..
                    })) => (root, source, target),
                    _ => return Err(disagree()),
                };
                let Some(DenialV1(D::Target {
                    paid_at: chosen,
                    source: countered,
                    ..
                })) = journal(*target_at)
                else {
                    return Err(disagree());
                };
                let same_target = matches!(target,
                    crate::state::StackTargetContractV4::Object { object, zone_change_count, .. }
                        if *object == countered.source
                            && *zone_change_count == countered.zone_change_count);
                if paid != source || chosen != paid_at || !same_target {
                    return Err(disagree());
                }
                if countered.spell_copy_origin.is_some() {
                    return Err(refuse(RefusalCodeV1::R2, R2_DELAYED_TRIGGER_COPY_DETAIL));
                }
                out.extend([
                    spell(at, source),
                    spell(*paid_at, countered),
                    spell(*target_at, countered),
                ]);
                // The payment and every later change of the controller.
                for &(at, row) in &rows {
                    let bound = match row {
                        DenialV1(D::Paid { source, .. }) if at == *root => source,
                        DenialV1(D::Rebound {
                            paid_at, source, ..
                        }) if paid_at == root => source,
                        _ => continue,
                    };
                    if (bound.source, bound.zone_change_count)
                        != (source.source, source.zone_change_count)
                    {
                        return Err(disagree());
                    }
                    out.push(spell(at, source));
                }
            }
            StandstillV1(standstill::JournalV1::Triggered {
                cast_at,
                cast,
                source,
            }) if waiting_effects_v1(state)
                .any(|e| standstill::bound(e).is_some_and(|(bound, _)| bound == at)) =>
            {
                let receipt_at = cast_at.checked_sub(1).ok_or_else(disagree)?;
                let agree = matches!(history.get(receipt_at),
                    Some(E::PublishedCastIdentityV1 { receipt }) if receipt == cast)
                    && matches!(history.get(*cast_at),
                        Some(E::SpellCast { spell, .. }) if *spell == cast.spell);
                if !agree {
                    return Err(disagree());
                }
                // Both receipts then name Future Sight too, and no export links
                // that. The import would stop at the trigger.
                if cast.future_sight_overload.is_some() {
                    return Err(refuse(
                        RefusalCodeV1::R2,
                        "the history of a delayed trigger names the Future Sight of an overload cast",
                    ));
                }
                out.extend([at, receipt_at, *cast_at].map(|at| TriggerRowV1 {
                    at,
                    object: cast.spell,
                    spell: Some(cast.stack_zone_change_count),
                }));
                out.push(TriggerRowV1 {
                    at,
                    object: source.source,
                    spell: None,
                });
            }
            _ => {}
        }
    }
    Ok(out)
}

/// The receipt of the cast that put `spell` on the stack as `item`, while the
/// spell's span still starts with that cast. An earlier cast of the same card
/// and a card that has left the stack give none.
fn live_cast_receipt_v1(
    state: &GameState,
    projection: &ProjectionV1,
    spell: ObjectId,
    item: StackItemId,
) -> Option<usize> {
    let cast_at = projection.current_span(spell)?.start_event;
    cast_receipt_at_v1(state, spell, item, cast_at)
}

fn cast_receipt_at_v1(
    state: &GameState,
    spell: ObjectId,
    item: StackItemId,
    cast_at: usize,
) -> Option<usize> {
    use crate::event::CommittedEvent as E;
    let history = &state.engine.event_history;
    let receipt_at = cast_at.checked_sub(1)?;
    let same_cast = matches!(history.get(receipt_at),
        Some(E::PublishedCastIdentityV1 { receipt })
            if receipt.spell == spell && receipt.stack_item_id == item)
        && matches!(history.get(cast_at), Some(E::SpellCast { spell: cast, .. }) if *cast == spell);
    same_cast.then_some(receipt_at)
}

/// A Circle that chose a spell checks its cast again when the permanent
/// enters and when it deals damage. Keep the cast and entry together only
/// along the public path from the chosen spell, never across a hidden move.
fn circle_links_v1(state: &GameState, projection: &ProjectionV1) -> Vec<(usize, ObjectId)> {
    use crate::eternal_sideboard_s1d_v1::TurnV1;
    let mut links = Vec::new();
    let Some(eternal) = &state.eternal_v1 else {
        return links;
    };
    for shield in &eternal.s1d.cop_shields {
        let Some(spell) = shield.spell.filter(|_| shield.turn == TurnV1::now(state)) else {
            continue;
        };
        let card = shield.source.object;
        let Some(span) = projection.tracked_at(card, shield.source.zone_change_count) else {
            continue;
        };
        if usize::try_from(spell.cast_history_index) != Ok(span.start_event) {
            continue;
        }
        let Some(path) = projection.public_path_from_stack(state, card, span) else {
            continue;
        };
        let Some(at) = cast_receipt_at_v1(state, card, spell.item, span.start_event) else {
            continue;
        };
        links.extend([(at, card), (span.start_event, card)]);
        if let Some(entry) = path.get(1) {
            if spell.entry_history_index == u64::try_from(entry.start_event).ok() {
                links.push((entry.start_event, card));
            }
        }
    }
    links
}

/// These spells can prove their cast again during entry. Reanimate has
/// a fixed target. For spells that choose on resolution, the graveyard
/// can still change and a hand or library choice is private.
/// The receipt precedes the spell's span but names only the cast and
/// generations the waiting spell already shows.
fn live_cast_receipts_v1<'a>(
    state: &'a GameState,
    projection: &'a ProjectionV1,
) -> impl Iterator<Item = (usize, ObjectId)> + 'a {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::resolving_copy_waiting;
    waiting_rows_v1(state)
        .filter(|row| row.kind == StackItemKind::Spell && !row.is_copy)
        .filter(|row| {
            let name = card_name(state.objects.get(row.source).card_def);
            matches!(
                name,
                "Show and Tell"
                    | "Animate Dead"
                    | "Exhume"
                    | "Tinker"
                    | "Flash"
                    | "Through the Breach"
                    | "Shallow Grave"
                    | "Corpse Dance"
            ) || (name == "Reanimate" && resolving_copy_waiting(state, row))
        })
        .filter_map(|row| {
            let item = row.v4.stack_item_id;
            let at = live_cast_receipt_v1(state, projection, row.source, item)?;
            Some((at, row.source))
        })
}

/// A spell cast by paying X life proves that payment again until it has
/// resolved, so the payment and the receipt of the cast must name the spell.
/// Both records come before the cast marker that starts the spell's span, and
/// the usual rule links neither. Link those two records of that one cast, for
/// as long as the span lasts. An earlier cast of the same card and a card
/// that has left the stack get no link. Version 1 links nothing here and
/// refuses the waiting spell.
fn live_life_payments_v1(
    state: &GameState,
    projection: &ProjectionV1,
) -> BTreeSet<(usize, ObjectId)> {
    use crate::event::CommittedEvent as E;
    let history = &state.engine.event_history;
    let mut links = BTreeSet::new();
    for (at, event) in history.of_kinds_v2(&[crate::event_history_v1::EventKindV1::CastLifeXPaidV1])
    {
        let E::CastLifeXPaidV1 {
            spell, stack_item, ..
        } = event
        else {
            continue;
        };
        if let Some(receipt_at) = live_cast_receipt_v1(state, projection, *spell, *stack_item) {
            links.extend([(at, *spell), (receipt_at, *spell)]);
        }
    }
    links
}

/// Whether X life was paid for a spell that still waits, or that the viewer
/// had not seen before its cast.
fn unseen_or_waiting_payment_v1(state: &GameState, projection: &ProjectionV1) -> bool {
    use crate::event::CommittedEvent as E;
    let kinds = [crate::event_history_v1::EventKindV1::CastLifeXPaidV1];
    let mut payments = state.engine.event_history.of_kinds_v2(&kinds);
    payments.any(|(at, event)| {
        matches!(event, E::CastLifeXPaidV1 { spell, .. } if !projection.tracked_across(*spell, at))
    }) || !live_life_payments_v1(state, projection).is_empty()
}

/// The exported state of one viewer at one decision.
pub(crate) fn export_v1(
    input: &ExportInputV1<'_>,
    options: ExportOptionsV1,
) -> Result<InfosetV1, ExportErrorV1> {
    export_versioned(input, options, false, false, None)
}

/// Opt in to event-time identity visibility. Historical v1 remains unchanged.
/// Active face-down public objects refuse until the canonical allocator can
/// represent them. A snapshot without visibility provenance also refuses.
pub fn export_v2(input: &ExportInputV1<'_>) -> Result<InfosetV1, ExportErrorV1> {
    export_versioned(input, ExportOptionsV1::default(), true, false, None)
}

/// Opt in to bounded recovery from historical export refusals (#579).
/// This successor retains v2 event-time visibility and preserves v1/v2.
pub fn export_v3(input: &ExportInputV1<'_>) -> Result<InfosetV1, ExportErrorV1> {
    export_versioned(input, ExportOptionsV1::default(), true, true, None)
}

/// Opt in to viewer-local reveal-name constraints. Only the event-time public
/// transcript can supply hand minima. Old copy rows remain outside this mode's
/// refill evidence and are never used to select the named hand occupants.
pub fn export_reveal_v4(input: &ExportInputV1<'_>) -> Result<InfosetV1, ExportErrorV1> {
    export_versioned(
        input,
        ExportOptionsV1::default(),
        true,
        true,
        Some(RevealSourceV4::State),
    )
}

enum RevealSourceV4<'a> {
    State,
    Journal(&'a crate::reveal_meaning_v3::RevealJournalV3),
}

struct RevealEvidenceV4 {
    knowledge: crate::reveal_meaning_v3::RevealKnowledgeV3,
    possible_eventless_moves: Vec<u16>,
    stack_returns: BTreeMap<u16, usize>,
}

fn require_curator_legacy_absence(state: &GameState) -> Result<(), ExportErrorV1> {
    if state.curator_unordered_reveal_v1 {
        return Err(refuse(
            RefusalCodeV1::R3,
            "Curator's unordered piles require their owning projection",
        ));
    }
    Ok(())
}

pub(crate) fn export_reveal_v4_from_journal(
    input: &ExportInputV1<'_>,
    journal: &crate::reveal_meaning_v3::RevealJournalV3,
) -> Result<InfosetV1, ExportErrorV1> {
    export_versioned(
        input,
        ExportOptionsV1::default(),
        true,
        true,
        Some(RevealSourceV4::Journal(journal)),
    )
}

fn reveal_evidence_v4(
    input: &ExportInputV1<'_>,
    source: RevealSourceV4<'_>,
) -> Result<RevealEvidenceV4, ExportErrorV1> {
    let journal = match source {
        RevealSourceV4::State => &input.state.reveal_meaning_v3,
        RevealSourceV4::Journal(journal) => journal,
    };
    let transcript = journal
        .transcript(input.viewer)
        .ok_or_else(|| refuse(RefusalCodeV1::R8, "visible reveal transcript unavailable"))?;
    let mut reducer = crate::reveal_meaning_v3::RevealReducerV3::default();
    reducer
        .absorb(&transcript)
        .map_err(|detail| refuse(RefusalCodeV1::R8, detail))?;
    let possible_eventless_moves = reducer.possible_eventless_moves(input.viewer.opponent());
    Ok(RevealEvidenceV4 {
        stack_returns: reducer.stack_returns(input.viewer.opponent()).clone(),
        knowledge: reducer.opponent_knowledge(input.viewer),
        possible_eventless_moves,
    })
}

/// The audited W1 pool has no persistent damage-identity custody consumer.
/// Gate by public decklists and operation phase, never by a private object's
/// membership in a retained ledger. Other pools keep the historical refusal.
pub(super) fn damage_pool_audited_v3(decklists: [&[u16]; 2], digest: &str) -> bool {
    digest == "68e7602f3a4df6217119406973954630800c358a10fca9f28e6cf9f20fd3b851"
        && decklists.iter().all(|deck| {
            deck.iter().all(|card| {
                crate::runtime_decks::RUNTIME_DECKS
                    .iter()
                    .any(|known| known.card_ids.contains(card))
            })
        })
}

fn damage_history_ready_v3(input: &ExportInputV1<'_>) -> bool {
    let state = input.state;
    damage_pool_audited_v3(
        input.decklists,
        crate::runtime_decks::RUNTIME_DECK_CATALOG_FILE_SHA256,
    ) && state.stack.is_empty()
        && state.engine.pending_cast.is_none()
        && state.engine.pending_activation.is_none()
        && state.engine.pending_effect.is_none()
        && state.engine.pending_triggers.is_empty()
}

/// Whether `span` begins with the record that created the spell copy `id`.
fn copy_birth(state: &GameState, id: ObjectId, span: &SpanV1) -> bool {
    span.start_gen == 0
        && matches!(
            state.engine.event_history.get(span.start_event),
            Some(crate::event::CommittedEvent::SpellCopyCreatedV1 { copy, .. }) if *copy == id
        )
}

/// Whether `span` is a spell copy's time on the stack that ended when the
/// copy ceased to exist there. The copy moved to no other zone, so nothing
/// that left the stack can be mistaken for it. A copy that became a token
/// moved, and does not count.
fn ceased_copy(state: &GameState, id: ObjectId, span: &SpanV1) -> bool {
    let object = state.objects.get(id);
    object.zone == Zone::Stack && object.zone_change_count == 0 && copy_birth(state, id, span)
}

/// Whether the spell copy `id`, or the token it became, ceased and nothing
/// live names it. Its object still holds the link to the spell it copied,
/// which must not count as a live reference to that card.
fn forgotten_copy(state: &GameState, kept: &BTreeSet<ObjectId>, id: ObjectId) -> bool {
    !kept.contains(&id) && ceased_copy_v1(state, id)
}

/// The tokens and spell copies that have ceased but that something live still
/// names (#1692). `tagged` is the state the collect pass reads. The projection
/// adds the copies they were copied from. Empty, without a walk, while no token
/// or copy has ceased.
pub(crate) fn named_gone_objects_v1(state: &GameState, tagged: &Value) -> BTreeSet<ObjectId> {
    let mut kept = BTreeSet::new();
    if !state
        .objects
        .iter()
        .any(|(id, _)| ceased_copy_v1(state, id))
    {
        return kept;
    }
    // The history holds no live reference. Leave it out of the walk's copy.
    let without = |value: &Value, keys: &[&str]| -> Value {
        let fields = value.as_object().into_iter().flatten();
        let fields = fields.filter(|(key, _)| !keys.contains(&key.as_str()));
        Value::Object(fields.map(|(k, v)| (k.clone(), v.clone())).collect())
    };
    let mut live = without(tagged, &["engine"]);
    live["engine"] = without(&tagged["engine"], &["event_history", "event_log"]);
    let mut record = |r: RefV1, region: &'static str| {
        let named = region == "live" && r.detached_paid_v4.is_none();
        if named && ceased_copy_v1(state, r.object) {
            kept.insert(r.object);
        }
    };
    // The collect pass walks the same fields and reports their errors.
    let _ = collect_refs(state, &BTreeSet::new(), &live, &mut record);
    kept
}

/// A recorded creation distinguishes a virtual spell from the physical
/// cast it names. It says nothing about two casts or unrelated departures.
fn copy_of_cast(
    state: &GameState,
    copy: ObjectId,
    birth: &SpanV1,
    parent: ObjectId,
    cast: &SpanV1,
) -> bool {
    use crate::event::CommittedEvent as E;
    let history = &state.engine.event_history;
    birth.start_gen == 0
        && matches!(history.get(birth.start_event),
            Some(E::SpellCopyCreatedV1 { copy: made, origin, .. })
                if *made == copy && !origin.parent_was_copy && origin.parent == parent
                && origin.parent_stack_zone_change_count == cast.start_gen)
        && matches!(history.get(cast.start_event),
            Some(E::SpellCast { spell, .. }) if *spell == parent)
}

/// Extra links justified by an exported row or token. Never extend a
/// tracking span to the rest of the history of the same physical card.
fn continuation_links(state: &GameState, projection: &ProjectionV1) -> BTreeSet<(usize, ObjectId)> {
    use crate::event::CommittedEvent as E;
    let history = &state.engine.event_history;
    let mut links = BTreeSet::new();
    for (at, event) in
        history.of_kinds_v2(&[crate::event_history_v1::EventKindV1::SpellCopyCreatedV1])
    {
        let E::SpellCopyCreatedV1 { copy, origin, .. } = event else {
            continue;
        };
        if !projection.tracked(*copy) || !projection.tracked(origin.parent) {
            continue;
        }
        let Some(birth) = projection
            .tracked_at(*copy, 0)
            .filter(|span| span.start_event == at)
        else {
            continue;
        };
        // A resolved copy's entry starts a new span. Bind that single
        // creation, and the entry, to the token while it exists, or while
        // something live still names it. Never to a later hidden incarnation.
        let object = state.objects.get(*copy);
        if birth.end.is_some() {
            let entry = projection
                .public_path_from_stack(state, *copy, birth)
                .and_then(|path| path.get(1));
            let Some(entry) = entry.filter(|_| {
                object.v4.is_token && !forgotten_copy(state, &projection.kept_copies, *copy)
            }) else {
                continue;
            };
            links.insert((at, *copy));
            links.insert((entry.start_event, *copy));
            // The same holds for every event in which the token became a
            // target on the battlefield. After it left, its waiting ward or
            // a spell that still names it can need that event (#1696).
            let targeted = history.of_kinds_v2(&[crate::event_history_v1::EventKindV1::Targeted]);
            links.extend(targeted.filter_map(|(at, event)| {
                matches!(event, E::Targeted { target, target_zone_change_count, .. }
                    if target == copy && *target_zone_change_count == entry.start_gen)
                .then_some((at, *copy))
            }));
        }
        if origin.parent_was_copy {
            continue;
        }
        let parent = origin.parent;
        let g = origin.parent_stack_zone_change_count;
        let Some(span) = projection.tracked_at(parent, g) else {
            continue;
        };
        // The live origin already discloses this stack incarnation. Follow
        // it only through moves V saw from one public zone to another.
        let Some(path) = projection.public_path_from_stack(state, parent, span) else {
            continue;
        };
        links.insert((at, parent));
        // Sage's target check reads both the receipt and its adjacent
        // marker. A receipt names *two* epochs, including the pre-stack
        // generation, so the normal current-span test cannot carry it. The
        // finished export authenticates the receipt of the token's own
        // parent cast (`stack_continuation_assertions`) and refuses another
        // one. A copy that still waits needs none, and its export holds none.
        if !object.v4.is_token {
            continue;
        }
        // The engine takes a later cast of the same card without a receipt
        // for a forged one, so each cast on the path keeps its own.
        for cast in path {
            let Some(receipt_at) = cast.start_event.checked_sub(1) else {
                continue;
            };
            if let Some(E::PublishedCastIdentityV1 { receipt }) = history.get(receipt_at) {
                if receipt.spell == parent && receipt.stack_zone_change_count == cast.start_gen {
                    links.insert((receipt_at, parent));
                    links.insert((cast.start_event, parent));
                }
            }
        }
    }
    links
}

/// An X-bounded spell checks both its announcement and the departure of
/// that permanent at resolution. The live contract already names this
/// incarnation and has passed the same-name batch and hidden-card checks.
fn x_target_links_v1(state: &GameState, projection: &ProjectionV1) -> BTreeSet<(usize, ObjectId)> {
    use crate::event::CommittedEvent as E;
    use crate::event_history_v1::EventKindV1 as K;
    let history = &state.engine.event_history;
    let witnesses = |item, object, g| {
        let span = projection.tracked_at(object, g)?;
        let end = span.end?;
        if !end.split || end.last_gen != g || projection.lapse_after(object, span).is_some() {
            return None;
        }
        // Use the end of the announced span even if the card moved again.
        let left = projection.event_items.binary_search(&end.item).ok()?;
        if !projection.event_observed[left].contains(&object)
            || !matches!(&history[left],
                E::ZoneChange { object: id, from: Zone::Battlefield, .. } if *id == object)
        {
            return None;
        }
        let mut targeted = history.of_kinds_v2(&[K::Targeted]);
        let at = targeted.find_map(|(at, event)| {
            matches!(event, E::Targeted {
                target, target_zone_change_count, targeting_stack_item, ..
            } if *targeting_stack_item == item
                && *target == object && *target_zone_change_count == g)
            .then_some(at)
        })?;
        (span.start_event..left).contains(&at).then_some([at, left])
    };
    let mut links = BTreeSet::new();
    for row in waiting_rows_v1(state) {
        if row.kind != StackItemKind::Spell || row.is_copy {
            continue;
        }
        let Some(spec) = row.v4.target_spec else {
            continue;
        };
        for (slot, &contract) in row.v4.target_contracts.iter().enumerate() {
            let StackTargetContractV4::Object {
                object,
                zone: Zone::Battlefield,
                zone_change_count: g,
                ..
            } = contract
            else {
                continue;
            };
            if row.targets.get(slot) != Some(&Target::Object(object))
                || !crate::engine::is_x_bounded_creature_slot(state, row.source, spec, slot)
            {
                continue;
            }
            if let Some(rows) = witnesses(row.v4.stack_item_id, object, g) {
                links.extend(rows.map(|at| (at, object)));
            }
        }
    }
    links
}

/// How versions 2 to 4 link the records that the engine compares with other
/// history rows at every step. Each set names a card in a history row.
#[derive(Default)]
struct RecordLinksV1 {
    /// Linked to the card that a waiting ability names. Everything here was
    /// public, and the waiting ability already names the same card.
    waiting: BTreeSet<(usize, ObjectId)>,
    /// Linked to a card that the viewer has followed since one of the rows.
    followed: BTreeSet<(usize, ObjectId)>,
    /// The viewer has lost the card since, so one stand-in takes its place in
    /// all of these rows: an index into `stand_ins`.
    shared: HashMap<(usize, ObjectId), usize>,
    stand_ins: Vec<StandInV1>,
    /// Rows that hold a whole permanent, with its generation there. Its cast
    /// came before that and is linked to nothing.
    saved: HashMap<(usize, ObjectId), u32>,
    /// The saved cards of copies, by copy and generation: those of a followed
    /// card, and those of a card with a stand-in.
    followed_copies: BTreeSet<(ObjectId, u32)>,
    shared_copies: HashMap<(ObjectId, u32), usize>,
}

/// One stand-in for a card in all rows of a record.
struct StandInV1 {
    /// The card's generation in the record, which counts as 0.
    from: u32,
    /// How many of its later zone changes are among the rows.
    moves: u32,
}

impl RecordLinksV1 {
    /// Keeps `object` the same card in all of `rows`, for a record that no
    /// waiting ability names. `g` is its generation in the record. `moves` is
    /// 1 if the engine counts the card's departure, which is one of the rows.
    fn keep_together(
        &mut self,
        export: &RecordExportV1<'_>,
        (object, g): (ObjectId, u32),
        rows: &[usize],
        moves: u32,
    ) {
        let card = RecordCardV1 {
            last: g,
            rows: rows.to_vec(),
            moves,
            copy: None,
        };
        self.keep_card(export, (object, g), &card);
    }

    /// As [`Self::keep_together`], for a card that can also move within the
    /// record. `from` is its first generation there.
    fn keep_card(
        &mut self,
        export: &RecordExportV1<'_>,
        (object, from): (ObjectId, u32),
        card: &RecordCardV1,
    ) {
        let rows = &card.rows;
        let span = export
            .projection
            .current_span(object)
            .filter(|_| export.known.contains_key(&object));
        if span.is_some_and(|span| {
            span.start_gen <= from && rows.iter().all(|&at| span.start_event <= at)
        }) {
            return;
        }
        let followed = span.filter(|span| {
            (from + 1..=card.last + 1).contains(&span.start_gen) && rows.contains(&span.start_event)
        });
        // A waiting X spell still names the departure after another visible
        // move. Keep its whole record together, including Fanatic's payment.
        let targeted = rows
            .iter()
            .any(|&at| export.x_targets.contains(&(at, object)));
        if targeted
            || followed.is_some_and(|span| !export.left_with_a_twin(object, span.start_gen - 1))
        {
            self.followed.extend(rows.iter().map(|&at| (at, object)));
            self.followed_copies
                .extend(card.copy.map(|copy| (object, copy)));
            return;
        }
        // A doubled trigger has two records of one entry and one departure.
        let known = rows.iter().find_map(|&at| self.shared.get(&(at, object)));
        let shared = known.copied().unwrap_or_else(|| {
            self.stand_ins.push(StandInV1 {
                from,
                moves: card.moves,
            });
            self.stand_ins.len() - 1
        });
        let stand_in = &mut self.stand_ins[shared];
        stand_in.moves = stand_in.moves.max(card.moves);
        self.shared
            .extend(rows.iter().map(|&at| ((at, object), shared)));
        if let Some(copy) = card.copy {
            self.shared_copies.entry((object, copy)).or_insert(shared);
        }
    }
}

/// One card in the rows of a record.
#[derive(Default)]
struct RecordCardV1 {
    /// Its last generation that the record names.
    last: u32,
    rows: Vec<usize>,
    /// 1 if the engine counts the card's departure, which is one of the rows.
    moves: u32,
    /// The generation in which the engine looks for the saved card that this
    /// one was a copy of.
    copy: Option<u32>,
}

/// What the links of a record depend on.
struct RecordExportV1<'a> {
    state: &'a GameState,
    projection: &'a ProjectionV1,
    bounds: &'a [usize],
    decklists: [&'a [u16]; 2],
    /// The cards that have a handle.
    known: &'a HashMap<ObjectId, u32>,
    /// Rows needed to validate a waiting X spell's departed target.
    x_targets: &'a BTreeSet<(usize, ObjectId)>,
}

impl RecordExportV1<'_> {
    /// Whether `object` ended its generation `g` in one batch with another
    /// card of its name and owner. A viewer can't tell which is which, so no
    /// link may follow either of them.
    fn left_with_a_twin(&self, object: ObjectId, g: u32) -> bool {
        let end = self.projection.span_of(object, g).and_then(|span| span.end);
        batch_twin_v1(
            self.state,
            self.projection,
            self.bounds,
            self.decklists,
            object,
            &[g],
        )
        .is_some_and(|(_, item, ..)| end.is_some_and(|end| end.item == item))
    }
}

/// Animate Dead, Recurring Nightmare, Goblin Welder and Oath of Druids record
/// each ability when it goes onto the stack. For the rest of the game the
/// engine compares that record with other rows about the same card: the entry
/// and the departure of the Aura, the return of the Nightmare to a hand, or
/// the tap of the Welder. All of them were public.
fn ability_record_links_v1(
    export: &RecordExportV1<'_>,
    metamorphs: &[UncastMetamorphV1],
    links: &mut RecordLinksV1,
) -> Result<(), ExportErrorV1> {
    use crate::event::CommittedEvent as E;
    let state = export.state;
    let history = &state.engine.event_history;
    let kinds = [crate::event_history_v1::EventKindV1::CopyProducerAbilityPublishedV1];
    for (at, event) in history.of_kinds_v2(&kinds) {
        let E::CopyProducerAbilityPublishedV1 { publication } = event else {
            continue;
        };
        let source = publication.source.source;
        let g = publication.source.zone_change_count;
        let taps =
            |&i: &usize| matches!(history.get(i), Some(E::Tap { object }) if *object == source);
        let moves = |&i: &usize| {
            matches!(history.get(i),
                Some(E::ZoneChange { object, .. }) if *object == source)
        };
        let leaves = |&i: &usize| {
            matches!(history.get(i),
                Some(E::ZoneChange { object, from: Zone::Battlefield, .. }) if *object == source)
        };
        let evidence_at = publication.evidence_at;
        let mut rows = vec![at];
        let mut left = None;
        let mut entry = None;
        match card_name(publication.source.card_def) {
            "Goblin Welder" => rows.extend((evidence_at..at).rev().find(taps)),
            "Recurring Nightmare" => rows.extend((evidence_at..at).find(leaves)),
            "Animate Dead" => {
                entry = Some(evidence_at);
                left = (evidence_at + 1..history.len()).find(leaves);
                rows.extend(entry.into_iter().chain(left));
            }
            _ => {}
        }
        // The Metamorph that it put onto the battlefield names the source too.
        let mut metamorphs = metamorphs.iter();
        let copied = metamorphs
            .find(|copy| copy.ability == Some((at, (source, g))))
            .and_then(|copy| copy.cards.get(&(source, g)));
        rows.extend(copied.iter().flat_map(|card| &card.rows));
        if waiting_rows_v1(state).any(|row| row.v4.stack_item_id == publication.item) {
            let host = publication.source.attached_to.map(|link| link.object);
            let targets = publication
                .targets
                .iter()
                .filter_map(|target| match target {
                    Target::Object(object) => Some(*object),
                    _ => None,
                });
            let named = std::iter::once(source).chain(host).chain(targets);
            links.waiting.extend(named.map(|object| (at, object)));
            links.waiting.extend(rows.iter().map(|&row| (row, source)));
            // The engine goes back from the Aura's present place to its entry.
            if let Some(entry) = entry {
                let seen = |i: &usize| export.projection.event_observed[*i].contains(&source);
                let later = (entry + 1..history.len()).filter(moves).filter(seen);
                links.waiting.extend(later.map(|row| (row, source)));
            }
            continue;
        }
        // The record of the Aura's entry would show which of two Auras left.
        if left.is_some() && export.left_with_a_twin(source, g) {
            return Err(refuse(RefusalCodeV1::R1, R1_SAME_NAME_BATCH_DETAIL));
        }
        let card = RecordCardV1 {
            last: g,
            rows,
            moves: u32::from(left.is_some()).max(copied.map_or(0, |card| card.moves)),
            copy: copied.and_then(|card| card.copy),
        };
        links.keep_card(export, (source, g), &card);
    }
    Ok(())
}

/// The private fields of the record of a Phyrexian Metamorph's copy that name
/// the spell that put it onto the battlefield.
#[derive(serde::Deserialize)]
struct MetamorphSpellV1 {
    cast_at: Option<usize>,
    reanimated_by: Option<AbilitySourceContractV4>,
    show_and_tell: Option<ShowAndTellChoiceV1>,
}

#[derive(Clone, Copy, serde::Deserialize)]
struct ShowAndTellChoiceV1 {
    producer: AbilitySourceContractV4,
    chosen_at: usize,
}

/// A Phyrexian Metamorph that entered without being cast, and what the engine
/// proves about it for the rest of the game.
struct UncastMetamorphV1 {
    /// The row of the ability that put it there, and that ability's source.
    ability: Option<(usize, (ObjectId, u32))>,
    /// By card and by its first generation in the record.
    cards: BTreeMap<(ObjectId, u32), RecordCardV1>,
}

impl UncastMetamorphV1 {
    fn add(&mut self, card: (ObjectId, u32), last: u32, rows: &[usize]) -> &mut RecordCardV1 {
        let card = self.cards.entry(card).or_default();
        card.last = card.last.max(last);
        card.rows.extend(rows);
        card
    }
}

/// Phyrexian Metamorph can enter as a copy without being cast, for example
/// with Show and Tell, Reanimate or Goblin Welder. The engine then proves the
/// record of the copy at every step: the choice, the entry, the card that was
/// copied, the land that was discarded for a copy of Mox Diamond, and the
/// spell or ability. All of this was public once the Metamorph had entered.
fn uncast_metamorphs_v1(
    export: &RecordExportV1<'_>,
) -> Result<Vec<UncastMetamorphV1>, ExportErrorV1> {
    use crate::copy_entry_v1::{ability_publication_at, EntryAnswer, ProvenanceV1};
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    use crate::event::CommittedEvent as E;
    use crate::event_history_v1::EventKindV1 as K;
    let state = export.state;
    let history = &state.engine.event_history;
    let leaves = |i: usize, card: ObjectId, zone: Zone| {
        matches!(history.get(i),
            Some(E::ZoneChange { object, from, .. }) if *object == card && *from == zone)
    };
    let mut metamorphs = Vec::new();
    for (at, event) in history.of_kinds_v2(&[K::MeddlingMageEntryV1]) {
        let E::MeddlingMageEntryV1 { journal } = event else {
            continue;
        };
        let JournalV1::MetamorphCopied {
            entry_history_index,
            copy,
            ..
        } = &**journal
        else {
            continue;
        };
        let entry = *entry_history_index;
        let spell: MetamorphSpellV1 = serde_json::to_value(copy)
            .and_then(serde_json::from_value)
            .map_err(|error| refuse(RefusalCodeV1::R2, format!("a copy record: {error}")))?;
        let mut metamorph = UncastMetamorphV1 {
            ability: None,
            cards: BTreeMap::new(),
        };
        // The copy as it entered, and as it was chosen.
        let mut record = vec![at];
        record.extend(copy.prepared_at);
        record.extend(spell.show_and_tell.map(|show| show.chosen_at));

        let (card, g) = (copy.physical.source, copy.physical.zone_change_count);
        let own = metamorph.add((card, g), g + 1, &record);
        own.rows.push(entry);
        own.copy = Some(g + 1);
        // A viewer who sees where it went from the battlefield follows it.
        let left = (entry + 1..history.len()).find(|&i| leaves(i, card, Zone::Battlefield));
        let span = export.projection.current_span(card);
        if span.is_some_and(|span| Some(span.start_event) == left)
            && !export.left_with_a_twin(card, g + 1)
        {
            own.rows.extend(left);
        }

        let publication = copy
            .ability
            .and_then(|ability| ability_publication_at(state, ability.published_at));
        let (copied, c) = (copy.copied.source, copy.copied.zone_change_count);
        let original = metamorph.add((copied, c), c, &record);
        original.copy = Some(c);
        // Goblin Welder can sacrifice the artifact that is copied, and then it
        // leaves just before the Metamorph enters.
        let welded = copy.ability.zip(publication).filter(|(_, publication)| {
            card_name(publication.source.card_def) == "Goblin Welder"
                && publication.targets.first() == Some(&Target::Object(copied))
        });
        let mut departure = None;
        if let Some((ability, _)) = welded {
            let since = ability.published_at + 1;
            departure = (since..entry)
                .rev()
                .find(|&i| leaves(i, copied, Zone::Battlefield));
            original.rows.extend((since..entry).filter(|&i| {
                matches!(history.get(i),
                    Some(E::Sacrificed { object, .. }) if *object == copied)
            }));
        }
        let departure = departure
            .or_else(|| (entry + 1..history.len()).find(|&i| leaves(i, copied, Zone::Battlefield)));
        if let Some(left) = departure {
            // The count would show which of two equal cards was copied.
            if export.left_with_a_twin(copied, c) {
                return Err(refuse(RefusalCodeV1::R1, R1_SAME_NAME_BATCH_DETAIL));
            }
            original.rows.push(left);
            // When the donor record shares the X target's departure,
            // copied_incarnation_at_entry counts the intervening moves
            // too. The current span already includes its own first move.
            let current = export.projection.current_span(copied);
            if let Some(now) = current.filter(|_| export.x_targets.contains(&(left, copied))) {
                original
                    .rows
                    .extend((left + 1..now.start_event).filter(|&i| {
                    export.projection.event_observed[i].contains(&copied)
                        && matches!(&history[i], E::ZoneChange { object, .. } if *object == copied)
                }));
            }
            original.moves = 1;
        }
        if let Some(host) = copy.copied.attached_to {
            let host = (host.object, host.zone_change_count);
            metamorph.add(host, host.1, &record);
        }

        if let (Some(EntryAnswer::Discard(Some(land))), Some(discarded_at)) =
            (copy.entry_answer, copy.discarded_at)
        {
            let mut receipts = history.of_kinds_v2(&[K::CopyEntryProvenanceV1]);
            let paid = receipts.find_map(|(row, event)| match event {
                E::CopyEntryProvenanceV1 { journal } => match &**journal {
                    ProvenanceV1::CopyDiscardPaid { discard_at, .. }
                        if *discard_at == discarded_at =>
                    {
                        Some(row)
                    }
                    _ => None,
                },
                _ => None,
            });
            metamorph.add((card, g), g + 1, paid.as_slice());
            let (land, h) = (land.source, land.zone_change_count);
            let discarded = metamorph.add((land, h), h, &record);
            discarded.rows.push(discarded_at);
            discarded.rows.extend(paid);
            // The engine counts the discard.
            discarded.moves = 1;
        }

        let producer = spell.show_and_tell.map(|show| show.producer);
        if let (Some(producer), Some(cast_at)) = (spell.reanimated_by.or(producer), spell.cast_at) {
            let (spell, s) = (producer.source, producer.zone_change_count);
            let cast = metamorph.add((spell, s.saturating_sub(1)), s, &record);
            // The receipt of the cast comes right before it.
            cast.rows.extend([cast_at.saturating_sub(1), cast_at]);
            let resolved = (cast_at + 1..history.len()).find(|&i| leaves(i, spell, Zone::Stack));
            cast.rows.extend(resolved);
        }

        if let Some((ability, publication)) = copy.ability.zip(publication) {
            let source = (ability.source.source, ability.source.zone_change_count);
            metamorph.ability = Some((ability.published_at, source));
            metamorph.add(source, source.1, &record);
            let host = publication.source.attached_to;
            if let Some(host) = host.map(|host| (host.object, host.zone_change_count)) {
                metamorph.add(host, host.1, &record);
            }
            for (&(object, _), card) in &mut metamorph.cards {
                if host.is_some_and(|host| host.object == object)
                    || publication.targets.contains(&Target::Object(object))
                {
                    card.rows.push(ability.published_at);
                }
            }
        }
        metamorphs.push(metamorph);
    }
    Ok(metamorphs)
}

/// Keeps every card of such a record together, except the source of an
/// ability: [`ability_record_links_v1`] does that, because the ability has a
/// record of its own.
fn uncast_metamorph_links_v1(
    export: &RecordExportV1<'_>,
    metamorphs: &[UncastMetamorphV1],
    links: &mut RecordLinksV1,
) {
    for metamorph in metamorphs {
        let source = metamorph.ability.map(|(_, source)| source);
        for (&card, rows) in &metamorph.cards {
            if Some(card) != source {
                links.keep_card(export, card, rows);
            }
        }
    }
}

/// A waiting Goblin Bombardment proves the sacrifice that paid for it, and
/// names the creature. Once Goblin Bombardment has left, the damage uses the
/// last record of it, which has to match its departure.
fn bombardment_links_v1(state: &GameState) -> Vec<(usize, ObjectId)> {
    use crate::event::CommittedEvent as E;
    use crate::source_power_activation_v1::bombardment::selected;
    let history = &state.engine.event_history;
    let kinds = [crate::event_history_v1::EventKindV1::SourceDamageBeforeLeavingV1];
    let mut links = Vec::new();
    for row in waiting_rows_v1(state).filter(|row| selected(state, row)) {
        let paid = row.v4.bombardment_lki_v1.0;
        let (Some(paid), Some(source)) = (paid, row.v4.ability_source_contract) else {
            continue;
        };
        let payment = [paid.sacrifice_at, paid.move_at];
        links.extend(payment.map(|at| (at as usize, paid.cost.object)));
        for (at, event) in history.of_kinds_v2(&kinds) {
            let E::SourceDamageBeforeLeavingV1 { damage_source } = event else {
                continue;
            };
            let last = damage_source.source;
            if last.source != source.source || last.zone_change_count != source.zone_change_count {
                continue;
            }
            let left = (at + 1..history.len()).find(|&i| {
                matches!(history.get(i), Some(E::ZoneChange { object, .. }) if *object == last.source)
            });
            links.extend(std::iter::once(at).chain(left).map(|i| (i, last.source)));
        }
    }
    links
}

/// The fields of Minsc & Boo's record of a sacrifice that name a card or a
/// history row.
#[derive(serde::Deserialize)]
struct MinscSacrificeV1 {
    source: AbilitySourceContractV4,
    creature: AbilitySourceContractV4,
    sacrifice_at: usize,
    move_at: usize,
}

/// The history row of the sacrifice, if `effect` is the damage of Minsc & Boo.
fn minsc_sacrifice_row_v1(effect: &crate::effect::EffectOp) -> Option<usize> {
    use crate::effect::EffectOp::StandardV1;
    use crate::eternal_cards_v1::EternalOpV1::E7bV1;
    use crate::eternal_vintage_e7b_v1::E7bOpV1::MinscDamageBoundV1;
    use crate::standard_cards_v1::StandardOpV1::EternalV1;
    match effect {
        StandardV1(EternalV1(E7bV1(MinscDamageBoundV1 { sacrifice }))) => Some(*sacrifice),
        _ => None,
    }
}

/// The damage of Minsc & Boo proves the sacrifice of the Hamster, but names
/// only the place of its record in the history. The record of the target
/// names what the waiting trigger names. If Minsc & Boo have left, the record
/// of their departure has to match too. All of these moves were public.
fn minsc_links_v1(
    export: &RecordExportV1<'_>,
    links: &mut RecordLinksV1,
) -> Result<(), ExportErrorV1> {
    use crate::eternal_cards_v1::owned_draws_v1::JournalV1 as J;
    use crate::event::CommittedEvent as E;
    let state = export.state;
    let history = &state.engine.event_history;
    for at in waiting_effects_v1(state).filter_map(minsc_sacrifice_row_v1) {
        let Some(E::EternalOwnedDrawV1 { journal }) = history.get(at) else {
            continue;
        };
        let J::MinscSacrifice(proof) = &**journal else {
            continue;
        };
        let proof: MinscSacrificeV1 = serde_json::to_value(proof)
            .and_then(serde_json::from_value)
            .map_err(|error| refuse(RefusalCodeV1::R2, format!("a sacrifice record: {error}")))?;
        links.waiting.insert((at, proof.source.source));
        let creature = (proof.creature.source, proof.creature.zone_change_count);
        let rows = [proof.sacrifice_at, proof.move_at, at];
        links.keep_together(export, creature, &rows, 0);
    }
    let kinds = [crate::event_history_v1::EventKindV1::EternalOwnedDrawV1];
    for (at, event) in history.of_kinds_v2(&kinds) {
        let E::EternalOwnedDrawV1 { journal } = event else {
            continue;
        };
        match &**journal {
            J::MinscTarget(target) => {
                let target = serde_json::to_value(target).unwrap_or_default();
                let waiting = waiting_rows_v1(state)
                    .filter(|row| target["item"] == json!(row.v4.stack_item_id));
                for row in waiting {
                    let targets = row.targets.iter().filter_map(|target| match target {
                        Target::Object(object) => Some(*object),
                        _ => None,
                    });
                    let named = std::iter::once(row.source).chain(targets);
                    links.waiting.extend(named.map(|object| (at, object)));
                }
            }
            J::MinscDeparture {
                at: left,
                departure,
            } => {
                let gone = departure.facts.source;
                let mut sources = waiting_rows_v1(state)
                    .filter_map(|row| row.v4.ability_source_contract)
                    .chain(
                        crate::engine::queued_triggers_v1(state)
                            .filter_map(|trigger| trigger.source_contract),
                    );
                if sources.any(|source| {
                    source.source == gone.source
                        && source.zone_change_count == gone.zone_change_count
                }) {
                    links
                        .waiting
                        .extend([(at, gone.source), (*left, gone.source)]);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The Standstill whose trigger the history row `triggered_at` records.
fn standstill_v1(state: &GameState, triggered_at: usize) -> Option<ObjectId> {
    use crate::eternal_cards_v1::owned_draws_v1::{standstill::JournalV1 as S, JournalV1 as J};
    use crate::event::CommittedEvent as E;
    match state.engine.event_history.get(triggered_at)? {
        E::EternalOwnedDrawV1 { journal } => match &**journal {
            J::StandstillV1(S::Triggered { source, .. }) => Some(source.source),
            _ => None,
        },
        _ => None,
    }
}

/// The finished sacrifices of Standstill: the row of the trigger, and the
/// rows of the record, the sacrifice and the departure.
fn standstill_sacrifices_v1(state: &GameState) -> impl Iterator<Item = (usize, [usize; 3])> + '_ {
    use crate::eternal_cards_v1::owned_draws_v1::{standstill::JournalV1 as S, JournalV1 as J};
    use crate::event::CommittedEvent as E;
    let kinds = [crate::event_history_v1::EventKindV1::EternalOwnedDrawV1];
    let rows = state.engine.event_history.of_kinds_v2(&kinds);
    let rows: Vec<_> = rows
        .filter_map(|(at, event)| match event {
            E::EternalOwnedDrawV1 { journal } => match &**journal {
                J::StandstillV1(S::SacrificeCompleted {
                    triggered_at,
                    sacrifice_at,
                    departure_at,
                    ..
                }) => Some((*triggered_at, [at, *sacrifice_at, *departure_at])),
                _ => None,
            },
            _ => None,
        })
        .collect();
    rows.into_iter()
}

/// Two records hold a card's generation without the card: the whole permanent
/// that was sacrificed for its own damage, and Standstill's sacrifice. Another
/// field or the row of the trigger names it, so write it next to the
/// generation for the walk. Version 1 doesn't, and refuses these games.
fn name_saved_objects_v1(state: &GameState, tagged: &mut Value) {
    use crate::event::CommittedEvent as E;
    let kinds = [crate::event_history_v1::EventKindV1::FixedDamageDepartureV3];
    let departures = state.engine.event_history.of_kinds_v2(&kinds);
    let departures = departures.filter_map(|(at, event)| match event {
        E::FixedDamageDepartureV3 { departure }
            if card_name(departure.facts.source.card_def) == "Mogg Fanatic"
                || (card_name(departure.facts.source.card_def) == "Goblin Bombardment"
                    && departure.snapshot.name == crate::eternal_cube_c8c_v1::ABSORBING_MAN) =>
        {
            let row = "/FixedDamageDepartureV3/departure/snapshot";
            Some((at, row, departure.facts.source.source))
        }
        _ => None,
    });
    let sacrifices = standstill_sacrifices_v1(state).filter_map(|(triggered_at, [at, ..])| {
        let row = "/EternalOwnedDrawV1/journal/StandstillV1/SacrificeCompleted";
        Some((at, row, standstill_v1(state, triggered_at)?))
    });
    for (at, path, object) in departures.chain(sacrifices) {
        let row = tagged["engine"]["event_history"][at].pointer_mut(path);
        if let Some(row) = row.and_then(Value::as_object_mut) {
            row.insert(super::rewrite::OWN_OBJECT.into(), tagged_value(&object));
        }
    }
}

/// While the trigger of a Standstill that it has sacrificed still draws, the
/// engine compares its record with the sacrifice and the departure, and its
/// source with the start row linked by active_draw_source.
fn standstill_links_v1(state: &GameState) -> impl Iterator<Item = (usize, ObjectId)> + '_ {
    use crate::eternal_cards_v1::owned_draws_v1::standstill::bound;
    standstill_sacrifices_v1(state)
        .filter(move |&(triggered_at, _)| {
            waiting_effects_v1(state)
                .any(|effect| bound(effect).is_some_and(|(at, _)| at == triggered_at))
        })
        .filter_map(move |(triggered_at, rows)| {
            let card = standstill_v1(state, triggered_at)?;
            Some(rows.into_iter().map(move |at| (at, card)))
        })
        .flatten()
}

/// Mogg Fanatic or a copy of Goblin Bombardment was sacrificed for its
/// own damage. The engine keeps comparing the saved permanent, its
/// sacrifice and departure, the
/// ability as it was paid for and the ability as it left the stack. Both
/// copies of the ability name the target too. All of this was public.
fn fixed_damage_links_v1(export: &RecordExportV1<'_>, links: &mut RecordLinksV1) {
    use crate::event::CommittedEvent as E;
    use crate::event_history_v1::EventKindV1 as K;
    let state = export.state;
    let history = &state.engine.event_history;
    for (at, event) in history.of_kinds_v2(&[K::FixedDamagePaidV3]) {
        let E::FixedDamagePaidV3 { payment } = event else {
            continue;
        };
        let item = &payment.item;
        let Some(source) = item.v4.ability_source_contract else {
            continue;
        };
        let (card, g) = (source.source, source.zone_change_count);
        let saved_at = payment.departure as usize;
        links.saved.insert((saved_at, card), g);
        let leaves = |&i: &usize| {
            matches!(history.get(i),
                Some(E::Sacrificed { object, .. } | E::ZoneChange { object, .. })
                    if *object == card)
        };
        let removed = history.of_kinds_v2(&[K::FixedDamageRemovedV3]);
        let removed = removed
            .filter(|(_, event)| {
                matches!(event, E::FixedDamageRemovedV3 { removal }
                    if removal.payment as usize == at)
            })
            .map(|(row, _)| row);
        let abilities: Vec<usize> = std::iter::once(at).chain(removed).collect();
        let mut rows = vec![saved_at];
        rows.extend((saved_at + 1..at).filter(leaves));
        rows.extend(&abilities);
        // Absorbing Man's payment also proves the copy that was active
        // when he left. Keep the application, the saved printing and the
        // last battlefield form with this incarnation, even after resolution.
        let copying = card_name(source.card_def) == "Goblin Bombardment";
        if copying {
            let applied = history.of_kinds_v2(&[K::CopyEntryProvenanceV1]);
            rows.extend(applied.filter_map(|(i, event)| {
                let E::CopyEntryProvenanceV1 { journal } = event else {
                    return None;
                };
                matches!(&**journal, crate::copy_entry_v1::ProvenanceV1::AbsorbingCopyApplied { host, .. }
                    if i < saved_at && (host.object, host.zone_change_count) == (card, g)).then_some(i)
            }));
            rows.extend((saved_at + 1..at).filter(|&i| {
                matches!(&history[i], E::LeftBattlefieldCopyV1 { source, .. }
                    if (source.source, source.zone_change_count) == (card, g))
            }));
        }
        let targets = item
            .v4
            .target_contracts
            .iter()
            .filter_map(|target| match target {
                StackTargetContractV4::Object {
                    object,
                    zone_change_count,
                    ..
                } => Some((*object, *zone_change_count)),
                _ => None,
            })
            .filter(|&(target, _)| target != card);
        if waiting_rows_v1(state).any(|row| row.v4.stack_item_id == item.v4.stack_item_id) {
            links.waiting.extend(rows.iter().map(|&row| (row, card)));
            links
                .waiting
                .extend(targets.map(|(target, _)| (at, target)));
            continue;
        }
        links.keep_card(
            export,
            (card, g),
            &RecordCardV1 {
                rows,
                last: g,
                moves: 1,
                copy: copying.then_some(g),
            },
        );
        for target in targets {
            links.keep_together(export, target, &abilities, 0);
        }
    }
}

/// Each room of the Undercity that a player entered has two history rows, and
/// both name the card that gave the initiative. Before the next room the engine
/// compares the two rows of the first one. The card may have left since.
fn undercity_links_v1(export: &RecordExportV1<'_>, links: &mut RecordLinksV1) {
    use crate::eternal_cards_v1::e3::dungeons::occurrences::RoomJournalV1;
    use crate::eternal_cards_v1::owned_draws_v1::JournalV1;
    use crate::event::CommittedEvent as E;
    let history = &export.state.engine.event_history;
    let kinds = [crate::event_history_v1::EventKindV1::EternalOwnedDrawV1];
    for (at, event) in history.of_kinds_v2(&kinds) {
        let E::EternalOwnedDrawV1 { journal } = event else {
            continue;
        };
        let JournalV1::DungeonRoomV1(RoomJournalV1::Entered(entry)) = &**journal else {
            continue;
        };
        let source = entry.source;
        if matches!(history.get(at + 1), Some(E::InitiativeTrigger { binding })
            if binding.source == source)
        {
            let card = (source.source, source.zone_change_count);
            links.keep_together(export, card, &[at, at + 1], 0);
        }
    }
}

/// Curie's draw authenticates the combat hit and the next row together.
/// After removal it also reads the departure and its base-power receipt.
/// Only the incarnation named by the waiting trigger can supply those rows.
fn curie_links_v1(state: &GameState) -> Vec<(usize, ObjectId)> {
    use crate::effect::EffectOp;
    use crate::eternal_cards_v1::{owned_draws_v1::JournalV1, EternalOpV1};
    use crate::eternal_legacy_e7a_v1::{curie, E7aOpV1};
    use crate::event::CommittedEvent as E;
    use crate::standard_cards_v1::StandardOpV1;
    let mut links = Vec::new();
    let history = &state.engine.event_history;
    let stack = waiting_rows_v1(state).filter_map(|row| {
        row.inline_effect
            .as_ref()
            .zip(row.v4.ability_source_contract)
    });
    let queued = crate::engine::queued_triggers_v1(state)
        .filter_map(|t| t.source_contract.map(|source| (&t.effect, source)));
    for (effect, source) in stack.chain(queued) {
        let EffectOp::StandardV1(StandardOpV1::EternalV1(op)) = effect else {
            continue;
        };
        let EternalOpV1::E7aV1(E7aOpV1::CurieDrawBoundV1 { combat_at }) = op else {
            continue;
        };
        if curie::combat_source(state, *combat_at) != Some(source) {
            continue;
        }
        let card = source.source;
        links.extend([(*combat_at, card), (*combat_at + 1, card)]);
        let kinds = [crate::event_history_v1::EventKindV1::EternalOwnedDrawV1];
        for (index, event) in history.of_kinds_v2(&kinds) {
            let E::EternalOwnedDrawV1 { journal } = event else {
                continue;
            };
            let JournalV1::CurieDeparture {
                at, source: old, ..
            } = **journal
            else {
                continue;
            };
            if at > *combat_at
                && at.checked_add(1) == Some(index)
                && old.source == card
                && old.zone_change_count == source.zone_change_count
            {
                links.extend([(at, card), (index, card)]);
            }
        }
    }
    links
}

/// A waiting ability can read the power that its source had last. The history
/// row of that power names the source, and so does the ability.
fn last_power_links_v1(state: &GameState) -> Vec<(usize, ObjectId)> {
    use crate::event::CommittedEvent as E;
    let kinds = [crate::event_history_v1::EventKindV1::PowerBeforeLeavingBattlefield];
    let mut links = Vec::new();
    // Halana and Alena read the marker on resolution, even if they left
    // before placement. Heartfire Hero already captured the amount.
    let queued = crate::engine::queued_triggers_v1(state)
        .filter(|t| {
            matches!(
                t.effect,
                crate::effect::EffectOp::StandardLegendV1(
                    crate::standard_legends_v1::LegendEffectV1::SourcePowerCountersAndHaste
                )
            )
        })
        .filter_map(|t| t.source_contract);
    for source in waiting_rows_v1(state)
        .filter_map(|row| row.v4.ability_source_contract)
        .chain(queued)
    {
        for (at, event) in state.engine.event_history.of_kinds_v2(&kinds) {
            if matches!(event, E::PowerBeforeLeavingBattlefield { object, zone_change_count, .. }
                if *object == source.source && *zone_change_count == source.zone_change_count)
            {
                links.push((at, source.source));
            }
        }
    }
    links
}

/// Keep the released Pauper encoding when no waiting permanent needs a
/// link. For example, draws before Brainstorm's choice and a creature
/// returned by Snap without a leave trigger need no new handles. The larger
/// catalogs also have copies and abilities that watch other permanents leave.
fn needs_unread_links_v1(state: &GameState) -> bool {
    use crate::event::CommittedEvent as E;
    use crate::trigger::{battlefield_entry_object, triggers_for, TriggerCondition};

    cfg!(feature = "standard-magezero-fixtures")
        || state.engine.event_log.iter().any(|event| match event {
            E::ZoneChange {
                from: Zone::Battlefield,
                to: Zone::Hand,
                object,
                ..
            } if (object.0 as usize) < state.objects.len() => {
                triggers_for(state.objects.get(*object).card_def)
                    .iter()
                    .any(|ability| ability.condition == TriggerCondition::LeftBattlefield)
            }
            E::ZoneChange {
                from: Zone::Battlefield,
                ..
            } => true,
            _ => battlefield_entry_object(event).is_some(),
        })
}

/// Where each event of `event_log` stands in the history. The engine hasn't
/// read these events yet: triggers wait in them, and Phantasmal Image's choice
/// what to copy. It writes them to both lists in the same order, and the
/// history can hold records in between. `None` for the two kinds that it only
/// logs. Refuses if the history lacks any other event.
fn unread_rows_v1(state: &GameState) -> Result<Vec<Option<usize>>, ExportErrorV1> {
    use crate::event::CommittedEvent as E;
    let mut history = state.engine.event_history.iter().enumerate().rev();
    let mut places = Vec::with_capacity(state.engine.event_log.len());
    for event in state.engine.event_log.iter().rev() {
        places.push(match event {
            E::OptionalAdditionalCostPaid { .. } | E::RoomDoorUnlockedV1 { .. } => None,
            _ => {
                let Some((at, _)) = history.find(|(_, row)| *row == event) else {
                    return Err(refuse(RefusalCodeV1::R2, R2_UNREAD_EVENT_DETAIL));
                };
                Some(at)
            }
        });
    }
    places.reverse();
    Ok(places)
}

/// Fills `event_log` with the finished history rows. They show the viewer
/// nothing new. The events that the history doesn't hold are still there.
fn restore_unread_v1(tagged: &mut Value, places: &[Option<usize>]) -> Result<(), ExportErrorV1> {
    let shape = || refuse(RefusalCodeV1::R2, "engine shape");
    let engine = &mut tagged["engine"];
    let logged = engine["event_log"].take();
    let mut logged = logged.as_array().into_iter().flatten();
    let history = engine["event_history"].as_array().ok_or_else(shape)?;
    let rows = places.iter().map(|place| match place {
        Some(at) => history.get(*at).cloned(),
        None => logged.next().cloned(),
    });
    let rows = rows.collect::<Option<Vec<Value>>>().ok_or_else(shape)?;
    engine["event_log"] = Value::Array(rows);
    Ok(())
}

/// The unread events in which a permanent left the battlefield.
#[derive(Default)]
struct UnreadDeparturesV1 {
    /// Each of these events, by its history row and the permanent.
    moves: BTreeSet<(usize, ObjectId)>,
    /// Those of them that an equal card left with. The viewer can't tell which
    /// of the two an earlier row means (lead ruling 7 (a)).
    unsure: BTreeSet<(usize, ObjectId)>,
    /// The unread rows that say what these were before their move.
    marks: BTreeSet<usize>,
    /// The unread rows about the other ones from before their move.
    links: BTreeSet<(usize, ObjectId)>,
    /// The other ones, with their generation on the battlefield. A leave
    /// trigger reads what the game recorded of them there.
    epochs: BTreeSet<(ObjectId, u32)>,
}

/// Finds them. The move itself names a permanent that the viewer has followed
/// to where it is now, like any row since then. But a trigger looks back at the
/// permanent as it was, so it needs the rows and records from before too. The
/// viewer saw it leave, so these links show them nothing new.
fn unread_departures_v1(
    state: &GameState,
    projection: &ProjectionV1,
    bounds: &[usize],
    decklists: [&[u16]; 2],
    refs: &[(RefV1, &'static str)],
    places: &[Option<usize>],
) -> UnreadDeparturesV1 {
    use crate::event::CommittedEvent as E;
    let log = &state.engine.event_log;
    let mut out = UnreadDeparturesV1::default();
    for (index, event) in log.iter().enumerate() {
        let E::ZoneChange {
            object,
            from: Zone::Battlefield,
            ..
        } = event
        else {
            continue;
        };
        let Some(at) = places[index] else {
            continue;
        };
        out.moves.insert((at, *object));
        let span = projection.current_span(*object);
        if span.is_none_or(|span| span.start_event != at) {
            continue;
        }
        let now = state.objects.get(*object).zone_change_count;
        let g = crate::trigger::generation_before_move(*object, now, &log[index..]);
        let Some(g) = g.filter(|g| g + 1 == now) else {
            continue;
        };
        let entered = log[..index].iter().rposition(|event| {
            matches!(event,
                E::ZoneChange { object: moved, .. }
                | E::CreateToken { object: moved, .. }
                | E::Draw { object: Some(moved), .. }
                | E::SpellCast { spell: moved, .. } if moved == object)
        });
        let first = entered.map_or(0, |entered| entered + 1);
        let rows: BTreeSet<usize> = places[first..index].iter().copied().flatten().collect();
        let mut before = Vec::new();
        for (r, _) in refs {
            let there = match r.class {
                ClassV1::Event(row) => rows.contains(&row),
                ClassV1::Record(_) => !r.generations.is_empty(),
                ClassV1::Live => false,
            };
            if there && r.object == *object && r.generations.iter().all(|&named| named == g) {
                before.push(r);
            }
        }
        let twin = !before.is_empty()
            && batch_twin_v1(state, projection, bounds, decklists, *object, &[g]).is_some();
        let epochs = |r: &&RefV1| !r.generations.is_empty();
        let row = |r: &RefV1| match r.class {
            ClassV1::Event(row) => Some(row),
            _ => None,
        };
        if twin {
            out.unsure.insert((at, *object));
            let marks = before.into_iter().filter(epochs);
            out.marks.extend(marks.filter_map(row));
            continue;
        }
        out.epochs.insert((*object, g));
        let rows = before.into_iter().filter_map(row);
        out.links.extend(rows.map(|row| (row, *object)));
    }
    out
}

/// Whether a trigger reads a permanent in one of the `lost` history rows, or
/// what an unsure one was before. The export names placeholders there. Copies of
/// the game collect their triggers with and without them. They must agree on the
/// triggers, their order and every value stored in them or elsewhere in the game.
/// Caller of the Claw needs the last part: it counts creatures without a trigger.
fn trigger_reads_v1(
    state: &GameState,
    places: &[Option<usize>],
    lost: &BTreeSet<(usize, ObjectId)>,
    departures: &UnreadDeparturesV1,
) -> bool {
    use crate::event::CommittedEvent as E;
    let mut original = state.clone();
    let mut stand_ins = Vec::new();
    for &(at, object) in lost {
        let owner = state.objects.get(object).owner;
        let card = own_card_v1(state, object);
        let stand_in = template_object_v1(owner, card, Zone::Command, 0);
        stand_ins.push((at, original.objects.push(stand_in)));
    }
    let mut gone = original.clone();
    for (at, stand_in) in stand_ins {
        let engine = &mut gone.engine;
        let logged = places.iter().position(|place| *place == Some(at));
        let logged = logged.and_then(|index| engine.event_log.get_mut(index));
        for event in logged.into_iter().chain(engine.event_history.get_mut(at)) {
            if let E::ZoneChange { object, .. } = event {
                *object = stand_in;
            }
        }
    }
    let mut unmarked = original.clone();
    let mut place = places.iter();
    let mark = |place: Option<&Option<usize>>| {
        place.is_some_and(|at| at.is_some_and(|at| departures.marks.contains(&at)))
    };
    let log = &mut unmarked.engine.event_log;
    log.retain(|_| !mark(place.next()));
    let unsure = |id: ObjectId| departures.unsure.iter().any(|&(_, object)| object == id);
    let forget_unsure = |game: &mut GameState| {
        if let Some(rows) = &mut game.counter_lki_v1 {
            rows.retain(|row| !unsure(row.source.object));
        }
        if let Some(rows) = &mut game.creature_stats_lki_v1 {
            rows.retain(|row| !unsure(row.source.object));
        }
    };
    forget_unsure(&mut unmarked);
    let collect = |mut game: GameState| {
        let pending = game.engine.pending_effect.as_ref();
        let resolving = pending.map(|pending| pending.resolving_item.clone());
        let triggers = match resolving {
            Some(item) => crate::trigger::capture_triggers_without_sba_owning(&mut game, &item),
            None => crate::trigger::capture_triggers_without_sba(&mut game),
        };
        // Only what the copies were given to differ in is made equal again.
        for &(at, object) in lost {
            if let Some(E::ZoneChange { object: named, .. }) = game.engine.event_history.get_mut(at)
            {
                *named = object;
            }
        }
        forget_unsure(&mut game);
        (triggers, game)
    };
    let collected = collect(original);
    collect(gone) != collected || collect(unmarked) != collected
}

pub(crate) const R2_LIMITED_CATALOG_DETAIL: &str =
    "Limited history has no viewer-safe infoset projection";

// A copy-entry question retains the whole original game and its digest.
// Kinship and token attachment can own the enclosing replay. Identify a
// printed Mox by its own source and the fixed decline option alone, without
// reading a hidden card name or the lands available to discard.
fn pending_printed_mox_discard(state: &GameState) -> bool {
    use crate::copy_entry_v1::EntryAnswer;
    use crate::linked_aura_operation_v1::GeneralChoiceV36;
    let owner = &state.engine.linked_aura_operation_v1;
    [
        owner.pending_meddling_mage_v1.as_ref().map(|p| &p.choice),
        owner.pending_kinship_v1.as_ref().map(|p| &p.choice),
        owner
            .pending_token_attachment_v48
            .as_ref()
            .map(|p| &p.choice),
    ]
    .into_iter()
    .flatten()
    .any(|menu| {
        let GeneralChoiceV36::CopyEntryOptionV1 { choice, .. } = menu else {
            return false;
        };
        choice.physical.source == choice.copied.source
            && choice.options.first() == Some(&EntryAnswer::Discard(None))
    })
}

fn export_versioned(
    input: &ExportInputV1<'_>,
    options: ExportOptionsV1,
    visibility_v2: bool,
    recovery_v3: bool,
    reveal_source: Option<RevealSourceV4<'_>>,
) -> Result<InfosetV1, ExportErrorV1> {
    // Limited departure records contain private object snapshots. Refuse by
    // catalog before reading either the state or the viewer's reveal journal.
    if cfg!(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    )) {
        return Err(refuse(RefusalCodeV1::R2, R2_LIMITED_CATALOG_DETAIL));
    }
    let state = input.state;
    if pending_printed_mox_discard(state) {
        return Err(refuse(
            RefusalCodeV1::R3,
            "Pending entry discard is unavailable in this infoset export",
        ));
    }
    require_curator_legacy_absence(state)?;
    if crate::eternal_premodern_p2d_v1::waiting_question_source(state).is_some() {
        return Err(refuse(
            RefusalCodeV1::R3,
            crate::eternal_premodern_p2d_v1::ECHO_QUESTION_NEEDS_TAP_V1,
        ));
    }
    let pending = state
        .engine
        .linked_aura_operation_v1
        .pending_meddling_mage_v1
        .as_deref();
    use crate::linked_aura_operation_v1::{GeneralAnswerV36, GeneralChoiceV36};
    let replay = pending.filter(|pending| match &pending.choice {
        GeneralChoiceV36::ShowAndTellV1 { .. } => pending.answers.iter().all(|answer| {
            matches!(answer, GeneralAnswerV36::ShowAndTellV1 { choice, .. }
                if choice.physical.is_none())
        }),
        GeneralChoiceV36::ReanimateMetamorphV1 { choice, .. } => {
            // Shallow Grave and Corpse Dance take the top creature from
            // a public graveyard. Flash, Breach and Tinker still have a
            // private hand or search selection at this checkpoint.
            pending.answers.is_empty()
                && matches!(
                    card_name(choice.producer.card_def),
                    "Reanimate"
                        | "Animate Dead"
                        | "Goblin Welder"
                        | "Recurring Nightmare"
                        | "Oath of Druids"
                        | "Exhume"
                        | "Shallow Grave"
                        | "Corpse Dance"
                )
        }
        _ => false,
    });
    if let Some(pending) = replay.filter(|_| visibility_v2) {
        crate::linked_aura_operation_v1::validate(state).map_err(record_refusal_v1)?;
        // Project the world before resolution. The live checkpoint
        // contains both hands, the earlier player's private answer
        // and a digest of the original world. None can be copied.
        let revealed = oath_origin(state, pending, input.viewer).map_err(record_refusal_v1)?;
        let original = revealed.as_deref().unwrap_or(&pending.original);
        let origin = ExportInputV1 {
            state: original,
            journal: original.observation_journal.notes(),
            viewer: input.viewer,
            decklists: input.decklists,
            marks: input.marks,
        };
        let mut out = export_canonical(&origin, options, true, recovery_v3, reveal_source)?;
        replay_entry_choice(&mut out, pending, input.viewer).map_err(record_refusal_v1)?;
        let labels: Vec<_> = out.handles.iter().map(HandleV1::label).collect();
        out.bytes = canonical_bytes_with_schema(&out.state, &labels, out.schema);
        out.sha256 = format!("{:x}", Sha256::digest(&out.bytes));
        return Ok(out);
    }
    export_canonical(input, options, visibility_v2, recovery_v3, reveal_source)
}

/// The authenticated Oath question comes after both players saw the
/// prefix. Project that prefix with the original trigger so the sorted
/// refill cannot change which creature is found or which cards are milled.
fn oath_origin(
    state: &GameState,
    pending: &crate::eternal_sideboard_s1b_v1::meddling_mage_entry::CheckpointV1,
    viewer: PlayerId,
) -> Result<Option<Box<GameState>>, String> {
    use crate::linked_aura_operation_v1::GeneralChoiceV36;
    let GeneralChoiceV36::ReanimateMetamorphV1 { choice, .. } = &pending.choice else {
        return Ok(None);
    };
    if card_name(choice.producer.card_def) != "Oath of Druids" {
        return Ok(None);
    }
    let owner = choice.physical.owner;
    let library = &pending.original.players[owner.index()].library;
    for (index, row) in state.known_library_cards(viewer, owner).iter().enumerate() {
        if row.position as usize != index || library.get(index) != Some(&row.object) {
            break;
        }
        if row.object == choice.physical.source {
            let mut origin = pending.original.clone();
            // spellbench-public-reveal: Oath revealed through this entrant.
            origin.reveal_library_top(viewer, owner, index + 1);
            return Ok(Some(origin));
        }
    }
    Err("Oath lost the revealed prefix through the entering creature".into())
}

/// The choice itself proves an eligible card exists. If sorting the
/// unknown pool put every such card in the library, exchange just two
/// ordinary refill slots. Never move a known name, a pin or a tracked card.
fn ensure_show_menu(
    out: &mut InfosetV1,
    player: PlayerId,
    revealed: Option<u16>,
) -> Result<(), String> {
    use crate::eternal_cards_v1::e3::{show_and_tell_cards, show_and_tell_eligible};
    let state = &mut out.state;
    let matches = |id| revealed.is_none_or(|def| state.objects.get(id).card_def == def);
    if show_and_tell_cards(state, player)
        .iter()
        .any(|c| matches(c.object))
    {
        return Ok(());
    }
    let free = |id: ObjectId| {
        matches!(
            out.handles[id.0 as usize],
            HandleV1::U {
                pinned: false,
                known_name: false,
                ..
            }
        )
    };
    let zones = &state.players[player.index()];
    let hand = zones.hand.iter().copied().find(|&id| free(id));
    let library = zones.library.iter().copied().find(|&id| {
        free(id)
            && matches(id)
            && show_and_tell_eligible(
                &crate::card_def::CARD_DEFS[state.objects.get(id).card_def as usize],
            )
    });
    let (Some(hand), Some(library)) = (hand, library) else {
        return Err("no free slots for the projected Show and Tell choice".into());
    };
    let old = state.objects.get(hand).card_def;
    let new = state.objects.get(library).card_def;
    *state.objects.get_mut(hand) = template_object_v1(player, new, Zone::Hand, 1);
    *state.objects.get_mut(library) = template_object_v1(player, old, Zone::Library, 1);
    Ok(())
}

/// Let the engine issue its own checkpoint in the projected game. The
/// earlier hand answer stays private until both players have answered.
/// At the copy question the entrants have been revealed, but the identity
/// of a particular copy in the opponent's hand is still private.
fn replay_entry_choice(
    out: &mut InfosetV1,
    pending: &crate::eternal_sideboard_s1b_v1::meddling_mage_entry::CheckpointV1,
    viewer: PlayerId,
) -> Result<(), String> {
    use crate::engine::{advance_until_decision, step, Action};
    use crate::linked_aura_operation_v1::{
        self as linked, GeneralAnswerV36, GeneralChoiceV36, OperationV1,
    };
    let hand = match &pending.choice {
        GeneralChoiceV36::ShowAndTellV1 { choice, .. } if choice.physical.is_none() => {
            Some(choice.player)
        }
        _ => None,
    };
    let selected = |player| {
        pending.answers.iter().find_map(|answer| match answer {
            GeneralAnswerV36::ShowAndTellV1 { choice, selected } if choice.player == player => {
                *selected
            }
            _ => None,
        })
    };
    let opponent = viewer.opponent();
    if hand == Some(opponent) {
        ensure_show_menu(out, opponent, None)?;
    } else if let Some(shown) = selected(opponent).filter(|_| hand.is_none()) {
        ensure_show_menu(out, opponent, Some(shown.card_def))?;
    }
    let tracked = |id| {
        out.tracked_natives
            .iter()
            .position(|&native| native == id)
            .map(|slot| ObjectId(slot as u32))
    };
    // The Exhume picks and Oath's yes answer already live in the projected
    // effect frames. Advance consumes those frames exactly once.
    let state = &mut out.state;
    match &pending.operation {
        OperationV1::Advance => {}
        OperationV1::Step(Action::Pass) => {
            crate::engine::issue_standing_decision_v1(state)?;
            step(state, Action::Pass)?;
        }
        _ => return Err("the entry did not start with priority passing".into()),
    }
    advance_until_decision(state);
    for _ in 0..2 {
        let current = &state
            .engine
            .linked_aura_operation_v1
            .pending_meddling_mage_v1;
        let Some(GeneralChoiceV36::ShowAndTellV1 { choice, .. }) =
            current.as_ref().map(|p| &p.choice)
        else {
            break;
        };
        if choice.physical.is_some() || hand == Some(choice.player) {
            break;
        }
        let action = match selected(choice.player) {
            Some(own) if choice.player == viewer => {
                let card = tracked(own.source).ok_or("Show and Tell lost the viewer's card")?;
                Action::ChooseEffectTarget(Target::Object(card))
            }
            Some(shown) if hand.is_none() => {
                let card = choice
                    .candidates
                    .iter()
                    .find(|card| card.card_def == shown.card_def)
                    .ok_or("Show and Tell lost a revealed entrant")?;
                Action::ChooseEffectTarget(Target::Object(card.source))
            }
            _ => Action::FinishEffectSelection,
        };
        step(state, action)?;
        advance_until_decision(state);
    }
    let current = state
        .engine
        .linked_aura_operation_v1
        .pending_meddling_mage_v1
        .as_ref();
    let same = match (&pending.choice, current.map(|p| &p.choice)) {
        (
            GeneralChoiceV36::ShowAndTellV1 { choice: a, .. },
            Some(GeneralChoiceV36::ShowAndTellV1 { choice: b, .. }),
        ) => a.player == b.player && a.physical.is_some() == b.physical.is_some(),
        (
            GeneralChoiceV36::ReanimateMetamorphV1 { choice: a, .. },
            Some(GeneralChoiceV36::ReanimateMetamorphV1 { choice: b, .. }),
        ) => {
            a.chooser() == b.chooser()
                && a.stack_item == b.stack_item
                && a.producer.card_def == b.producer.card_def
                && tracked(a.physical.source) == Some(b.physical.source)
                && a.candidates.len() == b.candidates.len()
                && a.candidates.iter().zip(&b.candidates).all(|(old, new)| {
                    tracked(old.source) == Some(new.source) && old.card_def == new.card_def
                })
        }
        _ => false,
    };
    if !same {
        return Err("no matching entry choice in the projected game".into());
    }
    for row in state.known_hand_cards(viewer, opponent) {
        if let HandleV1::U { known_name, .. } = &mut out.handles[row.object.0 as usize] {
            *known_name = true;
        }
    }
    linked::validate(state)
}

fn export_canonical(
    input: &ExportInputV1<'_>,
    options: ExportOptionsV1,
    visibility_v2: bool,
    recovery_v3: bool,
    reveal_source: Option<RevealSourceV4<'_>>,
) -> Result<InfosetV1, ExportErrorV1> {
    let state = input.state;
    let reveal_evidence_v4 = reveal_source
        .map(|source| reveal_evidence_v4(input, source))
        .transpose()?;
    let v = input.viewer;
    let opp = v.opponent();
    let mutant = options.mutant;
    let is = |m: MutantV1| mutant == Some(m);
    if cfg!(feature = "eternal-fixtures")
        && crate::eternal_cards_v1::e3::dungeons::occurrences::undercity_requires_successor(state)
    {
        return Err(refuse(
            RefusalCodeV1::R3,
            "Bound Undercity rooms are unavailable in this infoset export",
        ));
    }
    if crate::eternal_opening_v1::requires_successor(state) {
        return Err(refuse(
            RefusalCodeV1::R3,
            "Eternal opening actions are unavailable in this infoset export",
        ));
    }
    // An entry's `original_sha256` covers the whole game, hidden cards
    // included, and stays in the history. Blank it before lifting this refusal.
    // The record of a Metamorph that wasn't cast has no such hash, unless it
    // copied a Meddling Mage. Version 1 refuses it all the same.
    let named_entry = if visibility_v2 {
        let names = state
            .eternal_v1
            .as_ref()
            .map(|eternal| &eternal.s1b.mage_names);
        crate::copy_entry_v1::flat_requires_successor(state)
            || names.is_some_and(|names| !names.is_empty())
    } else {
        crate::eternal_sideboard_s1b_v1::meddling_mage_entry::requires_successor(state)
    };
    if named_entry {
        return Err(refuse(
            RefusalCodeV1::R3,
            "Meddling Mage named entry is unavailable in this infoset export",
        ));
    }
    if crate::copy_entry_v1::uncast_metamorph_became_the_form(state) {
        return Err(refuse(
            RefusalCodeV1::R3,
            "Phyrexian Metamorph as a copy of a face-down creature is unavailable in this infoset \
             export",
        ));
    }
    if crate::text_color_change_v1::requires_successor(state) {
        return Err(refuse(
            RefusalCodeV1::R3,
            "Text color-word replacement is unavailable in this infoset export",
        ));
    }

    crate::graveyard_order_v1::refuse_legacy(state)
        .map_err(|error| refuse(RefusalCodeV1::R2, error))?;

    // The canonical allocator does not model hidden sideboards. Refuse from
    // the explicit public profile before any projection or name-sensitive
    // validation, including when both private lists are empty or depleted.
    if crate::eternal_outside_game_v1::outside_game_profile(state).is_some() {
        return Err(refuse(
            RefusalCodeV1::R2,
            "outside-game profile is not representable in infoset export",
        ));
    }
    if crate::eternal_sideboard_s1a_v1::surgical::search_active(state) {
        return Err(refuse(
            RefusalCodeV1::R3,
            "Surgical Extraction's private search is unavailable",
        ));
    }

    if crate::engine::pending_martyr_reveal_v1(state) {
        return Err(refuse(
            RefusalCodeV1::R3,
            "Martyr of Sands's private reveal payment is unavailable",
        ));
    }

    // Step 2 (the projection feeds step 1's I1 and I4).
    if visibility_v2 {
        // Refuse before any name-sensitive invariant, seam or allocation.
        // Face-down status and the right to look are viewer-observable;
        // neither this decision nor its detail consults the hidden name.
        if state.objects.iter().any(|(_, o)| {
            is_public(o.zone)
                && o.v4
                    .face_down_v1
                    .is_some_and(|f| f.lookers & (1 << v.index()) == 0)
        }) {
            return Err(refuse(
                RefusalCodeV1::R2,
                "active face-down object is not representable in infoset v2",
            ));
        }
        for (index, event) in state.engine.event_history.iter().enumerate() {
            let object = match event {
                crate::event::CommittedEvent::ZoneChange { object, .. }
                | crate::event::CommittedEvent::SpellCast { spell: object, .. } => *object,
                _ => continue,
            };
            if state
                .observation_journal
                .visibility_v2(index, object)
                .is_none()
            {
                return Err(refuse(
                    RefusalCodeV1::R2,
                    "event-time visibility provenance unavailable for infoset v2",
                ));
            }
        }
    } else if let Some(field) = copy_record_field_v1(state) {
        // Version 1 never had a rule for a copy on a permanent. It refuses
        // before any check that reads a name, so that the refusal does not
        // depend on a card the viewer can't see.
        return Err(refuse(
            RefusalCodeV1::R2,
            format!("an unregistered tuple holds an object and numbers under `{field}`"),
        ));
    }
    if state
        .objects
        .iter()
        .any(|(id, _)| known_own_card_v1(state, id).is_none())
    {
        return Err(refuse(
            RefusalCodeV1::R2,
            "several copies on one permanent leave its own card open",
        ));
    }
    // The state the reference walks read. An error here is reported at the
    // collect pass, after the checks that come before it.
    let prepared = || -> Result<_, ExportErrorV1> {
        let mut tagged = tagged_value(state);
        if visibility_v2 {
            name_saved_objects_v1(state, &mut tagged);
        }
        let live_offer = crate::engine::live_optional_cost_offer_index_v1(state)
            .map_err(stack_continuation_refusal_v1)?;
        if let Some(at) = live_offer {
            // The offer kept an exact copy of the resolving spell's row. Map it
            // only once, using the live row's links even when a discarded card
            // or another cast reference has since changed zones.
            tagged["engine"]["event_history"][at][OPTIONAL_COST_OFFER_V1]["item"] = Value::Null;
        }
        let discards = if visibility_v2 {
            past_rows::name_rows(&mut tagged);
            past_rows::take_discards(&mut tagged)
        } else {
            None
        };
        let detached_receipts = if reveal_evidence_v4.is_some() {
            mark_detached_receipts_v4(state, &mut tagged, v)?
        } else {
            Vec::new()
        };
        // Check the history even when the released placeholders suffice.
        // Only linked events come back at the end from the finished history.
        let unread = visibility_v2
            .then(|| unread_rows_v1(state))
            .transpose()?
            .filter(|_| needs_unread_links_v1(state));
        if let Some(places) = &unread {
            if let Some(events) = tagged["engine"]["event_log"].as_array_mut() {
                let mut place = places.iter();
                events.retain(|_| matches!(place.next(), Some(None)));
            }
        }
        Ok((tagged, live_offer, detached_receipts, discards, unread))
    };
    let prepared = prepared();
    let kept = prepared.as_ref().map_or_else(
        |_| BTreeSet::new(),
        |(tagged, ..)| named_gone_objects_v1(state, tagged),
    );
    let mut projection = project_for_export(state, input.journal, v, visibility_v2, kept);
    if let Some(evidence) = &reveal_evidence_v4 {
        // The old guard treated every reveal as a possible event-less move.
        // Search arrivals and continuously public non-stack transfers now
        // have positive evidence. Other reference, epoch and seam checks
        // still apply, including for a potentially ambiguous stack return.
        projection
            .revealed
            .clone_from(&evidence.possible_eventless_moves);
    } else if visibility_v2 {
        public_producer_returns(input, &mut projection);
    }
    // Decide from public names before checking spans or generation counts.
    // A withdrawn copy on top of the library can be two moves ahead of
    // the walk. Reporting that discrepancy would identify the copy.
    let uncertain = uncertain_returns_v1(input, &projection, reveal_evidence_v4.as_ref())?;
    // Version 1 refuses all these games, with or without equal cards.
    if visibility_v2
        && (copy_record_field_v1(state).is_some()
            || unseen_or_waiting_payment_v1(state, &projection))
        && lost_equal_card_v1(state, &projection, input.decklists)
    {
        return Err(refuse(RefusalCodeV1::R2, R2_LOST_EQUAL_CARD_DETAIL));
    }
    // Step 1.
    invariants(state, &projection, input.decklists)?;
    if is(MutantV1::L7) {
        // Harness sensitivity: a refusal that reads the opponent's true hand.
        let hand = &state.players[opp.index()].hand;
        if hand
            .first()
            .is_some_and(|id| state.objects.get(*id).card_def.is_multiple_of(2))
        {
            return Err(refuse(RefusalCodeV1::L7, "synthetic"));
        }
    }
    knowledge_check(
        state,
        &projection,
        is(MutantV1::L8) || is(MutantV1::L11) || is(MutantV1::L12) || is(MutantV1::L14),
    )?;
    // R3: a pending library-search plan owned by the opponent (design 6.7).
    // R3b (amendment 43.2): V's own pending library search, decided by the
    // pending effect's owner and chooser (the planner reads it for V), never
    // inferred from another refusal. Any other pending search the planner
    // cannot read refuses fail closed under R3's own detail (C5).
    use crate::effect::library_choice_search_v2::plan_future_v3;
    match plan_future_v3(state, opp) {
        Ok(None) => {}
        Ok(Some(_)) => return Err(refuse(RefusalCodeV1::R3, R3_OPPONENT_DETAIL)),
        Err(_) => match plan_future_v3(state, v) {
            Ok(Some(_)) => return Err(refuse(RefusalCodeV1::R3b, R3B_OWN_DETAIL)),
            Ok(None) | Err(_) => return Err(refuse(RefusalCodeV1::R3, R3_UNREADABLE_DETAIL)),
        },
    }

    // Step 3: unknown slots per owner, hand then library.
    let mut slots: Vec<SlotV1> = Vec::new();
    let mut opp_hand_tracked: Vec<ObjectId> = Vec::new();
    // Tokens and spell copies sitting in a hand or library: outside the card
    // pool, public, tracked by the projection, placed by handle (issue 713).
    let mut opp_hand_public: Vec<ObjectId> = Vec::new();
    let mut library_public: Vec<(PlayerId, usize, ObjectId)> = Vec::new();
    let live_outside_pool =
        |id: ObjectId, zone: Zone| projection.tracked(id) && live_outside_pool_v1(state, id, zone);
    for owner in [PlayerId::P0, PlayerId::P1] {
        let p = &state.players[owner.index()];
        if owner != v {
            // Amendments 43.7 and 43.8: no opponent-hand object is
            // tracked, so none takes a `C:` handle; V's facts (names) become
            // known-name occupants below. Mutants L14 (the rule before 43.4:
            // known copies tracked, in fact order) and L8 (count facts too,
            // invented continuity) bind facts to the true copies of their
            // name, in hand order: mutants may read the truth.
            let bind = |facts: &mut dyn Iterator<Item = u16>, out: &mut Vec<ObjectId>| {
                for def in facts {
                    if let Some(&id) = p
                        .hand
                        .iter()
                        .find(|id| state.objects.get(**id).card_def == def && !out.contains(id))
                    {
                        out.push(id);
                    }
                }
            };
            if is(MutantV1::L14) || is(MutantV1::L8) {
                bind(
                    &mut projection
                        .hand_facts
                        .iter()
                        .filter(|f| f.known)
                        .map(|f| f.card_def),
                    &mut opp_hand_tracked,
                );
            }
            if is(MutantV1::L8) {
                bind(
                    &mut projection
                        .hand_facts
                        .iter()
                        .filter(|f| !f.known)
                        .map(|f| f.card_def),
                    &mut opp_hand_tracked,
                );
            }
            // Issue 713: a token or spell copy in the hand is public and
            // tracked; it takes a handle, not a hidden slot.
            let public: Vec<ObjectId> = p
                .hand
                .iter()
                .copied()
                .filter(|id| !opp_hand_tracked.contains(id) && live_outside_pool(*id, Zone::Hand))
                .collect();
            let untracked: Vec<ObjectId> = p
                .hand
                .iter()
                .copied()
                .filter(|id| !opp_hand_tracked.contains(id) && !public.contains(id))
                .collect();
            let first_slot = opp_hand_tracked.len() + public.len();
            opp_hand_public = public;
            for (k, native) in untracked.into_iter().enumerate() {
                slots.push(SlotV1 {
                    owner,
                    zone: Zone::Hand,
                    index: first_slot + k,
                    native,
                });
            }
        }
        // A token or spell copy in a library is placed by handle. It keeps
        // its native position only while V knows that position (a library
        // fact, or the one position V's projection allows). Otherwise, as
        // after a shuffle, it takes the top-most position V cannot rule out
        // for it among the positions V does not know, and the hidden slots
        // take the rest in order: the export never shows the true position.
        // With no such object the open positions are exactly the hidden
        // slots' native positions, as before.
        let known = &projection.library[owner.index()];
        let possible = |id: ObjectId| projection.library_public.get(&id);
        let mut open: Vec<usize> = Vec::new();
        let mut hidden: Vec<ObjectId> = Vec::new();
        let mut floating: Vec<ObjectId> = Vec::new();
        for (i, &native) in p.library.iter().enumerate() {
            let position = i as u32;
            if live_outside_pool(native, Zone::Library) {
                let fixed = known.get(&position) == Some(&native)
                    || possible(native).is_some_and(|s| s.len() == 1 && s.contains(&position));
                if fixed {
                    library_public.push((owner, i, native));
                    continue;
                }
                if known.contains_key(&position)
                    || !possible(native).is_some_and(|s| s.contains(&position))
                {
                    return Err(refuse(
                        RefusalCodeV1::R5,
                        "a public library object lies outside the positions V allows",
                    ));
                }
                floating.push(native);
                open.push(i);
            } else if !known.contains_key(&position) {
                hidden.push(native);
                open.push(i);
            }
        }
        floating.sort_by_key(|id| {
            projection
                .current_span(*id)
                .map_or((usize::MAX, u32::MAX), |s| (s.start_item, s.start_pos))
        });
        for id in floating {
            let Some(k) = open
                .iter()
                .position(|i| possible(id).is_some_and(|s| s.contains(&(*i as u32))))
            else {
                return Err(refuse(
                    RefusalCodeV1::R5,
                    "no open library position for a public object",
                ));
            };
            library_public.push((owner, open.remove(k), id));
        }
        for (index, native) in open.into_iter().zip(hidden) {
            slots.push(SlotV1 {
                owner,
                zone: Zone::Library,
                index,
                native,
            });
        }
    }

    // Live references (collect pass): R(o), R1, R1b, R2 inputs.
    let (mut tagged, live_offer, detached_receipts, discards, unread) = prepared?;
    let copied = copy_record_field_v1(state).is_some();
    // The choice row may be replaced on a second cast. Refuse an
    // unresolved rollback even when only the replacement row survives:
    // its extra span would otherwise identify the copy in the history.
    let reveal_used = std::cell::Cell::new(false);
    past_rows::drop_lost_rows(state, &projection, copied, &mut tagged, |id| {
        let rollback = !uncertain.is_empty()
            && state.objects.get(id).owner == opp
            && uncertain.contains(card_name(own_card_v1(state, id)));
        if rollback {
            reveal_used.set(true);
        }
        rollback
    });
    let mut refs: Vec<(RefV1, &'static str)> = Vec::new();
    {
        let mut record = |r: RefV1, region: &'static str| refs.push((r, region));
        collect_refs(state, &projection.kept_copies, &tagged, &mut record)?;
    }

    let pins_all = contract_pins(state);
    let pinned_untracked: Vec<ObjectId> = pins_all
        .iter()
        .copied()
        .filter(|id| !projection.tracked(*id))
        .collect();
    let in_slot: HashMap<ObjectId, usize> = slots
        .iter()
        .enumerate()
        .map(|(i, s)| (s.native, i))
        .collect();
    // Amendment 43.5 (lead ruling 8): a paid-cost reference to an object
    // that has since left V's tracking (no handle, no pin) becomes a 6.9
    // tombstone instead of an R1 refusal, when no pending resolution reads
    // the paid object and V saw the payment (V observed the paid epoch).
    // The record keeps its own fields; only the object becomes `H:`, at
    // generation 0. Otherwise R1 stays. R1b still reads such a reference
    // (Sol round 1): whether the paid copy is untracked can depend on which
    // same-name copy V later drew, so R1b's name-level join test must
    // refuse in both worlds before tracking decides the tombstone; so does
    // R1 `same_name_batch` below (Sol round 2).
    let unread_paid = if reveal_evidence_v4.is_none() {
        unread_paid_costs_v1(state, &tagged, v)
    } else {
        BTreeSet::new()
    };
    let paid_tomb = |r: &RefV1| -> bool {
        r.class == ClassV1::Live
            && r.paid_cost
            && !projection.tracked(r.object)
            && !pinned_untracked.contains(&r.object)
            && matches!(r.generations.as_slice(), [g]
                if projection.span_of(r.object, *g).is_some()
                    && unread_paid.contains(&(r.object, *g)))
    };
    let detached_paid = |r: &RefV1| -> Option<(PlayerId, u16)> {
        r.detached_paid_v4.map(|index| detached_receipts[index])
    };

    // Lead ruling 7 (a): a live reference keeps its link across an unlinked
    // visible move (6.5, the Lembas table) only while V can tell which copy
    // moved. If another object of the same name and owner also left the
    // same zone (changing zone in V's sight, or leaving V's sight) in the
    // same batch of V's transcript (no V decision between the two), V cannot
    // pair the reference with either copy: refuse, fail closed. Reads V's
    // spans, the names and zones V saw and V's own decision points only.
    // It reads 43.5's tombstone-eligible paid-cost references too (Sol
    // round 2): which copy stays tracked after such a batch is not V's
    // information, so the batch test runs before tracking decides. Lead
    // ruling 11 (R1): it runs before R1b and the R1 untracked test, which
    // read tracking, so both worlds refuse with the same subclass.
    // Amendment 43.8 (lead ruling 13, rule 2): a live reference to an
    // opponent-owned object that crosses the hand seam ([`seam_bound_v1`])
    // refuses `same_name_hand` when a card of its name entered or left the
    // opponent's hand in V's transcript after the reference's creation
    // bound. It reads V's transcript only and runs before every test that
    // reads spans.
    // Lead ruling 19: a unit the reveal-triggered rule refuses is ineligible
    // (`same_name_hand_reveal`) only when it is the sole refusing test, so
    // every other test still runs, on every reference it does not refuse,
    // and the export refuses with the reveal subclass only where it would
    // otherwise deliver (the end of this function).
    // The rows of a delayed trigger will name their spells like a live
    // reference, so they take the same tests in the same order (#1691).
    // Whether V followed the spells comes after all of these. An error in the
    // rows is reported there too. The hand epoch in such a row is the spell's
    // own cast, as in the receipt of a waiting spell, and a row without an
    // epoch names the spell on the stack.
    let trigger_rows = delayed_trigger_rows_v1(state);
    let row_spells: BTreeMap<(usize, ObjectId), u32> = trigger_rows
        .iter()
        .flatten()
        .filter_map(|row| Some(((row.at, row.object), row.spell?)))
        .collect();
    let checked_refs: Vec<(RefV1, &'static str)> = refs
        .iter()
        .filter_map(|(r, region)| {
            let mut r = r.clone();
            if let ClassV1::Event(e) = r.class {
                let g = row_spells.get(&(e, r.object))?;
                if r.generations.is_empty() {
                    r.generations.push(*g);
                }
                r.cast_receipt = true;
            } else if *region != "live" || detached_paid(&r).is_some() {
                return None;
            }
            Some((r, "live"))
        })
        .collect();
    let hand = same_name_hand_v1(state, &projection, &checked_refs, opp);
    if hand.seam.is_some() {
        return Err(refuse(RefusalCodeV1::R1, R1_SAME_NAME_HAND_DETAIL));
    }
    // A reference the reveal rule refuses, wherever the rewrite meets it
    // (the state walk or an arena object's own fields): the flagged set, or
    // the rule itself for an arena reference walked apart. Each use is
    // recorded, and any use makes the export refuse with the reveal
    // subclass at its end, never deliver (Sol code review on lead ruling
    // 19, finding 2).
    let reveal_placeholder = |r: &RefV1| -> bool {
        let hit = r.class == ClassV1::Live
            && (hand.reveal_refuses(r)
                || (state.objects.get(r.object).owner == opp
                    && reveal_rule_v1(state, &projection, r)));
        if hit {
            reveal_used.set(true);
        }
        hit
    };

    let bounds = projection.batch_bounds(input.marks);
    for (r, _) in &checked_refs {
        if !hand.reveal_refuses(r)
            && batch_twin_v1(
                state,
                &projection,
                &bounds,
                input.decklists,
                r.object,
                &r.generations,
            )
            .is_some()
        {
            return Err(refuse(RefusalCodeV1::R1, R1_SAME_NAME_BATCH_DETAIL));
        }
    }

    // R1b (a name-level, public-event predicate), then R1 and R2. A
    // reference the reveal-triggered rule refused takes none of them.
    for (r, _) in &checked_refs {
        if hand.reveal_refuses(r) {
            continue;
        }
        for &g in &r.generations {
            let Some(span) = projection.span_of(r.object, g) else {
                if projection.tracked(r.object) || pinned_untracked.contains(&r.object) {
                    return Err(refuse(
                        RefusalCodeV1::R2,
                        "a live reference to an unobserved epoch",
                    ));
                }
                continue;
            };
            // R1b reads where V's tracking lapsed: an amendment 43.3 split
            // (a visible zone change the bot cannot link) is no lapse, and a
            // live reference across one links as 6.5 maps it.
            if let Some(end) = projection.lapse_after(r.object, span) {
                let owner = state.objects.get(r.object).owner;
                let def = own_card_v1(state, r.object);
                let joined = if is(MutantV1::L13) {
                    // v6: refuse only if the referenced copy itself is back.
                    projection.tracked(r.object)
                } else {
                    projection
                        .arrivals
                        .iter()
                        .any(|a| a.item > end.item && a.owner == owner && a.card_def == def)
                };
                if joined {
                    return Err(refuse(
                        RefusalCodeV1::R1b,
                        format!(
                            "a live reference may join a later {} of its owner",
                            card_name(def)
                        ),
                    ));
                }
            }
        }
    }
    for (r, _) in &checked_refs {
        if projection.tracked(r.object) || hand.reveal_refuses(r) {
            continue;
        }
        if pinned_untracked.contains(&r.object) || paid_tomb(r) {
            continue;
        }
        // A live physical reference to an object V does not track: the
        // refusal reads only V's tracking, never the object's true zone.
        return Err(refuse(
            RefusalCodeV1::R1,
            "a live reference names an untracked object",
        ));
    }
    // A token or spell copy is no card. Once it has ceased, it is in no
    // hidden zone, though its waiting ability may still name it (#1692).
    // Never let it take a slot there as a real card.
    if pinned_untracked.iter().any(|id| {
        let object = state.objects.get(*id);
        object.v4.is_token || object.spell_copy_origin.is_some()
    }) {
        return Err(refuse(
            RefusalCodeV1::R7,
            "a gone token or spell copy cannot fill a hidden slot",
        ));
    }
    // Step 4: joint pinned allocation.
    let opp_hand_slots = slots
        .iter()
        .filter(|s| s.owner == opp && s.zone == Zone::Hand)
        .count();
    let opp_lib_slots = slots
        .iter()
        .filter(|s| s.owner == opp && s.zone == Zone::Library)
        .count();
    let tracked_defs = |owner: PlayerId| -> Vec<u16> {
        state
            .objects
            .iter()
            .filter(|(id, o)| {
                o.owner == owner
                    && !o.v4.is_token
                    && o.spell_copy_origin.is_none()
                    && (projection.tracked(*id)
                        || ((is(MutantV1::L8) || is(MutantV1::L14))
                            && opp_hand_tracked.contains(id)))
            })
            .map(|(id, _)| own_card_v1(state, id))
            .collect()
    };
    let pinned_defs = |owner: PlayerId| -> Vec<u16> {
        pinned_untracked
            .iter()
            .filter(|id| state.objects.get(**id).owner == owner)
            .map(|id| state.objects.get(*id).card_def)
            .collect()
    };
    // Pool5: decklist minus public zones, tracked objects, pinned definitions.
    let mut pool5 = multiset(input.decklists[opp.index()].iter().copied());
    subtract(&mut pool5, tracked_defs(opp)).map_err(|d| {
        fault(
            FaultCodeV1::I4,
            format!("{} observed beyond the decklist", card_name(d)),
        )
    })?;
    subtract(&mut pool5, pinned_defs(opp)).map_err(|d| {
        refuse(
            RefusalCodeV1::R7,
            format!("pinned {} beyond the decklist", card_name(d)),
        )
    })?;
    // Amendment 43.8: the names V knows in the opponent's hand (L) are
    // known-name occupants, ordered by name only; they leave the pool before
    // the survivor allocation. Mutants L8 and L14 hold copies for them
    // instead.
    let mut mutant_bound = multiset(
        opp_hand_tracked
            .iter()
            .map(|id| state.objects.get(*id).card_def),
    );
    // Amendment 43.8 revision c (lead ruling 15, fallback D): the export
    // claims no opponent-hand names, only the hand size (every hand card is
    // an unknown occupant filled from the pool). The reducer's names (L),
    // count facts (C) and survivor tree (F) feed only the harness's
    // soundness check and the validity mutants, which still claim them.
    let hand_mutant =
        is(MutantV1::L8) || is(MutantV1::L11) || is(MutantV1::L12) || is(MutantV1::L14);
    let mut bound_names = Vec::new();
    if let Some(evidence) = &reveal_evidence_v4 {
        // The minima name hidden hand cards, so they are bounded by the
        // hidden hand: a token or spell copy in the hand (issue 713) is
        // public, takes no hidden slot and never counts toward them.
        let hand_size = state.players[opp.index()].hand.len() - opp_hand_public.len();
        for (def, count) in evidence.knowledge.hand(opp) {
            if count > hand_size - bound_names.len() {
                return Err(refuse(
                    RefusalCodeV1::R8,
                    "reveal minima exceed the public hand size",
                ));
            }
            bound_names.extend(std::iter::repeat_n(def, count));
        }
    }
    let mut known_pins = BTreeMap::new();
    if reveal_evidence_v4.is_some() {
        for &id in &pinned_untracked {
            let object = state.objects.get(id);
            if object.owner != opp || !bound_names.contains(&object.card_def) {
                continue;
            }
            let Some(g) = returned_source_in_hand(state, &projection, id) else {
                return Err(refuse(
                    RefusalCodeV1::R7,
                    "reveal-name bound overlaps an unresolved physical pin",
                ));
            };
            known_pins.insert(id, g);
        }
        // Each proven pin has already been subtracted from the refill pool.
        for &id in known_pins.keys() {
            let Some(i) = bound_names
                .iter()
                .position(|&def| def == own_card_v1(state, id))
            else {
                return Err(refuse(
                    RefusalCodeV1::R7,
                    "more public returns than known hand slots",
                ));
            };
            bound_names.swap_remove(i);
        }
    }
    for f in projection
        .hand_facts
        .iter()
        .filter(|f| f.known && hand_mutant)
    {
        match mutant_bound.get_mut(&f.card_def) {
            Some(c) if *c > 0 => *c -= 1,
            _ => bound_names.push(f.card_def),
        }
    }
    bound_names.sort_by_key(|d| name_key(*d));
    subtract(&mut pool5, bound_names.iter().copied()).map_err(|d| {
        if reveal_evidence_v4.is_some() {
            return refuse(
                RefusalCodeV1::R8,
                "reveal minima exceed the public refill pool",
            );
        }
        fault(
            FaultCodeV1::I4,
            format!("{} known in the hand beyond the decklist", card_name(d)),
        )
    })?;
    let survivors = &projection.survivors;
    let allocation = if !hand_mutant {
        Ok(Vec::new())
    } else if is(MutantV1::L11) {
        // Tracker-rule facts only.
        Ok(projection
            .hand_facts
            .iter()
            .filter(|f| !f.known)
            .map(|f| f.card_def)
            .collect::<Vec<_>>())
    } else if is(MutantV1::L12) {
        // v6's allocator: the cards V knows in the hand (43.8: the names in
        // L; mutants L8 and L14: their copies) count toward nodes.
        allocate_counting_arrivals(
            &projection,
            state,
            &opp_hand_tracked,
            &bound_names,
            &pool5,
            opp_hand_slots.saturating_sub(bound_names.len()),
        )
    } else {
        survivors.allocate(
            &pool5,
            opp_hand_slots.saturating_sub(bound_names.len()),
            &name_key,
        )
    };
    let known_names = match allocation {
        Ok(x) => {
            // Sol round 8: one order for every known-name occupant, by name
            // only, so whether a name came from a bound fact or from F
            // cannot move the payload.
            let mut all: Vec<u16> = bound_names.iter().copied().chain(x).collect();
            all.sort_by_key(|d| name_key(*d));
            all
        }
        Err(e) => {
            return Err(refuse(
                RefusalCodeV1::R8,
                match e {
                    AllocationErrorV1::Unrepresentable => "survivor tree unrepresentable",
                    AllocationErrorV1::NotLaminar => "survivor tree not laminar",
                    AllocationErrorV1::Unfillable => "survivor deficit cannot be filled",
                },
            ));
        }
    };
    if hand_mutant && projection.r8_latch && !is(MutantV1::L11) {
        // Ruling 40.4's fallback for the draw-back gap of 6.4: a card put
        // back from a hand V knew about was drawn back (or such cards were
        // scried or reordered), so V may know more than the tree keeps;
        // refuse until the projection releases the latch.
        return Err(refuse(
            RefusalCodeV1::R8,
            "a put-back card from a hand V knew about was drawn back or reordered",
        ));
    }
    if hand_mutant && survivors.tainted() && !is(MutantV1::L11) {
        return Err(refuse(
            RefusalCodeV1::R8b,
            "a public event located a survivor-node card outside the hand",
        ));
    }
    // R4: tracker-rule facts implied by the allocation.
    if hand_mutant && !is(MutantV1::L11) && !is(MutantV1::L8) {
        let facts = multiset(
            projection
                .hand_facts
                .iter()
                .filter(|f| !f.known)
                .map(|f| f.card_def),
        );
        let placed = multiset(known_names.iter().copied());
        if facts
            .iter()
            .any(|(d, c)| placed.get(d).copied().unwrap_or(0) < *c)
        {
            return Err(refuse(
                RefusalCodeV1::R4,
                "a tracker-rule fact is not implied by F",
            ));
        }
    }
    let cap = PinCapacityV1 {
        hand_slots: opp_hand_slots,
        required_hand: known_names.len(),
        library_slots: opp_lib_slots,
    };
    let mut pin_zone: HashMap<ObjectId, (Zone, u32)> = HashMap::new();
    let opp_pins: Vec<ObjectId> = pinned_untracked
        .iter()
        .copied()
        .filter(|id| state.objects.get(*id).owner == opp)
        .collect();
    let pin_inputs: Vec<PinV1> = opp_pins
        .iter()
        .map(|id| {
            let end = projection.last_span(*id).and_then(|s| s.end);
            let (zone, since) = end.map_or((Zone::Library, 0), |e| (e.zone, e.item));
            PinV1 {
                last_zone: if zone == Zone::Hand {
                    Zone::Hand
                } else {
                    Zone::Library
                },
                since,
            }
        })
        .collect();
    let transfers: Vec<_> = projection
        .transfers
        .iter()
        .copied()
        .filter(|t| t.owner == opp)
        .collect();
    let zones = if is(MutantV1::L9) {
        allocate_pins_independent_v4(&pin_inputs, &transfers)
    } else {
        allocate_pins(&pin_inputs, &transfers, cap)
            .ok_or_else(|| refuse(RefusalCodeV1::R7, "no feasible joint pin allocation"))?
    };
    for ((id, pin), zone) in opp_pins.iter().zip(&pin_inputs).zip(&zones) {
        if known_pins.contains_key(id) && *zone != Zone::Hand {
            return Err(refuse(
                RefusalCodeV1::R7,
                "a known return must occupy a hand slot",
            ));
        }
        pin_zone.insert(*id, (*zone, u32::from(*zone != pin.last_zone)));
    }
    for id in pinned_untracked
        .iter()
        .filter(|id| state.objects.get(**id).owner == v)
    {
        // A V-owned untracked pin is in V's library: top-most own slot.
        pin_zone.insert(*id, (Zone::Library, 0));
    }

    // Steps 4 to 6: fill the slots.
    let mut fills: Vec<Option<FillV1>> = vec![None; slots.len()];
    for id in &pinned_untracked {
        let (zone, h) = pin_zone[id];
        let owner = state.objects.get(*id).owner;
        let target = if is(MutantV1::L6) {
            in_slot.get(id).copied()
        } else {
            (0..slots.len())
                .find(|&i| fills[i].is_none() && slots[i].owner == owner && slots[i].zone == zone)
        };
        let Some(i) = target else {
            return Err(refuse(
                RefusalCodeV1::R7,
                "no free slot for a pinned object",
            ));
        };
        fills[i] = Some(FillV1::Pin { object: *id, h });
    }
    for def in &known_names {
        let Some(i) = (0..slots.len())
            .find(|&i| fills[i].is_none() && slots[i].owner == opp && slots[i].zone == Zone::Hand)
        else {
            return Err(refuse(RefusalCodeV1::R8, "no hand slot for a survivor"));
        };
        fills[i] = Some(FillV1::KnownName(*def));
    }
    for owner in [PlayerId::P0, PlayerId::P1] {
        let mut pool = multiset(input.decklists[owner.index()].iter().copied());
        subtract(&mut pool, tracked_defs(owner))
            .and_then(|()| subtract(&mut pool, pinned_defs(owner)))
            .map_err(|d| {
                refuse(
                    RefusalCodeV1::R5,
                    format!("{} beyond the decklist", card_name(d)),
                )
            })?;
        if owner == opp {
            subtract(&mut pool, known_names.iter().copied())
                .map_err(|_| refuse(RefusalCodeV1::R8, "survivors beyond the pool"))?;
        }
        let mut sorted: Vec<u16> = Vec::new();
        for (d, c) in &pool {
            sorted.extend(std::iter::repeat_n(*d, *c as usize));
        }
        let free: Vec<usize> = (0..slots.len())
            .filter(|&i| fills[i].is_none() && slots[i].owner == owner)
            .collect();
        if free.len() != sorted.len() {
            return Err(refuse(
                RefusalCodeV1::R5,
                format!(
                    "refill pool of {} has {} cards for {} slots",
                    owner.0,
                    sorted.len(),
                    free.len()
                ),
            ));
        }
        for (i, def) in free.into_iter().zip(sorted) {
            let def = if is(MutantV1::L1) {
                state.objects.get(slots[i].native).card_def
            } else {
                def
            };
            fills[i] = Some(FillV1::Refill(def));
        }
    }
    let fills: Vec<FillV1> = fills
        .into_iter()
        .map(|f| f.expect("every slot filled"))
        .collect();

    // Step 7: handles. C first, then U per owner in step-3 order, then H.
    let mut tracked = tracked_order(
        state,
        &projection,
        is(MutantV1::L3),
        (!is(MutantV1::L14)).then_some(opp_hand_tracked.as_slice()),
        recovery_v3,
    )?;
    if is(MutantV1::L8) || is(MutantV1::L14) {
        // Mutant L8's bound copies take `C:` handles (invented continuity);
        // L14 keeps the rule before 43.7 (bound copies tracked, fact order).
        for id in &opp_hand_tracked {
            if !tracked.contains(id) {
                tracked.push(*id);
            }
        }
    }
    let mut handles: Vec<HandleV1> = Vec::new();
    let mut new_id: HashMap<ObjectId, u32> = HashMap::new();
    for (n, id) in tracked.iter().enumerate() {
        new_id.insert(*id, handles.len() as u32);
        handles.push(HandleV1::C { n: n as u32 });
    }
    let mut slot_id: Vec<u32> = vec![0; slots.len()];
    for owner in [PlayerId::P0, PlayerId::P1] {
        let mut i_owner = 0u32;
        for (i, s) in slots.iter().enumerate() {
            if s.owner != owner {
                continue;
            }
            slot_id[i] = handles.len() as u32;
            let (known_name, pinned) = match fills[i] {
                FillV1::Pin { object, .. } => {
                    new_id.insert(object, handles.len() as u32);
                    (known_pins.contains_key(&object), true)
                }
                FillV1::KnownName(_) => (true, false),
                FillV1::Refill(_) => (false, false),
            };
            handles.push(HandleV1::U {
                owner: owner.0,
                i: i_owner,
                known_name,
                pinned,
            });
            i_owner += 1;
        }
    }

    // Step 8: the canonical epoch path. p0(o) = min R(o) over live and
    // linked references, else the start of the current span.
    // Mutant L8's bound copies keep `C:` continuity: history references made
    // inside the copy's last span link to its handle, as if the count fact
    // were still that physical copy.
    let l8_bound: BTreeSet<ObjectId> = if is(MutantV1::L8) {
        opp_hand_tracked
            .iter()
            .copied()
            .filter(|id| !projection.tracked(*id))
            .collect()
    } else {
        BTreeSet::new()
    };
    let mut continuation = continuation_links(state, &projection);
    // What proves a payment for bargain, if V saw the whole way to it (#1664).
    continuation.extend(
        crate::engine::payment_proofs_v1(state)
            .into_iter()
            .filter(|proof| projection.followed_in_public(proof.object, proof.from, proof.paid))
            .map(|proof| (proof.at, proof.object)),
    );
    // A card that isn't a creature can have been one as it paid for casualty or
    // bargain. Then only its last stats show that, so they keep their link to the
    // payment (#1621). Everyone saw that permanent and its sacrifice.
    let stats_record = stats_record_v1(&tagged).map(ClassV1::Record);
    let paid_stats = |r: &RefV1| -> bool {
        let [left] = r.generations[..] else {
            return false;
        };
        Some(r.class) == stats_record
            && crate::engine::only_stats_explain_payment_v1(state, r.object)
            && projection.followed_in_public(r.object, left, left + 1)
            && refs.iter().any(|(paid, region)| {
                *region == "live"
                    && paid.paid_cost
                    && paid.object == r.object
                    && paid.generations == [left + 1]
                    && detached_paid(paid).is_none()
                    && !paid_tomb(paid)
            })
    };
    // The rows of a delayed trigger keep a spell only if V followed it from the
    // stack through public zones. The import would stop at any other row. A
    // spell that the reveal rule refused has no span to follow: its rows stay
    // unlinked, and the export is refused at its end.
    let mut trigger_sources = Vec::new();
    let mut trigger_spells = BTreeSet::new();
    for TriggerRowV1 { at, object, spell } in trigger_rows? {
        let Some(g) = spell else {
            trigger_sources.push((at, object));
            continue;
        };
        let row = ClassV1::Event(at);
        let mut refused = hand.reveal.iter();
        if refused.any(|r| r.class == row && r.object == object) {
            continue;
        }
        let path = projection
            .tracked_at(object, g)
            .and_then(|span| projection.public_path_from_stack(state, object, span));
        let Some(path) = path else {
            return Err(refuse(RefusalCodeV1::R1, R1_DELAYED_TRIGGER_DETAIL));
        };
        trigger_spells.insert((at, object));
        // Chandra's trigger looks for the row in which the spell left the
        // stack. That row may name a stand-in only if the cast receipt does.
        let receipt = matches!(
            state.engine.event_history[at],
            crate::event::CommittedEvent::PublishedCastIdentityV1 { .. }
        );
        if let Some(left) = path.get(1).filter(|_| receipt) {
            trigger_spells.insert((left.start_event, object));
        }
    }
    continuation.extend(trigger_spells);
    let x_targets = x_target_links_v1(state, &projection);
    let mut records = RecordLinksV1::default();
    if visibility_v2 {
        let export = RecordExportV1 {
            state,
            projection: &projection,
            bounds: &bounds,
            decklists: input.decklists,
            known: &new_id,
            x_targets: &x_targets,
        };
        records
            .waiting
            .extend(live_cast_receipts_v1(state, &projection));
        records.followed.extend(circle_links_v1(state, &projection));
        let metamorphs = uncast_metamorphs_v1(&export)?;
        ability_record_links_v1(&export, &metamorphs, &mut records)?;
        uncast_metamorph_links_v1(&export, &metamorphs, &mut records);
        records.waiting.extend(bombardment_links_v1(state));
        minsc_links_v1(&export, &mut records)?;
        records.waiting.extend(standstill_links_v1(state));
        records
            .waiting
            .extend(crate::eternal_cards_v1::owned_draws_v1::active_draw_source(
                state,
            ));
        fixed_damage_links_v1(&export, &mut records);
        records.waiting.extend(curie_links_v1(state));
        records.waiting.extend(last_power_links_v1(state));
        undercity_links_v1(&export, &mut records);
        continuation.append(&mut records.followed);
    }
    continuation.extend(x_targets);
    let departures = unread.as_ref().map_or_else(Default::default, |places| {
        unread_departures_v1(state, &projection, &bounds, input.decklists, &refs, places)
    });
    continuation.extend(&departures.links);
    let copy_record = copy_record_v1(&tagged);
    // The history names the cards that the caster of Portent looked at. That
    // row links a card only for a viewer who has followed it since then. Anyone
    // else may know the card by now, but not that it was one of the three.
    let portent_look = |e: usize| {
        use crate::eternal_cards_v1::owned_draws_v1::{portent, JournalV1};
        let event = &state.engine.event_history[e];
        matches!(event, crate::event::CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(**journal, JournalV1::PortentV1(portent::JournalV1::Look { .. })))
    };
    let linkable = |r: &RefV1| -> bool {
        if matches!(r.class, ClassV1::Event(e) if continuation.contains(&(e, r.object))) {
            return true;
        }
        if r.class == ClassV1::Record(copy_record)
            && matches!(r.generations[..], [g]
                if records.followed_copies.contains(&(r.object, g)))
        {
            return true;
        }
        if matches!(r.class, ClassV1::Record(_)) && !r.generations.is_empty() {
            let mut named = r.generations.iter();
            if named.all(|&g| departures.epochs.contains(&(r.object, g))) {
                return true;
            }
        }
        if l8_bound.contains(&r.object) {
            let Some(span) = projection.last_span(r.object) else {
                return false;
            };
            if !r.generations.is_empty() {
                return r
                    .generations
                    .iter()
                    .all(|&g| g >= span.start_gen && span.end.is_none_or(|end| g <= end.last_gen));
            }
            return match r.class {
                ClassV1::Event(e) => {
                    e >= span.start_event
                        && span
                            .end
                            .is_none_or(|end| projection.event_items[e] < end.item)
                }
                ClassV1::Record(_) => false,
                ClassV1::Live => true,
            };
        }
        let Some(span) = projection.current_span(r.object) else {
            return false;
        };
        if is(MutantV1::L5) {
            return true;
        }
        // The caster's look comes right after the row.
        if matches!(r.class, ClassV1::Event(e) if portent_look(e) && span.start_event > e + 1) {
            return false;
        }
        if !r.generations.is_empty() {
            return r.generations.iter().all(|&g| g >= span.start_gen);
        }
        match r.class {
            ClassV1::Event(e) => e >= span.start_event,
            ClassV1::Record(_) => false,
            ClassV1::Live => true,
        }
    };
    // The cast of a saved permanent, from before the record of it.
    let before_saved = |r: &RefV1, g: u32| {
        matches!(r.class, ClassV1::Event(e)
            if records.saved.get(&(e, r.object)).is_some_and(|&from| g < from))
    };
    let mut p0: HashMap<ObjectId, u32> = HashMap::new();
    for (r, region) in &refs {
        if detached_paid(r).is_some() {
            continue;
        }
        // Mutant L4 links raw history references to current handles; its
        // epochs map on the same path, so they count toward p0 too.
        let raw_l4 =
            is(MutantV1::L4) && r.class != ClassV1::Live && !pinned_untracked.contains(&r.object);
        let counts = (*region == "live" && !paid_tomb(r))
            || (new_id.contains_key(&r.object) && (linkable(r) || raw_l4 || paid_stats(r)));
        if counts {
            for &g in r.generations.iter().filter(|&&g| !before_saved(r, g)) {
                let e = p0.entry(r.object).or_insert(g);
                *e = (*e).min(g);
            }
        }
    }
    let base = |id: ObjectId| -> u32 {
        let span_start = projection
            .current_span(id)
            .or_else(|| projection.last_span(id))
            .map_or(0, |s: &SpanV1| s.start_gen);
        p0.get(&id).copied().unwrap_or(span_start)
    };
    let phi = |id: ObjectId, g: u32| -> Option<u32> {
        // The producer created the virtual object at generation zero.
        // Keep that epoch only while it is still the current stack span.
        if projection
            .current_span(id)
            .is_some_and(|s| copy_birth(state, id, s))
        {
            return Some(g);
        }
        let b = base(id);
        let g = if is(MutantV1::L10) {
            // v4: a reference's epoch is the object's epoch when the
            // reference was made, one observed move after a departure.
            let e_last = projection.objects[id.0 as usize].last_obs_gen;
            if g < e_last {
                g + 1
            } else {
                g
            }
        } else {
            g
        };
        g.checked_sub(b).map(|d| d + 1)
    };

    // Step 8 (rewrite) with tombstones for unlinkable history references.
    let tomb_base = handles.len() as u32;
    let mut tombstones: Vec<GameObject> = Vec::new();
    let template = template_object_v1;
    let unnamed_def = |owner: PlayerId| -> u16 {
        input.decklists[owner.index()]
            .iter()
            .copied()
            .min_by_key(|d| name_key(*d))
            .unwrap_or(0)
    };
    let damage_ready = recovery_v3 && damage_history_ready_v3(input);
    let damage_event = |e: usize| {
        matches!(
            state.engine.event_history[e],
            crate::event::CommittedEvent::Damage { .. }
        )
    };
    let event_kind_ok = |e: usize| -> bool {
        matches!(
            state.engine.event_history[e],
            crate::event::CommittedEvent::Draw { .. }
                | crate::event::CommittedEvent::ZoneChange { .. }
                | crate::event::CommittedEvent::SpellCast { .. }
                | crate::event::CommittedEvent::CreateToken { .. }
                // Ceased copies outside a live chain get history tombstones.
                | crate::event::CommittedEvent::SpellCopyCreatedV1 { .. }
                | crate::event::CommittedEvent::SpellCopyCeasedV1 { .. }
                // The public cast announcement right before SpellCast; an
                // unlinked reference in it becomes an unnamed tombstone.
                | crate::event::CommittedEvent::PublishedCastIdentityV1 { .. }
                // A finished spell's offer can name a card that went back
                // into a library. Keep the history without linking that card.
                | crate::event::CommittedEvent::SpellResolutionOptionalCostOfferedV1 { .. }
        )
            // This marker precedes a face-down battlefield departure. It
            // carries only an object/epoch, so v2 can preserve it with an
            // unnamed tombstone rather than revealing the old incarnation.
            || (visibility_v2
                && matches!(
                    state.engine.event_history[e],
                    crate::event::CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange { .. }
                ))
            || (damage_ready && damage_event(e))
    };
    let mut timestamps: BTreeSet<u64> = BTreeSet::new();
    let pinned_set: BTreeSet<ObjectId> = pinned_untracked.iter().copied().collect();
    // The origin and permission epochs a spell's live row and source object
    // disclose. History records that refer to those same epochs use the
    // live mapping for them.
    // Each matching live reference already counts toward the base.
    let live_cast_origins: BTreeSet<(ObjectId, Vec<u32>)> = refs
        .iter()
        .filter(|(r, region)| *region == "live" && r.cast_receipt)
        .map(|(r, _)| (r.object, r.generations.clone()))
        .collect();
    let live_cast_origin = |r: &RefV1| {
        r.cast_receipt
            && r.class != ClassV1::Live
            && live_cast_origins.contains(&(r.object, r.generations.clone()))
    };
    // A copy record of a permanent that has left keeps its link while a live
    // reference names the same incarnation: an ability on the stack needs it.
    let live_copy = |r: &RefV1| {
        r.class == ClassV1::Record(copy_record)
            && refs.iter().any(|(live, region)| {
                *region == "live"
                    && live.object == r.object
                    && r.generations.iter().all(|g| live.generations.contains(g))
                    && detached_paid(live).is_none()
                    && !paid_tomb(live)
            })
    };
    let mut waiting_markers = live_storm_markers_v1(state, &projection)?;
    waiting_markers.extend(live_designation_markers_v1(state));
    waiting_markers.extend(live_ornament_markers_v1(state));
    waiting_markers.extend(live_denial_markers_v1(state, &projection));
    waiting_markers.extend(trigger_sources);
    if visibility_v2 {
        waiting_markers.extend(live_route_markers_v1(state, &projection));
    }
    waiting_markers.append(&mut records.waiting);
    let mut shared_ids: Vec<Option<u32>> = vec![None; records.stand_ins.len()];
    let life_payments = if visibility_v2 {
        live_life_payments_v1(state, &projection)
    } else {
        BTreeSet::new()
    };
    // Amendment 43.5's tombstones are `H:<e>:<k>`: e numbers past every
    // event and history-like record, k counts them in walk order.
    let paid_e = (state.engine.event_history.len() + record_count_v1(&tagged)) as u32;
    let mut paid_k = 0u32;
    let mut lost = departures.unsure.clone();
    {
        let mut resolve = |r: RefV1| -> Result<ResolvedV1, ExportErrorV1> {
            let o = r.object;
            // Lead ruling 19: a reference the reveal-triggered rule refused
            // becomes a placeholder tombstone, so that the rest of the export
            // runs every other test; the export then refuses with the reveal
            // subclass instead of delivering these bytes.
            let historical = detached_paid(&r).or_else(|| {
                (paid_tomb(&r) || reveal_placeholder(&r)).then(|| {
                    let source = state.objects.get(o);
                    (source.owner, source.card_def)
                })
            });
            if let Some((owner, def)) = historical {
                let id = tomb_base + tombstones.len() as u32;
                tombstones.push(template(owner, def, Zone::Command, 0));
                handles.push(HandleV1::H {
                    e: paid_e,
                    j: paid_k,
                    named: true,
                });
                paid_k += 1;
                return Ok(Some((id, vec![0; r.generations.len()])));
            }
            // The saved card of a copy names the stand-in too, unless the copy is
            // linked as it is.
            let shared = match (r.class, &r.generations[..]) {
                (ClassV1::Event(e), _) => records.shared.get(&(e, o)).map(|shared| (e, shared)),
                (ClassV1::Record(record), &[g])
                    if record == copy_record && !linkable(&r) && !live_copy(&r) =>
                {
                    let e = state.engine.event_history.len() + record;
                    records.shared_copies.get(&(o, g)).map(|shared| (e, shared))
                }
                _ => None,
            };
            if let Some((e, &shared)) = shared {
                if departures.moves.contains(&(e, o)) {
                    lost.insert((e, o));
                }
                let stand_in = &records.stand_ins[shared];
                let id = *shared_ids[shared].get_or_insert_with(|| {
                    let owner = state.objects.get(o).owner;
                    let def = own_card_v1(state, o);
                    let id = tomb_base + tombstones.len() as u32;
                    tombstones.push(template(owner, def, Zone::Command, stand_in.moves));
                    handles.push(HandleV1::H {
                        e: e as u32,
                        j: r.slot,
                        named: true,
                    });
                    id
                });
                let g = r.generations.iter();
                let g = g.map(|g| g.saturating_sub(stand_in.from)).collect();
                return Ok(Some((id, g)));
            }
            let raw_history = is(MutantV1::L4) && r.class != ClassV1::Live;
            if let Some(&id) = new_id.get(&o) {
                let pin = pinned_set.contains(&o);
                if r.class == ClassV1::Live
                    || linkable(&r)
                    || live_cast_origin(&r)
                    || live_copy(&r)
                    || paid_stats(&r)
                    || matches!(r.class, ClassV1::Event(e) if waiting_markers.contains(&(e, o)))
                    || matches!(r.class, ClassV1::Event(e) if life_payments.contains(&(e, o)))
                    || (raw_history && !pin)
                {
                    let g = r
                        .generations
                        .iter()
                        .map(|&g| {
                            if before_saved(&r, g) {
                                return Ok(0);
                            }
                            phi(o, g).ok_or_else(|| refuse(RefusalCodeV1::R2, "epoch below p0"))
                        })
                        .collect::<Result<Vec<u32>, _>>()?;
                    return Ok(Some((id, g)));
                }
            }
            if let (true, Some(&i)) = (raw_history, in_slot.get(&o)) {
                return Ok(Some((slot_id[i], vec![1; r.generations.len()])));
            }
            match r.class {
                ClassV1::Live => Err(refuse(
                    RefusalCodeV1::R1,
                    "a live reference names an object with no handle",
                )),
                ClassV1::Event(e) | ClassV1::Record(e) => {
                    if let ClassV1::Event(e) = r.class {
                        if departures.moves.contains(&(e, o)) {
                            lost.insert((e, o));
                        }
                        let seen = projection.tracked_across(o, e);
                        // The cast makes a spell that cost X life public right
                        // after its payment. As in the cast receipt, a viewer
                        // who had not seen the card gets an unnamed tombstone.
                        // Version 1 keeps refusing.
                        let paid_life = visibility_v2
                            && matches!(
                                &state.engine.event_history[e],
                                crate::event::CommittedEvent::CastLifeXPaidV1 { spell, .. }
                                    if *spell == o
                            );
                        // After version 1, an unnamed tombstone stands for a
                        // card that Portent showed to its caster.
                        let looked = visibility_v2 && portent_look(e);
                        if !event_kind_ok(e) && !seen && !paid_life && !looked {
                            return Err(refuse(
                                RefusalCodeV1::R2,
                                format!(
                                    "a {} event names a hidden object",
                                    serde_json::to_value(&state.engine.event_history[e])
                                        .ok()
                                        .and_then(|v| v
                                            .as_object()
                                            .and_then(|m| m.keys().next().cloned()))
                                        .unwrap_or_default()
                                ),
                            ));
                        }
                        // In an archived offer, the cast origin and permission
                        // inherit the source contract's object. For these
                        // unlinked epochs the walker writes only the zeros and
                        // ignores the returned id. No handle is needed.
                        if r.cast_receipt
                            && matches!(
                                state.engine.event_history[e],
                                crate::event::CommittedEvent::SpellResolutionOptionalCostOfferedV1 { .. }
                            )
                        {
                            return Ok(Some((0, vec![0; r.generations.len()])));
                        }
                    }
                    let named = match r.class {
                        ClassV1::Event(e) => {
                            if recovery_v3 && damage_event(e) {
                                // Keep identities already justified through
                                // this historical event. An unnamed endpoint
                                // receives the ordinary per-reference H slot.
                                let item = projection.event_items[e];
                                projection.tracked_after(o, item)
                                    && item > 0
                                    && projection.tracked_after(o, item - 1)
                            } else if event_kind_ok(e) {
                                projection.event_observed[e].contains(&o)
                            } else {
                                let item = projection.event_items[e];
                                projection.tracked_after(o, item)
                            }
                        }
                        _ => false,
                    };
                    let owner = match r.class {
                        ClassV1::Event(e) if recovery_v3 && damage_event(e) && !named => state
                            .observation_journal
                            .damage_public_owner_v3(e, o)
                            .ok_or_else(|| {
                                refuse(
                                    RefusalCodeV1::R2,
                                    "unobserved Damage owner has no public event-time proof",
                                )
                            })?,
                        _ => state.objects.get(o).owner,
                    };
                    let def = if named {
                        own_card_v1(state, o)
                    } else {
                        unnamed_def(owner)
                    };
                    let id = tomb_base + tombstones.len() as u32;
                    tombstones.push(template(owner, def, Zone::Command, 0));
                    handles.push(HandleV1::H {
                        e: match r.class {
                            ClassV1::Event(e) => e as u32,
                            _ => (state.engine.event_history.len() + e) as u32,
                        },
                        j: r.slot,
                        named,
                    });
                    Ok(Some((id, vec![0; r.generations.len()])))
                }
            }
        };
        let mut ts = |t: u64| -> Option<u64> {
            timestamps.insert(t);
            None
        };
        rewrite_state(state, &mut tagged, &mut resolve, &mut ts)?;
    }
    if let Some(at) = live_offer {
        tagged["engine"]["event_history"][at][OPTIONAL_COST_OFFER_V1]["item"] =
            tagged["stack"][state.stack.len() - 1].clone();
    }
    past_rows::restore_discards(&mut tagged, discards)?;
    if let Some(places) = &unread {
        restore_unread_v1(&mut tagged, places)?;
        if !lost.is_empty() && trigger_reads_v1(state, places, &lost, &departures) {
            return Err(refuse(RefusalCodeV1::R1, R1_UNREAD_DEPARTURE_DETAIL));
        }
    }

    // Arena: C objects rewritten, U occupants fresh, H tombstones.
    let mut items: Vec<Value> = Vec::with_capacity(handles.len());
    let objects_tagged = tagged_value(&state.objects);
    let arena = objects_tagged["items"]
        .as_array()
        .ok_or_else(|| refuse(RefusalCodeV1::R2, "arena shape"))?;
    for id in &tracked {
        let mut value = arena[id.0 as usize].clone();
        let current = state.objects.get(*id).zone_change_count;
        {
            let mut resolve = |r: RefV1| -> Result<ResolvedV1, ExportErrorV1> {
                // Lead ruling 19: a placeholder (the referencing object's
                // own handle); these bytes are never delivered.
                if reveal_placeholder(&r) {
                    let own = new_id.get(id).copied().ok_or_else(|| {
                        refuse(RefusalCodeV1::R2, "a tracked object with no handle")
                    })?;
                    return Ok(Some((own, vec![0; r.generations.len()])));
                }
                let Some(&nid) = new_id.get(&r.object) else {
                    return Err(refuse(
                        RefusalCodeV1::R1,
                        "a tracked object references an object with no handle",
                    ));
                };
                let g = r
                    .generations
                    .iter()
                    .map(|&g| {
                        phi(r.object, g).ok_or_else(|| refuse(RefusalCodeV1::R2, "epoch below p0"))
                    })
                    .collect::<Result<Vec<u32>, _>>()?;
                Ok(Some((nid, g)))
            };
            let mut ts = |t: u64| -> Option<u64> {
                timestamps.insert(t);
                None
            };
            let map = value
                .as_object_mut()
                .ok_or_else(|| refuse(RefusalCodeV1::R2, "object shape"))?;
            let own = phi(*id, current)
                .ok_or_else(|| refuse(RefusalCodeV1::R2, format!("current epoch of {}", id.0)))?;
            map.insert("zone_change_count".into(), Value::from(own));
            if forgotten_copy(state, &projection.kept_copies, *id) {
                map.insert("spell_copy_origin".into(), Value::Null);
            }
            let mut walker = WalkerV1 {
                resolve: &mut resolve,
                timestamp: &mut ts,
                slot: 0,
                check_pairs: true,
                self_object: Some(*id),
                item_self_paid: None,
                container: None,
                membership: false,
                turn_scoped: false,
                announcing: false,
                in_cast_origin_route: false,
                container_seq: None,
                seq_next: 0,
            };
            for (k, field) in map.iter_mut() {
                if k == "zone_change_count" {
                    continue;
                }
                walker.walk(field, ClassV1::Live, k)?;
            }
        }
        items.push(value);
    }
    for owner in [PlayerId::P0, PlayerId::P1] {
        for (i, s) in slots.iter().enumerate() {
            if s.owner != owner {
                continue;
            }
            let object = match fills[i] {
                FillV1::Pin { object, h } => {
                    let true_obj = state.objects.get(object);
                    let e_last = projection
                        .last_span(object)
                        .and_then(|sp| sp.end)
                        .map_or(true_obj.zone_change_count, |e| e.last_gen);
                    let zcc = if is(MutantV1::L6) {
                        true_obj.zone_change_count
                    } else {
                        phi(object, e_last).unwrap_or(1) + h
                    };
                    let zone = if is(MutantV1::L6) {
                        true_obj.zone
                    } else {
                        s.zone
                    };
                    template(owner, true_obj.card_def, zone, zcc)
                }
                FillV1::KnownName(def) | FillV1::Refill(def) => {
                    let zcc = if is(MutantV1::L2) {
                        state.objects.get(s.native).zone_change_count
                    } else {
                        1
                    };
                    template(owner, def, s.zone, zcc)
                }
            };
            items.push(serde_json::to_value(&object).expect("objects serialize"));
        }
    }
    for t in &tombstones {
        items.push(serde_json::to_value(t).expect("objects serialize"));
    }

    // Zone vectors and knowledge rows (step 9).
    let map = tagged
        .as_object_mut()
        .ok_or_else(|| refuse(RefusalCodeV1::R2, "state shape"))?;
    map.insert("objects".into(), json!({ "items": items }));
    // Every object a zone vector or knowledge row names has a handle; a
    // projection that tracks a fact's object without tracking the object
    // is a ledger bug, refused (R5) rather than exported.
    let handle_of = |id: &ObjectId| -> Result<u32, ExportErrorV1> {
        new_id.get(id).copied().ok_or_else(|| {
            refuse(
                RefusalCodeV1::R5,
                format!("object {} is placed without a handle", id.0),
            )
        })
    };
    for owner in [PlayerId::P0, PlayerId::P1] {
        let p = &state.players[owner.index()];
        let mut hand: Vec<u32> = Vec::new();
        if owner == v {
            for id in &p.hand {
                hand.push(handle_of(id)?);
            }
        } else {
            for id in &opp_hand_tracked {
                hand.push(handle_of(id)?);
            }
            for id in &opp_hand_public {
                hand.push(handle_of(id)?);
            }
        }
        let mut library: Vec<Option<u32>> = vec![None; p.library.len()];
        for (pos, id) in &projection.library[owner.index()] {
            library[*pos as usize] = Some(handle_of(id)?);
        }
        for (public_owner, pos, id) in &library_public {
            if *public_owner == owner {
                library[*pos] = Some(handle_of(id)?);
            }
        }
        for (i, s) in slots.iter().enumerate() {
            if s.owner != owner {
                continue;
            }
            match s.zone {
                Zone::Hand => {
                    if hand.len() != s.index {
                        return Err(refuse(RefusalCodeV1::R2, "hand slot order"));
                    }
                    hand.push(slot_id[i]);
                }
                _ => library[s.index] = Some(slot_id[i]),
            }
        }
        let library: Vec<u32> = library
            .into_iter()
            .map(|x| x.ok_or_else(|| refuse(RefusalCodeV1::R2, "library slot unfilled")))
            .collect::<Result<_, _>>()?;
        let pm = &mut map["players"][owner.index()];
        pm["hand"] = json!(hand);
        pm["library"] = json!(library);
    }
    // Knowledge rows: V-observer physical rows and synthetic bindings; the
    // opponent-observer rows are empty (R6 is a schema constant).
    let mut library_knowledge: [[Vec<LibraryKnowledgeEntry>; 2]; 2] = Default::default();
    let mut hand_knowledge: [[Vec<HandKnowledgeEntry>; 2]; 2] = Default::default();
    for owner in [PlayerId::P0, PlayerId::P1] {
        for (pos, id) in &projection.library[owner.index()] {
            library_knowledge[v.index()][owner.index()].push(LibraryKnowledgeEntry {
                position: *pos,
                object: ObjectId(handle_of(id)?),
                zone_change_count: phi(*id, state.objects.get(*id).zone_change_count).unwrap_or(1),
            });
        }
    }
    for id in &opp_hand_tracked {
        hand_knowledge[v.index()][opp.index()].push(HandKnowledgeEntry {
            object: ObjectId(handle_of(id)?),
            zone_change_count: phi(*id, state.objects.get(*id).zone_change_count).unwrap_or(1),
        });
    }
    for (i, f) in fills.iter().enumerate() {
        if let FillV1::Pin { object, .. } = f {
            if let Some(&g) = known_pins.get(object) {
                hand_knowledge[v.index()][opp.index()].push(HandKnowledgeEntry {
                    object: ObjectId(slot_id[i]),
                    zone_change_count: phi(*object, g).unwrap_or(1),
                });
            }
        } else if let FillV1::KnownName(_) = f {
            hand_knowledge[v.index()][opp.index()].push(HandKnowledgeEntry {
                object: ObjectId(slot_id[i]),
                zone_change_count: 1,
            });
        }
    }
    hand_knowledge[v.index()][opp.index()].sort_by_key(|k| k.object);
    map.insert(
        "library_knowledge".into(),
        serde_json::to_value(&library_knowledge).expect("rows"),
    );
    map.insert(
        "hand_knowledge".into(),
        serde_json::to_value(&hand_knowledge).expect("rows"),
    );

    // Timestamps: rank 1..N with ties kept; next timestamp N + 1.
    let rank: BTreeMap<u64, u64> = timestamps
        .iter()
        .enumerate()
        .map(|(i, t)| (*t, i as u64 + 1))
        .collect();
    let next = rank.len() as u64 + 1;
    rewrite_timestamps(&mut tagged, &rank)?;
    past_rows::unname_rows(&mut tagged);
    tagged["engine"]["next_effect_timestamp"] = json!(next);

    // Step 11: static assertions, then the canonical state.
    if has_tag(&tagged) {
        return Err(refuse(
            RefusalCodeV1::R2,
            "a native id survived the rewrite",
        ));
    }
    let mut out: GameState = serde_json::from_value(tagged)
        .map_err(|e| refuse(RefusalCodeV1::R2, format!("the export does not load: {e}")))?;
    crate::engine::ordinary_cleanup_v1::bind_exported_hand(state, &mut out)
        .map_err(|detail| refuse(RefusalCodeV1::R2, detail))?;
    out.resample_future_randomness_for_search_v3(INFOSET_RNG_SEED_V1);
    let has_reveal_knowledge = reveal_evidence_v4.is_some();
    out.reveal_knowledge_v4 = reveal_evidence_v4.map(|evidence| {
        let mut viewers = [Default::default(), Default::default()];
        viewers[v.index()] = evidence.knowledge;
        viewers
    });
    if has_reveal_knowledge {
        out.hand_departures_by_name_v1 = false;
        out.hand_knowledge_by_name_v2 = false;
    }
    // The pinned W1 pool audited for damage history also has no Searing
    // Blaze or way to introduce it. Keep its released export bytes by
    // dropping the unused override only on the canonical copy. The live
    // game and exports for unrecognized lists retain both entry facts.
    if out.land_entries_this_turn_v1.is_some()
        && input.decklists.iter().all(|deck| !deck.is_empty())
        && damage_pool_audited_v3(
            input.decklists,
            crate::runtime_decks::RUNTIME_DECK_CATALOG_FILE_SHA256,
        )
    {
        out.land_entries_this_turn_v1 = None;
    }
    crate::effect::refresh_binding_fingerprints_v1(&mut out);
    crate::eternal_cards_v1::owned_draws_v1::row_hashes::rebuild_v1(state, &mut out)
        .map_err(|error| refuse(RefusalCodeV1::R2, error))?;
    let counted: BTreeSet<u32> = shared_ids
        .iter()
        .zip(&records.stand_ins)
        .filter(|(_, stand_in)| stand_in.moves == 1)
        .filter_map(|(id, _)| *id)
        .collect();
    static_assertions(&out, &handles, v, &counted)?;
    // Lead ruling 19: every other test passed, so the reveal-triggered rule
    // is the sole refusing test: ineligible by definition, not C5.
    if !hand.reveal.is_empty() || reveal_used.get() {
        return Err(refuse(RefusalCodeV1::R1, R1_SAME_NAME_HAND_REVEAL_DETAIL));
    }
    // Only bytes this export delivers need the import's continuation check.
    // A reveal refusal's state carries placeholder references, which that
    // check would misread as a broken continuation.
    stack_continuation_assertions(&out)?;
    if visibility_v2 {
        record_assertions_v1(&out)?;
    }
    // Rebinding the hand can make a cleanup decision exportable even when
    // a spell's earlier departure became two unrelated history handles.
    // Advance checks that pair before it can offer the discard. Keep the
    // visibility refusals above and never join the old and new spans here.
    if out
        .engine
        .pending_discard
        .as_ref()
        .is_some_and(|pending| crate::engine::ordinary_cleanup_v1::owns_discard(&out, pending))
    {
        crate::controlled_creature_grants_v1::validate_color_history(&out)
            .map_err(|_| refuse(RefusalCodeV1::R2, R2_CLEANUP_COLOR_HISTORY_DETAIL_V1))?;
    }
    let schema = if has_reveal_knowledge {
        super::INFOSET_SCHEMA_REVEAL_V4
    } else if recovery_v3 {
        super::INFOSET_SCHEMA_V3
    } else if visibility_v2 {
        super::INFOSET_SCHEMA_V2
    } else {
        INFOSET_SCHEMA_V1
    };
    let labels: Vec<String> = handles.iter().map(HandleV1::label).collect();
    let bytes = canonical_bytes_with_schema(&out, &labels, schema);
    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    Ok(InfosetV1 {
        schema,
        state: out,
        bytes,
        sha256,
        handles,
        tracked_natives: tracked,
    })
}

/// The import authenticates every stack spell and resolution continuation
/// before its first decision. Refuse any canonical state it would refuse, so
/// every published payload loads (a detached input spell, or an optional cost
/// whose resolving row is gone). Play then authenticates a resolved permanent
/// spell copy (Sage of the Skies' token) whenever it is a target or an
/// ability source: refuse a state whose copy would fail there too, so every
/// published payload resumes. The ward of such a token reads the same records,
/// also after the token left.
fn stack_continuation_assertions(out: &GameState) -> Result<(), ExportErrorV1> {
    let mut restored = out.clone();
    restored.restored_cast_receipts_v1.0 = true;
    crate::engine::restore_preflight_v1(&restored)
        .map_err(|(_, error)| error)
        .and_then(|()| crate::engine::validate_storm_cast_receipts_v1(&restored))
        .and_then(|()| {
            crate::engine::validate_restored_cast_receipts_v1(&mut restored)
                .map_err(|(_, error)| error)
        })
        .map_err(stack_continuation_refusal_v1)?;
    crate::engine::validate_resolved_permanent_copies_v1(&restored).map_err(|error| {
        refuse(
            RefusalCodeV1::R2,
            format!("{R2_RESOLVED_COPY_DETAIL_V1}: {error}"),
        )
    })?;
    for row in restored.stack.iter().filter(|row| waiting_ward_v1(row)) {
        let source = restored.objects.try_get(row.source);
        if source.is_some_and(|source| source.spell_copy_origin.is_some()) {
            crate::engine::validated_stack_item_target_spec(row, &restored)
                .map_err(stack_continuation_refusal_v1)?;
        }
    }
    if let Some(pending) = &restored.engine.pending_spell_copy {
        crate::engine::validate_pending_spell_copy(&restored, pending)
            .map_err(stack_continuation_refusal_v1)?;
    }
    Ok(())
}

/// The engine compares the records of [`RecordLinksV1`] with other history
/// rows at every step. A game in which they don't agree would stop, so refuse
/// to export it.
fn record_assertions_v1(out: &GameState) -> Result<(), ExportErrorV1> {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry;
    use crate::eternal_vintage_e7b_v1::minsc;
    use crate::source_power_activation_v1::bombardment;
    crate::copy_entry_v1::validate_retained_abilities(out).map_err(record_refusal_v1)?;
    if meddling_mage_entry::requires_successor(out) {
        meddling_mage_entry::validate_retained(out).map_err(record_refusal_v1)?;
    }
    crate::fixed_source_damage_v3::validate_state(out).map_err(record_refusal_v1)?;
    for row in waiting_rows_v1(out) {
        if bombardment::selected(out, row) {
            bombardment::departed_source(out, row).map_err(record_refusal_v1)?;
        }
        let sacrifice = row.inline_effect.as_ref().and_then(minsc_sacrifice_row_v1);
        if sacrifice.is_some_and(|at| !minsc::owns(out, row, at)) {
            return Err(record_refusal_v1("Minsc & Boo lost their sacrifice".into()));
        }
        minsc::departed_target_legal(out, row).map_err(record_refusal_v1)?;
    }
    Ok(())
}

fn record_refusal_v1(error: String) -> ExportErrorV1 {
    refuse(
        RefusalCodeV1::R2,
        format!("the record of an ability would not authenticate after the import: {error}"),
    )
}

fn stack_continuation_refusal_v1(error: String) -> ExportErrorV1 {
    refuse(
        RefusalCodeV1::R2,
        format!("the export's stack continuation does not authenticate: {error}"),
    )
}

/// The R2 detail of an export whose resolved permanent spell copy would not
/// authenticate as a target or an ability source after the import.
pub(crate) const R2_RESOLVED_COPY_DETAIL_V1: &str =
    "a resolved spell copy would not authenticate after the import";

pub(crate) const R2_CLEANUP_COLOR_HISTORY_DETAIL_V1: &str =
    "source color history would not authenticate before the cleanup discard";

/// Lead ruling 7 (a), R1 `same_name_batch`: the first (epoch, ending span
/// item, origin zone, twin) at which a live reference's object left a zone
/// in the same batch of V's transcript as another object of its name and
/// owner from the same zone. Every end of the referenced object counts, a
/// lapse (it left V's sight) as much as a split (lead ruling 11, R1): a
/// twin's departure counts either way. The scan starts at the span the
/// reference resolves to (Sol round 7: an older span ending at the same
/// generation is history the reference does not name); without one, every
/// end at or after the epoch. It stops after the first lapse: which later
/// spans belong to the referenced copy is not V's information there, and
/// R1b decides.
pub(crate) fn batch_twin_v1(
    state: &GameState,
    projection: &ProjectionV1,
    bounds: &[usize],
    decklists: [&[u16]; 2],
    object: ObjectId,
    generations: &[u32],
) -> Option<(u32, usize, Zone, ObjectId)> {
    let track = projection.objects.get(object.0 as usize)?;
    let o = state.objects.get(object);
    let name = card_name(own_card_v1(state, object));
    for &g in generations {
        let from_span = projection.span_of(object, g).map(|s| s.start_item);
        let ends = track
            .spans
            .iter()
            .filter(|s| from_span.is_none_or(|start| s.start_item >= start))
            .filter_map(|s| s.end.map(|end| (s, end)))
            .filter(|(_, e)| e.last_gen >= g);
        let mut lapsed = false;
        for (span, end) in ends {
            if lapsed {
                break;
            }
            lapsed = !end.split;
            let batch = projection.batch_of(bounds, end.item);
            // A card can leave the same zone twice with a hidden move in
            // between. If its owner has two copies, the viewer cannot tell
            // whether both departures were this card's. The reference can
            // name either departure. A public split alone doesn't break
            // tracking, and a decision separates the batches.
            if track.spans.iter().any(|other| {
                let Some(e) = other.end else {
                    return false;
                };
                if e.item == end.item
                    || e.from != end.from
                    || projection.batch_of(bounds, e.item) != batch
                {
                    return false;
                }
                let (earlier, later) = if e.item < end.item {
                    (other, span)
                } else {
                    (span, other)
                };
                projection
                    .lapse_after(object, earlier)
                    .is_some_and(|lost| lost.item < later.start_item)
            }) && decklists[o.owner.index()]
                .iter()
                .filter(|&&d| card_name(d) == name)
                .nth(1)
                .is_some()
            {
                return Some((g, end.item, end.from, object));
            }
            let twin = projection.objects.iter().enumerate().find(|(i, other)| {
                let id = ObjectId(*i as u32);
                let other_obj = state.objects.get(id);
                *i != object.0 as usize
                    && other_obj.owner == o.owner
                    && card_name(own_card_v1(state, id)) == name
                    && other.spans.iter().any(|s| {
                        s.end.is_some_and(|e| {
                            e.from == end.from
                                && projection.batch_of(bounds, e.item) == batch
                                && !(end.from == Zone::Stack
                                    && (ceased_copy(state, id, s)
                                        || copy_of_cast(state, object, span, id, s)
                                        || copy_of_cast(state, id, s, object, span)))
                        })
                    })
            });
            if let Some((i, _)) = twin {
                return Some((g, end.item, end.from, ObjectId(i as u32)));
            }
        }
    }
    None
}

/// Diagnostics only (the bridge's `W1_INFOSET_REFUSAL_LOG`, never on the
/// wire): every live reference to an object V does not track, with the
/// object's true card, owner, zone and generation, V's last span of it, and
/// the JSON paths of the state where the reference sits. Reads S freely; it
/// explains a refusal after the fact and feeds nothing back.
pub(crate) fn refusal_diagnostics_v1(input: &ExportInputV1<'_>) -> Value {
    let state = input.state;
    let projection = project_v1(state, input.journal, input.viewer);
    let tagged = tagged_value(state);
    let mut refs: Vec<(RefV1, &'static str)> = Vec::new();
    {
        let mut record = |r: RefV1, region: &'static str| refs.push((r, region));
        if collect_refs(state, &projection.kept_copies, &tagged, &mut record).is_err() {
            return json!({"error": "collect pass refused"});
        }
    }
    let pins = contract_pins(state);
    fn paths(v: &Value, tag: &str, at: String, out: &mut Vec<String>) {
        match v {
            Value::String(s) if s == tag => out.push(at),
            Value::Array(xs) => {
                for (i, x) in xs.iter().enumerate() {
                    paths(x, tag, format!("{at}[{i}]"), out);
                }
            }
            Value::Object(m) => {
                for (k, x) in m {
                    if k == tag {
                        out.push(format!("{at}.<key>"));
                    }
                    paths(x, tag, format!("{at}.{k}"), out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (r, region) in &refs {
        if *region != "live" || projection.tracked(r.object) || !seen.insert(r.object) {
            continue;
        }
        let o = state.objects.get(r.object);
        let tag = format!("{}{}", crate::ids::OBJECT_ID_TAG_PREFIX_V1, r.object.0);
        let mut at = Vec::new();
        paths(&tagged, &tag, "state".into(), &mut at);
        at.retain(|p| {
            !p.starts_with("state.engine.event_history") && !p.starts_with("state.objects")
        });
        at.truncate(12);
        let span = projection.last_span(r.object).map(|s| {
            json!({"start_item": s.start_item, "start_gen": s.start_gen,
                   "end": s.end.map(|e| json!({"item": e.item, "zone": format!("{:?}", e.zone),
                                               "last_gen": e.last_gen, "split": e.split}))})
        });
        out.push(json!({
            "object": r.object.0,
            "card": card_name(o.card_def),
            "owner": o.owner.0,
            "zone": format!("{:?}", o.zone),
            "generation": o.zone_change_count,
            "ref_generations": r.generations,
            "pinned": pins.contains(&r.object),
            "last_span": span,
            "paths": at,
        }));
    }
    // Lead ruling 9 (a): the items that hold paid-cost records, with their
    // kind, source card, effect and 43.5's verdict (log only).
    let holder = |where_: &str, i: usize, item: &crate::state::StackItem| {
        let effect = item
            .inline_effect
            .as_ref()
            .map(|e| format!("{e:?}").chars().take(240).collect::<String>());
        json!({
            "at": format!("{where_}[{i}]"),
            "kind": format!("{:?}", item.kind),
            "source_card": card_name(state.objects.get(item.source).card_def),
            "source_zone": format!("{:?}", state.objects.get(item.source).zone),
            "controller": item.controller.0,
            "inline_effect": effect,
            "granted": item.v4.granted_by.is_some(),
            "paid_cost_cards": item
                .v4
                .paid_cost_refs
                .iter()
                .map(|p| card_name(p.card_def))
                .collect::<Vec<_>>(),
            "unread_43_5": paid_costs_unread_v1(state, item),
        })
    };
    let mut holders: Vec<Value> = state
        .stack
        .iter()
        .enumerate()
        .filter(|(_, item)| !item.v4.paid_cost_refs.is_empty())
        .map(|(i, item)| holder("stack", i, item))
        .collect();
    if let Some(pending) = state.engine.pending_effect.as_ref() {
        if !pending.resolving_item.v4.paid_cost_refs.is_empty() {
            holders.push(holder("pending_effect", 0, &pending.resolving_item));
        }
    }
    // Amendment 43.9: the live references `same_name_batch` refuses, with
    // the object, its twin, the batch's ending item and the state paths
    // that hold the reference (log only).
    let bounds = projection.batch_bounds(input.marks);
    let mut batch_refs = Vec::new();
    for (r, region) in &refs {
        if *region != "live" {
            continue;
        }
        let Some((g, item, from, twin)) = batch_twin_v1(
            state,
            &projection,
            &bounds,
            input.decklists,
            r.object,
            &r.generations,
        ) else {
            continue;
        };
        let o = state.objects.get(r.object);
        let tag = format!("{}{}", crate::ids::OBJECT_ID_TAG_PREFIX_V1, r.object.0);
        let mut at = Vec::new();
        paths(&tagged, &tag, "state".into(), &mut at);
        at.retain(|p| {
            !p.starts_with("state.engine.event_history") && !p.starts_with("state.objects")
        });
        at.truncate(12);
        batch_refs.push(json!({
            "object": r.object.0,
            "card": card_name(o.card_def),
            "owner": o.owner.0,
            "zone": format!("{:?}", o.zone),
            "generation": o.zone_change_count,
            "ref_generations": r.generations,
            "epoch": g,
            "end_item": item,
            "from": format!("{from:?}"),
            "twin": twin.0,
            "twin_zone": format!("{:?}", state.objects.get(twin).zone),
            "tracked": projection.tracked(r.object),
            "paid_cost": r.paid_cost,
            "membership": r.membership,
            "turn_scoped": r.turn_scoped,
            "container": r.container.map(|(s, e)| format!("{} {:?}", s.0, e)),
            "paths": at,
        }));
    }
    json!({"viewer": input.viewer.0, "items": projection.items, "untracked_live_refs": out,
           "batch_refs": batch_refs,
           "paid_cost_holders": holders,
           "seam_refs": seam_refs_v1(input.state, input.viewer)})
}

/// Diagnostics only (the bridge's `W1_INFOSET_REFUSAL_LOG`, never on the
/// wire): the R2 handle-order collisions of 6.2 step 7 (`tracked_order`):
/// every group of tracked objects whose current spans start at the same
/// (stream item, V-presented position), with each object's card, owner,
/// zone, position in its zone list, generation, the record that starts the
/// span (an event's kind and the objects V identified in it, or no event:
/// a note or the event-less re-mint after the last record) and the state
/// paths that hold a reference to it. Reads S freely; feeds nothing back.
pub(crate) fn r2_order_diagnostics_v1(input: &ExportInputV1<'_>) -> Value {
    let state = input.state;
    let projection = project_v1(state, input.journal, input.viewer);
    let tagged = tagged_value(state);
    fn paths(v: &Value, tag: &str, at: String, out: &mut Vec<String>) {
        match v {
            Value::String(s) if s == tag => out.push(at),
            Value::Array(xs) => {
                for (i, x) in xs.iter().enumerate() {
                    paths(x, tag, format!("{at}[{i}]"), out);
                }
            }
            Value::Object(m) => {
                for (k, x) in m {
                    paths(x, tag, format!("{at}.{k}"), out);
                }
            }
            _ => {}
        }
    }
    let opp = input.viewer.opponent();
    let mut groups: BTreeMap<(usize, u32), Vec<ObjectId>> = BTreeMap::new();
    for (id, o) in state.objects.iter() {
        if !projection.tracked(id) || (o.owner == opp && o.zone == Zone::Hand) {
            continue;
        }
        let key = projection
            .current_span(id)
            .map_or((usize::MAX, u32::MAX), |s| (s.start_item, s.start_pos));
        groups.entry(key).or_default().push(id);
    }
    let position = |id: ObjectId| -> Option<usize> {
        let o = state.objects.get(id);
        let p = &state.players[o.owner.index()];
        match o.zone {
            Zone::Graveyard => p.graveyard.iter().position(|x| *x == id),
            Zone::Battlefield => p.battlefield.iter().position(|x| *x == id),
            Zone::Library => p.library.iter().position(|x| *x == id),
            Zone::Hand => p.hand.iter().position(|x| *x == id),
            Zone::Stack => state.stack.iter().position(|x| x.source == id),
            _ => None,
        }
    };
    let mut out = Vec::new();
    for ((item, pos), ids) in groups.into_iter().filter(|(_, ids)| ids.len() > 1) {
        let events: Vec<usize> = projection
            .event_items
            .iter()
            .enumerate()
            .filter(|(_, i)| **i == item)
            .map(|(e, _)| e)
            .collect();
        let records: Vec<Value> = events
            .iter()
            .map(|e| {
                let kind = state
                    .engine
                    .event_history
                    .get(*e)
                    .map(|ev| format!("{:?}", ev.kind_v1()));
                let observed: Vec<u32> = projection
                    .event_observed
                    .get(*e)
                    .map(|v| v.iter().map(|x| x.0).collect())
                    .unwrap_or_default();
                json!({"event": e, "kind": kind, "observed": observed})
            })
            .collect();
        let objects: Vec<Value> = ids
            .iter()
            .map(|id| {
                let o = state.objects.get(*id);
                let tag = format!("{}{}", crate::ids::OBJECT_ID_TAG_PREFIX_V1, id.0);
                let mut at = Vec::new();
                paths(&tagged, &tag, "state".into(), &mut at);
                at.retain(|p| {
                    !p.starts_with("state.engine.event_history")
                        && !p.starts_with("state.objects")
                        && !p.starts_with("state.observation_journal")
                });
                at.truncate(12);
                json!({"object": id.0, "card": card_name(o.card_def), "owner": o.owner.0,
                       "zone": format!("{:?}", o.zone), "zone_index": position(*id),
                       "generation": o.zone_change_count,
                       "span_start_gen": projection.current_span(*id).map(|s| s.start_gen),
                       "spans": projection.objects.get(id.0 as usize).map(|t| t.spans.len()),
                       "paths": at})
            })
            .collect();
        out.push(json!({"item": item, "position": (pos != u32::MAX).then_some(pos),
                        "items": projection.items, "turn_starts_after": projection.turn_starts.iter().filter(|t| **t <= item).count(),
                        "records": records, "objects": objects}));
    }
    json!({"viewer": input.viewer.0, "items": projection.items, "collisions": out})
}

/// Collect pass: every reference with its region.
fn collect_refs(
    state: &GameState,
    kept: &BTreeSet<ObjectId>,
    tagged: &Value,
    record: &mut dyn FnMut(RefV1, &'static str),
) -> Result<(), ExportErrorV1> {
    let mut copy = tagged.clone();
    let mut resolve = |r: RefV1| -> Result<ResolvedV1, ExportErrorV1> {
        let region = match r.class {
            ClassV1::Live => "live",
            ClassV1::Event(_) => "event",
            ClassV1::Record(_) => "record",
        };
        record(r, region);
        Ok(None)
    };
    let mut ts = |_t: u64| -> Option<u64> { None };
    rewrite_state(state, &mut copy, &mut resolve, &mut ts)?;
    // The arena's own references (attachments, links) are live.
    if let Some(items) = tagged["objects"]["items"].as_array() {
        let mut walker = WalkerV1 {
            resolve: &mut resolve,
            timestamp: &mut ts,
            slot: 0,
            check_pairs: true,
            self_object: None,
            item_self_paid: None,
            container: None,
            membership: false,
            turn_scoped: false,
            announcing: false,
            in_cast_origin_route: false,
            container_seq: None,
            // Apart from the state walk's items.
            seq_next: 1 << 30,
        };
        for (i, item) in items.iter().enumerate() {
            let mut item = item.clone();
            walker.self_object = Some(ObjectId(i as u32));
            if let Some(m) = item.as_object_mut() {
                m.remove("zone_change_count");
                // The creation record of a ceased copy that nothing live
                // names is the sole remaining reference to its parent, not
                // a live link between two departed Chain Lightning copies.
                if forgotten_copy(state, kept, ObjectId(i as u32)) {
                    m.remove("spell_copy_origin");
                }
                for (k, f) in m.iter_mut() {
                    // Amendment 43.8: an object's attachment list names
                    // objects in their current incarnation (every zone
                    // change clears it, `clear_object_relations`): like a
                    // zone's membership, it never crosses the hand seam.
                    walker.membership = k == "attachments";
                    let walked = walker.walk(f, ClassV1::Live, k);
                    walker.membership = false;
                    walked?;
                }
            }
        }
    }
    Ok(())
}

/// History-like records (6.9): references outside the current span become
/// tombstones instead of refusals.
const HISTORY_RECORDS_V1: &[&str] = &[
    "trigger_uses_v1",
    "creature_death_turn_v1",
    "creatures_attacked_turn_v1",
    "attack_declaration_turn_v1",
    "counter_lki_v1",
    "creature_stats_lki_v1",
];

/// Records of what a permanent was on the battlefield, inside state that is
/// otherwise live. They stay when it leaves, so they are history-like too.
/// So do the colors of mana spent on a Phyrexian Metamorph (it may copy a
/// sunburst artifact) and on Engineered Explosives or a copy of it, and the
/// manifested permanents, which stay listed if they were copied. A game
/// without a copy keeps those three live. Version 1 refuses a game with a
/// copy.
const COPY_RECORDS_V1: [(&str, &str); 5] = [
    ("/standard_v1/copied_card_defs", "copied_card_defs"),
    ("/eternal_v1/e7a/stage_hosts", "stage_hosts"),
    ("/eternal_v1/lurrus/colors_spent", "colors_spent"),
    ("/eternal_v1/s1b/explosives", "explosives"),
    ("/eternal_v1/e7a/manifested", "manifested"),
];

/// The field that holds the first copy on a permanent, if the game has one.
fn copy_record_field_v1(state: &GameState) -> Option<&'static str> {
    let mut copies = state.standard_v1.as_ref()?.saved_copy_printings_v1();
    let (_, aegis, _) = copies.next()?;
    Some(if aegis.is_some() {
        "aegis"
    } else {
        "copied_card_defs"
    })
}

/// Whether the viewer has lost sight of a card that has an equal one in its
/// owner's decklist. For some cards the game keeps an entry after they have
/// left, such as the name chosen for Pithing Needle, but replaces it when the
/// same card is played again. An export would then tell the viewer which of
/// the two cards was played. A basic land has no such entry, unless it has
/// been a copy. Then all lands of its name count, because a refusal for just
/// that one land would tell it apart from the others.
fn lost_equal_card_v1(
    state: &GameState,
    projection: &ProjectionV1,
    decklists: [&[u16]; 2],
) -> bool {
    use crate::card_def::{Supertype, CARD_DEFS};
    let saved = state.standard_v1.iter();
    let copies = saved.flat_map(|saved| saved.saved_copy_printings_v1());
    let were_copies: BTreeSet<&str> = copies
        .map(|(host, ..)| card_name(own_card_v1(state, host)))
        .collect();
    state.objects.iter().any(|(id, object)| {
        let spans = &projection.objects[id.0 as usize].spans;
        if !spans.iter().any(|s| s.end.is_some_and(|end| !end.split)) {
            return false;
        }
        let card = &CARD_DEFS[usize::from(own_card_v1(state, id))];
        if card.supertypes.contains(&Supertype::Basic) && !were_copies.contains(card.name) {
            return false;
        }
        let deck = decklists[object.owner.index()];
        let equal = deck.iter().filter(|&&other| card_name(other) == card.name);
        equal.count() > 1
    })
}

/// Fields rebuilt by the export instead of rewritten.
const REBUILT_V1: &[&str] = &["objects", "library_knowledge", "hand_knowledge"];

fn rewrite_state(
    state: &GameState,
    tagged: &mut Value,
    resolve: &mut dyn FnMut(RefV1) -> Result<ResolvedV1, ExportErrorV1>,
    ts: &mut dyn FnMut(u64) -> Option<u64>,
) -> Result<(), ExportErrorV1> {
    let copy_record = ClassV1::Record(copy_record_v1(tagged));
    let copied = copy_record_field_v1(state).is_some();
    let copies = COPY_RECORDS_V1
        .map(|(path, _)| tagged.pointer_mut(path).filter(|_| copied).map(Value::take));
    let map = tagged
        .as_object_mut()
        .ok_or_else(|| refuse(RefusalCodeV1::R2, "state shape"))?;
    let mut walker = WalkerV1 {
        resolve,
        timestamp: ts,
        slot: 0,
        check_pairs: true,
        self_object: None,
        item_self_paid: None,
        container: None,
        membership: false,
        turn_scoped: false,
        announcing: false,
        in_cast_origin_route: false,
        container_seq: None,
        seq_next: 0,
    };
    let mut record = 0usize;
    for (k, field) in map.iter_mut() {
        if REBUILT_V1.contains(&k.as_str()) {
            continue;
        }
        if k == "players" {
            // Hands and libraries are rebuilt from the slot layout.
            if let Some(players) = field.as_array_mut() {
                for p in players {
                    if let Some(pm) = p.as_object_mut() {
                        for (pk, pf) in pm.iter_mut() {
                            if pk == "hand" || pk == "library" {
                                continue;
                            }
                            walker.membership = pk == "battlefield" || pk == "graveyard";
                            let walked = walker.walk(pf, ClassV1::Live, pk);
                            walker.membership = false;
                            walked?;
                        }
                    }
                }
            }
            continue;
        }
        if k == "engine" {
            let Some(em) = field.as_object_mut() else {
                return Err(refuse(RefusalCodeV1::R2, "engine shape"));
            };
            for (ek, ef) in em.iter_mut() {
                if ek == "ordinary_cleanup_v1" {
                    // Like players[].hand, this exact-hand snapshot is rebuilt
                    // from the exported slots. Walking it would pin hidden
                    // cards and preserve the opponent's native hand order.
                    ef["hand"] = json!([]);
                }
                if ek == "event_history" {
                    if let Some(events) = ef.as_array_mut() {
                        for (e, event) in events.iter_mut().enumerate() {
                            walker.slot = 0;
                            walker.walk(event, ClassV1::Event(e), "event")?;
                        }
                    }
                } else if ek == "event_log" {
                    if let Some(events) = ef.as_array_mut() {
                        for event in events.iter_mut() {
                            walker.slot = 0;
                            walker.walk(event, ClassV1::Record(record), "event_log")?;
                            record += 1;
                        }
                    }
                } else {
                    // Amendment 43.8: the combat state names creatures in
                    // their current incarnation (leaving the battlefield
                    // removes a creature from combat, 506.4): membership.
                    // This turn's until-end-of-turn effects are bounded by
                    // the turn's start.
                    walker.membership = ek == "combat";
                    walker.turn_scoped = ek == "until_end_of_turn";
                    walker.announcing = ek == "pending_cast" || ek == "pending_activation";
                    let walked = walker.walk(ef, ClassV1::Live, ek);
                    walker.membership = false;
                    walker.turn_scoped = false;
                    walker.announcing = false;
                    walked?;
                }
            }
            continue;
        }
        if HISTORY_RECORDS_V1.contains(&k.as_str()) {
            walker.slot = 0;
            walker.walk(field, ClassV1::Record(record), k)?;
            record += 1;
            continue;
        }
        walker.membership = k == "exile" || k == "command";
        let walked = walker.walk(field, ClassV1::Live, k);
        walker.membership = false;
        walked?;
    }
    walker.slot = 0;
    for ((path, name), rows) in COPY_RECORDS_V1.into_iter().zip(copies) {
        if let (Some(at), Some(mut rows)) = (tagged.pointer_mut(path), rows) {
            walker.walk(&mut rows, copy_record, name)?;
            *at = rows;
        }
    }
    Ok(())
}

fn rewrite_timestamps(value: &mut Value, rank: &BTreeMap<u64, u64>) -> Result<(), ExportErrorV1> {
    let mut resolve = |_r: RefV1| -> Result<ResolvedV1, ExportErrorV1> { Ok(None) };
    let mut missing = None;
    let mut ts = |t: u64| -> Option<u64> {
        let r = rank.get(&t).copied();
        if r.is_none() {
            missing = Some(t);
        }
        r
    };
    let mut walker = WalkerV1 {
        resolve: &mut resolve,
        timestamp: &mut ts,
        slot: 0,
        check_pairs: false,
        self_object: None,
        item_self_paid: None,
        container: None,
        membership: false,
        turn_scoped: false,
        announcing: false,
        in_cast_origin_route: false,
        container_seq: None,
        seq_next: 0,
    };
    if let Some(map) = value.as_object_mut() {
        for (k, f) in map.iter_mut() {
            if k == "engine" {
                if let Some(em) = f.as_object_mut() {
                    for (ek, ef) in em.iter_mut() {
                        if ek != "next_effect_timestamp" {
                            walker.walk(ef, ClassV1::Live, ek)?;
                        }
                    }
                }
                continue;
            }
            walker.walk(f, ClassV1::Live, k)?;
        }
    }
    if let Some(t) = missing {
        return Err(refuse(
            RefusalCodeV1::R2,
            format!("timestamp {t} has no rank"),
        ));
    }
    Ok(())
}

/// 6.8's static assertions on the canonical state. The stand-ins in `counted`
/// take a card's place in its departure too, and count that one move.
fn static_assertions(
    state: &GameState,
    handles: &[HandleV1],
    v: PlayerId,
    counted: &BTreeSet<u32>,
) -> Result<(), ExportErrorV1> {
    let fail = |d: &str| Err(refuse(RefusalCodeV1::R2, format!("static assertion: {d}")));
    let opp = v.opponent();
    if state.objects.len() != handles.len() {
        return fail("one handle per object");
    }
    if !state.hand_knowledge[opp.index()].iter().all(Vec::is_empty)
        || !state.library_knowledge[opp.index()]
            .iter()
            .all(Vec::is_empty)
    {
        return fail("opponent-observer rows are empty");
    }
    for k in &state.hand_knowledge[v.index()][opp.index()] {
        match handles.get(k.object.0 as usize) {
            Some(HandleV1::C { .. })
            | Some(HandleV1::U {
                known_name: true, ..
            }) => {}
            _ => return fail("a hand row binds a known object or a known_name occupant"),
        }
    }
    for (id, o) in state.objects.iter() {
        match &handles[id.0 as usize] {
            HandleV1::H { .. } => {
                let count = u32::from(counted.contains(&id.0));
                if o.zone_change_count != count || o.zone != Zone::Command {
                    return fail("tombstones are generation 0 in no zone");
                }
            }
            HandleV1::U { pinned: false, .. } => {
                if o.zone_change_count != 1 {
                    return fail("unreferenced and synthetic occupants are generation 1");
                }
            }
            _ => {}
        }
        if !is_public(o.zone) && matches!(handles[id.0 as usize], HandleV1::H { .. }) {
            return fail("tombstone in a hidden zone");
        }
    }
    Ok(())
}

/// SHA-256 of the canonical bytes, from handle labels (the payload's form).
pub(crate) fn canonical_digest_v1(state: &GameState, labels: &[String]) -> String {
    format!(
        "{:x}",
        Sha256::digest(canonical_bytes_from_labels(state, labels))
    )
}

/// The payload bytes: schema, handle labels and the canonical state.
fn canonical_bytes(state: &GameState, handles: &[HandleV1]) -> Vec<u8> {
    let labels: Vec<String> = handles.iter().map(HandleV1::label).collect();
    canonical_bytes_from_labels(state, &labels)
}

fn canonical_bytes_from_labels(state: &GameState, labels: &[String]) -> Vec<u8> {
    canonical_bytes_with_schema(state, labels, INFOSET_SCHEMA_V1)
}

pub(crate) fn canonical_digest_with_schema(
    state: &GameState,
    labels: &[String],
    schema: &str,
) -> String {
    format!(
        "{:x}",
        Sha256::digest(canonical_bytes_with_schema(state, labels, schema))
    )
}

fn canonical_bytes_with_schema(state: &GameState, labels: &[String], schema: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(schema.as_bytes());
    bytes.push(b'\n');
    bytes.extend_from_slice(&serde_json::to_vec(&labels).expect("labels serialize"));
    bytes.push(b'\n');
    bytes.extend_from_slice(&serde_json::to_vec(state).expect("state serializes"));
    bytes
}

/// Mutant L12: v6's allocator, in which tracked cards and pins count.
fn allocate_counting_arrivals(
    projection: &ProjectionV1,
    state: &GameState,
    opp_hand_tracked: &[ObjectId],
    known: &[u16],
    pool5: &NamesV1,
    slots: usize,
) -> Result<Vec<u16>, AllocationErrorV1> {
    let h0: Vec<u16> = opp_hand_tracked
        .iter()
        .map(|id| state.objects.get(*id).card_def)
        .chain(known.iter().copied())
        .collect();
    let mut placed: Vec<u16> = Vec::new();
    let mut pool = pool5.clone();
    for node in projection.survivors.nodes() {
        let mut have = multiset(h0.iter().chain(&placed).copied());
        let inter = |have: &NamesV1| -> i64 {
            node.k
                .iter()
                .map(|(n, c)| i64::from((*c).min(have.get(n).copied().unwrap_or(0))))
                .sum()
        };
        while node.m - inter(&have) > 0 {
            let pick = node
                .k
                .keys()
                .copied()
                .filter(|n| pool.get(n).copied().unwrap_or(0) > 0)
                .min_by_key(|n| name_key(*n))
                .ok_or(AllocationErrorV1::Unfillable)?;
            if placed.len() >= slots {
                return Err(AllocationErrorV1::Unfillable);
            }
            *pool.get_mut(&pick).expect("present") -= 1;
            placed.push(pick);
            *have.entry(pick).or_default() += 1;
        }
    }
    Ok(placed)
}

/// Diagnostics (amendment 43.8; tests and the refusal log, never the
/// payload): the live references to opponent
/// objects that cross the hand seam, with their creation bound, the seam
/// events of their name and the JSON paths that hold their object.
pub(crate) fn seam_refs_v1(state: &GameState, viewer: PlayerId) -> Vec<String> {
    let projection = project_v1(state, state.observation_journal.notes(), viewer);
    let tagged = tagged_value(state);
    let mut refs: Vec<(RefV1, &'static str)> = Vec::new();
    {
        let mut record = |r: RefV1, region: &'static str| refs.push((r, region));
        if collect_refs(state, &projection.kept_copies, &tagged, &mut record).is_err() {
            return vec!["collect refused".into()];
        }
    }
    fn paths(v: &Value, tag: &str, at: String, out: &mut Vec<String>) {
        match v {
            Value::String(s) if s == tag => out.push(at),
            Value::Array(xs) => {
                for (i, x) in xs.iter().enumerate() {
                    paths(x, tag, format!("{at}[{i}]"), out);
                }
            }
            Value::Object(m) => {
                for (k, x) in m {
                    paths(x, tag, format!("{at}.{k}"), out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    let opp = viewer.opponent();
    // Amendment 43.10: the test that refused, from the export's own
    // function, first; then the references the seam test reads (the
    // same-item companion exemption applied).
    let hand = same_name_hand_v1(state, &projection, &refs, opp);
    let first = match (hand.seam, hand.reveal.first()) {
        (Some(r), _) => Some(("seam", r)),
        (None, Some(r)) => Some(("reveal", *r)),
        (None, None) => None,
    };
    if let Some((branch, r)) = first {
        out.push(format!(
            "refused by {branch}: object {} {} gens {:?} paid {} container {:?}",
            r.object.0,
            card_name(own_card_v1(state, r.object)),
            r.generations,
            r.paid_cost,
            r.container,
        ));
    }
    for (r, region) in &refs {
        if *region != "live" || state.objects.get(r.object).owner != opp {
            continue;
        }
        if companion_exempt_v1(&projection, &refs, r) {
            continue;
        }
        let Some(b) = seam_bound_v1(&projection, r) else {
            continue;
        };
        let name = card_name(own_card_v1(state, r.object));
        let seams: Vec<usize> = projection
            .seams
            .iter()
            .filter(|(_, d)| card_name(*d) == name)
            .map(|(i, _)| *i)
            .collect();
        let tag = format!("{}{}", crate::ids::OBJECT_ID_TAG_PREFIX_V1, r.object.0);
        let mut at = Vec::new();
        paths(&tagged, &tag, "state".into(), &mut at);
        at.retain(|p| !p.starts_with("state.engine.event_history"));
        at.truncate(12);
        out.push(format!(
            "object {} {name} gens {:?} bound {b} seams {seams:?} refuses {} receipt {} paid {} container {:?} paths {at:?}",
            r.object.0,
            r.generations,
            seams.iter().any(|i| *i > b),
            r.cast_receipt,
            r.paid_cost,
            r.container,
        ));
    }
    out
}
