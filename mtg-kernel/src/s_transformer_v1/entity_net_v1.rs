//! Opt-in CPU implementation of the direct entity policy, value, and
//! supervised visit-target update. Nothing in the default trainer selects it.
//! Architecture based on Will Wroble's MageZero NetGraph (MIT, see
//! docs/licenses/magezero.txt). See docs/native_entity_network_v1.md.
mod forward;
mod layout;
mod rows;
#[cfg(test)]
mod tests;

use super::{
    check_finite_v1, ensure_mxcsr_v1, SplitMixV1, TrainingMathV1, ADAM_BETA1_V1, ADAM_BETA2_V1,
    ADAM_EPSILON_V1,
};
use crate::actor_graph_v1::ActorGraphV1;
use crate::rl_session::{FastActorDecisionV1, FastActorSessionV1};
use forward::{Cache, Readout};
use layout::Layout;
pub use layout::RecipeV1;
use rows::Rows;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const SCHEMA: &str = "kernel-direct-entity-cpu-v1";
const MAX_STATES: usize = 64;

/// Actual forward work, independent of the clock. One local query reads
/// itself and all retained neighbors. Global pairs count one attention head.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkV1 {
    pub local_queries: u64,
    pub local_tokens: u64,
    pub cache_hits: u64,
    pub global_queries: u64,
    pub global_pairs_per_head: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UpdateV1 {
    pub loss: f32,
    pub forward: WorkV1,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputV1 {
    /// One logit per live menu position. No score for any other row.
    pub logits: Vec<f32>,
    /// Expected outcome from the decision player's perspective.
    pub value: f32,
}

pub struct ExampleV1<'a> {
    pub graph: &'a ActorGraphV1,
    pub visits: &'a [u32],
    pub value: f32,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    schema: String,
    recipe: RecipeV1,
    weights: Vec<f32>,
    first: Vec<f32>,
    second: Vec<f32>,
    step: i32,
    rng: u64,
}

/// Complete, synchronous state. A scorer borrows it immutably, so neither
/// model replacement nor an update can leave reachable stale cache entries.
pub struct TrainerV1 {
    layout: Layout,
    state: State,
}

pub struct ScorerV1<'a> {
    model: &'a TrainerV1,
    cache: Cache,
}

impl ScorerV1<'_> {
    /// Use the currently bound player view without a protocol round trip.
    /// Return the same graph for any later supervised example. The caller
    /// still submits the live index against the original decision.
    pub fn score_session(
        &mut self,
        session: &FastActorSessionV1,
        decision: FastActorDecisionV1,
    ) -> Result<(ActorGraphV1, OutputV1), String> {
        let graph = session
            .actor_graph_v1(decision)
            .map_err(|e| format!("actor graph: {e:?}"))?;
        let output = self.score(&[&graph])?.pop().unwrap();
        Ok((graph, output))
    }

    /// Cumulative, including any work before a refusal.
    pub fn work(&self) -> WorkV1 {
        self.cache.work
    }

    /// The order is stable. Only one state's scratch is live at a time.
    pub fn score(&mut self, graphs: &[&ActorGraphV1]) -> Result<Vec<OutputV1>, String> {
        ensure_mxcsr_v1()?;
        if graphs.is_empty() || graphs.len() > MAX_STATES {
            return Err("expected 1..=64 entity graphs".into());
        }
        let l = &self.model.layout;
        graphs
            .iter()
            .map(|input| {
                let graph = l.check(input)?;
                let mut rows = self.model.rows();
                graph
                    .forward(l, &mut rows, &mut self.cache, None)
                    .extract(&rows)
            })
            .collect()
    }
}

impl TrainerV1 {
    /// Import a flat, contiguous f32 vector in RecipeV1::tensors order. This
    /// starts fresh Adam state. Use restore for an interrupted training run.
    pub fn new(recipe: RecipeV1, weights: Vec<f32>, dropout_seed: u64) -> Result<Self, String> {
        let l = Layout::new(recipe.clone())?;
        if weights.len() != l.total
            || weights[l.edges..l.edges + recipe.width]
                .iter()
                .any(|&v| v != 0.)
        {
            return Err("wrong entity weight count or nonzero label padding".into());
        }
        check_finite_v1("entity weights", &weights)?;
        let state = State {
            schema: SCHEMA.into(),
            recipe,
            weights,
            first: vec![0.; l.total],
            second: vec![0.; l.total],
            step: 0,
            rng: dropout_seed,
        };
        Ok(Self { layout: l, state })
    }

    pub fn weights(&self) -> &[f32] {
        &self.state.weights
    }

    pub fn step(&self) -> i32 {
        self.state.step
    }

