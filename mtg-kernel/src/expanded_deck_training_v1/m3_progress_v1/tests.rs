//! Synthetic attempts only. No session, model, worker pool or clock waits.

use super::*;
use crate::card_def::card_id_by_name;
#[cfg(feature = "eternal-fixtures")]
use crate::expanded_deck_training_v1::m3_supervision_v1::test_waits::{wait_until, PATIENCE};
use crate::expanded_deck_training_v1::{
    derived_retry_seed_v1, encoder_refusal_voids_v1::EncoderRefusalV1, submitted_action_v1,
    tests::deck_format_tests, CollectionEpisodeOptionsV1, ExpandedDeckListV1,
    NON_NATURAL_RETRY_LIMIT,
};
use crate::rl::{TerminalClassificationV1, TerminalOutcomeV1, TerminalSafeCodeV2};
use crate::rl_session::{RlSessionTerminalV1, RL_SESSION_SCHEMA_VERSION};

fn episode(id: &str) -> ExpandedEpisodeV1 {
    let lists = ["a", "b"].map(|label| ExpandedDeckListV1 {
        label: label.into(),
        mainboard: vec![],
        sideboard: vec![],
    });
    let mut episode = deck_format_tests::episode(lists, false, None);
    episode.id = id.into();
    episode
}

#[test]
fn only_completed_physical_decisions_renew_their_own_game() {
    let (observer, starts) = channel(37);
    let sec = Duration::from_secs;
    let a = episode("a");
    let b = episode("b"); // deliberately the same seed
    let stalled = begin(Some(&observer), 5, &a, 1, a.seed).unwrap();
    let quiet = starts.try_recv().unwrap();
    let playing = begin(Some(&observer), 4, &b, 1, b.seed).unwrap();
    let live = starts.try_recv().unwrap();
    let t = quiet.started_at;
    assert!(!quiet.sample(t).expired);
    assert_eq!(quiet.sample(t).physical_decisions, 0);
    assert_eq!(quiet.sample(t).end, None);

    // Synthetic session count starts at 40. Partial policy steps leave it
    // unchanged. Both attempts are open while the reader samples them.
    stalled.after_step(40, 40);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            playing.after_step(40, 41);
            let first = live.sample(Instant::now());
            playing.after_step(40, 41);
            playing.after_step(40, 40);
            assert_eq!(live.sample(Instant::now()), first);
        });
        assert!(!quiet.sample(t + sec(599)).expired);
    });
    let sample = live.sample(Instant::now());
    assert_eq!(sample.physical_decisions, 1);
    assert_eq!(sample.end, None);

    // Supply deterministic timestamps to the same counter under its lock.
    let u = sample.last_progress;
    playing.handle.state().advance(2, u + sec(599));
    playing.handle.state().advance(2, u + sec(850));
    playing.handle.state().advance(1, u + sec(900));
    playing.handle.state().advance(3, u + sec(598)); // out of order
    assert!(quiet.sample(t + sec(600)).expired);
    assert!(!live.sample(u + sec(600)).expired);
    let snapshot = live.sample(u + sec(1198));
    assert_eq!(snapshot.physical_decisions, 2);
    assert_eq!(snapshot.last_progress, u + sec(599));
    assert!(!snapshot.expired);
    playing.handle.state().advance(3, u + sec(1198));
    assert!(!live.sample(u + sec(1797)).expired);
    assert!(live.sample(u + sec(1798)).expired);
    assert_eq!(quiet.sample(t + sec(1798)).physical_decisions, 0);
}

