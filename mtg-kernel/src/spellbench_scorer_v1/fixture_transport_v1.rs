//! Diagnostic for the native fixture driver. Only actor collection enters
//! the scope. Replay, the optimizer and other callers of the scorer stay out.

use super::{into_tensor_v4, NativeFlatDecisionTensorV4, ObservedTensorBitsV1};
use crate::agent_bridge_flat_v4_encode::tensor_bits_v1;
use serde_json::{json, Value};
use std::cell::Cell;
use std::marker::PhantomData;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Direct,
    Json,
}

#[derive(Default)]
struct Totals {
    recorded: u64,
    scored: u64,
    round_trips: u64,
}

pub(crate) struct Run {
    mode: Mode,
    totals: Mutex<Totals>,
}

static RUN: OnceLock<Run> = OnceLock::new();

/// Select one arm for the entire invocation, including all collection workers.
pub fn install_v1(mode: &str) -> Result<(), String> {
    RUN.set(Run::new(mode)?)
        .map_err(|_| "FlatV4 fixture mode already set".into())
}

/// Called after worker joins, for the process's stdout result only.
pub fn receipt_v1() -> Result<Value, String> {
    RUN.get().ok_or("missing FlatV4 fixture mode")?.receipt()
}

// Count locally on the thread that owns the episode. Only a completed
// trajectory needs to synchronize with the other workers.
#[derive(Clone, Copy)]
struct Window {
    mode: Mode,
    scored: u64,
    round_trips: u64,
}

thread_local! {
    static CURRENT: Cell<Option<Window>> = const { Cell::new(None) };
}

impl Run {
    pub(crate) fn new(mode: &str) -> Result<Self, String> {
        let mode = match mode {
            "direct" => Mode::Direct,
            "json" => Mode::Json,
            _ => return Err("--fixture-flat-v4 expects direct or json".into()),
        };
        Ok(Self {
            mode,
            totals: Mutex::default(),
        })
    }

    pub(crate) fn begin(&self) -> Result<Episode<'_>, String> {
        if CURRENT.get().is_some() {
            return Err("nested FlatV4 fixture collection".into());
        }
        CURRENT.set(Some(Window {
            mode: self.mode,
            scored: 0,
            round_trips: 0,
        }));
        Ok(Episode(self, PhantomData))
    }

    pub(crate) fn receipt(&self) -> Result<Value, String> {
        let totals = self.totals.lock().map_err(|e| e.to_string())?;
        if totals.recorded == 0 {
            return Err("no FlatV4 fixture decisions recorded".into());
        }
        Ok(json!({
            "schema": "mtg-kernel-fixture-flat-v4/v1",
            "mode": if self.mode == Mode::Json { "json" } else { "direct" },
            "recorded": totals.recorded,
            "scored": totals.scored,
            "round_trips": totals.round_trips,
        }))
    }
}

pub(crate) fn begin_episode_v1() -> Result<Option<Episode<'static>>, String> {
    RUN.get().map(Run::begin).transpose()
}

// The guard must stay on the thread whose scoring calls it counts.
pub(crate) struct Episode<'a>(&'a Run, PhantomData<*mut ()>);

impl Drop for Episode<'_> {
    fn drop(&mut self) {
        CURRENT.set(None);
    }
}

impl Episode<'_> {
    pub(crate) fn finish_v1(self, decisions: usize) -> Result<(), String> {
        let window = CURRENT.get().ok_or("missing FlatV4 fixture episode")?;
        // Independently counted from the validated trajectory, both seats,
        // including policy substeps and inference-cache hits.
        let recorded = decisions as u64;
        let expected = if self.0.mode == Mode::Json {
            recorded
        } else {
            0
        };
        if window.scored != recorded || window.round_trips != expected {
            return Err(format!(
                "FlatV4 fixture counted {} scores and {} round trips for {recorded} decisions, expected {expected} round trips",
                window.scored, window.round_trips,
            ));
        }
        let mut totals = self.0.totals.lock().map_err(|e| e.to_string())?;
        totals.recorded += recorded;
        totals.scored += window.scored;
        totals.round_trips += window.round_trips;
        Ok(())
    }
}

pub(crate) fn after_fill_v1(tensor: &mut NativeFlatDecisionTensorV4) -> Result<(), String> {
    let Some(mut window) = CURRENT.get() else {
        return Ok(());
    };
    window.scored += 1;
    if window.mode == Mode::Json {
        let bytes = serde_json::to_vec(&tensor_bits_v1(tensor)).map_err(|e| e.to_string())?;
        #[cfg(test)]
        let bytes = test_wire(bytes);
        let decoded: ObservedTensorBitsV1 =
            serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        // The shared forward, its cache key and the collector's clone all
        // read this same slot. Selection still draws from the acting seat.
        *tensor = into_tensor_v4(decoded);
        window.round_trips += 1;
    }
    CURRENT.set(Some(window));
    Ok(())
}

#[cfg(test)]
thread_local! {
    static CHANGE_WIRE: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
fn test_wire(bytes: Vec<u8>) -> Vec<u8> {
    if !CHANGE_WIRE.replace(false) {
        return bytes;
    }
    let mut bits: ObservedTensorBitsV1 = serde_json::from_slice(&bytes).unwrap();
    bits.state.fill(1.0_f32.to_bits());
    serde_json::to_vec(&bits).unwrap()
}

#[cfg(test)]
pub(crate) fn change_next_wire() {
    CHANGE_WIRE.set(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workers_keep_all_thirteen_vectors_and_count_their_own_rows() {
        let run = Run::new("json").unwrap();
        let bits = ObservedTensorBitsV1 {
            state: vec![0, 1, (-0.0f32).to_bits(), f32::MAX.to_bits()],
            object_features: vec![2],
            object_card_ids: vec![3],
            object_groups: vec![4],
            object_node_ids: vec![5],
            edge_features: vec![6],
            edge_source_indices: vec![7],
            edge_target_indices: vec![8],
            action_features: vec![10, 9],
            action_ref_features: vec![11],
            action_ref_card_ids: vec![12],
            action_ref_action_indices: vec![13],
            action_ref_node_indices: vec![14],
        };
        std::thread::scope(|scope| {
            for n in [1, 2] {
                let (run, bits) = (&run, &bits);
                scope.spawn(move || {
                    let mut tensor = into_tensor_v4(bits.clone());
                    let episode = run.begin().unwrap();
                    for _ in 0..n {
                        after_fill_v1(&mut tensor).unwrap();
                        assert_eq!(json!(tensor_bits_v1(&tensor)), json!(bits));
                    }
                    episode.finish_v1(n).unwrap();
                    assert!(CURRENT.get().is_none());
                });
            }
        });
        let receipt = run.receipt().unwrap();
        for field in ["recorded", "scored", "round_trips"] {
            assert_eq!(receipt[field], 3);
        }
    }

    #[test]
    fn bypass_or_mixed_modes_cannot_supply_a_receipt() {
        assert!(Run::new("other").is_err());
        let run = Run::new("json").unwrap();
        assert!(run.receipt().is_err());
        let episode = run.begin().unwrap();
        assert!(run.begin().is_err());
        assert!(episode.finish_v1(1).is_err());
        let episode = run.begin().unwrap();
        let mut window = CURRENT.get().unwrap();
        window.scored = 1;
        CURRENT.set(Some(window));
        assert!(episode.finish_v1(1).is_err());
        assert!(run.receipt().is_err());
        assert!(CURRENT.get().is_none());
    }
}
