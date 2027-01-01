//! In-process direct graph for a bounded subset of player-visible decisions.
//!
//! The only session entry reads the V4 acting-seat view and the matching
//! ordered actions. No encoder below this boundary has a GameState. Keep the
//! issued decision and game binding outside the model, and use the original
//! index of the chosen logit when answering the session.
//!
//! See docs/native_actor_graph_v1.md for limitations. The graph shape matches
//! the direct reader, but the vocabulary includes Kernel-specific features.
use crate::policy_observation_v6::{ObservationV6, PolicyObservationExtensionsV6};
use crate::rl::{
    ActionSemanticV1, CardPrivateV1, CardStableRefV1, KnownLibraryCardV4, ObservationV5,
    PlayerSeatV1, PublicObservationProjectionV5,
};
use crate::rl_session::{FastActorDecisionV1, FastActorSessionV1};
use serde::Serialize;
use std::collections::BTreeMap;

mod actions;
mod position;
#[cfg(test)]
mod tests;

pub const ACTOR_GRAPH_PROFILE_V1: &str = "kernel-direct-actor-graph/v1";

/// Only these columns and live_rows enter the model. No arena identifiers,
/// private action tokens, persistent object handles or state hashes.
#[derive(Debug, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct DirectRecordV1 {
    pub action_type: u8,
    pub indices: Vec<i32>,
    pub values: Vec<i32>,
    pub edge_parent: Vec<usize>,
    pub edge_child: Vec<usize>,
    pub edge_label: Vec<i32>,
    pub policy_node: Vec<usize>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ActorGraphV1 {
    pub profile: &'static str,
    pub record: DirectRecordV1,
    /// One entry per legal action, strictly in the order presented by the
    /// caller. For Boolean choices these are false/true logit columns.
    pub live_rows: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphErrorV1 {
    InvalidDecision,
    UnsupportedObservation,
    UnsupportedPhasing,
    UnsupportedStagedEscape,
    UnsupportedMenu,
    UnresolvedReference,
    AmbiguousEdge,
    InvalidPrefix,
    FeatureCollision,
    IntegerRange,
}

type Error = GraphErrorV1;
type Result<T> = std::result::Result<T, Error>;
type Card = CardStableRefV1;
type Seat = PlayerSeatV1;
type Action = ActionSemanticV1;

impl FastActorSessionV1 {
    /// An additive scorer input. On refusal propagate the error, never
    /// substitute a guessed menu or omit individual legal actions.
    pub fn actor_graph_v1(&self, expected: FastActorDecisionV1) -> Result<ActorGraphV1> {
        let (view, actions) = self
            .actor_visible_decision_v4(expected)
            .map_err(|_| Error::InvalidDecision)?;
        if view.acting_player != expected.acting_player
            || expected.legal_action_count as usize != actions.len()
        {
            return Err(Error::InvalidDecision);
        }
        // The view has no flag for a face-down permanent, and a face-up copy of
        // one shows the same definition. Both players see which of them it is.
        let state = self.game_state();
        let face_up_forms = view.projection.surface.battlefield.iter().flatten();
        let face_up_forms = face_up_forms
            .map(|card| &card.stable)
            .filter(|card| {
                let object = crate::ids::ObjectId(card.arena_id);
                crate::copy_entry_v1::is_face_up_form(state, object)
            })
            .cloned()
            .collect();
        encode_with(&view, &actions, face_up_forms)
    }
}

/// For a producer that already owns a validated, one-pick-at-a-time trigger
/// menu. Supply its actor-only view, prefix and remaining original indices.
/// This function cannot issue a decision or authorize a move.
pub fn trigger_graph_v1(
    view: &ObservationV5,
    prefix: &[usize],
    remaining: &[usize],
) -> Result<ActorGraphV1> {
    if view.projection.phased_out.is_some() {
        return Err(Error::UnsupportedPhasing);
    }
    if view.schema_version != crate::rl::OBSERVATION_SCHEMA_VERSION_V5
        || view.surface_version != crate::surface_v2::H2_PREDICATE_VERSION
        || view.policy_surface_version != crate::policy_surface_v5::POLICY_SURFACE_VERSION
        || !view.known_face_down_cards.is_empty()
    {
        return Err(Error::UnsupportedObservation);
    }
    let visible = Visible {
        actor: view.acting_player,
        projection: &view.projection,
        own: &view.own_hand,
        library: &view.known_library_cards,
        hand: &view.known_hand_cards,
        db: view.card_db_hash,
    };
    let mut b = Builder::new();
    b.position(&visible)?;
    b.triggers(&visible, prefix, remaining)
}

struct Visible<'a> {
    actor: Seat,
    projection: &'a PublicObservationProjectionV5,
    own: &'a [CardPrivateV1],
    library: &'a [Vec<KnownLibraryCardV4>; 2],
    hand: &'a [Vec<CardPrivateV1>; 2],
    db: u64,
}