/// A reader has the lock when a step is counted. The step keeps the time from
/// before that wait, so no reader can turn a step in time into a late one.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn a_count_that_waits_for_a_reader_keeps_its_own_time() {
    let (observer, starts) = channel(37);
    let e = episode("reader");
    let active = begin(Some(&observer), 0, &e, 1, e.seed).unwrap();
    let handle = starts.try_recv().unwrap();
    let reader = handle.state();
    let released = std::thread::scope(|scope| {
        let counting = scope.spawn(|| active.after_step(0, 1));
        // A failure lets the lock go too, so that the count can end.
        wait_until("the count has its time", || {
            handle.changing.load(Ordering::SeqCst)
        });
        std::thread::sleep(Duration::from_millis(200));
        assert!(!counting.is_finished());
        let released = Instant::now();
        drop(reader);
        counting.join().unwrap();
        released
    });
    let sample = handle.sample(Instant::now());
    assert_eq!(sample.physical_decisions, 1);
    assert!(sample.last_progress < released);
}

/// The step has read its time and waits for the lock that a look has. The look
/// can't leave it out, so it lets the step through and looks again.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn a_look_lets_a_step_through_that_has_its_time_already() {
    let (observer, starts) = channel(37);
    let [e, f] = ["step", "beside it"].map(episode);
    let active = begin(Some(&observer), 0, &e, 1, e.seed).unwrap();
    let _beside = begin(Some(&observer), 1, &f, 1, f.seed).unwrap();
    let handles: Vec<_> = starts.try_iter().collect();
    std::thread::scope(|scope| {
        let looks = std::cell::Cell::new(0);
        let started = Instant::now();
        // A failure in here lets every lock of the look go.
        let (now, samples) = look(&handles, || {
            looks.set(looks.get() + 1);
            if looks.get() == 1 {
                scope.spawn(|| active.after_step(0, 1));
                wait_until("the step has its time", || {
                    handles[0].changing.load(Ordering::SeqCst)
                });
            }
            assert!(started.elapsed() < PATIENCE, "the step never gets through");
            Instant::now()
        });
        assert!(looks.get() > 1);
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0].physical_decisions, 1);
        assert!(samples[0].last_progress <= now);
    });
}

#[test]
fn a_late_increment_or_terminal_cannot_hide_a_full_gap() {
    let (observer, starts) = channel(37);
    let e = episode("gap");
    let _active = begin(Some(&observer), 0, &e, 1, e.seed).unwrap();
    let handle = starts.try_recv().unwrap();
    let t = handle.started_at;
    let deadline = t + Duration::from_secs(600);
    let mut timely = handle.sample(t);
    let mut late = timely;
    let mut resumed = timely;
    timely.finish(End::Natural, None, deadline - Duration::from_nanos(1));
    assert!(!timely.at(deadline + Duration::from_secs(600)).expired);
    late.finish(End::Natural, None, deadline);
    assert!(late.expired);
    resumed.advance(1, deadline);
    assert!(resumed.expired);
    assert_eq!(resumed.physical_decisions, 1);
}

pub(in super::super) fn refusal() -> CollectEpisodeErrorV1 {
    CollectEpisodeErrorV1::EncoderRefusal(Box::new(EncoderRefusalV1 {
        kind: "UnsupportedVisibleObservation".into(),
        eligible: true,
        text: "refused".into(),
        step: 0,
        physical_decision_id: 0,
        substep_index: 0,
        decision_kind: "Surface".into(),
        acting_seat: 0,
        acting_is_learner: true,
        submitted_actions: 0,
        last_action_source: None,
        last_acting_seat: None,
        menu_cards: vec![],
    }))
}

pub(in super::super) fn halt() -> CollectEpisodeErrorV1 {
    CollectEpisodeErrorV1::NonNatural(Box::new(RlSessionTerminalV1 {
        schema_version: RL_SESSION_SCHEMA_VERSION,
        deck_ids: ["a".into(), "b".into()],
        deck_hashes: [0; 2],
        episode_id: 1,
        terminal_outcome: TerminalOutcomeV1::Halted,
        terminal_classification: TerminalClassificationV1::Halted,
        terminal_code: TerminalSafeCodeV2::FailClosed,
        winner: None,
        terminal_reward: [0; 2],
        terminal_reason: "halted".into(),
        policy_step_count: 2,
        physical_decision_count: 1,
    }))
}

