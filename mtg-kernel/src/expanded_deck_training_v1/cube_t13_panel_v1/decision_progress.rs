//! In-process observations for one T13 worker. Start, accepted-step callbacks,
//! live reads and finish take the same lock before reading the same clock.
//! A pause before a callback is part of the worker-observed gap. These times
//! cannot identify an earlier engine transition or prove subprocess liveness.

use std::ops::Range;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    Accepted(u64),
    Live,
    Finish(u64),
}

/// The first observation of a full gap, with the count and time *before*
/// the event. A late acceptance still counts as a successful policy step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Gap {
    pub(super) key: u64,
    pub(super) accepted_before: u64,
    pub(super) since: Instant,
    pub(super) observed_at: Instant,
    pub(super) event: Event,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sample {
    pub(super) key: u64,
    pub(super) started_at: Instant,
    pub(super) accepted: u64,
    pub(super) last_accepted_at: Option<Instant>,
    pub(super) observed_at: Instant,
    pub(super) finished_at: Option<Instant>,
    pub(super) key_first_gap: Option<Gap>,
    pub(super) worker_first_gap: Option<Gap>,
}

impl Sample {
    fn observe(&mut self, event: Event, now: Instant) -> Option<Self> {
        if self.finished_at.is_some() || now < self.observed_at {
            return None;
        }
        match event {
            Event::Accepted(n) if n != self.accepted.checked_add(1)? => return None,
            Event::Finish(n) if n != self.accepted => return None,
            _ => {}
        }
        let since = self.last_accepted_at.unwrap_or(self.started_at);
        if now.duration_since(since) >= LIMIT {
            let gap = Gap {
                key: self.key,
                accepted_before: self.accepted,
                since,
                observed_at: now,
                event,
            };
            self.key_first_gap.get_or_insert(gap);
            self.worker_first_gap.get_or_insert(gap);
        }
        self.observed_at = now;
        match event {
            Event::Accepted(n) => {
                self.accepted = n;
                self.last_accepted_at = Some(now);
            }
            Event::Live => {}
            Event::Finish(_) => self.finished_at = Some(now),
        }
        Some(*self)
    }
}

#[derive(Default)]
struct History {
    // Contiguous from the first scheduled key. Only the tail can be open.
    keys: Vec<Sample>,
    incomplete: bool,
}

impl History {
    fn observe(&mut self, key: u64, event: Event, now: Instant) -> Option<Sample> {
        let current = self.keys.last_mut()?;
        if self.incomplete || current.key != key || current.finished_at.is_some() {
            return None;
        }
        let sample = current.observe(event, now);
        if sample.is_none() {
            // A time reversal or a missing/repeated callback cannot be
            // repaired by a later matching counter or a fresh key.
            self.incomplete = true;
        }
        sample
    }
}

pub(super) struct Worker<C = fn() -> Instant> {
    keys: Range<u64>,
    clock: C,
    history: Mutex<History>,
}

impl Worker {
    pub(super) fn new(keys: Range<u64>) -> Self {
        Self::with_clock(keys, Instant::now)
    }
}

impl<C: Fn() -> Instant> Worker<C> {
    fn with_clock(keys: Range<u64>, clock: C) -> Self {
        Self {
            keys,
            clock,
            history: Mutex::new(History::default()),
        }
    }

    pub(super) fn begin(&self, key: u64) -> Option<ActiveKey<'_, C>> {
        let mut history = self.history.lock().ok()?;
        if history.incomplete
            || !self.keys.contains(&key)
            || key - self.keys.start != history.keys.len() as u64
        {
            return None;
        }
        let now = (self.clock)();
        let worker_first_gap = match history.keys.last() {
            Some(previous) => {
                if now < previous.finished_at? {
                    history.incomplete = true;
                    return None;
                }
                previous.worker_first_gap
            }
            None => None,
        };
        history.keys.push(Sample {
            key,
            started_at: now,
            accepted: 0,
            last_accepted_at: None,
            observed_at: now,
            finished_at: None,
            key_first_gap: None,
            worker_first_gap,
        });
        Some(ActiveKey {
            worker: self,
            key,
            sealed: false,
        })
    }

    /// A reader can run while collection is stalled. Contention, poison,
    /// a stale key or missing evidence gives no sample and renews nothing.
    pub(super) fn live(&self, key: u64) -> Option<Sample> {
        let mut history = self.history.try_lock().ok()?;
        history.observe(key, Event::Live, (self.clock)())
    }

    /// An observed violation survives a later lost finish. None alone never
    /// establishes a clean interval: that requires the sealed key evidence.
    pub(super) fn first_gap(&self) -> Option<Gap> {
        self.history.try_lock().ok()?.keys.last()?.worker_first_gap
    }

    /// A delayed reader gets exactly the sealed record, even across rollover.
    pub(super) fn finished(&self, key: u64) -> Option<Sample> {
        let index = usize::try_from(key.checked_sub(self.keys.start)?).ok()?;
        let history = self.history.try_lock().ok()?;
        let sample = history.keys.get(index)?;
        sample.finished_at?;
        Some(*sample)
    }
}

