//! Reverse pass over the rows of one decision. Attention stores one query per
//! local neighborhood. Only the global blocks materialize every query.
use super::super::kernels::{
    gelu_backward_slice_v1, gelu_slice_v1, gemm_v1, layer_norm_row_backward_v1, layer_norm_row_v1,
    softmax_row_v1, InitV1,
};
use super::super::{BlockIdxV1, LinearIdxV1};
use std::rc::Rc;

type Id = usize;

enum Source {
    Constant,
    Parameter(usize, f32),
    Add(Id, Id),
    Linear(Id, LinearIdxV1),
    Norm {
        input: Id,
        gain: usize,
        bias: usize,
        mean: f32,
        inverse: f32,
    },
    Activation(Id, Activation),
    Attention {
        query: Id,
        context: Rc<[Id]>,
        weights: Vec<f32>,
    },
}

#[derive(Clone, Copy)]
enum Activation {
    Gelu,
    Relu,
}

pub(super) struct Rows<'a> {
    parameters: &'a [f32],
    width: usize,
    heads: usize,
    pub values: Vec<Vec<f32>>,
    sources: Vec<Source>,
    pub finite: bool,
}

fn add(to: &mut [f32], from: &[f32]) {
    for (dst, v) in to.iter_mut().zip(from) {
        *dst += *v;
    }
}

impl<'a> Rows<'a> {
    pub fn new(parameters: &'a [f32], width: usize, heads: usize) -> Self {
        Self {
            parameters,
            width,
            heads,
            values: vec![],
            sources: vec![],
            finite: true,
        }
    }

    fn push(&mut self, row: Vec<f32>, source: Source) -> Id {
        self.finite &= row.iter().all(|t| t.is_finite());
        let id = self.values.len();
        self.values.push(row);
        self.sources.push(source);
        id
    }

    pub fn hit(&mut self, row: Vec<f32>) -> Id {
        self.push(row, Source::Constant)
    }

    pub fn parameter(&mut self, offset: usize, scale: f32) -> Id {
        let row = self.parameters[offset..offset + self.width]
            .iter()
            .map(|x| x * scale)
            .collect();
        self.push(row, Source::Parameter(offset, scale))
    }

    pub fn sum(&mut self, left: Id, right: Id) -> Id {
        let mut row = self.values[left].clone();
        add(&mut row, &self.values[right]);
        self.push(row, Source::Add(left, right))
    }

    fn linear(&mut self, input: Id, layer: LinearIdxV1) -> Id {
        let x = &self.values[input];
        let mut row = self.parameters[layer.b..layer.b + layer.out_dim].to_vec();
        for (y, weights) in row
            .iter_mut()
            .zip(self.parameters[layer.w..].chunks_exact(x.len()))
        {
            for (&w, &v) in weights.iter().zip(x) {
                *y += w * v;
            }
        }
        self.push(row, Source::Linear(input, layer))
    }

    pub fn norm(&mut self, input: Id, (gain, bias): (usize, usize)) -> Id {
        let mut y = vec![0.; self.width];
        let (mean, inverse) = layer_norm_row_v1(
            &self.values[input],
            &self.parameters[gain..gain + self.width],
            &self.parameters[bias..bias + self.width],
            &mut y,
        );
        self.finite &= mean.is_finite() && inverse.is_finite() && inverse > 0.;
        self.push(
            y,
            Source::Norm {
                input,
                gain,
                bias,
                mean,
                inverse,
            },
        )
    }

    fn mlp(&mut self, input: Id, [a, b]: [LinearIdxV1; 2], activation: Activation) -> Id {
        let pre = self.linear(input, a);
        let mut y = vec![0.; a.out_dim];
        match activation {
            Activation::Gelu => gelu_slice_v1(&self.values[pre], &mut y),
            Activation::Relu => {
                for (dst, &src) in y.iter_mut().zip(&self.values[pre]) {
                    *dst = src.max(0.);
                }
            }
        }
        let mid = self.push(y, Source::Activation(pre, activation));
        self.linear(mid, b)
    }

    pub fn head(&mut self, input: Id, layers: [LinearIdxV1; 2]) -> Id {
        self.mlp(input, layers, Activation::Relu)
    }

    fn attention(&mut self, query: Id, context: Rc<[Id]>) -> Id {
        let d = self.width;
        let size = d / self.heads;
        let scale = (size as f32).sqrt().recip();
        let mut weights = vec![0.; self.heads * context.len()];
        let mut y = vec![0.; d];
        for (h, probs) in weights.chunks_exact_mut(context.len()).enumerate() {
            let start = h * size;
            let q = &self.values[query][start..start + size];
            for (p, &id) in probs.iter_mut().zip(context.iter()) {
                let k = &self.values[id][d + start..d + start + size];
                *p = q.iter().zip(k).map(|(a, b)| a * b).sum::<f32>() * scale;
            }
            self.finite &= probs.iter().all(|x| x.is_finite());
            softmax_row_v1(probs);
            for (&p, &id) in probs.iter().zip(context.iter()) {
                let v = &self.values[id][2 * d + start..2 * d + start + size];
                for (out, val) in y[start..start + size].iter_mut().zip(v) {
                    *out += p * val;
                }
            }
        }
        self.push(
            y,
            Source::Attention {
                query,
                context,
                weights,
            },
        )
    }

