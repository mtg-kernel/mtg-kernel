//! The field-by-field rewrite of a serialized state (W1 design 6.5, 6.8).
//!
//! The state is serialized with object ids tagged ([`ObjectIdTaggingV1`]),
//! so every object reference is found by value. Generations are paired with
//! their object by field name; timestamps are found by field name, or in
//! [`TIMESTAMP_FIELDS_V1`] if the name doesn't say so. Any generation-like or
//! timestamp-like field this module cannot classify is a refusal (R2): the
//! schema fails closed instead of exporting a value with no map entry.

use super::{ExportErrorV1, RefusalCodeV1};
use crate::ids::{ObjectId, ObjectIdTaggingV1, OBJECT_ID_TAG_PREFIX_V1};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// Where a reference sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClassV1 {
    /// Live state: contracts, bindings, attachments, pending items, zones.
    Live,
    /// Event `e` of the committed event history.
    Event(usize),
    /// A history-like record (LKI vectors, turn trackers, trigger uses, the
    /// transient event log). `r` numbers the record's top-level entries.
    Record(usize),
}

/// One object reference found in the state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RefV1 {
    pub class: ClassV1,
    /// Reference slot within its event or record (traversal order).
    pub slot: u32,
    pub object: ObjectId,
    /// Every epoch of the object the record stores beside it (a cast
    /// receipt stores its origin and stack epochs), in field order.
    pub generations: Vec<u32>,
    /// The `object` of a paid-cost record (`paid_cost_refs`), amendment
    /// 43.5.
    pub paid_cost: bool,
    /// Temporary V4 marker for this exact unread public receipt occurrence.
    pub detached_paid_v4: Option<usize>,
    /// Amendment 43.7 (Sol round 8, finding 2): the epochs come from a
    /// `spell_cast_origin` record paired with the object it describes (the
    /// arena object's own field, or the source contract that names it): the
    /// object's own cast receipt.
    pub cast_receipt: bool,
    /// Amendment 43.7 (Sol round 9): the reference sits inside a stack item
    /// (or a resolving item) that its source activated from the opponent's
    /// hand at the given epoch and paid with itself (cycling, channel): the
    /// item's (source, hand epoch). Its references to that epoch are the
    /// item's own receipt of the departure.
    pub item_self_paid: Option<(ObjectId, u32)>,
    /// Amendment 43.8: the stack item the reference sits in, if any: its
    /// source and the source's epoch the item records (its ability source
    /// contract), for the creation bound of a reference with no epoch.
    pub container: Option<(ObjectId, Option<u32>)>,
    /// Which stack item, pending trigger or pending resolution of the walk
    /// the reference sits in (its walk order): two references share it only
    /// inside the same item (Sol code review 1 on 43.8, finding 2: distinct
    /// triggers of one source share `container`).
    pub container_seq: Option<u32>,
    /// Amendment 43.8 (Sol design review 2): the reference is a zone's
    /// membership list (a player's battlefield or graveyard, the exile or
    /// command zone) or a list the engine clears at every zone change of the
    /// object (an attachment list, the combat state): it names the current
    /// incarnation, so tracking decides it, never the seam predicate.
    pub membership: bool,
    /// Amendment 43.8: the reference sits in this turn's until-end-of-turn
    /// effects, which the turn's start bounds.
    pub turn_scoped: bool,
    /// Amendment 43.8: the reference sits in the cast or activation being
    /// announced (`pending_cast`, `pending_activation`): made during the
    /// announcement, which no hand seam other than its own costs follows.
    pub announcing: bool,
    /// Amendment 43.8: an entry of a stack item's `discarded` list, written
    /// by the discard that paid the item's cost (the copy that moved, in
    /// V's sight, to the graveyard).
    pub discarded: bool,
}

pub(super) const DETACHED_PAID_V4: &str = "__infoset_detached_paid_v4";

