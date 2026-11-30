//! Scratch-only instrumented spans for the archived learner diagnostic.

use cudarc::driver::{sys::CUevent_flags, CudaEvent, CudaStream};
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(crate) enum Phase {
    HostPack,
    Upload,
    Forward,
    Backward,
    Adam,
    Download,
    Verify,
}

#[derive(Default)]
struct Timings {
    host: [Duration; 7],
    events: Vec<(Phase, CudaEvent, CudaEvent)>,
    device: [f64; 7],
    event_error: Option<String>,
}

impl Timings {
    fn harvest_events(&mut self) {
        for (phase, start, end) in self.events.drain(..) {
            match start.elapsed_ms(&end) {
                Ok(elapsed) => self.device[phase as usize] += f64::from(elapsed) / 1000.0,
                Err(error) => {
                    self.event_error.get_or_insert_with(|| format!("{error:?}"));
                }
            }
        }
    }
}

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static TIMINGS: RefCell<Option<Timings>> = const { RefCell::new(None) };
}

pub(crate) fn enabled() -> bool {
    ENABLED.get()
}

pub(crate) fn run<T>(
    instrument: bool,
    run_step: impl FnOnce() -> T,
) -> Result<(T, serde_json::Value), String> {
    ENABLED.set(true);
    if instrument {
        TIMINGS.set(Some(Timings::default()));
    }
    let result = run_step();
    ENABLED.set(false);
    let Some(mut timings) = TIMINGS.take() else {
        return Ok((result, serde_json::Value::Null));
    };
    timings.harvest_events();
    if let Some(error) = timings.event_error {
        return Err(error);
    }
    let host = |phase: Phase| timings.host[phase as usize].as_secs_f64();
    let device = |phase: Phase| timings.device[phase as usize];
    Ok((
        result,
        serde_json::json!({
            "host_pack_s": host(Phase::HostPack),
            "h2d_stream_s": device(Phase::Upload),
            "forward_stream_s": device(Phase::Forward),
            "backward_stream_s": device(Phase::Backward),
            "adam_stream_s": device(Phase::Adam),
            "d2h_stream_s": device(Phase::Download),
            "host_readback_verification_s": host(Phase::Verify),
        }),
    ))
}

pub(crate) struct HostSpan(Phase, Option<Instant>);

impl Drop for HostSpan {
    fn drop(&mut self) {
        if let Some(start) = self.1 {
            TIMINGS.with_borrow_mut(|trace| {
                if let Some(trace) = trace {
                    trace.host[self.0 as usize] += start.elapsed();
                }
            });
        }
    }
}

pub(crate) fn host(phase: Phase) -> HostSpan {
    HostSpan(
        phase,
        TIMINGS
            .with_borrow(|trace| trace.is_some())
            .then(Instant::now),
    )
}

pub(crate) fn on_stream<T>(stream: &CudaStream, phase: Phase, operation: impl FnOnce() -> T) -> T {
    if !TIMINGS.with_borrow(|trace| trace.is_some()) {
        return operation();
    }
    let event = || stream.record_event(Some(CUevent_flags::CU_EVENT_DEFAULT));
    let before = event();
    let result = operation();
    let after = event();
    TIMINGS.with_borrow_mut(|trace| {
        let trace = trace.as_mut().expect("running trace");
        match (before, after) {
            (Ok(start), Ok(end)) => trace.events.push((phase, start, end)),
            (Err(error), _) | (_, Err(error)) => {
                trace
                    .event_error
                    .get_or_insert_with(|| format!("{error:?}"));
            }
        }
        // The untraced bracket never allocates events. Bound traced handle
        // residency for large batches even if the driver has fallen behind.
        if trace.events.len() >= 2048 {
            trace.harvest_events();
        }
    });
    result
}
