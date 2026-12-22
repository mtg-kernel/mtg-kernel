//! Timing probe only, not for merging: one stderr line each time the thread
//! that drives a training run enters another part of an update. A part lasts
//! until the next line, so the parts cover the whole run without overlap.

/// Wall clock, CPU time of the process and CPU time of the calling thread, in
/// nanoseconds. The wall clock is the one `Instant` reads on Linux and
/// `perf record -k mono` stamps its samples with.
#[cfg(target_os = "linux")]
fn clocks_ns_v1() -> [i64; 3] {
    #[repr(C)]
    struct TimespecV1 {
        seconds: i64,
        nanoseconds: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: i32, time: *mut TimespecV1) -> i32;
    }
    // CLOCK_MONOTONIC, CLOCK_PROCESS_CPUTIME_ID, CLOCK_THREAD_CPUTIME_ID.
    [1, 2, 3].map(|clock| {
        let mut time = TimespecV1 {
            seconds: 0,
            nanoseconds: 0,
        };
        // SAFETY: a live, correctly laid out 64-bit Linux `timespec`.
        let status = unsafe { clock_gettime(clock, &mut time) };
        assert_eq!(status, 0, "clock {clock} is unavailable");
        time.seconds * 1_000_000_000 + time.nanoseconds
    })
}

#[cfg(not(target_os = "linux"))]
fn clocks_ns_v1() -> [i64; 3] {
    [0; 3]
}

static DRIVER: std::sync::OnceLock<std::thread::ThreadId> = std::sync::OnceLock::new();

/// The calling thread drives the run: names it and its process.
pub(crate) fn thread_v1() {
    DRIVER.get_or_init(|| std::thread::current().id());
    let thread = std::fs::read_link("/proc/thread-self").unwrap_or_default();
    eprintln!("phase-thread {} {}", std::process::id(), thread.display());
}

/// The driving thread is in `phase` from here on. No other thread prints.
pub(crate) fn mark_v1(phase: &str) {
    if DRIVER.get() != Some(&std::thread::current().id()) {
        return;
    }
    let [wall, process, thread] = clocks_ns_v1();
    eprintln!("phase-mark {phase} {wall} {process} {thread}");
}
