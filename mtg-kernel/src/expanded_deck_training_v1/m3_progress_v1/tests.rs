//! Synthetic attempts only. No session, model, worker pool or clock waits.

use super::*;
use crate::expanded_deck_training_v1::{
    derived_retry_seed_v1, encoder_refusal_voids_v1::EncoderRefusalV1, tests::deck_format_tests,
    CollectionEpisodeOptionsV1, ExpandedDeckListV1,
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
    timely.finish(End::Natural, deadline - Duration::from_nanos(1));
    assert!(!timely.at(deadline + Duration::from_secs(600)).expired);
    late.finish(End::Natural, deadline);
    assert!(late.expired);
    resumed.advance(1, deadline);
    assert!(resumed.expired);
    assert_eq!(resumed.physical_decisions, 1);
}

fn refusal() -> CollectEpisodeErrorV1 {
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

fn halt() -> CollectEpisodeErrorV1 {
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
    refused.state().finish(End::Error, again.started_at);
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
    finish(Some(start(4, "failed")), &error);
    assert!(matches!(error, Err(CollectEpisodeErrorV1::Other(text)) if text == "original"));
    drop(start(1, "early"));
    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let active = start(8, "unwind");
        active.after_step(0, 1);
        panic!("original panic");
    }));
    let payload = unwind.unwrap_err();
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"original panic"));
    caught_panic(Some(start(3, "caught")));
    let current = start(2, "current");
    for (slot, end, count) in [
        (4, End::Error, 0),
        (1, End::Error, 0),
        (8, End::Panicked, 1),
        (3, End::Panicked, 0),
    ] {
        let previous = starts.try_recv().unwrap();
        let sample = previous.sample(Instant::now());
        assert_eq!(previous.game.slot, slot);
        assert_eq!((sample.end, sample.physical_decisions), (Some(end), count));
    }
    let handle = starts.try_recv().unwrap();
    assert_eq!(handle.game.episode_id, "current");
    assert_eq!(handle.sample(Instant::now()).end, None);
    current.after_step(0, 1);
    finish(Some(current), &Ok(()));
    let done = handle.sample(Instant::now());
    assert_eq!(done.end, Some(End::Natural));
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
        let active = begin(reader, 0, &e, 1, e.seed);
        assert!(active.is_none());
        let error = Err::<(), _>(refusal());
        finish(active, &error);
        assert!(matches!(error, Err(CollectEpisodeErrorV1::EncoderRefusal(_))));
        assert_eq!(e, saved);
    }
}