fn start_attempt(observer: &Observer, slot: usize, e: &ExpandedEpisodeV1, n: u32) -> ActiveAttempt {
    let seed = if n == 1 {
        e.seed
    } else {
        derived_retry_seed_v1(&e.id, e.seed, n - 1)
    };
    begin(Some(observer), slot, e, n, seed).unwrap()
}

#[test]
fn ordinary_halts_keep_each_submission_even_after_success_on_the_same_slot() {
    let e = episode("retried");
    for second in [Some("Forest"), Some("Island"), None] {
        let (observer, starts) = channel(37);
        let cases = [
            (1, Some("Forest"), 0, End::NonNatural),
            (2, second, 1, End::NonNatural),
            (3, Some("Island"), 0, End::Natural),
        ];
        for (n, name, actor, end) in cases {
            let mut active = start_attempt(&observer, 7, &e, n);
            active.submitted((card_id_by_name("Forest"), 1 - actor));
            let typed = submitted_action_v1(false, Some(&mut active), actor, || {
                name.and_then(card_id_by_name)
            });
            assert_eq!(typed, None);
            active.after_step(0, 1);
            let outcome = if end == End::Natural {
                Ok(())
            } else {
                Err(halt())
            };
            finish(Some(active), &outcome);
        }

        // Read only after success. Even identical sources on one game must
        // survive as separate attempts for downstream attribution.
        for (n, name, actor, end) in cases {
            let handle = starts.try_recv().unwrap();
            assert_eq!((handle.game.slot, handle.attempt), (7, n));
            assert_eq!(handle.game.episode_id, e.id);
            let sample = handle.sample(Instant::now());
            assert_eq!(sample.end, Some(end));
            assert_eq!(
                sample.last_submission(),
                Some((name.map(str::to_owned), actor))
            );
        }
        assert!(starts.try_recv().is_err());
    }
}

#[test]
fn exhaustion_keeps_sourceless_and_unsubmitted_retries_distinct_from_a_sibling() {
    let (observer, starts) = channel(37);
    let e = episode("exhausted");
    let mut sibling = start_attempt(&observer, 6, &episode("sibling"), 1);
    let other = starts.try_recv().unwrap();
    let island = card_id_by_name("Island").unwrap();
    sibling.submitted((Some(island), 0));

    let mut first = start_attempt(&observer, 7, &e, 1);
    let halted = starts.try_recv().unwrap();
    let before = halted.sample(halted.started_at);
    let forest = card_id_by_name("Forest").unwrap();
    assert_eq!(
        submitted_action_v1(true, Some(&mut first), 0, || Some(forest)),
        Some((Some(forest), 0))
    );
    assert_eq!(
        submitted_action_v1(true, Some(&mut first), 1, || None),
        Some((None, 1))
    );
    assert_eq!(halted.sample(halted.started_at), before);
    first.after_step(0, 1);
    finish(Some(first), &Err::<(), _>(halt()));
    let retry = start_attempt(&observer, 7, &e, 2);
    let refused = starts.try_recv().unwrap();
    finish(Some(retry), &Err::<(), _>(refusal()));
    let mut last = start_attempt(&observer, 7, &e, 3);
    let exhausted = starts.try_recv().unwrap();
    last.submitted((Some(forest), 1));
    last.after_step(0, 1);
    finish(Some(last), &Err::<(), _>(halt()));

    let now = Instant::now();
    assert_eq!(exhausted.attempt, NON_NATURAL_RETRY_LIMIT);
    assert_eq!(halted.sample(now).end, Some(End::NonNatural));
    assert_eq!(halted.sample(now).last_submission(), Some((None, 1)));
    assert_eq!(refused.sample(now).end, Some(End::EncoderRefusal));
    assert_eq!(refused.sample(now).last_submission(), None);
    assert_eq!(exhausted.sample(now).end, Some(End::NonNatural));
    assert_eq!(
        exhausted.sample(now).last_submission(),
        Some((Some("Forest".to_owned()), 1))
    );
    assert_eq!(other.sample(now).end, None);
    assert_eq!(other.sample(now).last_submission(), None);
    finish(Some(sibling), &Ok(()));
    assert_eq!(
        other.sample(Instant::now()).last_submission(),
        Some((Some("Island".to_owned()), 0))
    );
    assert!(starts.try_recv().is_err());
}

