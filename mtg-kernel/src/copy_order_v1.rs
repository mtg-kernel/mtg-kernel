//! The saved order of a permanent's copy effects.
//!
//! Each copy effect keeps a record of how its permanent looked before it. The
//! records live with the cards that make them, so they don't say which copy is
//! newer. This row does, for a permanent with two or more of them.
//!
//! - A new copy goes on top and saves what was there. If a copy of the same
//!   kind is already on top, the new one replaces it and keeps its record. If
//!   that kind is deeper, the older copy ends first.
//! - When a copy ends, the next one above it takes over what it saved and the
//!   permanent doesn't change. If it was on top, the permanent looks that way
//!   again.
//! - Copies made as a permanent enters (Phantasmal Image, Superior Spider-Man,
//!   Phyrexian Metamorph) are always beneath all of these and are not listed.
//!
//! A permanent whose only copies are from Assimilation Aegis has no row: their
//! own list is already in order. An older save has no rows at all. A permanent
//! that already has two copies there plays as it did before.
#![cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]

use crate::card_def::{CardType, CARD_DEFS};
use crate::eternal_cards_v1::EternalStateV1;
use crate::eternal_cube_c8b_v1::C8bCopyModsV1;
use crate::ids::ObjectId;
use crate::state::{battlefield_incarnation_holds, GameState, ObjectLinkV4, ObjectStateV4};
use serde::{Deserialize, Serialize};

/// Which effect made a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CopyKindV1 {
    Stage,
    Woodland,
    Curie,
    EchoingDeeps,
    Saheeli,
    AbsorbingMan,
    Aegis {
        aegis: ObjectLinkV4,
        attachment_timestamp: u64,
    },
}

impl CopyKindV1 {
    /// Whether the copy has no end while the permanent stays.
    fn lasts(self) -> bool {
        matches!(self, Self::Stage | Self::Curie | Self::EchoingDeeps)
    }

    /// Whether wave E7a's list holds the copy's record.
    fn in_e7a(self) -> bool {
        self.lasts() || self == Self::Woodland
    }

    fn is_aegis(self) -> bool {
        matches!(self, Self::Aegis { .. })
    }
}

/// One battlefield permanent's copy effects, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyRowV1 {
    pub host: ObjectLinkV4,
    pub copies: Vec<CopyKindV1>,
}

/// The rows of every permanent with two or more copy effects. Empty, it is
/// left out of a save and adds nothing to the state hash.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CopyOrderV1 {
    pub rows: Vec<CopyRowV1>,
}

impl CopyOrderV1 {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

impl std::hash::Hash for CopyOrderV1 {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if !self.is_empty() {
            b"copy-order/v1".hash(state);
            self.rows.hash(state);
        }
    }
}

/// How a permanent looked before a copy effect.
pub(crate) struct SavedLookV1 {
    pub(crate) card_def: u16,
    pub(crate) name: String,
    pub(crate) face_index: u8,
    pub(crate) color_mask: u8,
    pub(crate) subtype_ids: Vec<u16>,
    /// Only Absorbing Man's and Assimilation Aegis's records have the ward.
    pub(crate) ward_generic: Option<u16>,
}

// ---- Reading ------------------------------------------------------------------------

fn row(state: &GameState, host: ObjectLinkV4) -> Option<&CopyRowV1> {
    state
        .eternal_v1
        .as_ref()?
        .copy_order
        .rows
        .iter()
        .find(|row| row.host == host)
}

