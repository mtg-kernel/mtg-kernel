//! Named flat weights in the reference model's named_parameters order.
use super::super::{BlockIdxV1, LayoutBuilderV1, LinearIdxV1, TensorSpecV1};
use crate::actor_graph_v1::feature;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(super) const ROOT: usize = 0;
pub(super) const PLAYER: usize = 1;
pub(super) const ABILITY: usize = 5;
pub(super) const LEAF: usize = 6;
pub(super) const STAGES: [usize; 6] = [PLAYER, 3, 4, 2, ABILITY, ROOT];
const NAMES: [&str; 6] = [
    "ROOT",
    "PLAYER",
    "STACK_OBJECT",
    "PERMANENT",
    "CARD",
    "ABILITY",
];

/// The vocabulary order is part of the model. It must come from training.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecipeV1 {
    pub width: usize,
    pub heads: usize,
    pub hidden: usize,
    pub leaves: Vec<i32>,
    pub labels: Vec<i32>,
    /// Probability in parts per million, applied to known training leaves only.
    pub leaf_dropout_ppm: u32,
}

pub(super) struct Layout {
    pub recipe: RecipeV1,
    pub types: BTreeMap<i32, usize>,
    pub leaves: BTreeMap<i32, usize>,
    pub labels: BTreeMap<i32, usize>,
    pub tensors: Vec<TensorSpecV1>,
    pub total: usize,
    pub scalar: usize,
    pub cls: usize,
    pub features: usize,
    pub kinds: usize,
    pub edges: usize,
    pub local: Vec<(usize, BlockIdxV1)>,
    pub global: [BlockIdxV1; 2],
    pub norm: (usize, usize),
    pub priority: [LinearIdxV1; 2],
    pub target: [LinearIdxV1; 2],
    pub binary: [LinearIdxV1; 2],
    pub value: [LinearIdxV1; 2],
}

impl RecipeV1 {
    pub fn tensors(&self) -> Result<Vec<TensorSpecV1>, String> {
        Ok(Layout::new(self.clone())?.tensors)
    }
}

fn table(keys: &[i32], first: usize) -> BTreeMap<i32, usize> {
    keys.iter()
        .enumerate()
        .map(|(i, &key)| (key, i + first))
        .collect()
}

impl Layout {
    pub fn new(recipe: RecipeV1) -> Result<Self, String> {
        let d = recipe.width;
        if !(1..=256).contains(&d)
            || !(1..=16).contains(&recipe.heads)
            || !d.is_multiple_of(recipe.heads)
            || !(1..=1024).contains(&recipe.hidden)
            || recipe.leaf_dropout_ppm >= 1_000_000
            || recipe.leaves.len() > 65_536
            || recipe.labels.len() > 8_192
        {
            return Err("invalid entity network dimensions or dropout".into());
        }
        let mut type_ids = NAMES.map(feature);
        type_ids[ROOT] = 0;
        let types = table(&type_ids, 0);
        let leaves = table(&recipe.leaves, 0);
        let labels = table(&recipe.labels, 1);
        if leaves.len() != recipe.leaves.len()
            || labels.len() != recipe.labels.len()
            || !leaves.contains_key(&feature("IsDecisionPlayer"))
            || types.keys().any(|id| leaves.contains_key(id))
        {
            return Err("invalid entity vocabulary".into());
        }

        let mut b = LayoutBuilderV1 {
            tensors: vec![],
            total: 0,
        };
        let scalar = b.vector("value_vector".into(), d);
        let cls = b.vector("cls".into(), d);
        let features = b.push("embedding.weight".into(), vec![leaves.len(), d], false);
        let kinds = b.push("type_embedding.weight".into(), vec![LEAF + 1, d], false);
        let edges = b.push(
            "edge_embedding.weight".into(),
            vec![labels.len() + 1, d],
            false,
        );
        let mut layer = |p: String| {
            let qkv = LinearIdxV1 {
                w: b.push(
                    format!("{p}.self_attn.in_proj_weight"),
                    vec![3 * d, d],
                    true,
                ),
                b: b.vector(format!("{p}.self_attn.in_proj_bias"), 3 * d),
                in_dim: d,
                out_dim: 3 * d,
            };
            let proj = b.linear(&format!("{p}.self_attn.out_proj"), d, d);
            let ff0 = b.linear(&format!("{p}.linear1"), d, recipe.hidden);
            let ff2 = b.linear(&format!("{p}.linear2"), recipe.hidden, d);
            BlockIdxV1 {
                qkv,
                proj,
                ff0,
                ff2,
                ln1_g: b.vector(format!("{p}.norm1.weight"), d),
                ln1_b: b.vector(format!("{p}.norm1.bias"), d),
                ln2_g: b.vector(format!("{p}.norm2.weight"), d),
                ln2_b: b.vector(format!("{p}.norm2.bias"), d),
            }
        };
        let mut local = vec![];
        for pass in 0..2 {
            for kind in STAGES {
                local.push((kind, layer(format!("local_layers.{pass}.{}", NAMES[kind]))));
            }
        }
        let global = std::array::from_fn(|i| layer(format!("global_layers.layers.{i}")));
        let norm = (
            b.vector("global_layers.norm.weight".into(), d),
            b.vector("global_layers.norm.bias".into(), d),
        );
        let mut head = |name: &str, out| {
            [
                b.linear(&format!("{name}_head.0"), d, 256),
                b.linear(&format!("{name}_head.2"), 256, out),
            ]
        };
        Ok(Self {
            recipe,
            types,
            leaves,
            labels,
            scalar,
            cls,
            features,
            kinds,
            edges,
            local,
            global,
            norm,
            priority: head("priority", 1),
            target: head("target", 1),
            binary: head("binary", 2),
            value: head("value", 1),
            tensors: b.tensors,
            total: b.total,
        })
    }
}
