//! Opt-in monotonic timing of one invocation's declared training interval.
//!
//! Signed M3.2 (T9 paired screen) times each execution from immediately before
//! the first collect dispatch, after the genesis is loaded, through the durable
//! publication of the sixteenth update, and includes every gap between them:
//! collection, trajectory I/O, validation, ordered preparation, the update and
//! every write. [`IntervalClockV1`] records exactly those two edges and every
//! collect dispatch and iteration publication between them, as
//! [`std::time::Instant`] readings held in memory, and reports integer
//! nanoseconds.
//!
//! The observer never writes, fails or changes what the run does: the driver
//! calls it at fixed points and it only reads the clock. It reports an
//! interval only for one uninterrupted invocation that starts from fresh
//! output and dispatches and publishes updates `0..N` itself, strictly in
//! order. A resumed run (a plan, a completed iteration or an earlier attempt
//! on disk), a missing or reordered update, a plan with fewer than `N`
//! iterations or a failed run yields `complete: false` with its reasons, never
//! a partial or summed interval. Setup before the first dispatch and the final
//! retention after the endpoint are reported separately, as is the
//! invocation's own scope.

use crate::durable_publication_v1::{capture_existing_publication_parent_v1, publish_new_bytes_v1};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

pub const INTERVAL_CLOCK_SCHEMA_V1: &str = "mtg-kernel-native-expanded-interval-clock/v1";

/// The signed T9 endpoint: the sixteenth update (updates `0..15`).
pub const T9_THROUGH_UPDATES_V1: usize = 16;

/// Reasons beyond this many are counted, not listed.
const MAX_LISTED_REASONS_V1: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EventV1 {
    /// Immediately before `execute_collect_with_carried_v1` for an iteration.
    CollectDispatch(usize),
    /// Immediately after the durable publication of an iteration's
    /// `complete.json` returned.
    Published(usize),
}

/// In-memory, infallible observer of one driver invocation.
#[derive(Debug)]
pub struct IntervalClockV1 {
    through_updates: usize,
    invocation_started: Instant,
    /// `(fresh output, planned iterations)` once the plan is admitted.
    plan: Option<(bool, usize)>,
    events: Vec<(EventV1, Instant)>,
    events_after_endpoint: u64,
    reasons: Vec<String>,
    unlisted_reasons: u64,
}

impl IntervalClockV1 {
    /// `invocation_started` is read by the caller as early as it can be; it
    /// bounds the setup and invocation scopes, never the interval.
    pub fn new_v1(through_updates: usize, invocation_started: Instant) -> Self {
        Self {
            through_updates,
            invocation_started,
            plan: None,
            events: Vec::new(),
            events_after_endpoint: 0,
            reasons: Vec::new(),
            unlisted_reasons: 0,
        }
    }

    pub fn through_updates_v1(&self) -> usize {
        self.through_updates
    }

    fn reason_v1(&mut self, reason: String) {
        if self.reasons.len() < MAX_LISTED_REASONS_V1 {
            self.reasons.push(reason);
        } else {
            self.unlisted_reasons += 1;
        }
    }

    fn ended_v1(&self) -> bool {
        self.through_updates > 0
            && self.events.last().map(|event| event.0)
                == Some(EventV1::Published(self.through_updates - 1))
    }

    /// The plan was admitted: `fresh_output` is whether `run.json` was absent
    /// before this invocation published it.
    pub(crate) fn plan_v1(&mut self, fresh_output: bool, planned_iterations: usize) {
        if self.plan.is_some() {
            self.reason_v1("the plan was admitted twice".into());
        }
        self.plan = Some((fresh_output, planned_iterations));
    }

    /// The iteration was already complete when this invocation reached it.
    pub(crate) fn completed_before_v1(&mut self, index: usize) {
        if index < self.through_updates {
            self.reason_v1(format!(
                "iteration {index} was complete before this invocation"
            ));
        }
    }

    /// The iteration had attempt directories from an earlier invocation.
    pub(crate) fn prior_attempts_v1(&mut self, index: usize) {
        if index < self.through_updates {
            self.reason_v1(format!(
                "iteration {index} had an attempt from an earlier invocation"
            ));
        }
    }

    pub(crate) fn collect_dispatch_v1(&mut self, index: usize, at: Instant) {
        self.record_at_v1(EventV1::CollectDispatch(index), at);
    }

    pub(crate) fn published_v1(&mut self, index: usize) {
        self.record_at_v1(EventV1::Published(index), Instant::now());
    }