/// The copies `host` has a record of, in no particular order except that the
/// Aegis copies are oldest first.
fn recorded(state: &GameState, host: ObjectLinkV4) -> Vec<CopyKindV1> {
    let mut kinds = Vec::new();
    if let Some(eternal) = &state.eternal_v1 {
        if let Some(copy) = eternal.e7a.copies.iter().find(|copy| copy.host == host) {
            // Echoing Deeps enters as a copy of a land card. Curie's ability
            // copies a creature card, also for an Echoing Deeps.
            let definition = |id: u16| CARD_DEFS.get(usize::from(id));
            let deeps = definition(copy.card_def).is_some_and(|def| def.name == "Echoing Deeps")
                && state
                    .objects
                    .try_get(host.object)
                    .and_then(|live| definition(live.card_def))
                    .is_some_and(|def| def.has_type(CardType::Land));
            kinds.push(if eternal.c5c.woodland_copies.contains(&host) {
                CopyKindV1::Woodland
            } else if eternal.e7a.stage_hosts.contains(&host) {
                CopyKindV1::Stage
            } else if deeps {
                CopyKindV1::EchoingDeeps
            } else {
                CopyKindV1::Curie
            });
        }
        if eternal
            .c8b
            .saheeli_copies
            .iter()
            .any(|copy| copy.host == host)
        {
            kinds.push(CopyKindV1::Saheeli);
        }
        if eternal
            .c8c
            .absorbing_copies
            .iter()
            .any(|copy| copy.host == host)
        {
            kinds.push(CopyKindV1::AbsorbingMan);
        }
    }
    kinds.extend(crate::standard_cards_v1::aegis_copy_kinds(state, host));
    kinds
}

/// The copies on `host`, oldest first. `None` if an older save has two or more
/// without their order.
fn layers(state: &GameState, host: ObjectLinkV4) -> Option<Vec<CopyKindV1>> {
    if let Some(row) = row(state, host) {
        return Some(row.copies.clone());
    }
    let kinds = recorded(state, host);
    (kinds.len() < 2 || kinds.iter().all(|kind| kind.is_aegis())).then_some(kinds)
}

/// The copy effects on `object`, oldest first. `None` if an older save has two
/// or more there without their order.
pub(crate) fn copies(state: &GameState, object: ObjectId) -> Option<Vec<CopyKindV1>> {
    let host = ObjectLinkV4 {
        object,
        zone_change_count: state.objects.try_get(object)?.zone_change_count,
    };
    layers(state, host)
}

/// The newest copy on `object`, if its order is saved.
pub(crate) fn top(state: &GameState, object: ObjectId) -> Option<CopyKindV1> {
    let host = ObjectLinkV4 {
        object,
        zone_change_count: state.objects.try_get(object)?.zone_change_count,
    };
    row(state, host)?.copies.last().copied()
}

/// Whether the newest copy on `object` comes from Curie's ability. `None` if
/// an older save has two or more copies there without their order.
pub(crate) fn curie_copy_is_newest(state: &GameState, object: ObjectId) -> Option<bool> {
    Some(copies(state, object)?.last() == Some(&CopyKindV1::Curie))
}

/// Whether a newer copy hides what `object`'s saved exceptions add, or that it
/// entered the battlefield as a copy. Saheeli's copy doesn't count: what she adds
/// is saved in the same place. Neither does Stage's if the exceptions are its own.
pub(crate) fn covers_entry_copy(state: &GameState, object: ObjectId) -> bool {
    match copies(state, object) {
        Some(copies) => copies.last().is_some_and(|&newest| {
            newest != CopyKindV1::Saheeli
                && !(newest == CopyKindV1::Stage
                    && !crate::eternal_cube_c8b_v1::has_entry_exceptions(state, object))
        }),
        // An older save without the order: only Absorbing Man's copy hides it,
        // as before.
        None => crate::eternal_cube_c8c_v1::is_absorbing_copy(state, object),
    }
}

