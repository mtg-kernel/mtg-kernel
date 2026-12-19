//! Passive, in-memory collection progress. Use a fresh channel for each
//! execution of a saved update. A collector retry stays on that channel.
//! Each start gives the reader a distinct handle, retained through the end
//! even if the worker immediately starts another attempt.

use super::{encoder_refusal_voids_v1::card_name_v1, CollectEpisodeErrorV1, ExpandedEpisodeV1};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) struct Observer {
    /// The declared update, which can differ from a local iteration number.
    update: u64,
    starts: mpsc::Sender<Arc<Attempt>>,
}

/// The command consumes the only sender. Even an identical-seed rerun
/// therefore has its own stream of starts. Each attempt sends exactly once.
#[cfg_attr(not(test), allow(dead_code, reason = "no supervisor wired yet"))]
pub(super) fn channel(update: u64) -> (Observer, mpsc::Receiver<Arc<Attempt>>) {
    let (starts, reader) = mpsc::channel();
    (Observer { update, starts }, reader)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Game {
    pub(super) update: u64,
    pub(super) pair_index: usize,
    pub(super) slot: usize,
    pub(super) episode_id: String,
    pub(super) scheduled_seed: u64,
}

#[cfg_attr(not(test), allow(dead_code, reason = "no supervisor wired yet"))]
pub(super) struct Attempt {
    pub(super) game: Game,
    pub(super) attempt: u32,
    pub(super) attempt_seed: u64,
    pub(super) started_at: Instant,
    state: Mutex<Sample>,
}

/// The collector's outcome, before any retry, refork or publication decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Natural,
    NonNatural,
    EncoderRefusal,
    Error,
    Panicked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sample {
    pub(super) physical_decisions: u64,
    pub(super) last_progress: Instant,
    pub(super) end: Option<End>,
    last_action: Option<(Option<u16>, u8)>,
    pub(super) expired: bool,
}

impl Sample {
    /// Once the attempt ends, None means no submission. A sourceless
    /// submission still identifies the physical acting seat.
    #[cfg_attr(not(test), allow(dead_code, reason = "no supervisor wired yet"))]
    pub(super) fn last_submission(&self) -> Option<(Option<String>, u8)> {
        self.last_action
            .map(|(source, seat)| (source.and_then(card_name_v1), seat))
    }

    // Check the previous gap before accepting progress or an end. A late
    // report cannot erase a full interval between two reader samples.
    fn at(mut self, now: Instant) -> Self {
        if self.end.is_none()
            && now.saturating_duration_since(self.last_progress) >= Duration::from_secs(600)
        {
            self.expired = true;
        }
        self
    }

    fn advance(&mut self, count: u64, now: Instant) {
        if self.end.is_none() && count > self.physical_decisions && now >= self.last_progress {
            *self = self.at(now);
            self.physical_decisions = count;
            self.last_progress = now;
        }
    }

    fn finish(&mut self, end: End, last_action: Option<(Option<u16>, u8)>, now: Instant) {
        if self.end.is_none() {
            *self = self.at(now);
            self.end = Some(end);
            self.last_action = last_action;
        }
    }
}

impl Attempt {
    fn state(&self) -> std::sync::MutexGuard<'_, Sample> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg_attr(not(test), allow(dead_code, reason = "no supervisor wired yet"))]
    pub(super) fn sample(&self, now: Instant) -> Sample {
        self.state().at(now)
    }
}

/// Only the attempt's stack frame owns a writer. No lookup by worker,
/// episode or seed can redirect an old writer to a new game.
pub(super) struct ActiveAttempt {
    handle: Arc<Attempt>,
    end: End,
    last_action: Option<(Option<u16>, u8)>,
}

pub(super) fn begin(
    observer: Option<&Observer>,
    slot: usize,
    scheduled: &ExpandedEpisodeV1,
    attempt: u32,
    attempt_seed: u64,
) -> Option<ActiveAttempt> {
    let observer = observer?;
    let started_at = Instant::now();
    let handle = Arc::new(Attempt {
        game: Game {
            update: observer.update,
            // tools/cube_v1/deal.py saves pair i in slots 2i and 2i+1.
            pair_index: slot / 2,
            slot,
            episode_id: scheduled.id.clone(),
            scheduled_seed: scheduled.seed,
        },
        attempt,
        attempt_seed,
        started_at,
        state: Mutex::new(Sample {
            physical_decisions: 0,
            last_progress: started_at,
            end: None,
            last_action: None,
            expired: false,
        }),
    });
    observer.starts.send(Arc::clone(&handle)).ok()?;
    Some(ActiveAttempt {
        handle,
        end: End::Error, // early return, including failed hook setup
        last_action: None,
    })
}

impl ActiveAttempt {
    // Keep this local until the outer collector has classified the attempt.
    // Even a failed step has a submission, but it cannot renew progress.
    pub(super) fn submitted(&mut self, action: (Option<u16>, u8)) {
        self.last_action = Some(action);
    }

    pub(super) fn after_step(&self, initial: u64, physical: u64) {
        self.handle
            .state()
            .advance(physical.saturating_sub(initial), Instant::now());
    }
}

impl Drop for ActiveAttempt {
    fn drop(&mut self) {
        let end = if std::thread::panicking() {
            End::Panicked
        } else {
            self.end
        };
        self.handle
            .state()
            .finish(end, self.last_action, Instant::now());
    }
}

pub(super) fn finish<T>(active: Option<ActiveAttempt>, result: &Result<T, CollectEpisodeErrorV1>) {
    if let Some(mut active) = active {
        active.end = match result {
            Ok(_) => End::Natural,
            Err(CollectEpisodeErrorV1::NonNatural(_)) => End::NonNatural,
            Err(CollectEpisodeErrorV1::EncoderRefusal(_)) => End::EncoderRefusal,
            Err(CollectEpisodeErrorV1::Other(_)) => End::Error,
        };
    }
}

/// T15 catches inside the attempt, before the guard is dropped.
pub(super) fn caught_panic(active: Option<ActiveAttempt>) {
    if let Some(mut active) = active {
        active.end = End::Panicked;
    }
}

#[cfg(test)]
mod tests;