/// Temporary key in a record that holds an object's generation but not the
/// object. Its value is that object. The walk removes the key.
pub(super) const OWN_OBJECT: &str = "__infoset_own_object";

/// What a reference becomes: the new id and the new epochs, in the order
/// given. `None` leaves it unchanged (collect pass).
pub(crate) type ResolvedV1 = Option<(u32, Vec<u32>)>;

pub(crate) fn tagged_value<T: serde::Serialize>(value: &T) -> Value {
    let _tagging = ObjectIdTaggingV1::begin();
    serde_json::to_value(value).expect("engine state serializes")
}

pub(crate) fn parse_tag(value: &Value) -> Option<ObjectId> {
    value
        .as_str()
        .and_then(|s| s.strip_prefix(OBJECT_ID_TAG_PREFIX_V1))
        .and_then(|n| n.parse().ok())
        .map(ObjectId)
}

fn parse_tag_str(s: &str) -> Option<ObjectId> {
    s.strip_prefix(OBJECT_ID_TAG_PREFIX_V1)
        .and_then(|n| n.parse().ok())
        .map(ObjectId)
}

/// Field names that hold an object generation.
pub(crate) fn is_generation_key(key: &str) -> bool {
    key.contains("zone_change") || key == "generation" || key.ends_with("_generation")
}

/// Field names that hold an effect timestamp.
pub(crate) fn is_timestamp_key(key: &str) -> bool {
    key.contains("timestamp")
}

/// Where a field of [`TIMESTAMP_FIELDS_V1`] holds its timestamps.
#[derive(Clone, Copy, Debug)]
pub(crate) enum StampsV1 {
    /// The field is a timestamp.
    Value,
    /// A tuple of so many entries. The last one is the timestamp.
    Last(usize),
    /// A list of such tuples.
    Rows(usize),
    /// A list of slots. Each one is empty or a timestamp.
    Slots,
}

/// Fields that hold a timestamp under a name that doesn't say so: the field
/// their holder is saved in, their own name, and the place of the timestamp.
/// The holder counts, because names like `color` mean something else in other
/// places. `issue1711_a_new_saved_number_is_sorted_into_a_list` fails if a
/// field is missing here.
pub(crate) const TIMESTAMP_FIELDS_V1: &[(&str, &str, StampsV1)] = &[
    ("v4", "temporary_base_pt_v1", StampsV1::Last(3)),
    ("creature_upgrade", "temporary_creature", StampsV1::Last(3)),
    ("creature_upgrade", "creature_types", StampsV1::Last(2)),
    ("creature_upgrade", "base_stats", StampsV1::Last(3)),
    ("creature_upgrade", "color", StampsV1::Last(2)),
    ("creature_upgrade", "keyword_grants", StampsV1::Rows(2)),
    ("creature_upgrade", "keyword_losses", StampsV1::Rows(2)),
    ("creature_upgrade", "combat_impulse", StampsV1::Value),
    ("e5a", "elks", StampsV1::Rows(2)),
    ("e7a", "dress_downs", StampsV1::Rows(2)),
    ("e8a", "harbingers", StampsV1::Rows(2)),
    ("e9a", "moons", StampsV1::Rows(2)),
    ("p1b", "opalescences", StampsV1::Rows(2)),
    ("p2c", "life_lands", StampsV1::Rows(3)),
    ("p3f", "skirges", StampsV1::Rows(2)),
    ("s1e", "hasty_spells", StampsV1::Rows(3)),
    ("s1e", "hasty_permanents", StampsV1::Rows(3)),
    ("s1g", "spirits", StampsV1::Rows(2)),
    ("c9b", "crewed_after_reconfig", StampsV1::Rows(2)),
    ("c9b", "karn_after_reconfig", StampsV1::Rows(3)),
    ("c9b", "robots_after_reconfig", StampsV1::Rows(2)),
    ("c9c", "nissa_emblems", StampsV1::Slots),
    ("c9c", "breach_haste", StampsV1::Rows(2)),
    ("popular_w07", "suppressed", StampsV1::Rows(3)),
];