/// The definition beneath every copy in `host`'s row, if it has one.
pub(crate) fn lowest_printing(state: &GameState, host: ObjectLinkV4) -> Option<u16> {
    let lowest = *row(state, host)?.copies.first()?;
    let eternal = state.eternal_v1.as_ref()?;
    match lowest {
        CopyKindV1::Aegis { .. } => crate::standard_cards_v1::first_aegis_printing(state, host),
        CopyKindV1::Saheeli => eternal
            .c8b
            .saheeli_copies
            .iter()
            .find(|copy| copy.host == host)
            .map(|copy| copy.card_def),
        CopyKindV1::AbsorbingMan => eternal
            .c8c
            .absorbing_copies
            .iter()
            .find(|copy| copy.host == host)
            .map(|copy| copy.orig_card_def),
        CopyKindV1::Stage | CopyKindV1::Woodland | CopyKindV1::Curie | CopyKindV1::EchoingDeeps => {
            eternal
                .e7a
                .copies
                .iter()
                .find(|copy| copy.host == host)
                .map(|copy| copy.card_def)
        }
    }
}

// ---- Starting and ending a copy -----------------------------------------------------

/// Saves the order of `host`'s copies, or drops its row when none is needed.
fn store(state: &mut GameState, host: ObjectLinkV4, copies: Vec<CopyKindV1>) {
    let needed = copies.len() >= 2 && !copies.iter().all(|kind| kind.is_aegis());
    if !needed && state.eternal_v1.is_none() {
        return;
    }
    let rows = &mut state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .copy_order
        .rows;
    match rows.iter().position(|row| row.host == host) {
        Some(index) if needed => rows[index].copies = copies,
        Some(index) => {
            rows.remove(index);
        }
        None if needed => rows.push(CopyRowV1 { host, copies }),
        None => {}
    }
}

/// Makes room for a new `kind` copy on `host`, before its effect changes the
/// permanent. Returns whether the copy keeps the record `host` already has of
/// that kind. Otherwise the caller saves the permanent's look in a new one.
pub(crate) fn start(state: &mut GameState, host: ObjectLinkV4, kind: CopyKindV1) -> bool {
    if kind.lasts() {
        if kind != CopyKindV1::Stage {
            crate::eternal_legacy_e7a_v1::end_stage_copy(state, host);
        }
        let ordered = layers(state, host).is_some();
        let kept = start_lasting(state, host);
        if ordered {
            crate::eternal_cube_c8b_v1::end_stage_exceptions(state, host.object);
        }
        return kept;
    }
    let Some(mut copies) = layers(state, host) else {
        // An older save: every kind keeps the one record it has.
        return !kind.is_aegis()
            && recorded(state, host)
                .iter()
                .any(|&copy| copy == kind || (copy.in_e7a() && kind.in_e7a()));
    };
    if !kind.is_aegis() {
        if copies.last() == Some(&kind) {
            return true;
        }
        if let Some(at) = copies.iter().position(|&copy| copy == kind) {
            end_at(state, host, copies.clone(), at, false);
            copies.remove(at);
        }
    }
    copies.push(kind);
    store(state, host, copies);
    false
}

/// A lasting copy replaces every other one: what was beneath them is all that
/// can ever show again.
fn start_lasting(state: &mut GameState, host: ObjectLinkV4) -> bool {
    match layers(state, host).as_deref() {
        // An older save keeps its one record here, as before.
        None => {
            crate::eternal_cube_c5c_v1::retire_woodland_copy(state, host);
            return recorded(state, host).iter().any(|copy| copy.in_e7a());
        }
        Some([]) => return false,
        // The record already has what was beneath the only copy.
        Some([only]) if only.in_e7a() => {
            crate::eternal_cube_c5c_v1::retire_woodland_copy(state, host);
            return true;
        }
        Some(_) => {}
    }
    while let Some(copies) = layers(state, host) {
        let Some(top) = copies.len().checked_sub(1) else {
            break;
        };
        end_at(state, host, copies, top, false);
    }
    false
}

/// Whether `host` has a copy with no end. It replaced every older copy, so
/// their records are gone.
pub(crate) fn has_lasting_copy(state: &GameState, host: ObjectLinkV4) -> bool {
    let copies = match row(state, host) {
        Some(row) => row.copies.clone(),
        None => recorded(state, host),
    };
    copies.iter().any(|copy| copy.lasts())
}

