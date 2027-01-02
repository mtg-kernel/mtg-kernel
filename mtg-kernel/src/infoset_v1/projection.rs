//! V's projected history (W1 design 6.1, 6.2 step 2): a port of Spellbench's
//! per-viewer tracker (`integrations/mtg_kernel/kernel_history_v2.py`,
//! `PublicHistory`) for one viewer, extended with spans, observed epochs,
//! unidentified transfers and the public-event logs the refusals read.
//!
//! The walk reads the committed event history and the observation journal in
//! the order the Python tracker absorbs them. It reads true object identities
//! (it has to: the native stream is omniscient), but every output is a
//! function of what V observed: which objects V can follow and since when,
//! the generations V saw them at, name-level hand facts, and public events.

use super::ledger::SurvivorTreeV1;
use crate::event::CommittedEvent;
use crate::ids::{ObjectId, PlayerId};
use crate::state::{
    GameState, ObjectLinkV4, ObservationNoteKindV1, ObservationNoteV1, StackItemKind, Zone,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn is_public(zone: Zone) -> bool {
    !matches!(zone, Zone::Hand | Zone::Library)
}

/// The card that `id` is. A permanent that became a copy shows another card,
/// but it uses up its own card in the decklist and is that card in every
/// other zone. `None` if several copies on one permanent leave this open.
pub(super) fn known_own_card_v1(state: &GameState, id: ObjectId) -> Option<u16> {
    let object = state.objects.get(id);
    let now = ObjectLinkV4 {
        object: id,
        zone_change_count: object.zone_change_count,
    };
    crate::standard_cards_v1::archived_copy_printing(state, now, object.card_def)
}

/// As [`known_own_card_v1`]. The export refuses a game where that is open.
pub(super) fn own_card_v1(state: &GameState, id: ObjectId) -> u16 {
    known_own_card_v1(state, id).unwrap_or(state.objects.get(id).card_def)
}

/// One maximal interval in which an object stays tracked (6.1). Items are
/// positions in the merged event and note stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SpanV1 {
    /// The generation at which the span began: the epoch the object entered
    /// (or was first seen in). Every new span starts this way, however V
    /// came to follow the object (Sol review of amendment 43.3): the default
    /// epoch baseline must not reveal whether a copy was tracked before.
    pub start_gen: u32,
    /// The earliest generation V observed for this span: one below
    /// `start_gen` when the span began with a move V observed (V saw the
    /// epoch the card left). Read only to validate live references (R2);
    /// it never makes that epoch history-linkable or sets the baseline.
    pub cover_gen: u32,
    pub start_item: usize,
    /// The object's position within the record where the span starts, as
    /// presented to V (its index among the objects V identified in that
    /// record); `u32::MAX` when V did not identify it there (ruling 3: such
    /// a span has no V-presented position).
    pub start_pos: u32,
    /// The event-history index from which references made inside the span
    /// may link to the object (the first event at or after `start_item`).
    pub start_event: usize,
    pub end: Option<SpanEndV1>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SpanEndV1 {
    /// The last generation V observed inside the span (e_last).
    pub last_gen: u32,
    /// The stream item that ended the span.
    pub item: usize,
    /// The zone V last saw the object in.
    pub zone: Zone,
    /// Amendment 43.3: the span ended at a zone change the bot-facing
    /// transcript does not link (the adapter mints a new id on every zone
    /// change), while the object stayed in V's sight. V still sees the object
    /// in its new zone, under a new span; it cannot link the two.
    pub split: bool,
    /// The zone the object was in before the stream item that ended the
    /// span (where a move it made there started). Lead ruling 7 (a): V tells
    /// two departures apart by their origin zone.
    pub from: Zone,
    /// Amendment 43.8 (Sol review of the design, finding 4): the span ended
    /// with a move V saw, so `last_gen` is the generation the object entered
    /// there (outside the span), not one V tracked it at.
    pub entered: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FactHowV1 {
    Revealed,
    Tracked,
    FromPublicZone,
}

/// A fact about the opponent's hand (amendment 43.8, lead ruling 13): a
/// name, never a copy. `known` facts form L, the names V knows are in the
/// hand (a lower bound per name); the others are count facts (C) left by an
/// unidentified departure, claimed only through the survivor tree (R4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HandFactV1 {
    pub card_def: u16,
    pub how: FactHowV1,
    pub known: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TransferDirV1 {
    /// Library to hand, unidentified to V.
    Draw,
    /// Hand to library, unidentified to V.
    PutBack,
}

/// An unidentified hand-library transfer of `owner` (6.3 C1 inventory).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TransferV1 {
    pub item: usize,
    pub owner: PlayerId,
    pub dir: TransferDirV1,
}

/// A card of `owner` named `card_def` became tracked by V from a hidden zone
/// (made public, looked at, or searched and revealed). R1b reads this log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ArrivalV1 {
    pub item: usize,
    pub owner: PlayerId,
    pub card_def: u16,
}

#[derive(Clone, Debug, Default)]
struct ObjectTrackV1 {
    exists: bool,
    owner: Option<PlayerId>,
    zone: Option<Zone>,
    moves: u32,
    tracked: bool,
    last_obs_gen: u32,
    last_obs_zone: Option<Zone>,
    spans: Vec<SpanV1>,
    hidden_v2: bool,
}