/// One writer per key. Dropping it, including on unwind, never creates
/// finish evidence. A fresh worker owns a fresh history.
pub(super) struct ActiveKey<'a, C> {
    worker: &'a Worker<C>,
    key: u64,
    sealed: bool,
}

impl<C: Fn() -> Instant> ActiveKey<'_, C> {
    /// Called synchronously by the collector's accepted_policy_step option.
    pub(super) fn accepted(&mut self, count: u64) {
        if let Ok(mut history) = self.worker.history.lock() {
            let now = (self.worker.clock)();
            let _ = history.observe(self.key, Event::Accepted(count), now);
        }
    }

    /// Require an independent final (key, successful policy steps) sample,
    /// including an explicit zero for an episode with no successful step.
    pub(super) fn finish(mut self, counted: Option<(u64, u64)>) -> Option<Sample> {
        let (key, count) = counted?;
        if key != self.key {
            return None;
        }
        let mut history = self.worker.history.lock().ok()?;
        let sample = history.observe(key, Event::Finish(count), (self.worker.clock)())?;
        self.sealed = true;
        Some(sample)
    }
}

impl<C> Drop for ActiveKey<'_, C> {
    fn drop(&mut self) {
        if self.sealed {
            return;
        }
        if let Ok(mut history) = self.worker.history.lock() {
            history.incomplete = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expanded_deck_training_v1 as trainer;
    use crate::expanded_deck_training_v1::{observe_policy_step_v1, CollectionEpisodeOptionsV1};
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn issue1342_t13_progress_first_step_and_zero_step_finish_are_inclusive() {
        for ms in [599_000, 599_900, 600_000, 600_100] {
            for steps in [0, 1] {
                let start = Instant::now();
                let clock = Cell::new(start);
                let worker = Worker::with_clock(7..8, || clock.get());
                let mut active = worker.begin(7).unwrap();
                let at = start + Duration::from_millis(ms);
                clock.set(at);
                if steps == 1 {
                    active.accepted(1);
                }
                let end = active.finish(Some((7, steps))).unwrap();
                assert_eq!(end.started_at, start);
                assert_eq!(end.accepted, steps);
                assert_eq!(end.last_accepted_at, (steps == 1).then_some(at));
                assert_eq!(end.finished_at, Some(at));
                let expected = (ms >= 600_000).then_some(Gap {
                    key: 7,
                    accepted_before: 0,
                    since: start,
                    observed_at: at,
                    event: if steps == 0 {
                        Event::Finish(0)
                    } else {
                        Event::Accepted(1)
                    },
                });
                assert_eq!(end.key_first_gap, expected);
                assert_eq!(end.worker_first_gap, expected);
                // The first reader can arrive long after the worker finished.
                clock.set(at + LIMIT + LIMIT);
                assert!(worker.live(7).is_none());
                assert_eq!(worker.finished(7), Some(end));
            }
        }
    }

    #[test]
    fn issue1342_t13_progress_slow_successes_survive_delayed_sampling() {
        let start = Instant::now();
        let clock = Cell::new(start);
        let worker = Worker::with_clock(11..12, || clock.get());
        let mut active = worker.begin(11).unwrap();
        clock.set(start + Duration::from_millis(599_900));
        active.accepted(1);
        clock.set(start + Duration::from_millis(600_250));
        let live = worker.live(11).unwrap();
        assert_eq!(live.accepted, 1);
        assert_eq!(live.worker_first_gap, None);
        for n in 2..=5 {
            clock.set(start + Duration::from_millis(n * 599_900));
            active.accepted(n);
        }
        let last = clock.get();
        clock.set(last + Duration::from_millis(599_999));
        let end = active.finish(Some((11, 5))).unwrap();
        assert_eq!(end.last_accepted_at, Some(last));
        assert_eq!(end.accepted, 5);
        assert_eq!(end.worker_first_gap, None);
    }

    #[test]
    fn issue1342_t13_progress_late_step_or_finish_cannot_hide_between_polls() {
        for late_step in [true, false] {
            let start = Instant::now();
            let clock = Cell::new(start);
            let worker = Worker::with_clock(80..82, || clock.get());
            let mut first = worker.begin(80).unwrap();
            let last = start + Duration::from_secs(1);
            clock.set(last);
            first.accepted(1);
            clock.set(last + Duration::from_millis(599_999));
            assert_eq!(worker.live(80).unwrap().key_first_gap, None);
            let at = last + Duration::from_millis(600_100);
            clock.set(at);
            let total = if late_step {
                first.accepted(2);
                2
            } else {
                1
            };
            let end = first.finish(Some((80, total))).unwrap();
            let gap = Gap {
                key: 80,
                accepted_before: 1,
                since: last,
                observed_at: at,
                event: if late_step {
                    Event::Accepted(2)
                } else {
                    Event::Finish(1)
                },
            };
            assert_eq!(end.key_first_gap, Some(gap));
            assert_eq!(end.accepted, total);
            // Record what happened even if a caller incorrectly starts
            // the next key before a supervisor observes the expired one.
            let mut next = worker.begin(81).unwrap();
            assert!(worker.live(80).is_none());
            assert!(worker.begin(80).is_none());
            let fresh = worker.live(81).unwrap();
            assert_eq!(fresh.accepted, 0);
            assert_eq!(fresh.last_accepted_at, None);
            assert_eq!(fresh.key_first_gap, None);
            assert_eq!(fresh.worker_first_gap, Some(gap));
            clock.set(at + LIMIT);
            next.accepted(1);
            let second = next.finish(Some((81, 1))).unwrap();
            assert_eq!(second.key_first_gap.unwrap().key, 81);
            assert_eq!(second.worker_first_gap, Some(gap));
            assert_eq!(worker.first_gap(), Some(gap));
            assert_eq!(worker.finished(80), Some(end));
            assert_eq!(worker.finished(81), Some(second));
        }
    }

    #[test]
    fn issue1342_t13_progress_live_reader_detects_a_stall_without_renewing_it() {
        let start = Instant::now();
        let ms = AtomicU64::new(0);
        let worker = Worker::with_clock(3..4, || {
            start + Duration::from_millis(ms.load(Ordering::Relaxed))
        });
        let mut active = worker.begin(3).unwrap();
        active.accepted(1);
        ms.store(599_999, Ordering::Relaxed);
        assert_eq!(worker.live(3).unwrap().key_first_gap, None);
        ms.store(600_000, Ordering::Relaxed);
        // No worker event takes place during either read.
        let live = std::thread::scope(|scope| scope.spawn(|| worker.live(3)).join().unwrap());
        let gap = Gap {
            key: 3,
            accepted_before: 1,
            since: start,
            observed_at: start + LIMIT,
            event: Event::Live,
        };
        assert_eq!(live.unwrap().worker_first_gap, Some(gap));
        ms.store(600_100, Ordering::Relaxed);
        active.accepted(2);
        ms.store(1_200_100, Ordering::Relaxed);
        let end = active.finish(Some((3, 2))).unwrap();
        assert_eq!(end.key_first_gap, Some(gap));
        assert_eq!(end.worker_first_gap, Some(gap));
        assert_eq!(end.accepted, 2);
    }

    #[test]
    fn issue1342_t13_progress_requires_a_contiguous_key_and_matching_finish() {
        let worker = Worker::new(5..7);
        assert!(worker.live(5).is_none());
        assert!(worker.finished(5).is_none());
        assert!(worker.begin(6).is_none());
        let active = worker.begin(5).unwrap();
        assert!(worker.begin(5).is_none());
        assert!(worker.begin(6).is_none());
        assert!(worker.finished(5).is_none());
        {
            let _busy = worker.history.lock().unwrap();
            assert!(worker.live(5).is_none());
        }
        drop(active);
        assert!(worker.finished(5).is_none());
        assert!(worker.live(5).is_none());
        assert!(worker.begin(6).is_none());

        for counted in [None, Some((6, 1)), Some((5, 0)), Some((5, 2))] {
            let worker = Worker::new(5..7);
            let mut active = worker.begin(5).unwrap();
            active.accepted(1);
            assert!(active.finish(counted).is_none());
            assert!(worker.finished(5).is_none());
            assert!(worker.begin(6).is_none());
        }
    }

    #[test]
    fn issue1342_t13_progress_lost_finish_preserves_only_observed_evidence() {
        for observed in [false, true] {
            let start = Instant::now();
            let clock = Cell::new(start);
            let worker = Worker::with_clock(2..4, || clock.get());
            let mut active = worker.begin(2).unwrap();
            clock.set(start + LIMIT);
            if observed {
                active.accepted(1);
            }
            // No final counter is available. A later read cannot supply one
            // or assign a timestamp to the unobserved end of the key.
            assert!(active.finish(None).is_none());
            clock.set(start + LIMIT + LIMIT);
            assert!(worker.live(2).is_none());
            assert!(worker.finished(2).is_none());
            assert!(worker.begin(3).is_none());
            assert_eq!(
                worker.first_gap(),
                observed.then_some(Gap {
                    key: 2,
                    accepted_before: 0,
                    since: start,
                    observed_at: start + LIMIT,
                    event: Event::Accepted(1),
                })
            );
        }
    }

    #[test]
    fn issue1342_t13_progress_rejects_missed_repeated_or_backdated_events() {
        for invalid in [0, 1, 3] {
            let worker = Worker::new(0..1);
            let mut key = worker.begin(0).unwrap();
            key.accepted(1);
            key.accepted(invalid);
            key.accepted(2);
            assert!(key.finish(Some((0, 2))).is_none());
            assert!(worker.finished(0).is_none());
        }
        let start = Instant::now();
        let clock = Cell::new(start);
        let worker = Worker::with_clock(0..1, || clock.get());
        let mut active = worker.begin(0).unwrap();
        clock.set(start + Duration::from_secs(1));
        assert!(worker.live(0).is_some());
        clock.set(start);
        active.accepted(1);
        assert!(active.finish(Some((0, 1))).is_none());
    }

    #[test]
    fn issue1342_t13_progress_success_gate_counts_substeps_and_the_terminal_step() {
        // Model two successful submissions within one physical decision.
        // No later decision is available to report the terminal acceptance.
        enum Reply {
            NextSubstep,
            Terminal,
        }
        let start = Instant::now();
        let clock = Cell::new(start);
        let worker = Worker::with_clock(4..5, || clock.get());
        let mut active = worker.begin(4).unwrap();
        {
            let mut notify = |n| active.accepted(n);
            let mut options = CollectionEpisodeOptionsV1 {
                accepted_policy_step: Some(&mut notify),
                ..Default::default()
            };
            for (previous, reply) in [Reply::NextSubstep, Reply::Terminal]
                .into_iter()
                .enumerate()
            {
                let count = previous as u64 + 1;
                let at = start + Duration::from_millis(count * 599_900);
                clock.set(at);
                observe_policy_step_v1(
                    Ok::<_, &str>(reply),
                    previous,
                    &mut options.accepted_policy_step,
                )
                .unwrap();
                let sample = worker.live(4).unwrap();
                assert_eq!(sample.accepted, count);
                assert_eq!(sample.last_accepted_at, Some(at));
                assert_eq!(sample.key_first_gap, None);
            }
        }
        let end = active.finish(Some((4, 2))).unwrap();
        assert_eq!(end.accepted, 2);
        assert_eq!(end.last_accepted_at, end.finished_at);
        assert_eq!(end.worker_first_gap, None);
    }

    #[test]
    fn issue1342_t13_progress_failed_step_preserves_error_and_deadline() {
        let mut defaults = CollectionEpisodeOptionsV1::default();
        assert!(defaults.accepted_policy_step.is_none());
        let failure = Err::<(), _>("session step failed");
        assert_eq!(
            observe_policy_step_v1(failure, 0, &mut defaults.accepted_policy_step),
            failure
        );
        let start = Instant::now();
        let clock = Cell::new(start);
        let worker = Worker::with_clock(9..10, || clock.get());
        let mut active = worker.begin(9).unwrap();
        {
            let mut notify = |n| active.accepted(n);
            let mut observer: Option<&mut dyn FnMut(u64)> = Some(&mut notify);
            observe_policy_step_v1(Ok::<(), &str>(()), 0, &mut observer).unwrap();
            clock.set(start + Duration::from_millis(599_900));
            assert_eq!(observe_policy_step_v1(failure, 1, &mut observer), failure);
        }
        clock.set(start + LIMIT);
        let end = active.finish(Some((9, 1))).unwrap();
        assert_eq!(end.last_accepted_at, Some(start));
        assert_eq!(
            end.key_first_gap,
            Some(Gap {
                key: 9,
                accepted_before: 1,
                since: start,
                observed_at: start + LIMIT,
                event: Event::Finish(1),
            })
        );
    }

    #[test]
    fn issue1342_t13_progress_collector_preserves_counter_and_typed_stop() {
        // Same synthetic FlatV9 genesis and stack size as the hand reader tests.
        std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(collect_until_refusal)
            .unwrap()
            .join()
            .unwrap();
    }

    fn collect_until_refusal() {
        use crate::flat_policy_v2::FlatDecisionErrorV2;
        use crate::priority_action_windows_v1::SeatPriorityWindowsV1;
        use crate::sideboard::DeckFormatV1;
        use crate::test_temp_dir_v1::TempTestDir;
        use trainer::cube_d9_collector_v1::write_fixture_export_v1;
        use trainer::tests::deck_format_tests::episode;

        let root = TempTestDir::new_v1("t13-progress");
        let source = write_fixture_export_v1(root.path(), &"55".repeat(32))
            .unwrap()
            .source;
        let (mut policy, identity, _) =
            trainer::load_collection_policy_and_identity_v1(&source, None).unwrap();
        let learner = trainer::ExpandedSeatBehaviorV1 { source, identity };
        let lists = ["Island", "Plains"].map(|name| trainer::ExpandedDeckListV1 {
            label: name.to_owned(),
            mainboard: vec![crate::card_def::card_id_by_name(name).unwrap(); 40],
            sideboard: vec![],
        });
        let mut spec = episode(lists, true, Some(DeckFormatV1::Limited40V1));
        spec.seed = 0x1342_0013_2000;
        spec.starting_player = 0;
        spec.priority_windows = Some([SeatPriorityWindowsV1::EngineWindowsV1; 2]);
        spec.max_stack_objects = Some(128);
        spec.max_physical_decisions = 16_384;
        spec.max_policy_steps = 32_768;
        spec.flat_v9 = true;
        spec.cube_flat_action_contract = true;
        spec.hand_knowledge_by_name_v2 = true;

        let mut baseline = None;
        for enabled in [false, true] {
            // Refuse before selecting step 2, after both London announcements.
            trainer::inject_refusal_for_test_v1(
                spec.seed,
                2,
                FlatDecisionErrorV2::UnsupportedVisibleObservation,
            );
            let start = Instant::now();
            let clock = Cell::new(start);
            let worker = Worker::with_clock(6..7, || clock.get());
            let mut active = worker.begin(6).unwrap();
            let counter = AtomicU64::new(0);
            let mut notify = |n: u64| {
                assert_eq!(counter.load(Ordering::Relaxed), n - 1);
                clock.set(start + Duration::from_secs(n));
                active.accepted(n);
            };
            let mut options = CollectionEpisodeOptionsV1 {
                progress: Some(&counter),
                typed_refusals: true,
                ..Default::default()
            };
            if enabled {
                options.accepted_policy_step = Some(&mut notify);
            }
            let result = trainer::collect_episode_hooked_with_options_v1(
                &mut policy,
                &learner,
                None,
                &spec,
                None,
                options,
            );
            let Err(trainer::CollectEpisodeErrorV1::EncoderRefusal(refusal)) = result else {
                panic!("expected the original typed refusal");
            };
            assert_eq!((refusal.step, refusal.submitted_actions), (2, 2));
            let counted = counter.load(Ordering::Relaxed);
            assert_eq!(counted, 2);
            let evidence = serde_json::to_value(refusal).unwrap();
            let end = active.finish(Some((6, counted)));
            if enabled {
                assert_eq!(Some(evidence), baseline);
                let end = end.unwrap();
                assert_eq!(end.accepted, 2);
                assert_eq!(end.last_accepted_at, Some(start + Duration::from_secs(2)));
                assert_eq!(end.worker_first_gap, None);
            } else {
                baseline = Some(evidence);
                assert!(end.is_none());
            }
        }
    }
}