#[test]
fn typed_retry_chain_keeps_the_saved_game_and_each_actual_seed() {
    let (batch, starts) = channel(37);
    let e = episode("opaque/id");
    let first = begin(Some(&batch), 7, &e, 1, e.seed);
    finish(first, &Err::<(), _>(refusal()));
    let retry_seed = derived_retry_seed_v1(&e.id, e.seed, 1);
    let second = begin(Some(&batch), 7, &e, 2, retry_seed).unwrap();
    // The reader can be late enough to miss the entire first attempt.
    let refused = starts.try_recv().unwrap();
    let retried = starts.try_recv().unwrap();
    assert_eq!(
        refused.game,
        Game {
            update: 37,
            pair_index: 3,
            slot: 7,
            episode_id: e.id.clone(),
            scheduled_seed: e.seed,
        }
    );
    assert_eq!((refused.attempt, refused.attempt_seed), (1, e.seed));
    assert_eq!(refused.game, retried.game);
    assert_ne!(e.seed, retry_seed);
    assert_eq!((retried.attempt, retried.attempt_seed), (2, retry_seed));
    let now = retried.started_at;
    let old = refused.sample(now);
    assert_eq!(old.end, Some(End::EncoderRefusal));
    assert_eq!(old.physical_decisions, 0);
    assert_eq!(retried.sample(now).end, None);
    second.after_step(0, 1);
    finish(Some(second), &Err::<(), _>(halt()));
    let third_seed = derived_retry_seed_v1(&e.id, e.seed, 2);
    let third = begin(Some(&batch), 7, &e, 3, third_seed);
    let last = starts.try_recv().unwrap();
    assert_eq!(last.game, refused.game);
    assert_eq!((last.attempt, last.attempt_seed), (3, third_seed));
    let halted = retried.sample(last.started_at);
    assert_eq!(halted.end, Some(End::NonNatural));
    assert_eq!(halted.physical_decisions, 1);
    assert_eq!(last.sample(last.started_at).physical_decisions, 0);
    finish(third, &Ok(()));
    assert_eq!(last.sample(Instant::now()).end, Some(End::Natural));

    // A new batch execution uses the original seed and a fresh handle.
    let (rerun, next) = channel(37);
    let _again = begin(Some(&rerun), 7, &e, 1, e.seed).unwrap();
    let again = next.try_recv().unwrap();
    assert_eq!(again.game, refused.game);
    assert_eq!((again.attempt, again.attempt_seed), (1, e.seed));
    assert!(!Arc::ptr_eq(&refused, &again));
    refused.state().advance(99, again.started_at);
    refused
        .state()
        .finish(End::Error, Some((None, 1)), again.started_at);
    assert_eq!(refused.sample(again.started_at), old);
    assert_eq!(again.sample(again.started_at).end, None);
    assert_eq!(again.sample(again.started_at).physical_decisions, 0);
}

