//! Actor-local width-128 FlatV4 encoder service. One handle binds one frozen model
//! and one training math. The actor retains pooling, the two heads and sampling.
use super::*;
use crate::training_math_v1::TrainingMathV1;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[cfg(test)]
mod grouping_tests;

#[cfg(feature = "gpu-exact-v1")]
mod cuda;

const MAX_REQUESTS: usize = 8;
// Each queued request owns at most 65,536 f32 inputs. A dispatched group
// packs at most 8 * 256 KiB = 2 MiB of input data. Queue storage, requests
// blocked at send, resident weights, activation/output and device buffers
// are additional. This is not a cap on process or device memory.
const MAX_FLOATS: usize = 65536;

type Reply = Result<Vec<f32>, String>;

struct Request {
    stage: WideEncoder,
    input: Vec<f32>,
    rows: usize,
    reply: mpsc::SyncSender<Reply>,
}

pub(crate) struct WideLayerScorer {
    model: Arc<NativePolicyValueNetWideV1>,
    math: TrainingMathV1,
    sender: Option<mpsc::SyncSender<Request>>,
    worker: Option<std::thread::JoinHandle<()>>,
    stats: Arc<Stats>,
    device: serde_json::Value,
}

#[derive(Default)]
struct Stats {
    groups: std::sync::atomic::AtomicU64,
    requests: std::sync::atomic::AtomicU64,
    max_group: std::sync::atomic::AtomicUsize,
    max_reply_us: std::sync::atomic::AtomicU64,
    local_fallbacks: std::sync::atomic::AtomicU64,
}

use std::sync::atomic::Ordering::Relaxed;