/// Ends the `kind` copy on `host` if its order is saved. False means that it
/// has no row, and the caller ends its record alone.
pub(crate) fn end(state: &mut GameState, host: ObjectLinkV4, kind: CopyKindV1) -> bool {
    let Some(copies) = row(state, host).map(|row| row.copies.clone()) else {
        return false;
    };
    let Some(at) = copies.iter().position(|&copy| copy == kind) else {
        return false;
    };
    end_at(state, host, copies, at, false);
    true
}

/// `end` for the Assimilation Aegis copy number `rank` on `host`, counted from
/// the oldest.
pub(crate) fn end_aegis(
    state: &mut GameState,
    host: ObjectLinkV4,
    rank: usize,
    leaving: bool,
) -> bool {
    let Some(copies) = row(state, host).map(|row| row.copies.clone()) else {
        return false;
    };
    let Some(at) = copies
        .iter()
        .enumerate()
        .filter(|(_, copy)| copy.is_aegis())
        .nth(rank)
        .map(|(at, _)| at)
    else {
        return false;
    };
    end_at(state, host, copies, at, leaving);
    true
}

/// `object` is about to leave the battlefield: its listed copies end, newest
/// first. The last one has no row and ends as a single copy does.
pub(crate) fn unwind_before_departure(state: &mut GameState, object: ObjectId) {
    let Some(live) = state.objects.try_get(object) else {
        return;
    };
    let host = ObjectLinkV4 {
        object,
        zone_change_count: live.zone_change_count,
    };
    while let Some(copies) = row(state, host).map(|row| row.copies.clone()) {
        let Some(top) = copies.len().checked_sub(1) else {
            break;
        };
        end_at(state, host, copies, top, true);
    }
}

/// How many Assimilation Aegis copies come before `at` in `copies`.
fn aegis_rank(copies: &[CopyKindV1], at: usize) -> usize {
    copies[..at].iter().filter(|copy| copy.is_aegis()).count()
}

/// Ends copy number `at` of `copies`, all the copies on `host`.
fn end_at(
    state: &mut GameState,
    host: ObjectLinkV4,
    mut copies: Vec<CopyKindV1>,
    at: usize,
    leaving: bool,
) {
    let rank = aegis_rank(&copies, at);
    let kind = copies[at];
    let ended = take_record(state, host, kind, rank);
    copies.remove(at);
    let holds = battlefield_incarnation_holds(state, host);
    let above = copies.get(at).copied();
    store(state, host, copies);
    let Some(EndedCopyV1 {
        look,
        prev_mods,
        nightmare,
    }) = ended
    else {
        return;
    };
    match above {
        Some(above) => give_record(state, host, above, rank, look),
        None if holds => show(state, host.object, look),
        None => {}
    }
    if !holds {
        return;
    }
    match kind {
        CopyKindV1::Saheeli => {
            crate::eternal_cube_c8b_v1::finish_saheeli_copy(state, host, prev_mods)
        }
        CopyKindV1::Aegis { .. } => crate::standard_cards_v1::pass_on_aegis_nightmare(
            state, host, rank, nightmare, !leaving,
        ),
        _ => {}
    }
}

/// What a removed record had saved.
struct EndedCopyV1 {
    look: SavedLookV1,
    /// Saheeli: the copy exceptions from before her copy.
    prev_mods: Option<C8bCopyModsV1>,
    /// Assimilation Aegis: whether the permanent was a Nightmare in addition.
    nightmare: bool,
}

/// Where wave E7a's list has `host`'s record for `kind`. A lasting copy is
/// older than any Woodland copy beside it.
fn e7a_index(eternal: &EternalStateV1, host: ObjectLinkV4, kind: CopyKindV1) -> Option<usize> {
    let mut records = eternal.e7a.copies.iter();
    if kind.lasts() {
        records.position(|copy| copy.host == host)
    } else {
        records.rposition(|copy| copy.host == host)
    }
}