    fn record_at_v1(&mut self, event: EventV1, at: Instant) {
        if self.ended_v1() {
            self.events_after_endpoint += 1;
            return;
        }
        // Any event past 2N already breaks the exact sequence; keep it bounded.
        if self.events.len() >= 2 * self.through_updates {
            self.events_after_endpoint += 1;
            self.reason_v1(format!("{event:?} after {} events", self.events.len()));
            return;
        }
        self.events.push((event, at));
    }

    /// The record for an invocation whose outcome is `run`: `Ok(complete)`
    /// when the driver and everything after it returned, else the error.
    pub fn finish_v1(&self, run: Result<bool, &str>) -> Value {
        self.finish_at_v1(run, Instant::now())
    }

    fn finish_at_v1(&self, run: Result<bool, &str>, finished: Instant) -> Value {
        let through = self.through_updates;
        let mut reasons = self.reasons.clone();
        let mut unlisted = self.unlisted_reasons;
        let mut note = |reason: String| {
            if reasons.len() < MAX_LISTED_REASONS_V1 {
                reasons.push(reason);
            } else {
                unlisted += 1;
            }
        };
        if through == 0 {
            note("the interval names no update".into());
        }
        match self.plan {
            None => note("the run stopped before its plan was admitted".into()),
            Some((fresh, planned)) => {
                if !fresh {
                    note("the output directory held a run plan before this invocation".into());
                }
                if planned < through {
                    note(format!(
                        "the plan has {planned} iterations, fewer than {through}"
                    ));
                }
            }
        }
        let start = match self.events.first() {
            Some((EventV1::CollectDispatch(_), at)) => Some(*at),
            Some((event, _)) => {
                note(format!(
                    "the first event is {event:?}, not a collect dispatch"
                ));
                None
            }
            None => {
                note("no collect dispatch".into());
                None
            }
        };
        for position in 0..2 * through {
            let want = if position % 2 == 0 {
                EventV1::CollectDispatch(position / 2)
            } else {
                EventV1::Published(position / 2)
            };
            match self.events.get(position) {
                Some((got, _)) if *got == want => {}
                Some((got, _)) => {
                    note(format!("event {position} is {got:?}, expected {want:?}"));
                    break;
                }
                None => {
                    note(format!(
                        "published {} of {through} updates{}",
                        position / 2,
                        if position % 2 == 1 {
                            format!("; update {} was dispatched", position / 2)
                        } else {
                            String::new()
                        }
                    ));
                    break;
                }
            }
        }
        for pair in self.events.windows(2) {
            if pair[1].1 < pair[0].1 {
                note("the monotonic clock went backwards".into());
                break;
            }
        }
        let since = |from: Instant, to: Instant| to.checked_duration_since(from).and_then(nanos_v1);
        let mut dispatch_ns = Vec::new();
        let mut published_ns = Vec::new();
        if let Some(start) = start {
            for (event, at) in &self.events {
                let offset = since(start, *at);
                match event {
                    EventV1::CollectDispatch(_) => dispatch_ns.push(offset),
                    EventV1::Published(_) => published_ns.push(offset),
                }
            }
        }
        let endpoint = self.ended_v1().then(|| self.events.last().unwrap().1);
        let elapsed_ns = match (start, endpoint) {
            (Some(start), Some(end)) => {
                let elapsed = since(start, end);
                if elapsed.is_none() {
                    note("the elapsed interval does not fit in u64 nanoseconds".into());
                }
                elapsed
            }
            _ => None,
        };
        let complete = reasons.is_empty() && unlisted == 0 && elapsed_ns.is_some();
        let (returned, run_complete, error) = match run {
            Ok(done) => ("ok", Some(done), None),
            Err(error) => ("error", None, Some(error)),
        };
        json!({
            "schema": INTERVAL_CLOCK_SCHEMA_V1,
            "clock": "std::time::Instant, monotonic (CLOCK_MONOTONIC on Linux)",
            "unit": "ns",
            "valid": complete && run.is_ok(),
            "interval": {
                "scope": format!(
                    "this invocation, from immediately before the first collect dispatch \
                     (after the genesis load) through the return of the durable publication \
                     of iterations/{:06}/complete.json; includes every gap, collection, \
                     validation, preparation, update and write between them",
                    through.saturating_sub(1)
                ),
                "through_updates": through,
                "complete": complete,
                "elapsed_ns": if complete { elapsed_ns } else { None },
                "incomplete_reasons": reasons,
                "unlisted_reasons": unlisted,
                "collect_dispatch_ns": dispatch_ns,
                "published_ns": published_ns,
                "events_after_endpoint": self.events_after_endpoint,
            },
            "outside_interval": {
                "setup_ns": start.and_then(|start| since(self.invocation_started, start)),
                "setup_scope": "from the invocation reading to the first collect dispatch: \
                    argument and config reading, plan admission, genesis load and the first \
                    collect command's publication",
                "final_ns": endpoint.and_then(|end| since(end, finished)),
                "final_scope": "from the endpoint to this record: later iterations, the \
                    endpoint's stdout line, completion.json, lock release and any optional \
                    receipts, portable chain and stdout result",
            },
            "process": {
                "invocation_ns": since(self.invocation_started, finished),
                "scope": "the driver from argument dispatch to this record; excludes \
                    process start-up, exit and any other invocation",
                "process_id": std::process::id(),
            },
            "run": {"returned": returned, "complete": run_complete, "error": error},
        })
    }
}