    /// Input ids always refer to the pre-block rows. Local blocks keep just
    /// the first output, global blocks keep all rows.
    pub fn block(&mut self, ids: &[Id], layer: BlockIdxV1, queries: usize) -> Vec<Id> {
        let qkv: Rc<[Id]> = ids
            .iter()
            .map(|&id| {
                let norm = self.norm(id, (layer.ln1_g, layer.ln1_b));
                self.linear(norm, layer.qkv)
            })
            .collect();
        ids.iter()
            .zip(qkv.iter())
            .take(queries)
            .map(|(&input, &q)| {
                let context = self.attention(q, Rc::clone(&qkv));
                let projected = self.linear(context, layer.proj);
                let base = self.sum(input, projected);
                let norm = self.norm(base, (layer.ln2_g, layer.ln2_b));
                let ff = self.mlp(norm, [layer.ff0, layer.ff2], Activation::Gelu);
                self.sum(base, ff)
            })
            .collect()
    }

    /// Accumulate an arbitrary cotangent of the selected legal logits and
    /// player rows. Several references may alias a single row.
    pub fn backward(&self, seeds: &[(Id, usize, f32)], grad: &mut [f32]) {
        let mut adj: Vec<_> = self.values.iter().map(|v| vec![0.; v.len()]).collect();
        for &(id, column, amount) in seeds {
            adj[id][column] += amount;
        }
        let d = self.width;
        let mut scratch = vec![0.; d];
        let mut dx = vec![0.; d];
        for (id, op) in self.sources.iter().enumerate().rev() {
            let mut dy = std::mem::take(&mut adj[id]);
            match *op {
                Source::Constant => unreachable!("training never reads cached rows"),
                Source::Parameter(offset, scale) => {
                    for (g, v) in grad[offset..].iter_mut().zip(dy) {
                        *g += scale * v;
                    }
                }
                Source::Add(a, b) => {
                    add(&mut adj[a], &dy);
                    add(&mut adj[b], &dy);
                }
                Source::Norm {
                    input,
                    gain,
                    bias,
                    mean,
                    inverse,
                } => {
                    layer_norm_row_backward_v1(
                        &self.values[input],
                        mean,
                        inverse,
                        &self.parameters[gain..gain + d],
                        &dy,
                        |j, dg, db| {
                            grad[gain + j] += dg;
                            grad[bias + j] += db;
                        },
                        &mut dx,
                        &mut scratch,
                    );
                    add(&mut adj[input], &dx);
                }
                Source::Linear(input, l) => {
                    gemm_v1(
                        1,
                        l.in_dim,
                        l.out_dim,
                        &dy,
                        l.out_dim,
                        1,
                        &self.parameters[l.w..],
                        InitV1::Existing,
                        &mut adj[input],
                    );
                    gemm_v1(
                        l.out_dim,
                        l.in_dim,
                        1,
                        &dy,
                        1,
                        1,
                        &self.values[input],
                        InitV1::Existing,
                        &mut grad[l.w..],
                    );
                    add(&mut grad[l.b..l.b + l.out_dim], &dy);
                }
                Source::Activation(input, activation) => {
                    match activation {
                        Activation::Gelu => gelu_backward_slice_v1(&self.values[input], &mut dy),
                        Activation::Relu => {
                            for (g, &v) in dy.iter_mut().zip(&self.values[input]) {
                                if v <= 0. {
                                    *g = 0.;
                                }
                            }
                        }
                    }
                    add(&mut adj[input], &dy);
                }
                Source::Attention {
                    query,
                    ref context,
                    ref weights,
                } => {
                    let size = d / self.heads;
                    let scale = (size as f32).sqrt().recip();
                    for (h, probs) in weights.chunks_exact(context.len()).enumerate() {
                        let start = h * size;
                        for (&p, &kv) in probs.iter().zip(context.iter()) {
                            // d logit_i = p_i * dy . (V_i - attention_output)
                            let inner: f32 = (start..start + size)
                                .map(|j| dy[j] * (self.values[kv][2 * d + j] - self.values[id][j]))
                                .sum();
                            let dot_grad = scale * p * inner;
                            for (j, &g) in dy.iter().enumerate().skip(start).take(size) {
                                adj[query][j] += dot_grad * self.values[kv][d + j];
                                adj[kv][d + j] += dot_grad * self.values[query][j];
                                adj[kv][2 * d + j] += p * g;
                            }
                        }
                    }
                }
            }
        }
    }
}