fn take_record(
    state: &mut GameState,
    host: ObjectLinkV4,
    kind: CopyKindV1,
    rank: usize,
) -> Option<EndedCopyV1> {
    if kind.is_aegis() {
        let (look, nightmare) = crate::standard_cards_v1::take_aegis_copy(state, host, rank)?;
        return Some(EndedCopyV1 {
            look,
            prev_mods: None,
            nightmare,
        });
    }
    if kind == CopyKindV1::Woodland {
        crate::eternal_cube_c5c_v1::retire_woodland_copy(state, host);
    }
    let eternal = state.eternal_v1.as_mut()?;
    let mut prev_mods = None;
    let look = match kind {
        CopyKindV1::Saheeli => {
            let copies = &mut eternal.c8b.saheeli_copies;
            let index = copies.iter().position(|copy| copy.host == host)?;
            let saved = copies.remove(index);
            prev_mods = saved.prev_mods;
            SavedLookV1 {
                card_def: saved.card_def,
                name: saved.name,
                face_index: saved.face_index,
                color_mask: saved.color_mask,
                subtype_ids: saved.subtype_ids,
                ward_generic: None,
            }
        }
        CopyKindV1::AbsorbingMan => {
            let copies = &mut eternal.c8c.absorbing_copies;
            let index = copies.iter().position(|copy| copy.host == host)?;
            let saved = copies.remove(index);
            SavedLookV1 {
                card_def: saved.orig_card_def,
                name: saved.orig_name,
                face_index: saved.orig_face_index,
                color_mask: saved.orig_color_mask,
                subtype_ids: saved.orig_subtype_ids,
                ward_generic: Some(saved.orig_ward_generic),
            }
        }
        _ => {
            let index = e7a_index(eternal, host, kind)?;
            let saved = eternal.e7a.copies.remove(index);
            SavedLookV1 {
                card_def: saved.card_def,
                name: saved.name,
                face_index: saved.face_index,
                color_mask: saved.color_mask,
                subtype_ids: saved.subtype_ids,
                ward_generic: None,
            }
        }
    };
    Some(EndedCopyV1 {
        look,
        prev_mods,
        nightmare: false,
    })
}

/// The generic ward that goes with `look` on `object`: its card's, unless the
/// permanent is face down. Then it is the saved one, or `None` to keep its own.
/// (What a copy saved while it was face down is wrong once it is face up.)
fn saved_ward(state: &GameState, object: ObjectId, look: &SavedLookV1) -> Option<u16> {
    let face_up = state
        .objects
        .try_get(object)
        .is_some_and(|live| live.v4.face_down_v1.is_none());
    if face_up {
        Some(ObjectStateV4::from_card_def(look.card_def).ward_generic)
    } else {
        look.ward_generic
    }
}

/// `kind`'s copy on `host` now saves `look`. `rank` is its number among the
/// Aegis copies there if it is one.
fn give_record(
    state: &mut GameState,
    host: ObjectLinkV4,
    kind: CopyKindV1,
    rank: usize,
    look: SavedLookV1,
) {
    let ward = saved_ward(state, host.object, &look);
    if kind.is_aegis() {
        crate::standard_cards_v1::give_aegis_copy(state, host, rank, look, ward);
        return;
    }
    let Some(eternal) = state.eternal_v1.as_mut() else {
        return;
    };
    match kind {
        CopyKindV1::Saheeli => {
            let copies = &mut eternal.c8b.saheeli_copies;
            if let Some(copy) = copies.iter_mut().find(|copy| copy.host == host) {
                copy.card_def = look.card_def;
                copy.name = look.name;
                copy.face_index = look.face_index;
                copy.color_mask = look.color_mask;
                copy.subtype_ids = look.subtype_ids;
            }
        }
        CopyKindV1::AbsorbingMan => {
            let copies = &mut eternal.c8c.absorbing_copies;
            if let Some(copy) = copies.iter_mut().find(|copy| copy.host == host) {
                copy.orig_card_def = look.card_def;
                copy.orig_name = look.name;
                copy.orig_face_index = look.face_index;
                copy.orig_color_mask = look.color_mask;
                copy.orig_subtype_ids = look.subtype_ids;
                if let Some(ward) = ward {
                    copy.orig_ward_generic = ward;
                }
            }
        }
        _ => {
            if let Some(index) = e7a_index(eternal, host, kind) {
                let copy = &mut eternal.e7a.copies[index];
                copy.card_def = look.card_def;
                copy.name = look.name;
                copy.face_index = look.face_index;
                copy.color_mask = look.color_mask;
                copy.subtype_ids = look.subtype_ids;
            }
        }
    }
}