#[cfg(test)]
fn encode(view: &ObservationV6, actions: &[Action]) -> Result<ActorGraphV1> {
    encode_with(view, actions, Vec::new())
}

/// `face_up_forms` are the face-up permanents with the definition of a
/// face-down one.
fn encode_with(
    view: &ObservationV6,
    actions: &[Action],
    face_up_forms: Vec<Card>,
) -> Result<ActorGraphV1> {
    if view.projection.phased_out.is_some() {
        return Err(Error::UnsupportedPhasing);
    }
    if view.extensions.pending_staged_escape_v1.is_some() {
        return Err(Error::UnsupportedStagedEscape);
    }
    if view.schema_version != crate::policy_observation_v6::OBSERVATION_SCHEMA_VERSION_V6
        || view.surface_version != crate::surface_v2::H2_PREDICATE_VERSION
        || view.policy_surface_version != crate::policy_surface_v5::POLICY_SURFACE_VERSION
        || !view.known_face_down_cards.is_empty()
    {
        return Err(Error::UnsupportedObservation);
    }
    let visible = Visible {
        actor: view.acting_player,
        projection: &view.projection,
        own: &view.own_hand,
        library: &view.known_library_cards,
        hand: &view.known_hand_cards,
        db: view.card_db_hash,
    };
    let mut b = Builder::new();
    b.face_up_forms = face_up_forms;
    b.position(&visible)?;
    b.extensions(&view.extensions)?;
    b.actions(&visible, actions)
}

fn index(seat: Seat) -> usize {
    match seat {
        Seat::P0 => 0,
        Seat::P1 => 1,
    }
}

fn int(value: impl TryInto<i32>) -> Result<i32> {
    value.try_into().map_err(|_| Error::IntegerRange)
}

// XMage feature hash v2. The arithmetic wraps in Java long, including
// abs(Long.MIN_VALUE). Hash the exact bytes (no locale or case folding).
pub(crate) fn feature(name: &str) -> i32 {
    const GOLDEN: u64 = 0x9e37_79b1_85eb_ca87;
    fn mix(mut x: u64) -> u64 {
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    }
    let mut h = mix(GOLDEN ^ (name.len() as u64).wrapping_mul(GOLDEN));
    let mut blocks = name.as_bytes().chunks_exact(8);
    for bytes in &mut blocks {
        h ^= mix(u64::from_le_bytes(bytes.try_into().unwrap()));
        h = h
            .rotate_left(27)
            .wrapping_mul(GOLDEN)
            .wrapping_add(0x1656_67b1_9e37_79f9);
    }
    let mut tail = [0; 8];
    let rest = blocks.remainder();
    tail[..rest.len()].copy_from_slice(rest);
    h ^= mix(u64::from_le_bytes(tail));
    for factor in [0xff51_afd7_ed55_8ccd, 0xc4ce_b9fe_1a85_ec53] {
        h = (h ^ (h >> 33)).wrapping_mul(factor);
    }
    let signed = (h ^ (h >> 33)) as i64;
    (signed.wrapping_abs() % i64::from(i32::MAX)) as i32
}