/// The projection's output.
#[derive(Clone, Debug)]
pub(crate) struct ProjectionV1 {
    pub viewer: PlayerId,
    pub objects: Vec<ObjectTrackSummaryV1>,
    /// V's library knowledge per owner: position from the top to object.
    pub library: [BTreeMap<u32, ObjectId>; 2],
    /// Issue 713: for each token or spell copy V saw enter a library, the
    /// positions from the top V cannot rule out for it, carried through the
    /// same public notes as `library`. A single position is one V knows;
    /// after a shuffle every position is possible, so the export must not
    /// place the object at its true position.
    pub library_public: BTreeMap<ObjectId, BTreeSet<u32>>,
    /// Name-level facts about the opponent's hand (amendment 43.8), in the
    /// order V learned them.
    pub hand_facts: Vec<HandFactV1>,
    /// Amendment 43.8: the seam events, (stream item, card definition): a
    /// card of V's opponent with that name entered or left the opponent's
    /// hand in V's transcript (named on the wire, or a reveal that may be a
    /// search outcome). Unnamed transfers are not seam events.
    pub seams: Vec<(usize, u16)>,
    /// Amendment 43.8: names of cards revealed in the opponent's hand (an
    /// aborted cast back to the hand is revealed this way, and no reveal is
    /// provably not one: revision b; the export's moves-without-events
    /// rule).
    pub revealed: Vec<u16>,
    /// First visible hand-reveal note for each opposing card definition,
    /// in stream order. Reveal-v4 may replace the list of suspect names.
    pub first_hand_reveals: Vec<(usize, u16)>,
    /// Amendment 43.8: the stream items at which turns began (upkeeps).
    pub turn_starts: Vec<usize>,
    /// Named departures from the opponent's hand, (stream item, card definition).
    pub departures: Vec<(usize, u16)>,
    /// Harness only (the realizability proof): the cards V saw enter the
    /// opponent's hand, each once, (stream item, card definition). Seam
    /// events are not arrival counts: a known library card's move and its
    /// search reveal are two seams of one card (Sol code review 1 on 43.8,
    /// finding 3).
    pub entries: Vec<(usize, u16)>,
    pub survivors: SurvivorTreeV1,
    pub transfers: Vec<TransferV1>,
    pub arrivals: Vec<ArrivalV1>,
    /// Stream items at which an owner's library order changed unseen by
    /// V's tracking (a shuffle, a reorder, a scry), with the owner.
    pub reorders: Vec<(usize, PlayerId)>,
    /// Unidentified draws from the top of an owner's library (not searches).
    pub top_draws: Vec<(usize, PlayerId)>,
    /// R8 (ruling 40.4's fallback for a gap of 6.4): V may know more about
    /// the opponent's hidden cards than the survivor tree keeps, because a
    /// card put back from a hand V knew something about was drawn back, or
    /// such put-back cards were scried or reordered. Set from V-observable
    /// events only; released once the opponent's hand is fully tracked (the
    /// tree is cleared) and no such put-back card is left in its library
    /// (a shuffle).
    pub r8_latch: bool,
    /// Stream item at which each event-history index was absorbed.
    pub event_items: Vec<usize>,
    /// Objects V identified in each event (move events), by event index.
    pub event_observed: Vec<Vec<ObjectId>>,
    /// Total stream items.
    pub items: usize,
    /// Per stream item: (events, notes) committed when it was absorbed, as
    /// running maxima (lead ruling 7 (a)): a decision presented at (h, j)
    /// follows exactly the items stamped at most (h, j).
    pub stamps: Vec<(usize, usize)>,
    /// Amendment 43.9 (cut 1): the item that moved the spell of the
    /// announcement in progress, walked after the committed stream. The
    /// announcement began at or after V's latest decision at its committed
    /// lengths (the caster's own cast decision, or a later V decision), so it
    /// shares a batch with no other item: not with the committed items those
    /// decisions follow (which used to make a first same-name copy, cast and
    /// resolved before the second, its twin), and not with event-less moves,
    /// whose time relative to those decisions is unknown and which keep the
    /// closed batch they had.
    pub open_item: Option<usize>,
    /// Internal consistency failures (a projection bug): R5.
    pub inconsistencies: Vec<String>,
    /// Harness only (the realizability proof): at each unidentified
    /// departure from the opponent's hand, the names V knew there (L) just
    /// before it.
    pub departure_known: Vec<(usize, Vec<u16>)>,
    /// Spell copies and tokens that something live may still name after they
    /// cease: the parents of copies on the stack and, for an export, what
    /// `export::named_gone_objects_v1` finds.
    pub kept_copies: BTreeSet<ObjectId>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ObjectTrackSummaryV1 {
    pub exists: bool,
    pub zone: Option<Zone>,
    pub tracked: bool,
    pub moves: u32,
    pub last_obs_gen: u32,
    pub spans: Vec<SpanV1>,
}

impl ProjectionV1 {
    /// Amendment 43.8: the span in which V tracked `id` at generation `g`
    /// (not one that only covers `g` as the epoch a seen move left).
    pub(crate) fn tracked_at(&self, id: ObjectId, g: u32) -> Option<&SpanV1> {
        let o = self.objects.get(id.0 as usize)?;
        o.spans.iter().rev().find(|s| {
            s.start_gen <= g
                && match s.end {
                    Some(end) => g + u32::from(end.entered) <= end.last_gen,
                    None => g <= o.moves,
                }
        })
    }
    /// Amendment 43.8: the stream item at which V saw `id` leave generation
    /// `g`: the start of the span that began with that move (it covers `g`).
    pub(crate) fn left_seen(&self, id: ObjectId, g: u32) -> Option<usize> {
        let o = self.objects.get(id.0 as usize)?;
        o.spans
            .iter()
            .find(|s| s.cover_gen == g && g < s.start_gen)
            .map(|s| s.start_item)
    }
    /// Amendment 43.8: the stream item at which V saw `id` move from a span
    /// into generation `g` (V tracked it up to that move).
    pub(crate) fn entered_seen(&self, id: ObjectId, g: u32) -> Option<usize> {
        let o = self.objects.get(id.0 as usize)?;
        o.spans
            .iter()
            .filter_map(|s| s.end)
            .find(|e| e.entered && e.last_gen == g)
            .map(|e| e.item)
    }
    pub(crate) fn tracked(&self, id: ObjectId) -> bool {
        self.objects.get(id.0 as usize).is_some_and(|o| o.tracked)
    }
    pub(crate) fn current_span(&self, id: ObjectId) -> Option<&SpanV1> {
        let o = self.objects.get(id.0 as usize)?;
        o.spans.last().filter(|s| s.end.is_none())
    }
    /// The span containing generation `g` of `id`, if V observed it.
    pub(crate) fn span_of(&self, id: ObjectId, g: u32) -> Option<&SpanV1> {
        let o = self.objects.get(id.0 as usize)?;
        o.spans.iter().rev().find(|s| {
            s.cover_gen <= g
                && match s.end {
                    Some(end) => g <= end.last_gen,
                    None => g <= o.moves,
                }
        })
    }
    /// The spans of `id` from `span`, its time on the stack, to its current
    /// one, if V followed it the whole way through public zones. That
    /// includes a later cast from one of them. A token may also end in a hand
    /// or library, where everyone still sees it until it ceases, and after
    /// that as long as something live names it.
    pub(crate) fn public_path_from_stack(
        &self,
        state: &GameState,
        id: ObjectId,
        span: &SpanV1,
    ) -> Option<&[SpanV1]> {
        let o = self.objects.get(id.0 as usize).filter(|o| o.tracked)?;
        let from = o.spans.iter().position(|s| std::ptr::eq(s, span))?;
        let path = &o.spans[from..];
        let followed = path.windows(2).enumerate().all(|(i, pair)| {
            pair[0].end.is_some_and(|end| {
                end.split
                    && is_public(end.from)
                    && (i != 0 || end.from == Zone::Stack)
                    && pair[1].start_item == end.item
                    && pair[1].start_gen == end.last_gen + 1
            })
        });
        let kept = self.kept_copies.contains(&id);
        let in_sight = |zone| is_public(zone) || kept || live_outside_pool_v1(state, id, zone);
        let still_there = path.last().is_some_and(|s| s.end.is_none())
            && o.zone.is_some_and(in_sight)
            && (path.len() > 1 || o.zone == Some(Zone::Stack));
        (followed && still_there).then_some(path)
    }
    /// Whether V followed `id` from generation `from` to generation `to`, with
    /// every move in between from a public zone.
    pub(crate) fn followed_in_public(&self, id: ObjectId, from: u32, to: u32) -> bool {
        let Some(o) = self.objects.get(id.0 as usize).filter(|o| o.tracked) else {
            return false;
        };
        let at = |g: u32| {
            let span = self.tracked_at(id, g)?;
            o.spans.iter().position(|other| std::ptr::eq(other, span))
        };
        let (Some(first), Some(last)) = (at(from), at(to)) else {
            return false;
        };
        o.spans.get(first..=last).is_some_and(|path| {
            path.windows(2).all(|pair| {
                pair[0].end.is_some_and(|end| {
                    end.split
                        && is_public(end.from)
                        && pair[1].start_item == end.item
                        && pair[1].start_gen == end.last_gen + 1
                })
            })
        })
    }
    pub(crate) fn last_span(&self, id: ObjectId) -> Option<&SpanV1> {
        self.objects.get(id.0 as usize)?.spans.last()
    }
    /// Lead ruling 7 (a): the stream items at which V's bot-facing records
    /// split the stream into batches, from V's decision marks (event-history
    /// length, journal length), ascending. A mark with no stamped item after
    /// it separates nothing (the current decision). With no marks known the
    /// whole stream is one batch (fail closed).
    /// The open item (amendment 43.9) takes no part: bounds count the other
    /// items, in stream order, so they are positions among those.
    pub(crate) fn batch_bounds(&self, marks: Option<&[(usize, usize)]>) -> Vec<usize> {
        let closed = || {
            self.stamps
                .iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != self.open_item)
                .map(|(_, s)| s)
        };
        let len = closed().count();
        let mut out: Vec<usize> = marks
            .unwrap_or(&[])
            .iter()
            .map(|&(h, j)| closed().take_while(|&&(e, n)| e <= h && n <= j).count())
            .filter(|&b| b < len)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
    /// The batch of stream item `item`: how many bounds lie at or before its
    /// position among the closed items. The open item (amendment 43.9) is a
    /// batch of its own, after every other.
    pub(crate) fn batch_of(&self, bounds: &[usize], item: usize) -> usize {
        match self.open_item {
            Some(open) if item == open => usize::MAX,
            Some(open) if item > open => bounds.partition_point(|&b| b < item),
            _ => bounds.partition_point(|&b| b <= item),
        }
    }
    /// Where V's tracking of `id` lapsed at or after `span` (the first end
    /// from `span` on that is not an amendment 43.3 split): the object left
    /// V's sight there. `None` when every later boundary is a split, so the
    /// object stayed in V's sight throughout.
    pub(crate) fn lapse_after(&self, id: ObjectId, span: &SpanV1) -> Option<SpanEndV1> {
        let o = self.objects.get(id.0 as usize)?;
        o.spans
            .iter()
            .skip_while(|s| !std::ptr::eq(*s, span))
            .filter_map(|s| s.end)
            .find(|e| !e.split)
    }
    /// Whether V tracked `id` right after stream item `item`.
    pub(crate) fn tracked_after(&self, id: ObjectId, item: usize) -> bool {
        self.objects.get(id.0 as usize).is_some_and(|o| {
            o.spans
                .iter()
                .any(|s| s.start_item <= item && s.end.is_none_or(|e| item < e.item))
        })
    }
    /// Whether V tracked `id` right before and right after event `event`.
    pub(crate) fn tracked_across(&self, id: ObjectId, event: usize) -> bool {
        let item = self.event_items[event];
        item > 0 && self.tracked_after(id, item - 1) && self.tracked_after(id, item)
    }
}

/// An unidentified put-back still on top of its owner's library.
#[derive(Clone, Debug)]
struct PutBackV1 {
    /// V knew something about the hand it left (a fact, a node, the latch).
    informative: bool,
    /// The departure's removal record (the opponent's put-backs only).
    record: Vec<u64>,
}

struct WalkV1<'a> {
    state: &'a GameState,
    // A live copy of a copy still authenticates against its immediate
    // parent's arena object, even after that parent ceased (Chain Lightning).
    kept_copies: BTreeSet<ObjectId>,
    for_export: bool,
    visibility_v2: bool,
    viewer: PlayerId,
    objs: Vec<ObjectTrackV1>,
    library: [BTreeMap<u32, ObjectId>; 2],
    library_public: BTreeMap<ObjectId, BTreeSet<u32>>,
    hand: Vec<HandFactV1>,
    seams: Vec<(usize, u16)>,
    departures: Vec<(usize, u16)>,
    entries: Vec<(usize, u16)>,
    first_hand_reveals: Vec<(usize, u16)>,
    turn_starts: Vec<usize>,
    departure_known: Vec<(usize, Vec<u16>)>,
    removed: Vec<(PlayerId, Option<ObjectId>)>,
    survivors: SurvivorTreeV1,
    transfers: Vec<TransferV1>,
    arrivals: Vec<ArrivalV1>,
    reorders: Vec<(usize, PlayerId)>,
    /// Unidentified put-backs per owner still on top of the library (no
    /// reorder since): the next unidentified draws take them back.
    /// Per owner, the unidentified put-backs still on top of the library,
    /// newest last, each flagged when V knew something about the hand it
    /// left (a hand fact or a survivor node): drawing such a card back can
    /// tell V more than the tree keeps.
    put_backs_on_top: [Vec<PutBackV1>; 2],
    /// The removal record of the latest unidentified departure (a put-back
    /// takes it onto its stack entry).
    last_departure: Vec<u64>,
    /// Per owner: a scry or reorder touched the put-back cards since the
    /// last shuffle, so draws no longer retire their markers in order.
    put_backs_scrambled: [bool; 2],
    top_draws: Vec<(usize, PlayerId)>,
    r8_latch: bool,
    item: usize,
    next_event: usize,
    inconsistencies: Vec<String>,
    /// Zones before the current item of the objects it moved.
    prev_zones: Vec<(ObjectId, Option<Zone>)>,
    last_observed: Vec<ObjectId>,
    /// (events, notes) committed so far, and each item's stamp.
    committed: (usize, usize),
    stamps: Vec<(usize, usize)>,
    /// Amendment 43.9 (cut 1): the walk is moving the spell of the
    /// announcement in progress; the item it settles is the open item.
    open: bool,
    open_item: Option<usize>,
    /// Amendment 43.8, the search mark: the owner of the card a `zone_move`
    /// from library to hand moved, when that was the latest wire event V
    /// received other than reveals of that owner's hand. A reveal while it
    /// is set may be a search outcome (R8b). Draws never set it.
    search_mark: Option<PlayerId>,
    /// The search run's moves (Sol round 12 on 43.7, finding 3): how many
    /// cards it moved that V did not know, and the names of those V knew
    /// at their library positions (already known facts). A reveal in the run
    /// shows one of them: a known one changes nothing; otherwise it is a
    /// new card (each card the run moved is revealed once), its own fact.
    search_unknown: usize,
    search_known: Vec<u16>,
}