/// Battlefield permanent `object`, perhaps phased out, looks like `look` again.
fn show(state: &mut GameState, object: ObjectId, look: SavedLookV1) {
    let ward = saved_ward(state, object, &look);
    let live = state.objects.get_mut(object);
    live.card_def = look.card_def;
    live.name = look.name;
    live.v4.face_index = look.face_index;
    live.v4.effective_color_mask = look.color_mask;
    live.v4.effective_subtype_ids = look.subtype_ids;
    if let Some(ward) = ward {
        live.v4.ward_generic = ward;
    }
}

// ---- Loading ------------------------------------------------------------------------

/// Whether every saved row fits its permanent's copy records. Two copies
/// without a row are fine: an older save has none.
pub(crate) fn check_rows(state: &GameState) -> Result<(), (ObjectId, String)> {
    let Some(eternal) = &state.eternal_v1 else {
        return Ok(());
    };
    let rows = &eternal.copy_order.rows;
    for (index, row) in rows.iter().enumerate() {
        if let Err(reason) = check_row(state, eternal, row, &rows[..index]) {
            let error = format!("saved order of a permanent's copy effects: {reason}");
            return Err((row.host.object, error));
        }
    }
    Ok(())
}

fn check_row(
    state: &GameState,
    eternal: &EternalStateV1,
    row: &CopyRowV1,
    earlier: &[CopyRowV1],
) -> Result<(), &'static str> {
    let (host, copies) = (row.host, &row.copies);
    if !battlefield_incarnation_holds(state, host) {
        return Err("the permanent is not on the battlefield");
    }
    if earlier.iter().any(|other| other.host == host) {
        return Err("the permanent has two rows");
    }
    if copies.len() < 2 || copies.iter().all(|copy| copy.is_aegis()) {
        return Err("the permanent needs no row");
    }
    if copies[1..].iter().any(|copy| copy.lasts()) {
        return Err("a lasting copy is not the oldest");
    }
    if copies
        .iter()
        .enumerate()
        .any(|(at, copy)| !copy.is_aegis() && copies[..at].contains(copy))
    {
        return Err("a copy effect is listed twice");
    }
    let listed = |kind| usize::from(copies.contains(&kind));
    let e7a = &eternal.e7a.copies;
    let saheeli = &eternal.c8b.saheeli_copies;
    let absorbing = &eternal.c8c.absorbing_copies;
    let aegis: Vec<CopyKindV1> = copies
        .iter()
        .copied()
        .filter(|copy| copy.is_aegis())
        .collect();
    if e7a.iter().filter(|copy| copy.host == host).count()
        != copies.iter().filter(|copy| copy.in_e7a()).count()
        || eternal.c5c.woodland_copies.contains(&host) != copies.contains(&CopyKindV1::Woodland)
        || saheeli.iter().filter(|copy| copy.host == host).count() != listed(CopyKindV1::Saheeli)
        || absorbing.iter().filter(|copy| copy.host == host).count()
            != listed(CopyKindV1::AbsorbingMan)
        || crate::standard_cards_v1::aegis_copy_kinds(state, host) != aegis
    {
        return Err("it differs from the permanent's copy records");
    }
    Ok(())
}