/// Fingerprints the export recomputes after renumbering
/// (`effect::refresh_binding_fingerprints_v1`) or that bind no object.
const FINGERPRINTS_V1: &[&str] = &[
    "stage_fingerprint",
    "progress_fingerprint",
    "filter_fingerprint",
];

/// Fields whose value is a `(value, timestamp)` pair.
const TIMESTAMP_PAIRS_V1: &[&str] = &["added_subtype_v1"];

/// The generation in a tuple of the copy records, by name and by position:
/// `aegis` and `host` hold `(object, generation)`, and `copied_card_defs`
/// holds `(object, generation, card)`. Every other tuple of an object and
/// numbers has no meaning here, so the walk refuses it.
fn tuple_generation(parent: &str, items: &[Value]) -> Option<u32> {
    let (object, generation) = match (parent, items) {
        ("aegis" | "host", [object, generation]) => (object, generation),
        ("copied_card_defs", [object, generation, card]) if card.is_u64() => (object, generation),
        _ => return None,
    };
    parse_tag(object)?;
    u32::try_from(generation.as_u64()?).ok()
}

pub(crate) fn generation_partner(id_key: &str, map: &Map<String, Value>) -> Option<String> {
    let stem = id_key.strip_suffix("_id").unwrap_or(id_key);
    [
        format!("{id_key}_zone_change_count"),
        format!("{id_key}_zone_change_generation"),
        format!("{id_key}_generation"),
        format!("{stem}_zone_change_count"),
        format!("{stem}_zone_change_generation"),
        format!("{stem}_generation"),
    ]
    .into_iter()
    .find(|candidate| map.contains_key(candidate))
}

/// Walks `value`, calling `resolve` on every object reference; resolved
/// references are written back.
pub(crate) struct WalkerV1<'a> {
    pub resolve: &'a mut dyn FnMut(RefV1) -> Result<ResolvedV1, ExportErrorV1>,
    /// Called for every timestamp value; returns its replacement (or None).
    pub timestamp: &'a mut dyn FnMut(u64) -> Option<u64>,
    pub slot: u32,
    /// Whether generation fields must pair with a tagged object (off for
    /// passes over an already rewritten state).
    pub check_pairs: bool,
    /// Inside an arena object: generation fields in a map that names no
    /// object are epochs of this object itself (`spell_cast_origin`).
    pub self_object: Option<ObjectId>,
    /// The enclosing self-paid hand activation, if any (see
    /// [`RefV1::item_self_paid`]).
    pub item_self_paid: Option<(ObjectId, u32)>,
    /// The enclosing stack item, if any (see [`RefV1::container`]).
    pub container: Option<(ObjectId, Option<u32>)>,
    /// The enclosing item's walk order (see [`RefV1::container_seq`]).
    pub container_seq: Option<u32>,
    /// The next item's walk order.
    pub seq_next: u32,
    /// Walking a zone's membership list (see [`RefV1::membership`]).
    pub membership: bool,
    /// Walking this turn's until-end-of-turn effects (see [`RefV1::turn_scoped`]).
    pub turn_scoped: bool,
    /// Walking an announcement (see [`RefV1::announcing`]).
    pub announcing: bool,
    /// Walking the `route` of a `spell_cast_origin` record.
    pub in_cast_origin_route: bool,
}

/// A stack item whose source activated it from the hand at epoch g and paid
/// a cost with itself: (source, g).
fn self_paid_from_hand(map: &Map<String, Value>) -> Option<(ObjectId, u32)> {
    let source = parse_tag(map.get("source")?)?;
    let v4 = map.get("v4")?.as_object()?;
    let contract = v4.get("ability_source_contract")?.as_object()?;
    if parse_tag(contract.get("source")?)? != source || contract.get("zone")?.as_str()? != "Hand" {
        return None;
    }
    let g = u32::try_from(contract.get("zone_change_count")?.as_u64()?).ok()?;
    let paid = v4.get("paid_cost_refs")?.as_array()?;
    paid.iter()
        .any(|p| p.get("object").and_then(parse_tag) == Some(source))
        .then_some((source, g))
}

