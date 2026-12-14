//! Validate column bounds and legal mapping before building any model rows.
use super::super::SplitMixV1;
use super::layout::{Layout, ABILITY, LEAF, PLAYER, ROOT};
use super::rows::Rows;
use super::OutputV1;
use crate::actor_graph_v1::{feature, ActorGraphV1, ACTOR_GRAPH_PROFILE_V1};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(super) struct Graph<'a> {
    input: &'a ActorGraphV1,
    kinds: Vec<usize>,
    players: [usize; 2],
    children: Vec<Vec<(usize, usize)>>,
}

impl Layout {
    pub fn check<'a>(&self, input: &'a ActorGraphV1) -> Result<Graph<'a>, String> {
        let r = &input.record;
        let n = r.indices.len();
        let e = r.edge_parent.len();
        if input.profile != ACTOR_GRAPH_PROFILE_V1
            || n > 4096
            || e > 8192
            || n != r.values.len()
            || e != r.edge_child.len()
            || e != r.edge_label.len()
            || input.live_rows.is_empty()
            || input.live_rows.len() > 256
            || r.policy_node.len() > 256
        {
            return Err("invalid entity graph profile, size or columns".into());
        }
        let mut players = vec![];
        let mut roots = 0;
        let mut entities = 0;
        let mut kinds = Vec::with_capacity(n);
        for (i, id) in r.indices.iter().enumerate() {
            let k = *self.types.get(id).unwrap_or(&LEAF);
            if k == PLAYER {
                players.push(i);
            }
            if k == ROOT {
                roots += 1;
            }
            if k != LEAF {
                entities += 1;
                if r.values[i] != 0 {
                    return Err("non-leaf scalar".into());
                }
            }
            kinds.push(k);
        }
        if roots != 1 || players.len() != 2 || entities > 255 {
            return Err("entity counts outside the native profile".into());
        }

        let decider = feature("IsDecisionPlayer");
        let mut actor = None;
        let mut children = vec![vec![]; n];
        let mut seen = BTreeSet::new();
        for ((&parent, &child), label) in r.edge_parent.iter().zip(&r.edge_child).zip(&r.edge_label)
        {
            if parent >= n || child >= n || kinds[parent] == LEAF || !seen.insert((parent, child)) {
                return Err("invalid entity edge".into());
            }
            if r.indices[child] == decider
                && (kinds[parent] != PLAYER || actor.replace(parent).is_some())
            {
                return Err("invalid decision marker".into());
            }
            if kinds[child] != LEAF || self.leaves.contains_key(&r.indices[child]) {
                children[parent].push((child, *self.labels.get(label).unwrap_or(&0)));
            }
        }
        let own = actor.ok_or("missing decision player")?;
        if players[1] == own {
            players.swap(0, 1);
        }
        let mut live = input.live_rows.clone();
        live.sort_unstable();
        if r.action_type == 5 {
            if !r.policy_node.is_empty() || live != [0, 1] {
                return Err("invalid Boolean columns".into());
            }
        } else {
            let mut recorded = r.policy_node.clone();
            recorded.sort_unstable();
            if !matches!(r.action_type, 0 | 1 | 3 | 4)
                || recorded != live
                || live.windows(2).any(|w| w[0] == w[1])
                || live.iter().any(|&i| {
                    i >= n
                        || matches!(kinds[i], ROOT | LEAF)
                        || (r.action_type != 3 && kinds[i] != ABILITY)
                })
            {
                return Err("invalid entity choice mapping".into());
            }
        }
        Ok(Graph {
            input,
            kinds,
            players: [players[0], players[1]],
            children,
        })
    }
}

type Key = [u8; 32];

/// FIFO local rows for exactly one borrowed model. A key includes the prior
/// row and every ordered (label row, context row) read by this layer.
#[derive(Default)]
pub(super) struct Cache {
    entries: BTreeMap<Key, Vec<f32>>,
    order: VecDeque<Key>,
    pub capacity: usize,
    pub work: super::WorkV1,
}

impl Cache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            ..Self::default()
        }
    }

    fn insert(&mut self, key: Key, row: &[f32]) {
        if self.entries.len() == self.capacity {
            let oldest = self.order.pop_front().unwrap();
            self.entries.remove(&oldest);
        }
        self.order.push_back(key);
        self.entries.insert(key, row.to_vec());
    }
}

pub(super) struct Readout {
    pub logits: Vec<(usize, usize)>,
    pub players: [usize; 2],
}