impl Drop for WideLayerScorer {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(crate) enum Backend {
    Cpu,
    #[cfg(feature = "gpu-exact-v1")]
    Cuda(usize),
}

impl WideLayerScorer {
    pub(crate) fn start(
        model: Arc<NativePolicyValueNetWideV1>,
        math: TrainingMathV1,
        backend: Backend,
        latency: Duration,
    ) -> Result<Self, String> {
        if latency > Duration::from_millis(1) {
            return Err("wide encoder batch window exceeds 1 ms".into());
        }
        let (sender, receiver) = mpsc::sync_channel::<Request>(MAX_REQUESTS);
        let (ready, started) = mpsc::sync_channel::<Result<serde_json::Value, String>>(1);
        let resident = model.clone();
        let stats = Arc::new(Stats::default());
        let counters = stats.clone();
        let worker = std::thread::Builder::new()
            .name("wide-layer-batch".into())
            .spawn(move || {
                if !default_fp() {
                    let _ = ready.send(Err(
                        "wide service needs default floating point controls".into()
                    ));
                    return;
                }
                match Executor::open(backend, &resident) {
                    Ok(executor) => {
                        let _ = ready.send(Ok(executor.identity()));
                        serve(&receiver, latency, &resident, math, &executor, &counters);
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let device = started
            .recv()
            .map_err(|_| "wide encoder startup disconnected")??;
        Ok(Self {
            model,
            math,
            sender: Some(sender),
            worker: Some(worker),
            device,
            stats,
        })
    }

    pub(crate) fn counters(&self) -> serde_json::Value {
        serde_json::json!({
            "device": self.device, "training_math": self.math,
            "encoder_groups": self.stats.groups.load(Relaxed),
            "encoder_requests": self.stats.requests.load(Relaxed),
            "max_requests_per_group": self.stats.max_group.load(Relaxed),
            "max_encoder_roundtrip_us": self.stats.max_reply_us.load(Relaxed),
            "local_encoder_fallbacks": self.stats.local_fallbacks.load(Relaxed),
        })
    }

    pub(crate) fn score(
        &self,
        view: NativeEncodedDecisionViewV1<'_>,
    ) -> Result<NativePolicyValueOutputV1, NativePolicyValueErrorV1> {
        let counts = view.validate(self.model.feature_transfer_config_v4_wide_v1())?;
        let activation = self.math.forward_activation_v1();
        self.model
            .forward_wide_rows_with_v1(view, counts, activation, |stage, input, rows| {
                if rows == 0 {
                    return Ok(Vec::new());
                }
                if input.len() > MAX_FLOATS || !default_fp() {
                    self.stats.local_fallbacks.fetch_add(1, Relaxed);
                    return Ok(apply_two_layer_tanh_rows_wide_v1(
                        stage.encoder(&self.model),
                        &input,
                        rows,
                        activation,
                    ));
                }
                let (reply, rx) = mpsc::sync_channel(1);
                let start = Instant::now();
                self.sender
                    .as_ref()
                    .expect("live scorer")
                    .send(Request {
                        stage,
                        input,
                        rows,
                        reply,
                    })
                    .map_err(|_| {
                        NativePolicyValueErrorV1::WideLayerService("service stopped".into())
                    })?;
                let result = rx
                    .recv()
                    .map_err(|_| {
                        NativePolicyValueErrorV1::WideLayerService("reply disconnected".into())
                    })?
                    .map_err(NativePolicyValueErrorV1::WideLayerService);
                self.stats
                    .max_reply_us
                    .fetch_max(start.elapsed().as_micros() as u64, Relaxed);
                result
            })
    }
}

enum Executor {
    Cpu,
    #[cfg(feature = "gpu-exact-v1")]
    Cuda(cuda::DenseDevice),
}

impl Executor {
    fn open(backend: Backend, _model: &NativePolicyValueNetWideV1) -> Result<Self, String> {
        match backend {
            Backend::Cpu => Ok(Self::Cpu),
            #[cfg(feature = "gpu-exact-v1")]
            Backend::Cuda(ordinal) => cuda::DenseDevice::open(ordinal, _model).map(Self::Cuda),
        }
    }

    fn identity(&self) -> serde_json::Value {
        match self {
            Self::Cpu => serde_json::Value::Null,
            #[cfg(feature = "gpu-exact-v1")]
            Self::Cuda(device) => serde_json::json!(device.identity),
        }
    }

    fn encode(
        &self,
        model: &NativePolicyValueNetWideV1,
        math: TrainingMathV1,
        stage: WideEncoder,
        input: &[f32],
        rows: usize,
    ) -> Reply {
        let encoder = stage.encoder(model);
        match self {
            Self::Cpu => Ok(apply_two_layer_tanh_rows_wide_v1(
                encoder,
                input,
                rows,
                math.forward_activation_v1(),
            )),
            #[cfg(feature = "gpu-exact-v1")]
            Self::Cuda(device) => device.encode(stage, encoder, input, rows, math),
        }
    }
}

fn serve(
    receiver: &mpsc::Receiver<Request>,
    latency: Duration,
    model: &NativePolicyValueNetWideV1,
    math: TrainingMathV1,
    executor: &Executor,
    counters: &Stats,
) {
    while let Ok(first) = receiver.recv() {
        let deadline = Instant::now() + latency;
        let mut pending = vec![first];
        while pending.len() < MAX_REQUESTS {
            match receiver.try_recv().or_else(|_| {
                receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            }) {
                Ok(req) => pending.push(req),
                Err(_) => break,
            }
        }
        // A layer can only share weights with requests at that same stage.
        while let Some(first) = pending.pop() {
            let stage = first.stage;
            let mut group = vec![first];
            let mut index = 0;
            while index < pending.len() {
                if pending[index].stage == stage {
                    group.push(pending.swap_remove(index));
                } else {
                    index += 1;
                }
            }
            counters.groups.fetch_add(1, Relaxed);
            counters.requests.fetch_add(group.len() as u64, Relaxed);
            counters.max_group.fetch_max(group.len(), Relaxed);
            let rows = group.iter().map(|r| r.rows).sum();
            let mut input = Vec::new();
            for req in &mut group {
                input.append(&mut req.input);
            }
            match executor.encode(model, math, stage, &input, rows) {
                Ok(output) => scatter(group, &output),
                Err(error) => {
                    for req in group {
                        let _ = req.reply.send(Err(error.clone()));
                    }
                    return;
                }
            }
        }
    }
}

fn default_fp() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        crate::deterministic_math_v1::read_mxcsr_v1() & 0xffc0 == 0x1f80
    }
    #[cfg(target_arch = "aarch64")]
    {
        let fpcr: u64;
        // SAFETY: read-only register access. Require default rounding, flush,
        // exception and alternate FP controls.
        unsafe { std::arch::asm!("mrs {}, fpcr", out(reg) fpcr, options(nomem, nostack)) };
        fpcr == 0
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        false
    }
}

fn scatter(group: Vec<Request>, output: &[f32]) {
    let mut offset = 0;
    for req in group {
        let end = offset + req.rows * W_HIDDEN_DIM_V1;
        let _ = req.reply.send(Ok(output[offset..end].to_vec()));
        offset = end;
    }
}