/// A stack item (`state::StackItem`) or a pending trigger
/// (`trigger::PendingTrigger`): its source and the source epoch its ability
/// source contract records, when the contract names that source.
fn stack_item_container(map: &Map<String, Value>) -> Option<(ObjectId, Option<u32>)> {
    let item = map.contains_key("is_copy") && map.contains_key("targets");
    let trigger = map.contains_key("source_contract") && map.contains_key("target_spec");
    if !(item || trigger) {
        return None;
    }
    let source = parse_tag(map.get("source")?)?;
    let contract = if item {
        map.get("v4").and_then(|v| v.get("ability_source_contract"))
    } else {
        map.get("source_contract")
    };
    let g = contract
        .and_then(|c| c.as_object())
        .filter(|c| c.get("source").and_then(parse_tag) == Some(source))
        .and_then(|c| c.get("zone_change_count"))
        .and_then(|g| g.as_u64())
        .and_then(|g| u32::try_from(g).ok());
    Some((source, g))
}

fn r2(detail: String) -> ExportErrorV1 {
    ExportErrorV1::refuse(RefusalCodeV1::R2, detail)
}

impl WalkerV1<'_> {
    pub(crate) fn walk(
        &mut self,
        value: &mut Value,
        class: ClassV1,
        parent: &str,
    ) -> Result<(), ExportErrorV1> {
        match value {
            Value::Object(map) => self.walk_map(map, class, parent),
            Value::Array(items) => {
                let tagged = items.iter().filter(|x| parse_tag(x).is_some()).count();
                let numbers = items.iter().filter(|x| x.is_u64() || x.is_i64()).count();
                let mut generation = None;
                if tagged > 0 && numbers > 0 {
                    generation = tuple_generation(parent, items);
                    if generation.is_none() {
                        return Err(r2(format!(
                            "an unregistered tuple holds an object and numbers under `{parent}`"
                        )));
                    }
                }
                if TIMESTAMP_PAIRS_V1.contains(&parent) && items.len() == 2 {
                    if let Some(t) = items[1].as_u64() {
                        if let Some(new) = (self.timestamp)(t) {
                            items[1] = Value::from(new);
                        }
                    }
                    return self.walk(&mut items[0], class, parent);
                }
                let mut new_generation = None;
                for item in items.iter_mut() {
                    if let Some(object) = parse_tag(item) {
                        let r = RefV1 {
                            class,
                            slot: self.next_slot(),
                            object,
                            generations: generation.into_iter().collect(),
                            paid_cost: false,
                            detached_paid_v4: None,
                            cast_receipt: false,
                            item_self_paid: self.item_self_paid,
                            container: self.container,
                            container_seq: self.container_seq,
                            membership: self.membership,
                            turn_scoped: self.turn_scoped,
                            announcing: self.announcing,
                            discarded: parent == "discarded",
                        };
                        if let Some((id, generations)) = (self.resolve)(r)? {
                            *item = Value::from(id);
                            new_generation = generations.first().copied();
                        }
                    } else {
                        self.walk(item, class, parent)?;
                    }
                }
                if let Some(generation) = new_generation {
                    items[1] = Value::from(generation);
                }
                Ok(())
            }
            Value::String(s) if s.starts_with(OBJECT_ID_TAG_PREFIX_V1) => {
                // A bare id at the top of a walk (callers walk fields).
                let object = parse_tag(value).ok_or_else(|| r2("malformed tag".into()))?;
                let r = RefV1 {
                    class,
                    slot: self.next_slot(),
                    object,
                    generations: Vec::new(),
                    paid_cost: false,
                    detached_paid_v4: None,
                    cast_receipt: false,
                    item_self_paid: self.item_self_paid,
                    container: self.container,
                    container_seq: self.container_seq,
                    membership: self.membership,
                    turn_scoped: self.turn_scoped,
                    announcing: self.announcing,
                    discarded: false,
                };
                if let Some((id, _)) = (self.resolve)(r)? {
                    *value = Value::from(id);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Replaces the timestamps of the field `key`, which holds them as `stamps`
    /// says. Any other shape refuses.
    fn replace_timestamps(
        &mut self,
        value: &mut Value,
        stamps: StampsV1,
        key: &str,
    ) -> Result<(), ExportErrorV1> {
        let wrong = || r2(format!("timestamp field `{key}` has an unexpected shape"));
        let mut found: Vec<&mut Value> = Vec::new();
        match (stamps, value) {
            (StampsV1::Value | StampsV1::Last(_), Value::Null) => {}
            (StampsV1::Value, stamp) => found.push(stamp),
            (StampsV1::Last(length), Value::Array(tuple)) => {
                if tuple.len() != length {
                    return Err(wrong());
                }
                found.extend(tuple.last_mut());
            }
            (StampsV1::Rows(length), Value::Array(rows)) => {
                for row in rows {
                    match row {
                        Value::Array(row) if row.len() == length => found.extend(row.last_mut()),
                        _ => return Err(wrong()),
                    }
                }
            }
            (StampsV1::Slots, Value::Array(slots)) => {
                found.extend(slots.iter_mut().filter(|slot| !slot.is_null()));
            }
            _ => return Err(wrong()),
        }
        for stamp in found {
            let old = stamp.as_u64().ok_or_else(wrong)?;
            if let Some(new) = (self.timestamp)(old) {
                *stamp = Value::from(new);
            }
        }
        Ok(())
    }

    fn next_slot(&mut self) -> u32 {
        let s = self.slot;
        self.slot += 1;
        s
    }

    fn walk_map(
        &mut self,
        map: &mut Map<String, Value>,
        class: ClassV1,
        parent: &str,
    ) -> Result<(), ExportErrorV1> {
        let inherited = self.self_object;
        if let Some(own) = map.remove(OWN_OBJECT) {
            self.self_object = parse_tag(&own);
        }
        let enclosing = (self.item_self_paid, self.container, self.container_seq);
        if let Some(item) = self_paid_from_hand(map) {
            self.item_self_paid = Some(item);
        }
        // A stack item or pending trigger, or a pending resolution
        // (`EffectContinuation`): everything in it belongs to the item.
        let c = stack_item_container(map).or_else(|| {
            map.get("resolving_item")
                .and_then(|v| v.as_object())
                .and_then(stack_item_container)
        });
        if let Some(c) = c {
            self.container = Some(c);
            self.container_seq = Some(self.seq_next);
            self.seq_next += 1;
        }
        let walked = self.walk_map_inner(map, class, parent);
        (self.item_self_paid, self.container, self.container_seq) = enclosing;
        self.self_object = inherited;
        walked
    }

    fn walk_map_inner(
        &mut self,
        map: &mut Map<String, Value>,
        class: ClassV1,
        parent: &str,
    ) -> Result<(), ExportErrorV1> {
        let detached_paid_v4 = if parent == "paid_cost_refs" {
            map.remove(DETACHED_PAID_V4)
                .and_then(|value| value.as_u64().and_then(|id| usize::try_from(id).ok()))
        } else {
            None
        };
        // Object-valued fields and their paired generations.
        let id_keys: Vec<String> = map
            .iter()
            .filter(|(_, v)| parse_tag(v).is_some())
            .map(|(k, _)| k.clone())
            .collect();
        let gen_keys: Vec<String> = map
            .iter()
            .filter(|(k, v)| {
                is_generation_key(k) && !v.is_null() && !v.is_object() && !v.is_array()
            })
            .map(|(k, _)| k.clone())
            .collect();
        // (id key or None for the containing object, the object, its
        // generation keys).
        let mut pairs: Vec<(Option<String>, ObjectId, Vec<String>)> = Vec::new();
        let mut claimed: Vec<String> = Vec::new();
        for k in &id_keys {
            let g = generation_partner(k, map).filter(|g| gen_keys.contains(g));
            if let Some(g) = &g {
                claimed.push(g.clone());
            }
            let object = parse_tag(&map[k]).expect("filtered");
            pairs.push((Some(k.clone()), object, g.into_iter().collect()));
        }
        let unclaimed: Vec<String> = gen_keys
            .iter()
            .filter(|g| !claimed.contains(g))
            .cloned()
            .collect();
        if !unclaimed.is_empty() && self.check_pairs {
            let unpaired: Vec<usize> = (0..pairs.len())
                .filter(|&i| pairs[i].2.is_empty())
                .collect();
            if pairs.len() == 1 {
                // One object: every epoch field in the record is its own.
                pairs[0].2.extend(unclaimed);
            } else if unclaimed.len() == 1 && unpaired.len() == 1 {
                pairs[unpaired[0]].2 = unclaimed;
            } else if let (true, Some(own)) = (pairs.is_empty(), self.self_object) {
                pairs.push((None, own, unclaimed));
            } else {
                return Err(r2(format!(
                    "generation field `{}` under `{parent}` pairs with no object",
                    unclaimed.join(",")
                )));
            }
        }
        // A record naming exactly one object owns the epochs of nested
        // records that name none (a source contract's `spell_cast_origin`).
        let single = match pairs.as_slice() {
            [(Some(_), object, _)] => Some(*object),
            _ => None,
        };
        // These routes record the spell's permission generation in a map
        // inside the cast origin. It belongs to the same cast as the origin.
        let cast_receipt = parent == "spell_cast_origin"
            || (self.in_cast_origin_route
                && matches!(
                    parent,
                    "ExilePermission"
                        | "ExileFreePermission"
                        | "GraveyardPermissionV1"
                        | "LibraryPermissionV1"
                ));
        for (k, object, gens) in pairs {
            let mut generations = gens
                .iter()
                .map(|g| {
                    map[g]
                        .as_u64()
                        .and_then(|x| u32::try_from(x).ok())
                        .ok_or_else(|| r2(format!("generation `{g}` is not a u32")))
                })
                .collect::<Result<Vec<u32>, _>>()?;
            // The retarget prompt names the freshly allocated copy, whose
            // generation is implicit in expected_spell_copy_source_object.
            // There is no serialized field to rewrite for this epoch.
            if parent == "pending_spell_copy" && k.as_deref() == Some("copy_source") {
                generations.push(0);
            }
            let paid_cost = parent == "paid_cost_refs" && k.as_deref() == Some("object");
            let r = RefV1 {
                class,
                slot: self.next_slot(),
                object,
                generations,
                paid_cost,
                detached_paid_v4: if paid_cost { detached_paid_v4 } else { None },
                cast_receipt: cast_receipt && k.is_none(),
                item_self_paid: self.item_self_paid,
                container: self.container,
                container_seq: self.container_seq,
                membership: self.membership,
                turn_scoped: self.turn_scoped,
                announcing: self.announcing,
                discarded: false,
            };
            if let Some((id, new_gens)) = (self.resolve)(r)? {
                if let Some(k) = k {
                    map.insert(k, Value::from(id));
                }
                for (g, new_gen) in gens.into_iter().zip(new_gens) {
                    map.insert(g, Value::from(new_gen));
                }
            }
        }
        // Object-keyed maps (planeswalkers' loyalty, a copy choice's values).
        // Each value is walked here and nowhere else: a resolved id is a plain
        // number, which a second walk could not pair with its generation.
        let mut keyed: BTreeSet<String> = BTreeSet::new();
        let tagged_keys: Vec<String> = map
            .keys()
            .filter(|k| parse_tag_str(k).is_some())
            .cloned()
            .collect();
        for k in tagged_keys {
            let object = parse_tag_str(&k).expect("filtered");
            // A loyalty entry links its planeswalker with the generation. The
            // key names that same permanent, not a card that was in a hand.
            let link = &map[&k]["permanent"];
            let generation = (parse_tag(&link["object"]) == Some(object))
                .then(|| link["zone_change_count"].as_u64())
                .flatten()
                .and_then(|g| u32::try_from(g).ok());
            let r = RefV1 {
                class,
                slot: self.next_slot(),
                object,
                generations: generation.into_iter().collect(),
                paid_cost: false,
                detached_paid_v4: None,
                cast_receipt: false,
                item_self_paid: self.item_self_paid,
                container: self.container,
                container_seq: self.container_seq,
                membership: self.membership,
                turn_scoped: self.turn_scoped,
                announcing: self.announcing,
                discarded: false,
            };
            let mut inner = map.remove(&k).expect("present");
            self.walk(&mut inner, class, parent)?;
            let k = (self.resolve)(r)?.map_or(k, |(id, _)| id.to_string());
            map.insert(k.clone(), inner);
            keyed.insert(k);
        }
        // Timestamps and nested values.
        let keys: Vec<String> = map
            .keys()
            .filter(|k| !keyed.contains(*k))
            .cloned()
            .collect();
        for k in keys {
            let v = map.get_mut(&k).expect("present");
            if parse_tag(v).is_some() || (v.is_number() && is_generation_key(&k)) {
                continue;
            }
            if k.contains("fingerprint")
                && !FINGERPRINTS_V1.contains(&k.as_str())
                && self.check_pairs
            {
                // A commitment the export does not recompute could carry
                // native ids: fail closed.
                return Err(r2(format!(
                    "unrecomputed fingerprint `{k}` under `{parent}`"
                )));
            }
            if is_timestamp_key(&k) && !TIMESTAMP_PAIRS_V1.contains(&k.as_str()) {
                match v {
                    Value::Null => {}
                    Value::Number(n) => {
                        let t = n
                            .as_u64()
                            .ok_or_else(|| r2(format!("timestamp `{k}` is not a u64")))?;
                        if let Some(new) = (self.timestamp)(t) {
                            *v = Value::from(new);
                        }
                    }
                    _ => {
                        return Err(r2(format!("timestamp field `{k}` has an unexpected shape")));
                    }
                }
                continue;
            }
            let field = TIMESTAMP_FIELDS_V1
                .iter()
                .find(|(holder, field, _)| *holder == parent && *field == k);
            if let Some((_, _, stamps)) = field {
                self.replace_timestamps(v, *stamps, &k)?;
            }
            // The rest of the field is walked like any other.
            let inherited = self.self_object;
            let inherited_route = self.in_cast_origin_route;
            if single.is_some() {
                self.self_object = single;
            }
            self.in_cast_origin_route |= parent == "spell_cast_origin" && k == "route";
            let walked = self.walk(v, class, &k);
            self.self_object = inherited;
            self.in_cast_origin_route = inherited_route;
            walked?;
        }
        Ok(())
    }
}

/// Static assertion: no tagged id survives the rewrite.
pub(crate) fn has_tag(value: &Value) -> bool {
    match value {
        Value::String(s) => s.starts_with(OBJECT_ID_TAG_PREFIX_V1),
        Value::Array(xs) => xs.iter().any(has_tag),
        Value::Object(m) => m
            .iter()
            .any(|(k, v)| k.starts_with(OBJECT_ID_TAG_PREFIX_V1) || has_tag(v)),
        _ => false,
    }
}