impl Readout {
    pub fn extract(&self, rows: &Rows<'_>) -> Result<OutputV1, String> {
        let [own, other] = self.players.map(|id| rows.values[id][0]);
        if !rows.finite || !(own - other).is_finite() {
            return Err("nonfinite entity network forward".into());
        }
        let logits = self
            .logits
            .iter()
            .map(|&(id, j)| rows.values[id][j])
            .collect();
        Ok(OutputV1 {
            logits,
            value: libm::tanhf(own - other),
        })
    }
}

impl Graph<'_> {
    pub fn forward(
        &self,
        layout: &Layout,
        rows: &mut Rows<'_>,
        cache: &mut Cache,
        mut dropout: Option<&mut SplitMixV1>,
    ) -> Readout {
        let r = &self.input.record;
        let d = layout.recipe.width;
        let n = self.kinds.len();
        let mut hidden = vec![0; n];
        let mut dropped = vec![false; n];
        let mut signatures = vec![[0; 32]; n];
        let decider = feature("IsDecisionPlayer");
        for (i, &kind) in self.kinds.iter().enumerate() {
            let base = rows.parameter(layout.kinds + d * kind, 1.);
            hidden[i] = base;
            signatures[i][0] = kind as u8;
            if kind == LEAF {
                let Some(&index) = layout.leaves.get(&r.indices[i]) else {
                    continue;
                };
                if let Some(rng) = &mut dropout {
                    dropped[i] = rng.unit_f64()
                        < f64::from(layout.recipe.leaf_dropout_ppm) / 1_000_000.
                        && r.indices[i] != decider;
                }
                let emb = rows.parameter(layout.features + d * index, 1.);
                let value = rows.parameter(layout.scalar, r.values[i] as f32 / 20.);
                let feature_row = rows.sum(emb, value);
                hidden[i] = rows.sum(base, feature_row);
                signatures[i][1..5].copy_from_slice(&(index as u32).to_le_bytes());
                signatures[i][5..9].copy_from_slice(&r.values[i].to_le_bytes());
            }
        }
        for (stage, &(kind, layer)) in layout.local.iter().enumerate() {
            let mut updates = vec![];
            for (i, &node_kind) in self.kinds.iter().enumerate() {
                if node_kind != kind {
                    continue;
                }
                let mut key = [0; 32];
                if cache.capacity != 0 {
                    debug_assert!(dropout.is_none());
                    let mut h = Sha256::new();
                    h.update([stage as u8]);
                    h.update(signatures[i]);
                    for &(child, label) in &self.children[i] {
                        h.update((label as u32).to_le_bytes());
                        h.update(signatures[child]);
                    }
                    key = h.finalize().into();
                    if let Some(row) = cache.entries.get(&key) {
                        cache.work.cache_hits += 1;
                        updates.push((i, rows.hit(row.clone()), key));
                        continue;
                    }
                }
                let mut tokens = vec![hidden[i]];
                for &(child, label) in &self.children[i] {
                    if dropped[child] {
                        continue;
                    }
                    let mut token = hidden[child];
                    if label != 0 {
                        let edge = rows.parameter(layout.edges + d * label, 1.);
                        token = rows.sum(token, edge);
                    }
                    tokens.push(token);
                }
                cache.work.local_queries += 1;
                cache.work.local_tokens += tokens.len() as u64;
                let id = rows.block(&tokens, layer, 1)[0];
                if cache.capacity != 0 && rows.finite {
                    cache.insert(key, &rows.values[id]);
                }
                updates.push((i, id, key));
            }
            // Same-type neighbors (including cycles) see the same prior stage.
            for (i, id, key) in updates {
                hidden[i] = id;
                signatures[i] = key;
            }
        }

        let mut global = vec![rows.parameter(layout.cls, 1.)];
        let mut positions = vec![0; n];
        for (i, &kind) in self.kinds.iter().enumerate() {
            if kind != LEAF {
                positions[i] = global.len();
                global.push(hidden[i]);
            }
        }
        for layer in layout.global {
            cache.work.global_queries += global.len() as u64;
            cache.work.global_pairs_per_head += (global.len() * global.len()) as u64;
            global = rows.block(&global, layer, global.len());
        }
        for id in &mut global {
            *id = rows.norm(*id, layout.norm);
        }
        let players = self
            .players
            .map(|i| rows.head(global[positions[i]], layout.value));
        let logits = if r.action_type == 5 {
            let both = rows.head(global[0], layout.binary);
            self.input.live_rows.iter().map(|&i| (both, i)).collect()
        } else {
            let head = if r.action_type == 3 {
                layout.target
            } else {
                layout.priority
            };
            self.input
                .live_rows
                .iter()
                .map(|&i| (rows.head(global[positions[i]], head), 0))
                .collect()
        };
        Readout { logits, players }
    }
}