/// Projects V's history from the native stream.
pub(crate) fn project_v1(
    state: &GameState,
    journal: &[ObservationNoteV1],
    viewer: PlayerId,
) -> ProjectionV1 {
    project_versioned(state, journal, viewer, false, None)
}

/// Event-time identity visibility; never inferred from a later incarnation.
pub(crate) fn project_v2(
    state: &GameState,
    journal: &[ObservationNoteV1],
    viewer: PlayerId,
) -> ProjectionV1 {
    project_versioned(state, journal, viewer, true, None)
}

/// The projection an export reads: `project_v1` or `project_v2`, with the
/// copies of departed spells that only a payload needs and the gone tokens
/// and copies in `kept` (`export::named_gone_objects_v1`).
pub(crate) fn project_for_export(
    state: &GameState,
    journal: &[ObservationNoteV1],
    viewer: PlayerId,
    visibility_v2: bool,
    kept: BTreeSet<ObjectId>,
) -> ProjectionV1 {
    project_versioned(state, journal, viewer, visibility_v2, Some(kept))
}

/// Whether `id` is a token or spell copy that no longer exists. The engine
/// leaves its last zone on the object and only drops it from that zone's
/// list, or its row from the stack. Everyone sees a copy or token cease, in a
/// hand or library too. A copy that is no token ceases on the stack. Only
/// Time Stop exiles it, and that card is in Limited builds alone, which
/// refuse every export.
pub(crate) fn ceased_copy_v1(state: &GameState, id: ObjectId) -> bool {
    let object = state.objects.get(id);
    if !object.v4.is_token && object.spell_copy_origin.is_none() {
        return false;
    }
    let listed = match object.zone {
        Zone::Stack => state
            .stack
            .iter()
            .any(|row| row.kind == StackItemKind::Spell && row.source == id),
        Zone::Hand | Zone::Library => live_outside_pool_v1(state, id, object.zone),
        Zone::Graveyard => state.players[object.owner.index()].graveyard.contains(&id),
        Zone::Exile => state.exile.contains(&id),
        // A phased-out token sits in the command zone and still exists.
        Zone::Battlefield | Zone::Command => true,
    };
    !listed
}

/// Whether `row` is a waiting ward. Its source is the permanent it belongs to.
pub(crate) fn waiting_ward_v1(row: &crate::state::StackItem) -> bool {
    let effect = row.inline_effect.as_ref();
    effect.is_some_and(crate::rl::is_ward_payment_v1)
}

fn project_versioned(
    state: &GameState,
    journal: &[ObservationNoteV1],
    viewer: PlayerId,
    visibility_v2: bool,
    kept: Option<BTreeSet<ObjectId>>,
) -> ProjectionV1 {
    let n = state.objects.len();
    let mut objs = vec![ObjectTrackV1::default(); n];
    for (id, object) in state.objects.iter() {
        let o = &mut objs[id.0 as usize];
        o.owner = Some(object.owner);
        // Cards begin in their owner's library; tokens and spell copies get
        // their zone from the event that creates them.
        if !object.v4.is_token && object.spell_copy_origin.is_none() {
            o.exists = true;
            o.zone = Some(Zone::Library);
        }
    }
    let for_export = kept.is_some();
    let mut kept_copies = kept.unwrap_or_default();
    let live_copies = state.stack.iter().filter(|row| row.is_copy);
    let children: Vec<ObjectId> = live_copies
        .map(|row| row.source)
        .chain(kept_copies.iter().copied())
        .collect();
    for mut child in children {
        while let Some(origin) = state
            .objects
            .try_get(child)
            .and_then(|o| o.spell_copy_origin)
        {
            if !origin.parent_was_copy || !kept_copies.insert(origin.parent) {
                break;
            }
            child = origin.parent;
        }
    }
    let mut w = WalkV1 {
        state,
        kept_copies,
        for_export,
        visibility_v2,
        viewer,
        objs,
        library: [BTreeMap::new(), BTreeMap::new()],
        library_public: BTreeMap::new(),
        hand: Vec::new(),
        seams: Vec::new(),
        departures: Vec::new(),
        entries: Vec::new(),
        first_hand_reveals: Vec::new(),
        turn_starts: Vec::new(),
        departure_known: Vec::new(),
        removed: Vec::new(),
        survivors: SurvivorTreeV1::default(),
        transfers: Vec::new(),
        arrivals: Vec::new(),
        reorders: Vec::new(),
        put_backs_on_top: [Vec::new(), Vec::new()],
        last_departure: Vec::new(),
        put_backs_scrambled: [false, false],
        top_draws: Vec::new(),
        r8_latch: false,
        item: 0,
        next_event: 0,
        inconsistencies: Vec::new(),
        prev_zones: Vec::new(),
        last_observed: Vec::new(),
        committed: (0, 0),
        stamps: Vec::new(),
        open: false,
        open_item: None,
        search_mark: None,
        search_unknown: 0,
        search_known: Vec::new(),
    };
    let events = &state.engine.event_history;
    let mut event_items = Vec::with_capacity(events.len());
    let mut event_observed = Vec::with_capacity(events.len());
    let mut cursor = 0;
    for (index, event) in events.iter().enumerate() {
        // Notes anchored before event `index` happen after event index-1:
        // a span they open may link references from event `index` on, never
        // from an earlier event (Sol r2).
        w.next_event = index;
        let mut positions = Vec::new();
        let mut after = Vec::new();
        // Issue 744: an event that moves a card out of a library claims the
        // last removal note of that library anchored before it (the engine
        // writes the note just before it commits the event).
        let claimed = w.library_departure(event).and_then(|owner| {
            let group = journal[cursor..]
                .iter()
                .take_while(|n| n.history_len <= index)
                .count();
            journal[cursor..cursor + group]
                .iter()
                .rposition(|n| library_removal_owner(&n.kind) == Some(owner))
                .map(|k| cursor + k)
        });
        while cursor < journal.len() && journal[cursor].history_len <= index {
            let note = &journal[cursor];
            let unclaimed = Some(cursor) != claimed;
            cursor += 1;
            w.committed.1 = w.committed.1.max(cursor);
            if matches!(
                note.kind,
                ObservationNoteKindV1::LibraryRemoval { .. }
                    | ObservationNoteKindV1::LibraryInsertion { .. }
            ) {
                positions.push(note);
            }
            if let ObservationNoteKindV1::HandCardRevealed { object, .. } = note.kind {
                if note.history_len == index
                    && w.objs
                        .get(object.0 as usize)
                        .is_some_and(|o| o.zone != Some(Zone::Hand))
                {
                    // Anchored to this event but made once its card reached
                    // the hand: the kernel commits the event after the move.
                    after.push(note);
                    continue;
                }
            }
            w.note(note);
            if unclaimed {
                w.removal_without_event(&note.kind);
            }
        }
        event_items.push(w.item);
        w.next_event = index;
        w.committed.0 = index + 1;
        w.event(event, index, &positions);
        event_observed.push(std::mem::take(&mut w.last_observed));
        w.removed.clear();
        // Deferred notes follow event `index`.
        w.next_event = index + 1;
        for note in after {
            w.note(note);
        }
    }
    w.next_event = events.len();
    for (k, note) in journal[cursor..].iter().enumerate() {
        w.committed.1 = w.committed.1.max(cursor + k + 1);
        w.note(note);
        w.removal_without_event(&note.kind);
    }
    // A spell being cast sits on the stack before its SpellCast commits:
    // the announcement is public, so the walk moves it as observed, in the
    // open batch (amendment 43.9, cut 1).
    w.open = true;
    if let Some(pending) = &state.engine.pending_cast {
        let id = pending.spell;
        let true_zone = state.objects.get(id).zone;
        if w.objs[id.0 as usize].zone != Some(true_zone) && is_public(true_zone) {
            let owner = w.owner(id);
            let from = w.objs[id.0 as usize].zone.unwrap_or(Zone::Hand);
            w.moved(id, true_zone);
            let visible = !visibility_v2
                || state
                    .objects
                    .get(id)
                    .v4
                    .face_down_v1
                    .is_none_or(|f| f.lookers & (1 << viewer.index()) != 0);
            w.objs[id.0 as usize].hidden_v2 = !visible;
            w.hand_move(id, owner, from, true_zone, visible);
            let observed = [id];
            w.settle(if visible { &observed } else { &[] });
        }
    }
    w.open = false;
    // Every object's native generation must equal the moves V's walk counted
    // (hidden moves included): otherwise the walk missed a zone change and
    // its epochs cannot be trusted.
    // Moves without committed events (an announced cast that was aborted,
    // a madness cast rolled back to the graveyard) happen in V's sight when
    // the card is public or in V's own hand: V-tracked objects found there
    // take their native zone and epoch, under a new span (amendment 43.3).
    let final_item = w.item;
    for (id, object) in state.objects.iter() {
        let viewer_hand = object.owner == viewer && object.zone == Zone::Hand;
        let o = &mut w.objs[id.0 as usize];
        if o.tracked
            && (is_public(object.zone) || viewer_hand)
            && (o.zone != Some(object.zone) || o.moves != object.zone_change_count)
            && o.moves <= object.zone_change_count
        {
            // Amendment 43.3: an event-less zone change still re-mints the
            // object's bot-facing id, so its span ends and a new one starts
            // after the last record, with no V-presented position (two such
            // objects cannot be ordered and the export refuses R2).
            if o.moves < object.zone_change_count {
                let last_gen = o.last_obs_gen;
                let zone = o.last_obs_zone.unwrap_or(Zone::Library);
                let item = final_item;
                let from = o.zone.unwrap_or(Zone::Library);
                if let Some(span) = o.spans.last_mut().filter(|s| s.end.is_none()) {
                    span.end = Some(SpanEndV1 {
                        last_gen,
                        item,
                        zone,
                        split: true,
                        from,
                        entered: false,
                    });
                }
                o.spans.push(SpanV1 {
                    start_gen: object.zone_change_count,
                    cover_gen: object.zone_change_count,
                    start_item: item,
                    start_pos: u32::MAX,
                    start_event: state.engine.event_history.len(),
                    end: None,
                });
            }
            o.zone = Some(object.zone);
            o.moves = object.zone_change_count;
            o.last_obs_gen = o.moves;
            o.last_obs_zone = o.zone;
        }
    }
    // Only tracked objects' epochs are exported from the walk; a hidden
    // object's count may miss event-less moves (an aborted cast) without
    // affecting any exported value.
    for (id, object) in state.objects.iter() {
        let o = &w.objs[id.0 as usize];
        if !o.tracked {
            continue;
        }
        if o.exists && o.moves != object.zone_change_count {
            w.inconsistencies.push(format!(
                "object {} moved {} times in the walk, generation {}",
                id.0, o.moves, object.zone_change_count
            ));
        }
        if o.exists && o.zone != Some(object.zone) {
            w.inconsistencies
                .push(format!("object {} zone differs from the walk", id.0));
        }
    }
    let items = w.item;
    ProjectionV1 {
        viewer,
        objects: w
            .objs
            .into_iter()
            .map(|o| ObjectTrackSummaryV1 {
                exists: o.exists,
                zone: o.zone,
                tracked: o.tracked,
                moves: o.moves,
                last_obs_gen: o.last_obs_gen,
                spans: o.spans,
            })
            .collect(),
        library: w.library,
        library_public: w.library_public,
        hand_facts: w.hand,
        seams: w.seams,
        departures: w.departures,
        entries: w.entries,
        revealed: w.first_hand_reveals.iter().map(|&(_, def)| def).collect(),
        first_hand_reveals: w.first_hand_reveals,
        turn_starts: w.turn_starts,
        survivors: w.survivors,
        transfers: w.transfers,
        arrivals: w.arrivals,
        reorders: w.reorders,
        top_draws: w.top_draws,
        r8_latch: w.r8_latch,
        event_items,
        event_observed,
        items,
        stamps: w.stamps,
        open_item: w.open_item,
        inconsistencies: w.inconsistencies,
        departure_known: w.departure_known,
        kept_copies: w.kept_copies,
    }
}