// Handles are per-call lookups only. Never emit them or iterate private keys
// to establish node order. Only the observation establishes that order.
struct Builder {
    record: DirectRecordV1,
    players: [usize; 2],
    stop: usize,
    stack: Vec<usize>,
    objects: BTreeMap<u32, (Card, usize)>,
    /// See [`encode_with`].
    face_up_forms: Vec<Card>,
    leaves: BTreeMap<(i32, Option<i32>), usize>,
    names: BTreeMap<i32, String>,
    edges: BTreeMap<(usize, usize), usize>,
}

impl Builder {
    fn new() -> Self {
        let mut b = Self {
            record: DirectRecordV1::default(),
            players: [0; 2],
            stop: 0,
            stack: vec![],
            objects: BTreeMap::new(),
            face_up_forms: vec![],
            leaves: BTreeMap::new(),
            names: BTreeMap::new(),
            edges: BTreeMap::new(),
        };
        b.node(0, 0);
        b
    }

    fn node(&mut self, id: i32, value: i32) -> usize {
        let slot = self.record.indices.len();
        self.record.indices.push(id);
        self.record.values.push(value);
        slot
    }

    fn entity(&mut self, kind: &str, name: &str) -> Result<usize> {
        let n = self.node(feature(kind), 0);
        self.leaf(n, name, None, "name")?;
        Ok(n)
    }

    fn symbol(&mut self, name: &str) -> Result<i32> {
        let id = feature(name);
        if let Some(previous) = self.names.get(&id) {
            if previous != name {
                return Err(Error::FeatureCollision);
            }
        } else {
            self.names.insert(id, name.to_owned());
        }
        Ok(id)
    }

    fn edge(&mut self, parent: usize, child: usize, name: &str) -> Result<()> {
        let label = self.symbol(name)?;
        if let Some(&existing) = self.edges.get(&(parent, child)) {
            if self.record.edge_label[existing] != label {
                // A repeated pair cannot represent two roles in a direct graph.
                return Err(Error::AmbiguousEdge);
            }
            return Ok(());
        }
        self.edges
            .insert((parent, child), self.record.edge_label.len());
        self.record.edge_parent.push(parent);
        self.record.edge_child.push(child);
        self.record.edge_label.push(label);
        Ok(())
    }

    fn leaf(&mut self, parent: usize, name: &str, value: Option<i32>, edge: &str) -> Result<()> {
        let id = self.symbol(name)?;
        if id == 0
            || ["PLAYER", "PERMANENT", "STACK_OBJECT", "CARD", "ABILITY"]
                .iter()
                .any(|s| feature(s) == id)
        {
            return Err(Error::FeatureCollision);
        }
        let child = if let Some(&node) = self.leaves.get(&(id, value)) {
            node
        } else {
            let node = self.node(id, value.unwrap_or_default());
            self.leaves.insert((id, value), node);
            node
        };
        self.edge(parent, child, edge)
    }

    fn flag(&mut self, parent: usize, name: &str) -> Result<()> {
        self.leaf(parent, name, None, "NONE")
    }

    fn number(&mut self, parent: usize, name: &str, value: impl TryInto<i32>) -> Result<()> {
        self.leaf(parent, name, Some(int(value)?), "NONE")
    }

    fn player(&self, seat: Seat) -> usize {
        self.players[index(seat)]
    }

    fn resolve(&self, reference: &Card) -> Result<usize> {
        let (live, node) = self
            .objects
            .get(&reference.arena_id)
            .ok_or(Error::UnresolvedReference)?;
        if live != reference {
            return Err(Error::UnresolvedReference);
        }
        Ok(*node)
    }
}