fn nanos_v1(duration: Duration) -> Option<u64> {
    u64::try_from(duration.as_nanos()).ok()
}

/// Publishes `record` once at the absent absolute `path`, durably and without
/// replacing anything (`durable_publication_v1`).
pub fn publish_interval_record_v1(path: &Path, record: &Value) -> Result<(), String> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err("timing record path has no parent or file name".into());
    };
    let name = name.to_str().ok_or("timing record name is not UTF-8")?;
    let mut bytes = serde_json::to_vec(record).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    let parent = capture_existing_publication_parent_v1(parent).map_err(|e| e.to_string())?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_nanos();
    publish_new_bytes_v1(
        &parent,
        format!(".{name}.stage-{}-{nonce}", std::process::id()),
        name,
        &bytes,
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    /// A clock whose events land at `base + offset_ns`, for exact arithmetic.
    struct Script {
        clock: IntervalClockV1,
        base: Instant,
    }

    impl Script {
        fn new(through: usize) -> Self {
            let base = Instant::now();
            Self {
                clock: IntervalClockV1::new_v1(through, base),
                base,
            }
        }
        fn at(&self, ns: u64) -> Instant {
            self.base + Duration::from_nanos(ns)
        }
        fn dispatch(&mut self, index: usize, ns: u64) {
            let at = self.at(ns);
            self.clock.record_at_v1(EventV1::CollectDispatch(index), at);
        }
        fn published(&mut self, index: usize, ns: u64) {
            let at = self.at(ns);
            self.clock.record_at_v1(EventV1::Published(index), at);
        }
        /// Fresh plan, then dispatch k at `setup + 10ms*k + gap`, publish k at
        /// `setup + 10ms*(k+1)`, for k in `0..count`.
        fn fresh_run(through: usize, count: usize, setup: u64) -> Self {
            let mut script = Self::new(through);
            script.clock.plan_v1(true, through);
            for k in 0..count as u64 {
                let gap = if k == 0 { 0 } else { 7 };
                script.dispatch(k as usize, setup + 10 * MS * k + gap);
                script.published(k as usize, setup + 10 * MS * (k + 1));
            }
            script
        }
        fn finish(&self, run: Result<bool, &str>, ns: u64) -> Value {
            self.clock.finish_at_v1(run, self.at(ns))
        }
    }

    fn reasons(record: &Value) -> Vec<String> {
        serde_json::from_value(record["interval"]["incomplete_reasons"].clone()).unwrap()
    }

    #[test]
    fn issue1342_cube_one_update_clock_preserves_the_short_t9_record() {
        // fresh_run would admit a plan the length of the observer.
        let mut script = Script::new(T9_THROUGH_UPDATES_V1);
        script.clock.plan_v1(true, 1);
        script.dispatch(0, 3 * MS);
        script.published(0, 13 * MS);
        let record = script.finish(Ok(true), 18 * MS);
        let interval = &record["interval"];
        assert_eq!(record["schema"], INTERVAL_CLOCK_SCHEMA_V1);
        assert_eq!(record["unit"], "ns");
        assert_eq!(record["valid"], false);
        assert_eq!(interval["through_updates"], 16);
        assert!(interval["scope"]
            .as_str()
            .unwrap()
            .contains("iterations/000015/complete.json"));
        assert_eq!(interval["complete"], false);
        assert!(interval["elapsed_ns"].is_null());
        assert_eq!(interval["collect_dispatch_ns"], json!([0]));
        assert_eq!(interval["published_ns"], json!([10 * MS]));
        assert_eq!(interval["events_after_endpoint"], 0);
        assert_eq!(interval["unlisted_reasons"], 0);
        assert_eq!(
            reasons(&record),
            [
                "the plan has 1 iterations, fewer than 16",
                "published 1 of 16 updates",
            ]
        );
        assert_eq!(record["outside_interval"]["setup_ns"], 3 * MS);
        assert!(record["outside_interval"]["final_ns"].is_null());
        assert_eq!(record["process"]["invocation_ns"], 18 * MS);
        assert_eq!(
            record["run"],
            json!({"returned":"ok","complete":true,"error":null})
        );
    }

    #[test]
    fn issue1342_cube_one_update_clock_separates_the_pair_from_the_return() {
        let setup = 3 * MS + 1;
        let end = setup + 10 * MS;
        let mut script = Script::fresh_run(1, 1, setup);
        let record = script.finish(Ok(true), end + 5 * MS);
        let interval = &record["interval"];
        assert_eq!(record["valid"], true);
        assert_eq!(interval["complete"], true);
        assert_eq!(interval["through_updates"], 1);
        assert!(interval["scope"]
            .as_str()
            .unwrap()
            .contains("iterations/000000/complete.json"));
        assert_eq!(interval["collect_dispatch_ns"], json!([0]));
        assert_eq!(interval["published_ns"], json!([10 * MS]));
        assert_eq!(interval["elapsed_ns"], 10 * MS);
        assert_eq!(interval["events_after_endpoint"], 0);
        assert!(reasons(&record).is_empty());
        assert_eq!(interval["unlisted_reasons"], 0);
        assert_eq!(record["outside_interval"]["setup_ns"], setup);
        assert_eq!(record["outside_interval"]["final_ns"], 5 * MS);
        assert_eq!(record["process"]["invocation_ns"], end + 5 * MS);

        // Each generic record below has an endpoint. None suffices for Cube.
        let partial = script.finish(Ok(false), end);
        assert_eq!(partial["valid"], true);
        assert_eq!(partial["run"]["complete"], false);
        let failed = script.finish(Err("completion failed"), end + MS);
        assert_eq!(failed["valid"], false);
        assert_eq!(failed["interval"], *interval);
        assert_eq!(
            failed["run"],
            json!({"returned":"error","complete":null,"error":"completion failed"})
        );
        script.dispatch(1, end + MS);
        script.published(1, end + 2 * MS);
        let extra = script.finish(Ok(true), end + 3 * MS);
        assert_eq!(extra["valid"], true);
        assert_eq!(extra["interval"]["events_after_endpoint"], 2);
        assert_eq!(extra["interval"]["elapsed_ns"], 10 * MS);
    }

    #[test]
    fn issue1342_cube_one_update_clock_refuses_prior_work_or_a_reused_clock() {
        let mut missing = Script::new(1);
        missing.dispatch(0, MS);
        missing.published(0, 2 * MS);
        assert_eq!(missing.finish(Ok(true), 3 * MS)["valid"], false);

        let mut prior = Script::new(1);
        prior.clock.plan_v1(false, 1);
        let mut skipped = Script::fresh_run(1, 0, 0);
        skipped.clock.completed_before_v1(0);
        let mut restarted = Script::fresh_run(1, 0, 0);
        restarted.clock.prior_attempts_v1(0);
        for mut script in [prior, skipped, restarted] {
            script.dispatch(0, MS);
            script.published(0, 2 * MS);
            let record = script.finish(Ok(true), 3 * MS);
            assert_eq!(record["valid"], false);
            assert!(record["interval"]["elapsed_ns"].is_null());
            assert_eq!(reasons(&record).len(), 1);
        }

        let mut stale = Script::fresh_run(1, 1, 0);
        stale.clock.plan_v1(true, 1);
        let record = stale.finish(Ok(true), 11 * MS);
        assert_eq!(record["valid"], false);
        assert_eq!(reasons(&record), ["the plan was admitted twice"]);
    }

    #[test]
    fn issue1342_cube_one_update_clock_needs_both_edges_in_order() {
        let mut script = Script::fresh_run(1, 0, 0);
        script.dispatch(0, 2 * MS);
        let missing = script.finish(Err("update failed"), 3 * MS);
        assert_eq!(missing["valid"], false);
        assert!(missing["interval"]["elapsed_ns"].is_null());
        assert_eq!(missing["interval"]["published_ns"], json!([]));
        script.published(0, MS);
        let reversed = script.finish(Ok(true), 3 * MS);
        assert_eq!(reversed["valid"], false);
        assert!(reversed["interval"]["elapsed_ns"].is_null());

        let mut repeated = Script::fresh_run(1, 1, 0);
        repeated.published(0, 11 * MS);
        let extra = repeated.finish(Ok(true), 12 * MS);
        assert_eq!(extra["interval"]["events_after_endpoint"], 1);
        assert_eq!(extra["interval"]["published_ns"], json!([10 * MS]));
    }

    #[test]
    fn the_interval_is_first_dispatch_to_the_sixteenth_publication_in_integer_ns() {
        let setup = 3 * MS + 1;
        let script = Script::fresh_run(16, 16, setup);
        let end = setup + 160 * MS;
        let record = script.finish(Ok(true), end + 5 * MS);
        assert_eq!(record["valid"], true, "{record}");
        assert_eq!(record["interval"]["complete"], true);
        assert_eq!(record["interval"]["through_updates"], 16);
        // Exact difference of the two edges, including every gap between.
        assert_eq!(record["interval"]["elapsed_ns"], 160 * MS);
        assert!(record["interval"]["elapsed_ns"].is_u64());
        assert_eq!(record["interval"]["collect_dispatch_ns"][0], 0);
        assert_eq!(record["interval"]["collect_dispatch_ns"][1], 10 * MS + 7);
        assert_eq!(record["interval"]["published_ns"][15], 160 * MS);
        assert_eq!(
            record["interval"]["collect_dispatch_ns"]
                .as_array()
                .unwrap()
                .len(),
            16
        );
        // Setup and final retention stay outside the interval.
        assert_eq!(record["outside_interval"]["setup_ns"], setup);
        assert_eq!(record["outside_interval"]["final_ns"], 5 * MS);
        assert_eq!(record["process"]["invocation_ns"], end + 5 * MS);
        assert!(record["interval"]["scope"]
            .as_str()
            .unwrap()
            .contains("iterations/000015/complete.json"));
    }

    #[test]
    fn events_after_the_endpoint_are_counted_and_never_extend_the_interval() {
        let mut script = Script::fresh_run(16, 16, 0);
        script.clock.plan = Some((true, 18));
        script.dispatch(16, 161 * MS);
        script.published(16, 170 * MS);
        script.clock.completed_before_v1(17);
        script.clock.prior_attempts_v1(16);
        let record = script.finish(Ok(false), 200 * MS);
        assert_eq!(record["valid"], true, "{record}");
        assert_eq!(record["interval"]["elapsed_ns"], 160 * MS);
        assert_eq!(record["interval"]["events_after_endpoint"], 2);
        assert_eq!(
            record["interval"]["published_ns"].as_array().unwrap().len(),
            16
        );
        assert_eq!(record["outside_interval"]["final_ns"], 40 * MS);
        assert_eq!(record["run"]["complete"], false);
    }

    #[test]
    fn a_missing_update_leaves_no_interval() {
        // Fifteen publications: the sixteenth update never published.
        let script = Script::fresh_run(16, 15, 0);
        let record = script.finish(Ok(false), 200 * MS);
        assert_eq!(record["valid"], false);
        assert_eq!(record["interval"]["complete"], false);
        assert!(record["interval"]["elapsed_ns"].is_null());
        assert_eq!(reasons(&record), vec!["published 15 of 16 updates"]);
        assert!(record["outside_interval"]["final_ns"].is_null());
        // Dispatched but not published.
        let mut script = Script::fresh_run(16, 15, 0);
        script.dispatch(15, 150 * MS);
        let record = script.finish(Err("run failed"), 200 * MS);
        assert_eq!(
            reasons(&record),
            vec!["published 15 of 16 updates; update 15 was dispatched"]
        );
        assert_eq!(record["run"]["error"], "run failed");
        // Nothing dispatched at all.
        let mut script = Script::new(16);
        script.clock.plan_v1(true, 16);
        let record = script.finish(Err("x"), MS);
        assert_eq!(
            reasons(&record),
            vec!["no collect dispatch", "published 0 of 16 updates"]
        );
        assert!(record["outside_interval"]["setup_ns"].is_null());
    }

    #[test]
    fn resumes_and_restarts_are_never_timed() {
        // Output that held a plan.
        let mut script = Script::fresh_run(16, 16, 0);
        script.clock.plan = Some((false, 16));
        let record = script.finish(Ok(true), 200 * MS);
        assert_eq!(record["valid"], false);
        assert!(record["interval"]["elapsed_ns"].is_null());
        assert_eq!(
            reasons(&record),
            vec!["the output directory held a run plan before this invocation"]
        );
        // A completed prefix: the first dispatch is a later update.
        let mut script = Script::new(16);
        script.clock.plan_v1(false, 16);
        script.clock.completed_before_v1(0);
        script.dispatch(1, MS);
        script.published(1, 2 * MS);
        let record = script.finish(Ok(false), 3 * MS);
        let got = reasons(&record);
        assert!(got.contains(&"iteration 0 was complete before this invocation".into()));
        assert!(got.contains(&"event 0 is CollectDispatch(1), expected CollectDispatch(0)".into()));
        // An earlier attempt inside the interval, even with every event present.
        let mut script = Script::fresh_run(16, 16, 0);
        script.clock.prior_attempts_v1(7);
        let record = script.finish(Ok(true), 200 * MS);
        assert_eq!(
            reasons(&record),
            vec!["iteration 7 had an attempt from an earlier invocation"]
        );
        assert_eq!(record["valid"], false);
    }

    #[test]
    fn reordered_repeated_or_unplanned_updates_are_refused() {
        // Publication without its dispatch (a reused collection or update).
        let mut script = Script::new(2);
        script.clock.plan_v1(true, 2);
        script.dispatch(0, 0);
        script.published(0, MS);
        script.published(1, 2 * MS);
        let record = script.finish(Ok(true), 3 * MS);
        assert_eq!(
            reasons(&record),
            vec!["event 2 is Published(1), expected CollectDispatch(1)"]
        );
        // A repeated dispatch of the same update.
        let mut script = Script::new(2);
        script.clock.plan_v1(true, 2);
        script.dispatch(0, 0);
        script.dispatch(0, MS);
        let record = script.finish(Err("x"), 3 * MS);
        assert_eq!(
            reasons(&record)[0],
            "event 1 is CollectDispatch(0), expected Published(0)"
        );
        // A plan shorter than the endpoint.
        let mut script = Script::fresh_run(16, 15, 0);
        script.clock.plan = Some((true, 15));
        let record = script.finish(Ok(true), 200 * MS);
        assert_eq!(
            reasons(&record),
            vec![
                "the plan has 15 iterations, fewer than 16",
                "published 15 of 16 updates"
            ]
        );
        // No plan admitted.
        let script = Script::new(16);
        let record = script.finish(Err("refused"), MS);
        assert_eq!(
            reasons(&record)[0],
            "the run stopped before its plan was admitted"
        );
        // A publication first.
        let mut script = Script::new(1);
        script.clock.plan_v1(true, 1);
        script.published(0, MS);
        let record = script.finish(Ok(true), 2 * MS);
        assert_eq!(
            reasons(&record)[0],
            "the first event is Published(0), not a collect dispatch"
        );
    }

    #[test]
    fn a_complete_interval_with_a_failed_run_is_reported_but_invalid() {
        let script = Script::fresh_run(16, 16, 0);
        let record = script.finish(Err("portable output failed"), 170 * MS);
        assert_eq!(record["interval"]["complete"], true);
        assert_eq!(record["interval"]["elapsed_ns"], 160 * MS);
        assert_eq!(record["valid"], false);
        assert_eq!(record["run"]["returned"], "error");
    }

    #[test]
    fn events_are_bounded_before_the_endpoint() {
        let mut script = Script::new(2);
        script.clock.plan_v1(true, 2);
        for k in 0..10 {
            script.dispatch(0, k * MS);
        }
        assert_eq!(script.clock.events.len(), 4);
        let record = script.finish(Err("x"), 20 * MS);
        assert_eq!(record["interval"]["events_after_endpoint"], 6);
        assert_eq!(record["valid"], false);
    }

    #[test]
    fn the_record_publishes_once_and_never_replaces() {
        let root = crate::test_temp_dir_v1::TempTestDir::new_v1("interval-clock-record");
        let path = root.join("timing.json");
        let record = Script::fresh_run(1, 1, 0).finish(Ok(true), 20 * MS);
        publish_interval_record_v1(&path, &record).unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved, record);
        assert!(publish_interval_record_v1(&path, &json!({})).is_err());
        let again: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(again, record);
        assert!(publish_interval_record_v1(&root.join("absent/timing.json"), &record).is_err());
    }
}