#[test]
fn errors_and_both_panic_paths_close_only_their_attempt_on_worker_reuse() {
    let (observer, starts) = channel(37);
    let start = |slot, id| {
        let e = episode(id);
        begin(Some(&observer), slot, &e, 1, e.seed).unwrap()
    };
    let error = Err::<(), _>(CollectEpisodeErrorV1::Other("original".into()));
    let mut failed = start(4, "failed");
    failed.submitted((None, 0)); // step returned an error before progress
    finish(Some(failed), &error);
    assert!(matches!(error, Err(CollectEpisodeErrorV1::Other(text)) if text == "original"));
    drop(start(1, "early"));
    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut active = start(8, "unwind");
        active.after_step(0, 1);
        active.submitted((None, 1));
        panic!("original panic");
    }));
    let payload = unwind.unwrap_err();
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"original panic"));
    let mut caught = start(3, "caught");
    caught.submitted((None, 0));
    caught_panic(Some(caught));
    let current = start(2, "current");
    for (slot, end, count, submission) in [
        (4, End::Error, 0, Some((None, 0))),
        (1, End::Error, 0, None),
        (8, End::Panicked, 1, Some((None, 1))),
        (3, End::Panicked, 0, Some((None, 0))),
    ] {
        let previous = starts.try_recv().unwrap();
        let sample = previous.sample(Instant::now());
        assert_eq!(previous.game.slot, slot);
        assert_eq!((sample.end, sample.physical_decisions), (Some(end), count));
        assert_eq!(sample.last_submission(), submission);
    }
    let handle = starts.try_recv().unwrap();
    assert_eq!(handle.game.episode_id, "current");
    assert_eq!(handle.sample(Instant::now()).end, None);
    current.after_step(0, 1);
    finish(Some(current), &Ok(()));
    let done = handle.sample(Instant::now());
    assert_eq!(done.end, Some(End::Natural));
    assert_eq!(done.last_submission(), None);
    assert_eq!(done.physical_decisions, 1);
    let later = done.last_progress + Duration::from_secs(600);
    assert_eq!(handle.sample(later), done);
}

#[test]
fn absent_and_disconnected_readers_leave_collection_inputs_and_errors_alone() {
    let e = episode("off");
    let saved = e.clone();
    let options = CollectionEpisodeOptionsV1::default();
    assert!(options.progress.is_none() && options.physical_progress.is_none());
    let (observer, starts) = channel(37);
    drop(starts);
    for reader in [None, Some(&observer)] {
        let mut active = begin(reader, 0, &e, 1, e.seed);
        assert!(active.is_none());
        let ordinary = submitted_action_v1(false, active.as_mut(), 0, || {
            panic!("unobserved ordinary collection must skip the source lookup")
        });
        assert_eq!(ordinary, None);
        let source = card_id_by_name("Forest");
        assert_eq!(
            submitted_action_v1(true, active.as_mut(), 1, || source),
            Some((source, 1))
        );
        let error = Err::<(), _>(refusal());
        finish(active, &error);
        assert!(matches!(
            error,
            Err(CollectEpisodeErrorV1::EncoderRefusal(_))
        ));
        assert_eq!(e, saved);
    }
}

fn saved_pair() -> [ExpandedEpisodeV1; 2] {
    let mut pair = [episode("left"), episode("right")];
    pair[1].learner_seat = 1;
    pair[1].seed += 1;
    pair
}

fn timed_start(
    observer: &Observer,
    saved: &[ExpandedEpisodeV1],
    slot: usize,
    n: u32,
    now: Instant,
) -> ActiveAttempt {
    let game = &saved[slot];
    let seed = if n == 1 {
        game.seed
    } else {
        derived_retry_seed_v1(&game.id, game.seed, n - 1)
    };
    begin_at(observer, slot, game, n, seed, now).unwrap()
}

fn end_at(active: ActiveAttempt, end: End, now: Instant) {
    active.handle.state().finish(end, active.last_action, now);
    // The guard's later drop cannot replace this terminal sample.
}