    pub fn scorer(&self, cache_rows: usize) -> Result<ScorerV1<'_>, String> {
        if cache_rows > 65_536 {
            return Err("entity cache exceeds 65536 rows".into());
        }
        Ok(ScorerV1 {
            model: self,
            cache: Cache::new(cache_rows),
        })
    }

    fn rows(&self) -> Rows<'_> {
        Rows::new(
            self.weights(),
            self.layout.recipe.width,
            self.layout.recipe.heads,
        )
    }

    /// The caller owns publication, the trusted digest and the data cursor.
    /// The state includes the model, full moments, step and leaf dropout RNG.
    pub fn checkpoint(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec(&self.state).map_err(|e| e.to_string())
    }

    pub fn restore(expected: &RecipeV1, bytes: &[u8], digest: [u8; 32]) -> Result<Self, String> {
        if <[u8; 32]>::from(Sha256::digest(bytes)) != digest {
            return Err("entity checkpoint digest differs".into());
        }
        let state: State = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if state.schema != SCHEMA || &state.recipe != expected || state.step < 0 {
            return Err("incompatible entity checkpoint".into());
        }
        let l = Layout::new(expected.clone())?;
        for (name, data) in [
            ("weights", &state.weights),
            ("first", &state.first),
            ("second", &state.second),
        ] {
            if data.len() != l.total
                || data[l.edges..l.edges + expected.width]
                    .iter()
                    .any(|&v| v != 0.)
            {
                return Err(format!("invalid {name} in entity checkpoint"));
            }
            check_finite_v1(name, data)?;
        }
        if state.second.iter().any(|&x| x < 0.) {
            return Err("negative second moment".into());
        }
        Ok(Self { layout: l, state })
    }

    fn gradient(&self, examples: &[ExampleV1<'_>]) -> Result<(UpdateV1, Vec<f32>, u64), String> {
        ensure_mxcsr_v1()?;
        if examples.is_empty() || examples.len() > MAX_STATES {
            return Err("expected 1..=64 entity examples".into());
        }
        let mut rng = SplitMixV1::new(self.state.rng);
        let mut grad = vec![0.; self.layout.total];
        let mut uncached = Cache::default();
        let mut loss = 0.;
        let scale = 1. / examples.len() as f32;
        for example in examples {
            let graph = self.layout.check(example.graph)?;
            if !(-1.0..=1.0).contains(&example.value)
                || example.visits.len() != example.graph.live_rows.len()
                || !example.visits.iter().any(|&x| x > 0)
            {
                return Err("invalid entity training target".into());
            }
            let mut rows = self.rows();
            let readout = graph.forward(&self.layout, &mut rows, &mut uncached, Some(&mut rng));
            let output = readout.extract(&rows)?;
            let (term, seeds) = training_loss(example, &readout, output, scale);
            loss += term * scale;
            rows.backward(&seeds, &mut grad);
        }
        if !loss.is_finite() {
            return Err("nonfinite entity loss".into());
        }
        check_finite_v1("entity gradient", &grad)?;
        // These biases add the same constant to every softmax entry (or
        // both player scores). Avoid turning rounding noise into Adam steps.
        let d = self.layout.recipe.width;
        for block in self
            .layout
            .local
            .iter()
            .map(|(_, l)| l)
            .chain(&self.layout.global)
        {
            grad[block.qkv.b + d..block.qkv.b + 2 * d].fill(0.);
        }
        for pair in [self.layout.priority, self.layout.target, self.layout.value] {
            grad[pair[1].b] = 0.;
        }
        Ok((
            UpdateV1 {
                loss,
                forward: uncached.work,
            },
            grad,
            rng.0,
        ))
    }

    /// One dense Adam update after the complete batch. On failure, including
    /// a bad later example, no weight, moment, step or RNG changes.
    pub fn update(&mut self, examples: &[ExampleV1<'_>], rate: f32) -> Result<UpdateV1, String> {
        if !rate.is_finite() || rate <= 0. {
            return Err("invalid entity learning rate".into());
        }
        let step = self
            .state
            .step
            .checked_add(1)
            .ok_or("entity Adam step exhausted")?;
        let (report, gradient, rng) = self.gradient(examples)?;
        let math = TrainingMathV1::PortableV1;
        let correction = |beta: f32| 1. - math.powi_f64_v1(f64::from(beta), step);
        let size = (f64::from(rate) / correction(ADAM_BETA1_V1)) as f32;
        let denom = correction(ADAM_BETA2_V1).sqrt() as f32;
        let mut next = self.state.clone();
        for (i, g) in gradient.into_iter().enumerate() {
            let m = next.first[i] + (g - next.first[i]) * (1. - ADAM_BETA1_V1);
            let v = next.second[i] * ADAM_BETA2_V1 + g * g * (1. - ADAM_BETA2_V1);
            let weight = next.weights[i] - size * m / (v.sqrt() / denom + ADAM_EPSILON_V1);
            if !weight.is_finite() || !m.is_finite() || !v.is_finite() {
                return Err("nonfinite entity Adam update".into());
            }
            next.first[i] = m;
            next.second[i] = v;
            next.weights[i] = weight;
        }
        next.step = step;
        next.rng = rng;
        self.state = next;
        Ok(report)
    }
}

type Seed = (usize, usize, f32);

fn training_loss(
    example: &ExampleV1<'_>,
    readout: &Readout,
    output: OutputV1,
    scale: f32,
) -> (f32, Vec<Seed>) {
    let v = output.value;
    let err = v - example.value;
    let dv = scale * 2. * err * (1. - v * v);
    let [own, other] = readout.players;
    let mut seeds = vec![(own, 0, dv), (other, 0, -dv)];
    let mut loss = err * err;
    if example.visits.len() > 1 {
        let total: u64 = example.visits.iter().map(|&x| u64::from(x)).sum();
        let maximum = output
            .logits
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        let partition = output
            .logits
            .iter()
            .map(|&x| libm::expf(x - maximum))
            .sum::<f32>();
        let normalizer = libm::logf(partition);
        for ((&(id, column), &count), logit) in
            readout.logits.iter().zip(example.visits).zip(output.logits)
        {
            let target = (f64::from(count) / total as f64) as f32;
            let z = logit - maximum;
            if count != 0 {
                loss += target * (libm::logf(target) - (z - normalizer));
            }
            seeds.push((id, column, scale * (libm::expf(z) / partition - target)));
        }
    }
    (loss, seeds)
}