/// A token or spell copy that still sits in its owner's `zone` list (hand or
/// library) in `state`. Such an object is outside the deck's card pool: V sees
/// it (it came from a public zone) and the engine removes it at the next
/// state-based sweep, with no event. Once it has ceased the zone list no
/// longer holds it and this is false.
pub(crate) fn live_outside_pool_v1(state: &GameState, id: ObjectId, zone: Zone) -> bool {
    let o = state.objects.get(id);
    if !(o.v4.is_token || o.spell_copy_origin.is_some()) {
        return false;
    }
    let p = &state.players[o.owner.index()];
    match zone {
        Zone::Hand => p.hand.contains(&id),
        Zone::Library => p.library.contains(&id),
        _ => false,
    }
}

/// The owner of the library a removal note names, if `kind` is one.
fn library_removal_owner(kind: &ObservationNoteKindV1) -> Option<PlayerId> {
    match kind {
        ObservationNoteKindV1::LibraryRemoval { owner, .. } => Some(*owner),
        _ => None,
    }
}

impl WalkV1<'_> {
    fn opp(&self) -> PlayerId {
        self.viewer.opponent()
    }
    fn owner(&self, id: ObjectId) -> PlayerId {
        self.objs[id.0 as usize]
            .owner
            .expect("arena objects have owners")
    }
    fn card_def(&self, id: ObjectId) -> u16 {
        own_card_v1(self.state, id)
    }

    fn is_tracked_now(&self, id: ObjectId) -> bool {
        let o = &self.objs[id.0 as usize];
        // Everyone saw a kept token cease, so it stays in sight where it was
        // last, though it no longer counts as part of that hand or library.
        let kept = self.kept_copies.contains(&id);
        if !(o.exists || kept) || (o.hidden_v2 && o.zone.is_some_and(is_public)) {
            return false;
        }
        match o.zone {
            None => false,
            // Amendment 43.7 (lead ruling 12; design 6.1, 6.2), kept by 43.8:
            // the bot-facing transcript gives the opponent's hand cards no
            // id, so V never follows a physical copy there. A card's span
            // ends when it enters the opponent's hand and a new one starts
            // when it leaves; in the hand V holds name-level facts only. V's
            // own hand is unchanged.
            //
            // A token or spell copy physically sitting in a hand or library
            // list is public and about to cease to exist (111.8, 707.10; the
            // next state-based sweep removes it without an event). It is not
            // part of the card pool, so it stays tracked there (issue 713).
            Some(Zone::Hand) => {
                o.owner == Some(self.viewer)
                    || kept
                    || live_outside_pool_v1(self.state, id, Zone::Hand)
            }
            Some(Zone::Library) => {
                let owner = self.owner(id);
                self.library[owner.index()].values().any(|&x| x == id)
                    || kept
                    || live_outside_pool_v1(self.state, id, Zone::Library)
            }
            Some(_) => true,
        }
    }

    /// Recomputes tracking after one stream item. `observed` lists objects V
    /// identified in the item (their new generation is V-observed).
    #[allow(
        clippy::needless_range_loop,
        reason = "the index is also the object id"
    )]
    fn settle(&mut self, observed: &[ObjectId]) {
        let item = self.item;
        let next_event = self.next_event;
        let prev_zones = std::mem::take(&mut self.prev_zones);
        let opp = self.opp();
        self.ceased_in_opponent_hand();
        for id in observed {
            let o = &mut self.objs[id.0 as usize];
            o.last_obs_gen = o.moves;
            o.last_obs_zone = o.zone;
        }
        self.last_observed = observed.to_vec();
        for i in 0..self.objs.len() {
            let id = ObjectId(i as u32);
            let now = self.is_tracked_now(id);
            let o = &self.objs[i];
            if now && !o.tracked {
                // Became tracked: from a hidden zone unless it was just
                // created. R1b reads these arrivals; a card of the opponent
                // located while in the library taints survivor nodes (R8b).
                let before = prev_zones
                    .iter()
                    .find(|(x, _)| *x == id)
                    .map_or(o.zone, |(_, z)| *z);
                if let (Some(before), Some(owner)) = (before, o.owner) {
                    if !is_public(before) {
                        let card_def = self.card_def(id);
                        self.arrivals.push(ArrivalV1 {
                            item,
                            owner,
                            card_def,
                        });
                        if before == Zone::Library && owner == opp {
                            self.survivors.taint_name(card_def);
                        }
                    }
                }
                // A span that begins with a move V observed covers the epoch
                // the card left (its origin epoch is one below the epoch it
                // entered, and V saw the move), for live-reference checks
                // only; the span itself starts at the entered epoch.
                let entered_by_observed_move =
                    observed.contains(&id) && prev_zones.iter().any(|(x, _)| *x == id);
                let o = &mut self.objs[i];
                let start_gen = o.moves;
                let cover_gen = if entered_by_observed_move {
                    o.moves.saturating_sub(1)
                } else {
                    o.moves
                };
                let start_pos = observed
                    .iter()
                    .position(|x| *x == id)
                    .map_or(u32::MAX, |p| p as u32);
                let o = &mut self.objs[i];
                o.spans.push(SpanV1 {
                    start_gen,
                    cover_gen,
                    start_item: item,
                    start_pos,
                    start_event: next_event,
                    end: None,
                });
                o.last_obs_gen = o.moves;
                o.last_obs_zone = o.zone;
            } else if !now && o.tracked {
                let from = prev_zones
                    .iter()
                    .find(|(x, _)| *x == id)
                    .map_or(o.zone, |(_, z)| *z)
                    .unwrap_or(Zone::Library);
                let entered = observed.contains(&id) && prev_zones.iter().any(|(x, _)| *x == id);
                let o = &mut self.objs[i];
                let last_gen = o.last_obs_gen;
                let zone = o.last_obs_zone.unwrap_or(Zone::Library);
                if let Some(span) = o.spans.last_mut() {
                    span.end = Some(SpanEndV1 {
                        last_gen,
                        item,
                        zone,
                        split: false,
                        from,
                        entered,
                    });
                }
            } else if now {
                // Amendment 43.3: a tracked object that changed zone in this
                // item ends its span and starts a new one, at this record and
                // its position in it as presented to V. The adapter mints a
                // new id on every zone change (kernel_observation_v2.py keys
                // ids by arena, generation and zone) and links history only
                // to the current id, so V cannot join the two spans. The new
                // span starts at the new epoch: nothing from before the move
                // links to it.
                let moves_here = prev_zones.iter().filter(|(x, _)| *x == id).count() as u32;
                if moves_here > 0 {
                    let first_zone = prev_zones
                        .iter()
                        .find(|(x, _)| *x == id)
                        .and_then(|(_, z)| *z);
                    let start_pos = observed
                        .iter()
                        .position(|x| *x == id)
                        .map_or(u32::MAX, |p| p as u32);
                    let o = &mut self.objs[i];
                    let last_gen = o.moves.saturating_sub(moves_here);
                    let zone = first_zone.unwrap_or(Zone::Library);
                    if let Some(span) = o.spans.last_mut().filter(|s| s.end.is_none()) {
                        span.end = Some(SpanEndV1 {
                            last_gen,
                            item,
                            zone,
                            split: true,
                            from: zone,
                            entered: false,
                        });
                    }
                    o.spans.push(SpanV1 {
                        start_gen: o.moves,
                        cover_gen: o.moves,
                        start_item: item,
                        start_pos,
                        start_event: next_event,
                        end: None,
                    });
                }
                self.objs[i].last_obs_gen = self.objs[i].moves;
                self.objs[i].last_obs_zone = self.objs[i].zone;
            }
            let o = &mut self.objs[i];
            o.tracked = now;
        }
        // A hand with no untracked card left: F is cleared (6.4).
        let opp_hand = self.state_hand_untracked(opp);
        if opp_hand == 0 {
            self.survivors.clear();
            if !self.put_backs_on_top[opp.index()]
                .iter()
                .any(|x| x.informative)
            {
                self.r8_latch = false;
            }
        }
        self.survivors.assert_laminar();
        if self.open {
            self.open_item = Some(self.item);
        }
        self.stamps.push(self.committed);
        self.item += 1;
    }

    /// Cards of `owner`'s hand outside what V tracks or knows by name
    /// (amendment 43.8: the hand count, on the wire, less the known facts).
    fn state_hand_untracked(&self, owner: PlayerId) -> usize {
        let untracked = self
            .objs
            .iter()
            .filter(|o| {
                o.exists && o.owner == Some(owner) && o.zone == Some(Zone::Hand) && !o.tracked
            })
            .count();
        let known = if owner == self.opp() {
            self.hand.iter().filter(|f| f.known).count()
        } else {
            0
        };
        untracked.saturating_sub(known)
    }

    /// Issue 751: a token or spell copy in the opponent's hand that has
    /// ceased to exist there (111.8, 707.10). `cease_to_exist` drops it from
    /// the hand list with no event and no note and leaves its zone and
    /// generation as they were, so no later event moves it, and the walk
    /// would count it in `state_hand_untracked` for the rest of the game:
    /// the survivor tree would never be cleared and the R8 latch never
    /// released. Such an object stops existing at the next settle. Like the
    /// library side (issue 744), the test reads only public facts: a token or
    /// copy, its generation, and whether the native hand still holds it. It
    /// was already untracked (`live_outside_pool_v1` reads the same hand
    /// list) or is a kept copy that stays tracked, so tracking does not
    /// change. V's own hand is left as it is:
    /// nothing counts it, and its objects stay tracked there. Only a token or
    /// spell copy that entered the opponent's hand through an event can
    /// match, so a walk in which none did is unchanged.
    #[allow(
        clippy::needless_range_loop,
        reason = "the index is also the object id"
    )]
    fn ceased_in_opponent_hand(&mut self) {
        let opp = self.opp();
        for i in 0..self.objs.len() {
            let o = &self.objs[i];
            if !(o.exists && o.zone == Some(Zone::Hand) && o.owner == Some(opp)) {
                continue;
            }
            let id = ObjectId(i as u32);
            let native = self.state.objects.get(id);
            if (native.v4.is_token || native.spell_copy_origin.is_some())
                && native.zone == Zone::Hand
                && native.zone_change_count == o.moves
                && !self.state.players[opp.index()].hand.contains(&id)
            {
                self.objs[i].exists = false;
            }
        }
    }

    fn moved(&mut self, id: ObjectId, zone: Zone) {
        let before = self.objs[id.0 as usize].zone;
        self.prev_zones.push((id, before));
        let o = &mut self.objs[id.0 as usize];
        o.zone = Some(zone);
        o.moves += 1;
        if zone != Zone::Library {
            self.library_public.remove(&id);
        }
    }

    /// Issue 713: a move into or out of `owner`'s library. A token or spell
    /// copy that enters it is at the position its insertion note names, or
    /// anywhere in the library when no note names one. A move with no
    /// position note shifts every other public object's position in that
    /// library by at most one, in a direction V cannot tell.
    fn library_public_move(
        &mut self,
        id: ObjectId,
        owner: PlayerId,
        out: bool,
        into: bool,
        positions: &[&ObservationNoteV1],
    ) {
        let noted = |insertion: bool| -> Vec<u32> {
            positions
                .iter()
                .filter_map(|n| match n.kind {
                    ObservationNoteKindV1::LibraryInsertion { owner: o, position }
                        if insertion && o == owner =>
                    {
                        Some(position)
                    }
                    ObservationNoteKindV1::LibraryRemoval { owner: o, position }
                        if !insertion && o == owner =>
                    {
                        Some(position)
                    }
                    _ => None,
                })
                .collect()
        };
        let inserted = noted(true);
        let unnoted_in = into && inserted.is_empty();
        let unnoted_out = out && noted(false).is_empty();
        if unnoted_in || unnoted_out {
            for (other, set) in self.library_public.iter_mut() {
                if *other == id || self.objs[other.0 as usize].owner != Some(owner) {
                    continue;
                }
                *set = set
                    .iter()
                    .flat_map(|&x| {
                        let up = unnoted_in.then_some(x + 1);
                        let down = if unnoted_out { x.checked_sub(1) } else { None };
                        std::iter::once(x).chain(up).chain(down)
                    })
                    .collect();
            }
        }
        let o = self.state.objects.get(id);
        if into && (o.v4.is_token || o.spell_copy_origin.is_some()) {
            let possible = match inserted.as_slice() {
                [position] => BTreeSet::from([*position]),
                _ => (0..self.library_count(owner)).collect(),
            };
            self.library_public.insert(id, possible);
        }
    }

    /// Issue 713: carries the positions V cannot rule out for each token or
    /// spell copy in a library through one note, by the rules `note` applies
    /// to `library`. A shuffle makes every position possible; a reorder or
    /// a scry V does not see makes every position it touched possible; a
    /// look, reorder or scry V sees fixes or excludes positions; a removal
    /// or an insertion at a public position shifts them.
    fn note_library_public(&mut self, kind: &ObservationNoteKindV1) {
        use ObservationNoteKindV1 as K;
        let owner = match kind {
            K::LibraryRandomized { owner }
            | K::LibraryLooked { owner, .. }
            | K::LibraryReordered { owner, .. }
            | K::LibraryScried { owner, .. }
            | K::LibraryRemoval { owner, .. }
            | K::LibraryInsertion { owner, .. } => *owner,
            K::HandCardRevealed { .. } => return,
        };
        if self.library_public.is_empty() {
            return;
        }
        let viewer = self.viewer;
        let length = self.library_count(owner);
        for (id, set) in self.library_public.iter_mut() {
            if self.objs[id.0 as usize].owner != Some(owner) {
                continue;
            }
            let id = *id;
            let old = std::mem::take(set);
            *set = match kind {
                K::LibraryRandomized { .. } => (0..length).collect(),
                K::LibraryLooked {
                    observer,
                    positions,
                    ..
                } => {
                    if *observer != viewer {
                        old
                    } else if let Some((p, _)) = positions.iter().find(|(_, o)| *o == id) {
                        BTreeSet::from([*p])
                    } else {
                        old.into_iter()
                            .filter(|x| positions.iter().all(|(p, _)| p != x))
                            .collect()
                    }
                }
                K::LibraryReordered {
                    ordered,
                    revealed_to,
                    ..
                } => {
                    let len = ordered.len() as u32;
                    if revealed_to.contains(&viewer) {
                        match ordered.iter().position(|o| *o == id) {
                            Some(k) => BTreeSet::from([k as u32]),
                            None => old.into_iter().filter(|x| *x >= len).collect(),
                        }
                    } else if old.iter().any(|x| *x < len) {
                        old.into_iter().chain(0..len).collect()
                    } else {
                        old
                    }
                }
                K::LibraryScried {
                    retained_top,
                    ordered_bottom,
                    ..
                } => {
                    let top = retained_top.len() as u32;
                    let bottom = ordered_bottom.len() as u32;
                    let prefix = top + bottom;
                    let first_bottom = length.saturating_sub(bottom);
                    let mut new: BTreeSet<u32> = old
                        .iter()
                        .filter(|x| **x >= prefix)
                        .map(|x| x - bottom)
                        .collect();
                    if owner == viewer {
                        if let Some(k) = retained_top.iter().position(|o| *o == id) {
                            new = BTreeSet::from([k as u32]);
                        } else if let Some(k) = ordered_bottom.iter().position(|o| *o == id) {
                            new = BTreeSet::from([first_bottom + k as u32]);
                        }
                    } else if old.iter().any(|x| *x < prefix) {
                        new.extend(0..top);
                        new.extend(first_bottom..length);
                    }
                    new
                }
                K::LibraryRemoval { position, .. } => old
                    .into_iter()
                    .filter(|x| x != position)
                    .map(|x| if x > *position { x - 1 } else { x })
                    .collect(),
                K::LibraryInsertion { position, .. } => old
                    .into_iter()
                    .map(|x| if x >= *position { x + 1 } else { x })
                    .collect(),
                K::HandCardRevealed { .. } => old,
            };
        }
    }

    fn event(&mut self, event: &CommittedEvent, index: usize, positions: &[&ObservationNoteV1]) {
        if self.visibility_v2 {
            match event {
                CommittedEvent::ZoneChange { object, .. }
                | CommittedEvent::SpellCast { spell: object, .. } => {
                    let visible = self
                        .state
                        .observation_journal
                        .visibility_v2(index, *object)
                        .is_some_and(|mask| mask & (1 << self.viewer.index()) != 0);
                    self.objs[object.0 as usize].hidden_v2 = !visible;
                }
                CommittedEvent::TurnedFaceUp { object, .. } => {
                    self.objs[object.0 as usize].hidden_v2 = false;
                    self.settle(&[*object]);
                    return;
                }
                _ => {}
            }
        }
        // Amendment 43.8: the search mark follows the wire events V receives
        // (kernel_history_v2.py `_event`): set by a `zone_move` from library
        // to hand, cleared by every other event the adapter emits, untouched
        // by committed events it does not emit.
        match event {
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Library,
                to: Zone::Hand,
                ..
            } => {
                let owner = self.owner(*object);
                if self.search_mark != Some(owner) {
                    self.search_unknown = 0;
                    self.search_known.clear();
                }
                self.search_mark = Some(owner);
            }
            CommittedEvent::Draw {
                object: Some(_), ..
            }
            | CommittedEvent::ZoneChange { .. }
            | CommittedEvent::CreateToken { .. } => {
                self.search_mark = None;
            }
            CommittedEvent::UpkeepBegan { .. } => {
                self.search_mark = None;
                self.turn_starts.push(self.item);
            }
            CommittedEvent::SpellCast { spell, .. } => {
                let copy = self.state.objects.get(*spell).spell_copy_origin.is_some();
                if !copy && self.objs[spell.0 as usize].zone != Some(Zone::Stack) {
                    self.search_mark = None;
                }
            }
            _ => {}
        }
        match event {
            CommittedEvent::Draw { player, object } => {
                let Some(id) = *object else {
                    self.settle(&[]);
                    return;
                };
                let was = self.objs[id.0 as usize].tracked;
                let from_library = self.objs[id.0 as usize].zone == Some(Zone::Library);
                self.moved(id, Zone::Hand);
                if from_library {
                    self.library_public_move(id, *player, true, false, positions);
                }
                self.library_to_hand(id, *player);
                let named = *player == self.viewer;
                if !named && !was && from_library {
                    self.transfers.push(TransferV1 {
                        item: self.item,
                        owner: *player,
                        dir: TransferDirV1::Draw,
                    });
                    self.top_draws.push((self.item, *player));
                }
                if from_library {
                    self.draw_from_top(*player, !named && !was);
                }
                // Prior tracking identifies the moved card only if V still
                // tracks it after the move (a known library card drawn); an
                // unidentified departure never names it.
                let observed: Vec<ObjectId> = if named || (was && self.is_tracked_now(id)) {
                    vec![id]
                } else {
                    vec![]
                };
                self.settle(&observed);
            }
            CommittedEvent::ZoneChange {
                object, from, to, ..
            } => {
                let id = *object;
                let was = self.objs[id.0 as usize].tracked;
                let owner = self.owner(id);
                let token_or_copy = {
                    let o = self.state.objects.get(id);
                    o.v4.is_token || o.spell_copy_origin.is_some()
                };
                if !self.objs[id.0 as usize].exists {
                    self.objs[id.0 as usize].exists = true;
                }
                // Whether V knows anything about the hand a card leaves.
                let informative = owner == self.opp()
                    && (!self.hand.is_empty() || !self.survivors.is_empty() || self.r8_latch);
                self.moved(id, *to);
                if *from == Zone::Library || *to == Zone::Library {
                    self.library_public_move(
                        id,
                        owner,
                        *from == Zone::Library,
                        *to == Zone::Library,
                        positions,
                    );
                }
                let public = is_public(*from) || is_public(*to);
                let named = (public || owner == self.viewer) && !self.objs[id.0 as usize].hidden_v2;
                if !token_or_copy {
                    self.hand_move(id, owner, *from, *to, named);
                }
                if *from == Zone::Library && *to == Zone::Hand && !named && !was {
                    self.transfers.push(TransferV1 {
                        item: self.item,
                        owner,
                        dir: TransferDirV1::Draw,
                    });
                }
                let put_back = *from == Zone::Hand && *to == Zone::Library && !named;
                if put_back {
                    let record = if owner == self.opp() {
                        std::mem::take(&mut self.last_departure)
                    } else {
                        Vec::new()
                    };
                    self.put_backs_on_top[owner.index()].push(PutBackV1 {
                        informative,
                        record,
                    });
                    // On top only when the insertion note says position 0;
                    // anywhere else (or unknown) the order is uncertain.
                    let at_top = positions.iter().any(|n| {
                        matches!(n.kind, ObservationNoteKindV1::LibraryInsertion { owner: o, position: 0 } if o == owner)
                    });
                    if !at_top {
                        self.put_backs_scrambled[owner.index()] = true;
                    }
                } else if (*from == Zone::Library || *to == Zone::Library)
                    && !self.put_backs_on_top[owner.index()].is_empty()
                {
                    // Any other move into or out of that library (a search,
                    // a mill, an identified card put on top) disturbs the
                    // put-back cards' positions.
                    self.put_backs_scrambled[owner.index()] = true;
                }
                if put_back {
                    self.transfers.push(TransferV1 {
                        item: self.item,
                        owner,
                        dir: TransferDirV1::PutBack,
                    });
                }
                // Prior tracking identifies the moved card only if V still
                // tracks it after the move (a known library card drawn); an
                // unidentified departure never names it.
                let observed: Vec<ObjectId> = if named || (was && self.is_tracked_now(id)) {
                    vec![id]
                } else {
                    vec![]
                };
                self.settle(&observed);
            }
            CommittedEvent::SpellCopyCreatedV1 { copy, origin, .. } => {
                // A producer puts a fresh object directly on the stack. It
                // never leaves a hand and never emits SpellCast. Only open
                // a span from a public parent, never from a hidden printing
                // or a historical template in a previously exported world. A
                // Storm trigger still copies a spell that was countered in
                // response: V saw that spell on the stack until it left.
                let g = origin.parent_stack_zone_change_count;
                let seen = self.objs.get(origin.parent.0 as usize).is_some_and(|p| {
                    let there = p.tracked && p.zone == Some(Zone::Stack) && p.moves == g;
                    let left = |s: &SpanV1| {
                        s.start_gen <= g
                            && s.end.is_some_and(|end| {
                                end.from == Zone::Stack
                                    && end.last_gen == g + u32::from(end.entered)
                            })
                    };
                    there || (self.for_export && p.spans.iter().any(left))
                });
                if seen
                    && self
                        .objs
                        .get(copy.0 as usize)
                        .is_some_and(|o| !o.exists && !o.hidden_v2)
                    && self
                        .state
                        .objects
                        .try_get(*copy)
                        .is_some_and(|o| o.spell_copy_origin == Some(*origin))
                {
                    let o = &mut self.objs[copy.0 as usize];
                    o.exists = true;
                    o.zone = Some(Zone::Stack);
                    self.settle(&[*copy]);
                } else {
                    self.settle(&[]);
                }
            }
            CommittedEvent::SpellCopyCeasedV1 {
                copy,
                stack_item_id,
            } => {
                // No zone change. Damage before this point keeps its
                // event-time proof. Unreferenced copies get no live handle.
                let created = self
                    .objs
                    .get(copy.0 as usize)
                    .and_then(|o| o.spans.last())
                    .and_then(|span| self.state.engine.event_history.get(span.start_event));
                if !self.kept_copies.contains(copy)
                    && matches!(created,
                    Some(CommittedEvent::SpellCopyCreatedV1 { copy: made, stack_item_id: row, .. })
                        if made == copy && row == stack_item_id)
                {
                    self.objs[copy.0 as usize].exists = false;
                }
                self.settle(&[]);
            }
            CommittedEvent::SpellCast { spell, .. } => {
                let id = *spell;
                let copy = self.state.objects.get(id).spell_copy_origin.is_some();
                let o = &mut self.objs[id.0 as usize];
                if copy {
                    // A spell copy is created on the stack at generation 0.
                    o.exists = true;
                    o.zone = Some(Zone::Stack);
                    let observed = [id];
                    let named = !o.hidden_v2;
                    self.settle(if named { &observed } else { &[] });
                    return;
                }
                let source = o.zone;
                if source == Some(Zone::Stack) {
                    let observed = [id];
                    let named = !o.hidden_v2;
                    self.settle(if named { &observed } else { &[] });
                    return;
                }
                let was = o.tracked;
                let owner = self.owner(id);
                self.moved(id, Zone::Stack);
                let named = !self.objs[id.0 as usize].hidden_v2;
                if let Some(source) = source {
                    self.hand_move(id, owner, source, Zone::Stack, named);
                }
                let _ = was;
                let observed = [id];
                self.settle(if named { &observed } else { &[] });
            }
            CommittedEvent::CreateToken { object, .. } => {
                // A token is created on the battlefield at generation 0.
                let id = *object;
                let o = &mut self.objs[id.0 as usize];
                o.exists = true;
                o.zone = Some(Zone::Battlefield);
                self.settle(&[id]);
            }
            _ => self.settle(&[]),
        }
    }

    fn note(&mut self, note: &ObservationNoteV1) {
        let viewer = self.viewer;
        self.note_library_public(&note.kind);
        match &note.kind {
            ObservationNoteKindV1::LibraryRandomized { owner } => {
                self.search_mark = None;
                self.reorders.push((self.item, *owner));
                let records: Vec<u64> = self.put_backs_on_top[owner.index()]
                    .drain(..)
                    .flat_map(|x| x.record)
                    .collect();
                if *owner == self.opp() {
                    self.survivors.unpin(&records, &[]);
                }
                self.put_backs_scrambled[owner.index()] = false;
                self.library[owner.index()].clear();
                self.settle(&[]);
            }
            ObservationNoteKindV1::LibraryLooked {
                observer,
                owner,
                positions,
            } => {
                if *observer != viewer {
                    self.settle(&[]);
                    return;
                }
                self.search_mark = None;
                let gone: Vec<u32> = positions.iter().map(|(p, _)| *p).collect();
                let natives: Vec<ObjectId> = positions.iter().map(|(_, o)| *o).collect();
                let lib = &mut self.library[owner.index()];
                lib.retain(|p, o| !gone.contains(p) && !natives.contains(o));
                let mut observed = Vec::new();
                for (p, id) in positions {
                    self.library[owner.index()].insert(*p, *id);
                    observed.push(*id);
                }
                self.settle(&observed);
            }
            ObservationNoteKindV1::LibraryReordered {
                owner,
                ordered,
                revealed_to,
            } => {
                self.search_mark = None;
                self.reorders.push((self.item, *owner));
                // Put-back cards stay among the top cards: no reset; their
                // positions are no longer certain (R8 latch).
                if !self.put_backs_on_top[owner.index()].is_empty() {
                    self.put_backs_scrambled[owner.index()] = true;
                }
                if *owner == self.opp()
                    && self.put_backs_on_top[owner.index()]
                        .iter()
                        .any(|x| x.informative)
                {
                    self.r8_latch = true;
                }
                let len = ordered.len() as u32;
                self.library[owner.index()].retain(|p, _| *p >= len);
                let mut observed = Vec::new();
                if revealed_to.contains(&viewer) {
                    for (p, id) in ordered.iter().enumerate() {
                        self.library[owner.index()].insert(p as u32, *id);
                        observed.push(*id);
                    }
                }
                self.settle(&observed);
            }
            ObservationNoteKindV1::LibraryScried {
                owner,
                retained_top,
                ordered_bottom,
            } => {
                self.search_mark = None;
                self.reorders.push((self.item, *owner));
                // Put-back cards stay among the top cards: no reset; their
                // positions are no longer certain (R8 latch).
                if !self.put_backs_on_top[owner.index()].is_empty() {
                    self.put_backs_scrambled[owner.index()] = true;
                }
                if *owner == self.opp()
                    && self.put_backs_on_top[owner.index()]
                        .iter()
                        .any(|x| x.informative)
                {
                    self.r8_latch = true;
                }
                let top = retained_top.len() as u32;
                let bottom = ordered_bottom.len() as u32;
                let prefix = top + bottom;
                let length = self.library_count(*owner);
                let old = std::mem::take(&mut self.library[owner.index()]);
                let mut updated: BTreeMap<u32, ObjectId> = old
                    .iter()
                    .filter(|(p, _)| **p >= prefix)
                    .map(|(p, o)| (*p - bottom, *o))
                    .collect();
                let mut observed = Vec::new();
                if *owner == viewer {
                    for (p, id) in retained_top.iter().enumerate() {
                        updated.insert(p as u32, *id);
                        observed.push(*id);
                    }
                    for (offset, id) in ordered_bottom.iter().enumerate() {
                        updated.insert(length - bottom + offset as u32, *id);
                        observed.push(*id);
                    }
                } else if prefix == 1 {
                    let first = retained_top.iter().chain(ordered_bottom).next().copied();
                    if let (Some(fact), Some(first)) = (old.get(&0), first) {
                        if *fact == first {
                            updated.insert(if bottom > 0 { length - 1 } else { 0 }, *fact);
                            observed.push(*fact);
                        }
                    }
                }
                self.library[owner.index()] = updated;
                self.settle(&observed);
            }
            ObservationNoteKindV1::HandCardRevealed {
                observer,
                owner,
                object,
            } => {
                // The historical native move-to-hand helper emits a reveal
                // even from concealed exile. Its event-anchored note is not
                // evidence of a public identity in v2. A genuinely subsequent
                // reveal has a later history_len and is still read normally.
                if self.visibility_v2
                    && matches!(self.state.engine.event_history.get(note.history_len),
                        Some(CommittedEvent::ZoneChange { object: moved, to: Zone::Hand, .. })
                        if moved == object)
                    && self
                        .state
                        .observation_journal
                        .visibility_v2(note.history_len, *object)
                        .is_some_and(|mask| mask & (1 << viewer.index()) == 0)
                {
                    self.settle(&[]);
                    return;
                }
                if *observer != viewer {
                    self.settle(&[]);
                    return;
                }
                if *owner == viewer {
                    self.search_mark = None;
                    self.settle(&[]);
                    return;
                }
                let id = *object;
                let native = self.state.objects.get(id);
                let token = native.v4.is_token || native.spell_copy_origin.is_some();
                if live_outside_pool_v1(self.state, id, Zone::Hand) || (self.for_export && token) {
                    // A token or spell copy in the hand is public and tracked
                    // (issue 713): the engine's reveal note names no hidden
                    // card, so it is no hand fact and no reveal-triggered
                    // refusal of a reference to an earlier incarnation. The
                    // search mark is cleared as the ordinary path clears it
                    // for a reveal outside a search run (the token's own zone
                    // move already cleared it). For an export the same holds
                    // once the token has ceased.
                    self.search_mark = None;
                    self.settle(&[]);
                    return;
                }
                let card_def = self.card_def(id);
                // Amendment 43.8 revision b (lead ruling 15): reveals are read
                // by name only. No reveal is provably not an aborted cast's,
                // so every one triggers the moves-without-events rule.
                if !self.first_hand_reveals.iter().any(|&(_, d)| d == card_def) {
                    self.first_hand_reveals.push((self.item, card_def));
                }
                if self.search_mark == Some(*owner) {
                    // In a search run the reveal may be a search outcome: it
                    // may locate a card outside the hand (R8b, applied before
                    // the reveal's own update; ruling 44) and may be a card
                    // entering the hand (a seam event).
                    self.survivors.taint_name(card_def);
                    self.seams.push((self.item, card_def));
                    if let Some(pos) = self.search_known.iter().position(|d| *d == card_def) {
                        // (a) The run's known move of the name and a
                        // re-revealed card of the name claim the same.
                        self.search_known.remove(pos);
                    } else if let Some(pos) = self
                        .hand
                        .iter()
                        .position(|f| !f.known && f.card_def == card_def)
                    {
                        // (b) A count fact of the name becomes a known fact
                        // (the adapter binds a reveal to an unbound fact):
                        // the claims stay the same multiset.
                        self.hand.remove(pos);
                        self.survivors.tracked_in_place(card_def);
                        self.hand.push(HandFactV1 {
                            card_def,
                            how: FactHowV1::Revealed,
                            known: true,
                        });
                    } else if self.search_unknown > 0 {
                        // (c) The 43.8 search-run reading: a moved card, its
                        // own fact. It can over-claim after a private move
                        // and an aborted cast's re-reveal (Sol code review 1,
                        // finding 1); under revision c (lead ruling 15,
                        // fallback D) these facts reach only the validity
                        // mutants and the harness, never P.
                        self.search_unknown -= 1;
                        self.entries.push((self.item, card_def));
                        self.hand.push(HandFactV1 {
                            card_def,
                            how: FactHowV1::Revealed,
                            known: true,
                        });
                    } else {
                        self.revealed_in_hand(card_def);
                    }
                } else {
                    self.search_mark = None;
                    self.revealed_in_hand(card_def);
                }
                // The opponent's hand is opaque (43.7): the reveal names a
                // card, never a copy V follows.
                self.settle(&[]);
            }
            ObservationNoteKindV1::LibraryRemoval { owner, position } => {
                let lib = std::mem::take(&mut self.library[owner.index()]);
                let captured = lib.get(position).copied();
                self.library[owner.index()] = lib
                    .into_iter()
                    .filter(|(p, _)| p != position)
                    .map(|(p, o)| (if p > *position { p - 1 } else { p }, o))
                    .collect();
                self.removed.push((*owner, captured));
                // Tracking settles with the move this note belongs to, so an
                // identified move keeps its span.
            }
            ObservationNoteKindV1::LibraryInsertion { owner, position } => {
                let lib = std::mem::take(&mut self.library[owner.index()]);
                self.library[owner.index()] = lib
                    .into_iter()
                    .map(|(p, o)| (if p >= *position { p + 1 } else { p }, o))
                    .collect();
            }
        }
    }

    /// A draw from the top of `player`'s library. With the order certain it
    /// takes the newest put-back's card: an unidentified draw of a card from
    /// a hand V knew about undoes that put-back's removal (the draw-back
    /// amendment to 6.4, Sol-reviewed); an identified one just retires the
    /// record. If the undo cannot be done soundly, or the order is uncertain
    /// while an informative put-back remains, R8 latches (ruling 40.4).
    fn draw_from_top(&mut self, player: PlayerId, unidentified: bool) {
        let opp = self.opp();
        let p = player.index();
        if self.put_backs_scrambled[p] {
            let informative = self.put_backs_on_top[p].iter().any(|x| x.informative);
            if unidentified && informative && player == opp {
                self.r8_latch = true;
            }
            return;
        }
        let Some(top) = self.put_backs_on_top[p].pop() else {
            return;
        };
        if player != opp {
            return;
        }
        let undone =
            !unidentified || !top.informative || self.survivors.undo_departure(&top.record);
        let keep: Vec<u64> = self.put_backs_on_top[p]
            .iter()
            .flat_map(|x| x.record.iter().copied())
            .collect();
        self.survivors.unpin(&top.record, &keep);
        if !undone {
            self.r8_latch = true;
        }
    }

    /// Issue 744: the owner of the library `event` moves a card out of, as
    /// the walk sees it before the event (a draw, a zone change from a
    /// library, a spell cast from one).
    fn library_departure(&self, event: &CommittedEvent) -> Option<PlayerId> {
        let in_library = |id: &ObjectId| self.objs[id.0 as usize].zone == Some(Zone::Library);
        match event {
            CommittedEvent::Draw {
                player,
                object: Some(id),
            } if in_library(id) => Some(*player),
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Library,
                ..
            } => Some(self.owner(*object)),
            CommittedEvent::SpellCast { spell, .. } if in_library(spell) => {
                Some(self.owner(*spell))
            }
            _ => None,
        }
    }

    /// Issue 744: a library removal note that no event claims. The engine
    /// writes one when a token or spell copy in a library ceases to exist
    /// (111.8, 707.10): `cease_to_exist` drops it from the library list with
    /// no event and leaves its zone and generation as they were, so no later
    /// event moves it. Such an object of that owner, still in the walk's
    /// library, stops existing here, so `library_count` no longer counts it.
    /// Only a token or spell copy that entered a library through an event can
    /// match, so a walk in which none did is unchanged.
    fn removal_without_event(&mut self, kind: &ObservationNoteKindV1) {
        let Some(owner) = library_removal_owner(kind) else {
            return;
        };
        let ceased = (0..self.objs.len() as u32).map(ObjectId).find(|&id| {
            let o = &self.objs[id.0 as usize];
            if !(o.exists && o.zone == Some(Zone::Library) && o.owner == Some(owner)) {
                return false;
            }
            let native = self.state.objects.get(id);
            (native.v4.is_token || native.spell_copy_origin.is_some())
                && native.zone == Zone::Library
                && native.zone_change_count == o.moves
                && !self.state.players[owner.index()].library.contains(&id)
        });
        if let Some(id) = ceased {
            self.objs[id.0 as usize].exists = false;
            self.library_public.remove(&id);
        }
    }

    fn library_count(&self, owner: PlayerId) -> u32 {
        self.objs
            .iter()
            .filter(|o| o.exists && o.zone == Some(Zone::Library) && o.owner == Some(owner))
            .count() as u32
    }

    /// A known library card that reaches its owner's hand stays known to V
    /// by name: V knew the card at the removed library position (the
    /// removal note captured V's positional fact).
    fn library_to_hand(&mut self, id: ObjectId, owner: PlayerId) {
        if owner == self.viewer {
            return;
        }
        let known = self
            .removed
            .iter()
            .any(|(o, captured)| *o == owner && *captured == Some(id));
        if self.search_mark == Some(owner) {
            if known {
                self.search_known.push(self.card_def(id));
            } else {
                self.search_unknown += 1;
            }
        }
        if known {
            let card_def = self.card_def(id);
            self.hand.push(HandFactV1 {
                card_def,
                how: FactHowV1::Tracked,
                known: true,
            });
            self.seams.push((self.item, card_def));
            self.entries.push((self.item, card_def));
        }
    }

    /// Amendment 43.8: a reveal of a card named `card_def` in the
    /// opponent's hand. A reveal and a re-reveal look alike on the wire, so
    /// it adds the name to L only when V knows no card of that name there;
    /// then the card is no longer an unknown one (a count fact of the name
    /// and one copy of it in every survivor node go: 6.4 "tracked in
    /// place"). Otherwise nothing changes.
    fn revealed_in_hand(&mut self, card_def: u16) {
        if self.hand.iter().any(|f| f.known && f.card_def == card_def) {
            return;
        }
        if let Some(pos) = self
            .hand
            .iter()
            .position(|f| !f.known && f.card_def == card_def)
        {
            self.hand.remove(pos);
        }
        self.survivors.tracked_in_place(card_def);
        self.hand.push(HandFactV1 {
            card_def,
            how: FactHowV1::Revealed,
            known: true,
        });
    }

    fn hand_move(&mut self, id: ObjectId, owner: PlayerId, from: Zone, to: Zone, named: bool) {
        if owner == self.viewer {
            return;
        }
        let card_def = self.card_def(id);
        if to == Zone::Hand && from != Zone::Hand {
            if is_public(from) && (!self.visibility_v2 || named) {
                self.hand.push(HandFactV1 {
                    card_def,
                    how: FactHowV1::FromPublicZone,
                    known: true,
                });
                self.seams.push((self.item, card_def));
                self.entries.push((self.item, card_def));
            } else if from == Zone::Library {
                self.library_to_hand(id, owner);
            }
            return;
        }
        if from != Zone::Hand || to == Zone::Hand {
            return;
        }
        if (!self.visibility_v2 && is_public(to)) || named {
            // Amendment 43.8: an identified departure names a card, never a
            // copy. A departing known X and a departing unknown X look alike
            // on the wire: a known fact of the name ends first, and the
            // survivor tree is untouched then (H - L keeps its multiset of
            // names either way); otherwise a count fact of the name ends and
            // every node loses one copy of the name.
            self.seams.push((self.item, card_def));
            self.departures.push((self.item, card_def));
            if let Some(pos) = self
                .hand
                .iter()
                .position(|f| f.known && f.card_def == card_def)
            {
                self.hand.remove(pos);
                return;
            }
            if let Some(pos) = self
                .hand
                .iter()
                .position(|f| !f.known && f.card_def == card_def)
            {
                self.hand.remove(pos);
            }
            self.survivors.identified_departure(card_def);
            return;
        }
        // An unidentified card left to a hidden zone: each name loses one
        // fact, every remaining fact becomes a count fact, and the survivor
        // tree takes the known names as T (6.4). No card stays tied to a
        // fact (the adapter unbinds every fact here; Sol code review 2).
        let known_names: Vec<u16> = self
            .hand
            .iter()
            .filter(|f| f.known)
            .map(|f| f.card_def)
            .collect();
        self.departure_known.push((self.item, known_names.clone()));
        self.last_departure = self
            .survivors
            .unidentified_departure(&known_names, to == Zone::Library);
        let mut seen = std::collections::BTreeSet::new();
        let mut kept = Vec::new();
        for fact in self.hand.iter().rev() {
            if seen.contains(&fact.card_def) {
                kept.push(HandFactV1 {
                    known: false,
                    ..*fact
                });
            } else {
                seen.insert(fact.card_def);
            }
        }
        kept.reverse();
        self.hand = kept;
    }
}