#[test]
fn lagged_poll_orders_the_original_gap_before_later_steps_and_finish() {
    let saved = saved_pair();
    let t = Instant::now();
    let at = |s| t + Duration::from_secs(s);
    for (step, deadline, count, first) in [(610, 600, 0, 0), (100, 700, 1, 1)] {
        let (observer, starts) = channel(37);
        let mut receiver = Receiver::new(37, &saved, starts).unwrap();
        let mut a = timed_start(&observer, &saved, 0, 1, t);
        let b = timed_start(&observer, &saved, 1, 1, at(50));
        a.handle.state().advance(1, at(step));
        end_at(b, End::Error, at(650));
        a.handle.state().advance(2, at(700));
        a.submitted((card_id_by_name("Forest"), 1));
        end_at(a, End::NonNatural, at(1400));
        drop(observer);

        let report = receiver.poll(at(2000));
        assert!(report.disconnected && !report.malformed);
        let left = report.attempts[0].1;
        let right = report.attempts[1].1;
        assert_eq!((left.physical_decisions, left.last_progress), (2, at(700)));
        assert_eq!(left.end, Some(End::NonNatural));
        assert_eq!(left.last_submission(), Some((Some("Forest".to_owned()), 1)));
        let original = Expiry {
            deadline: at(deadline),
            physical_decisions: count,
        };
        let sibling = Expiry {
            deadline: at(650),
            physical_decisions: 0,
        };
        assert_eq!(left.first_expiry, Some(original));
        assert_eq!(right.first_expiry, Some(sibling));
        assert_eq!(
            (right.end, right.ended_at),
            (Some(End::Error), Some(at(650)))
        );
        assert_eq!(
            report.order,
            ExpiryOrder::First {
                slot: first,
                attempt: 1,
                expiry: [original, sibling][first],
            }
        );
        assert_eq!(receiver.poll(at(3000)).order, report.order);
    }
}

#[test]
fn a_step_and_a_failure_at_the_same_deadline_leave_a_tie() {
    let saved = saved_pair();
    let (observer, starts) = channel(37);
    let mut receiver = Receiver::new(37, &saved, starts).unwrap();
    let t = Instant::now();
    let b = timed_start(&observer, &saved, 1, 1, t);
    let a = timed_start(&observer, &saved, 0, 1, t);
    for seconds in [0, 599, 600] {
        let report = receiver.poll(t + Duration::from_secs(seconds));
        assert_eq!(report.order, ExpiryOrder::Incomplete);
        assert_eq!(report.attempts.len(), 2);
        for (_, sample) in report.attempts {
            assert_eq!(sample.expired, seconds == 600);
            assert_eq!(sample.first_expiry.is_some(), seconds == 600);
            assert_eq!(sample.end, None);
        }
    }
    let deadline = t + Duration::from_secs(600);
    a.handle.state().advance(1, deadline);
    end_at(b, End::Panicked, deadline);
    end_at(a, End::Natural, deadline);
    drop(observer);
    let report = receiver.poll(deadline);
    assert_eq!(report.order, ExpiryOrder::Tied(deadline));
    assert_eq!(report.attempts[0].1.physical_decisions, 1);
    assert_eq!(report.attempts[1].1.end, Some(End::Panicked));
    for (_, sample) in report.attempts {
        assert_eq!(sample.first_expiry.unwrap().physical_decisions, 0);
        assert_eq!(sample.ended_at, Some(deadline));
    }
}

#[test]
fn a_racing_start_can_change_the_first_expiry_even_after_both_slots_ended() {
    let saved = saved_pair();
    let (observer, starts) = channel(37);
    let mut receiver = Receiver::new(37, &saved, starts).unwrap();
    let t = Instant::now();
    let at = |s| t + Duration::from_secs(s);
    let mut first = timed_start(&observer, &saved, 0, 1, t);
    first.submitted((None, 0));
    end_at(first, End::NonNatural, at(10));
    let sibling = timed_start(&observer, &saved, 1, 1, at(100));
    end_at(sibling, End::Error, at(700));
    let early = receiver.poll(at(800));
    assert_eq!(early.attempts.len(), 2);
    assert!(!early.disconnected);
    assert_eq!(early.order, ExpiryOrder::Incomplete);
    assert_eq!(early.attempts[1].1.first_expiry.unwrap().deadline, at(700));

    // Simulate a worker paused after timestamping the retry at 20, before
    // sending its handle. It resumes and reports a refusal after our poll.
    let retry = timed_start(&observer, &saved, 0, 2, at(20));
    end_at(retry, End::EncoderRefusal, at(805));
    let last = timed_start(&observer, &saved, 0, 3, at(810));
    end_at(last, End::Natural, at(815));
    drop(observer);
    // Neither a finish nor a start later than the supplied cut is backdated.
    for (cut, visible) in [(800, 2), (808, 3)] {
        let raced = receiver.poll(at(cut));
        assert_eq!(raced.order, ExpiryOrder::Incomplete);
        assert_eq!(raced.attempts.len(), visible);
        assert!(!raced.malformed);
    }
    let report = receiver.poll(at(900));
    assert_eq!(
        report.order,
        ExpiryOrder::First {
            slot: 0,
            attempt: 2,
            expiry: Expiry {
                deadline: at(620),
                physical_decisions: 0,
            },
        }
    );
    assert_eq!(report.attempts.len(), 4);
    let game = &saved[0];
    for (index, (handle, sample)) in report.attempts[..3].iter().enumerate() {
        let seed = if index == 0 {
            game.seed
        } else {
            derived_retry_seed_v1(&game.id, game.seed, index as u32)
        };
        assert_eq!(handle.game.episode_id, game.id);
        assert_eq!(handle.game.scheduled_seed, game.seed);
        assert_eq!(handle.attempt, index as u32 + 1);
        assert_eq!(handle.attempt_seed, seed);
        assert_eq!(
            sample.end,
            Some([End::NonNatural, End::EncoderRefusal, End::Natural][index])
        );
        assert_eq!(sample.last_submission(), (index == 0).then_some((None, 0)));
    }
    assert_eq!(report.attempts[3].0.game.slot, 1);
    assert_eq!(early.attempts[0].1, report.attempts[0].1);
}

#[test]
fn closure_does_not_fill_in_checkpoint_hits_missing_slots_or_unfinished_attempts() {
    let saved = saved_pair();
    let t = Instant::now();
    let (observer, starts) = channel(37);
    let mut receiver = Receiver::new(37, &saved, starts).unwrap();
    assert_eq!(receiver.poll(t).order, ExpiryOrder::Unobserved);
    drop(observer);
    let reused = receiver.poll(t);
    assert!(reused.disconnected && reused.attempts.is_empty());
    assert_eq!(reused.order, ExpiryOrder::Unobserved);

    let (observer, starts) = channel(37);
    let mut receiver = Receiver::new(37, &saved, starts).unwrap();
    end_at(timed_start(&observer, &saved, 0, 1, t), End::Natural, t);
    drop(observer);
    assert_eq!(receiver.poll(t).order, ExpiryOrder::Incomplete);

    let (observer, starts) = channel(37);
    let mut receiver = Receiver::new(37, &saved, starts).unwrap();
    let active = timed_start(&observer, &saved, 0, 1, t);
    let sibling = timed_start(&observer, &saved, 1, 1, t);
    end_at(sibling, End::EncoderRefusal, t);
    drop(observer);
    let busy = active.handle.state();
    let report = receiver.poll(t);
    assert_eq!(report.order, ExpiryOrder::Incomplete);
    assert_eq!(report.attempts.len(), 1);
    assert_eq!(report.attempts[0].1.end, Some(End::EncoderRefusal));
    drop(busy);
    let unfinished = receiver.poll(t);
    assert!(unfinished.disconnected && !unfinished.malformed);
    assert_eq!(unfinished.order, ExpiryOrder::Incomplete);
    assert_eq!(unfinished.attempts[0].1.end, None);
    end_at(active, End::Error, t);
    let terminal = receiver.poll(t);
    assert_eq!(terminal.order, ExpiryOrder::NoExpiryObserved);
    assert_eq!(terminal.attempts[0].1.end, Some(End::Error));
    assert_eq!(terminal.attempts[1].1.end, Some(End::EncoderRefusal));
}

#[test]
fn saved_deal_requires_adjacent_seats_and_unique_nonempty_ids() {
    let rejected = |saved: &[ExpandedEpisodeV1]| {
        assert!(Receiver::new(37, saved, channel(37).1).is_err());
    };
    let mut saved = saved_pair();
    rejected(&[]);
    rejected(&saved[..1]);
    saved.swap(0, 1);
    rejected(&saved);
    saved.swap(0, 1);
    saved[1].learner_seat = 0;
    rejected(&saved);
    saved[1].learner_seat = 1;
    saved[1].id = saved[0].id.clone();
    rejected(&saved);
    saved[1].id = " ".into();
    rejected(&saved);
}

#[test]
fn a_bad_start_cannot_be_repaired_by_later_valid_starts() {
    let saved = saved_pair();
    let t = Instant::now();
    let corruptions: &[fn(&mut Attempt)] = &[
        |a| a.game.update += 1,
        |a| a.game.slot = usize::MAX,
        |a| a.game.slot = 1,
        |a| a.game.pair_index += 1,
        |a| a.game.episode_id.clear(),
        |a| a.game.scheduled_seed += 1,
        |a| a.learner_seat = 1,
        |a| a.attempt = 0,
        |a| a.attempt_seed += 1,
    ];
    for corrupt in corruptions {
        let (old, events) = channel(37);
        end_at(timed_start(&old, &saved, 0, 1, t), End::Natural, t);
        let mut stale = events.try_recv().unwrap();
        corrupt(Arc::get_mut(&mut stale).unwrap());
        let (observer, starts) = channel(37);
        let mut receiver = Receiver::new(37, &saved, starts).unwrap();
        assert!(observer.starts.send(stale).is_ok());
        assert!(receiver.poll(t).malformed);
        for slot in [1, 0] {
            end_at(timed_start(&observer, &saved, slot, 1, t), End::Natural, t);
        }
        drop(observer);
        let report = receiver.poll(t);
        assert!(report.malformed);
        assert_eq!(report.order, ExpiryOrder::Incomplete);
        assert_eq!(report.attempts.len(), 2);
    }
}

#[test]
fn rejects_duplicate_skipped_stale_excess_and_overlapping_attempts() {
    let saved = saved_pair();
    let t = Instant::now();
    let at = |s| t + Duration::from_secs(s);
    for ordinals in [&[1, 1][..], &[2, 1], &[1, 3], &[1, 2, 1], &[1, 2, 3, 4]] {
        let (observer, starts) = channel(37);
        let mut receiver = Receiver::new(37, &saved, starts).unwrap();
        for &n in ordinals {
            end_at(timed_start(&observer, &saved, 0, n, t), End::NonNatural, t);
        }
        drop(observer);
        assert!(receiver.poll(t).malformed);
    }

    // A predecessor observed still open at the next start cannot be
    // retroactively closed to make this a well-formed chain.
    let (observer, starts) = channel(37);
    let mut receiver = Receiver::new(37, &saved, starts).unwrap();
    let first = timed_start(&observer, &saved, 0, 1, t);
    let second = timed_start(&observer, &saved, 0, 2, at(10));
    assert!(receiver.poll(at(10)).malformed);
    end_at(first, End::NonNatural, at(10));
    end_at(second, End::Natural, at(12));
    let sibling = timed_start(&observer, &saved, 1, 1, at(12));
    end_at(sibling, End::Natural, at(13));
    drop(observer);
    assert_eq!(receiver.poll(at(20)).order, ExpiryOrder::Incomplete);

    let game = &saved[0];
    let retry = derived_retry_seed_v1(&game.id, game.seed, 1);
    for (end, seed, start) in [
        (End::Natural, retry, 11),
        (End::Error, retry, 11),
        (End::Panicked, retry, 11),
        (End::NonNatural, game.seed, 11),
        (End::EncoderRefusal, retry, 9),
    ] {
        let (observer, starts) = channel(37);
        let mut receiver = Receiver::new(37, &saved, starts).unwrap();
        let first = timed_start(&observer, &saved, 0, 1, t);
        end_at(first, end, at(10));
        let second = begin_at(&observer, 0, game, 2, seed, at(start)).unwrap();
        end_at(second, End::Natural, at(12));
        drop(observer);
        let report = receiver.poll(at(20));
        assert!(report.malformed);
        assert_eq!(report.order, ExpiryOrder::Incomplete);
        assert_eq!(report.attempts[0].1.end, Some(end));
    }
}
