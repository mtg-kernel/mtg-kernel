//! Passive, in-memory collection progress. Use a fresh channel for each
//! execution of a saved update. A collector retry stays on that channel.
//! Each start gives the reader a distinct handle, retained through the end
//! even if the worker immediately starts another attempt.

#[cfg(feature = "eternal-fixtures")]
use super::encoder_refusal_voids_v1::SlotFailureV1;
#[cfg(feature = "eternal-fixtures")]
use super::m3_supervision_v1::Batch;
#[cfg(all(test, feature = "eternal-fixtures"))]
use super::m3_supervision_v1::Moment;
use super::{encoder_refusal_voids_v1::card_name_v1, CollectEpisodeErrorV1, ExpandedEpisodeV1};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) struct Observer {
    /// The declared update, which can differ from a local iteration number.
    update: u64,
    starts: mpsc::Sender<Arc<Attempt>>,
    /// Keeps every start and can end a game (`m3_supervision_v1`).
    #[cfg(feature = "eternal-fixtures")]
    batch: Option<Arc<Batch>>,
}

/// The command consumes the only sender. Even an identical-seed rerun
/// therefore has its own stream of starts. Each attempt sends exactly once.
#[cfg_attr(not(test), allow(dead_code, reason = "no supervisor wired yet"))]
pub(super) fn channel(update: u64) -> (Observer, mpsc::Receiver<Arc<Attempt>>) {
    let (starts, reader) = mpsc::channel();
    (
        Observer {
            update,
            starts,
            #[cfg(feature = "eternal-fixtures")]
            batch: None,
        },
        reader,
    )
}

#[cfg(feature = "eternal-fixtures")]
impl Observer {
    pub(super) fn supervise(&mut self, batch: Arc<Batch>) {
        self.batch = Some(batch);
    }

    pub(super) fn batch(&self) -> Option<&Batch> {
        self.batch.as_deref()
    }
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
    learner_seat: u8,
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
    /// The batch stopped, so the game ended before its next decision.
    #[cfg(feature = "eternal-fixtures")]
    Cancelled,
}

/// The first full gap, with the count before any late step or finish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Expiry {
    pub(super) deadline: Instant,
    pub(super) physical_decisions: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sample {
    pub(super) physical_decisions: u64,
    pub(super) last_progress: Instant,
    pub(super) end: Option<End>,
    pub(super) ended_at: Option<Instant>,
    pub(super) first_expiry: Option<Expiry>,
    last_action: Option<(Option<u16>, u8)>,
    pub(super) expired: bool,
    /// When the game itself was over. The collector's check of it comes later.
    #[cfg(feature = "eternal-fixtures")]
    pub(super) terminal_at: Option<Instant>,
    /// `last_action` at the first expiry.
    #[cfg(feature = "eternal-fixtures")]
    pub(super) expiry_action: Option<(Option<u16>, u8)>,
    /// Every accepted decision, substeps included. Only a development read
    /// counts them.
    #[cfg(feature = "eternal-fixtures")]
    pub(super) driver_decisions: u64,
    /// `driver_decisions` at the first expiry.
    #[cfg(feature = "eternal-fixtures")]
    pub(super) expiry_driver_decisions: u64,
}

impl Sample {
    /// Once the attempt ends, None means no submission. A sourceless
    /// submission still identifies the physical acting seat.
    #[cfg_attr(not(test), allow(dead_code, reason = "no supervisor wired yet"))]
    pub(super) fn last_submission(&self) -> Option<(Option<String>, u8)> {
        self.last_action
            .map(|(source, seat)| (source.and_then(card_name_v1), seat))
    }

    /// The last submission's source and seat. A supervised game shows it
    /// while it runs, any other game only after its end.
    #[cfg(feature = "eternal-fixtures")]
    pub(super) fn last_action(&self) -> Option<(Option<u16>, u8)> {
        self.last_action
    }

    // Check the previous gap before accepting progress or an end. A late
    // report cannot erase a full interval between two reader samples.
    fn at(mut self, now: Instant) -> Self {
        const LIMIT: Duration = Duration::from_secs(600);
        #[cfg(feature = "eternal-fixtures")]
        let now = self.terminal_at.map_or(now, |over| now.min(over));
        if self.end.is_none()
            && self.first_expiry.is_none()
            && now.saturating_duration_since(self.last_progress) >= LIMIT
        {
            self.first_expiry = Some(Expiry {
                deadline: self.last_progress + LIMIT,
                physical_decisions: self.physical_decisions,
            });
            self.expired = true;
            #[cfg(feature = "eternal-fixtures")]
            {
                self.expiry_action = self.last_action;
                self.expiry_driver_decisions = self.driver_decisions;
            }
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

    /// In a development read every accepted decision renews the clock.
    #[cfg(feature = "eternal-fixtures")]
    fn accept(&mut self, physical_decisions: u64, now: Instant) {
        if self.end.is_none() && now >= self.last_progress {
            *self = self.at(now);
            self.driver_decisions += 1;
            self.physical_decisions = physical_decisions;
            self.last_progress = now;
        }
    }

    fn finish(&mut self, end: End, last_action: Option<(Option<u16>, u8)>, now: Instant) {
        if self.end.is_none() {
            *self = self.at(now);
            self.end = Some(end);
            self.ended_at = Some(now);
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

/// One look at many attempts, all at the same time: it holds every lock while
/// it reads the clock, so no step can come in between.
#[cfg(feature = "eternal-fixtures")]
pub(super) fn look(
    attempts: &[Arc<Attempt>],
    now: impl FnOnce() -> Instant,
) -> (Instant, Vec<Sample>) {
    let states: Vec<_> = attempts.iter().map(|attempt| attempt.state()).collect();
    let now = now();
    (now, states.iter().map(|state| state.at(now)).collect())
}

/// Only the attempt's stack frame owns a writer. No lookup by worker,
/// episode or seed can redirect an old writer to a new game.
pub(super) struct ActiveAttempt {
    handle: Arc<Attempt>,
    end: End,
    last_action: Option<(Option<u16>, u8)>,
    #[cfg(feature = "eternal-fixtures")]
    batch: Option<Arc<Batch>>,
    #[cfg(feature = "eternal-fixtures")]
    cancelled: bool,
    /// Set before the end of an attempt that is fatal for its slot.
    #[cfg(feature = "eternal-fixtures")]
    pub(super) failure: Option<SlotFailureV1>,
}

pub(super) fn begin(
    observer: Option<&Observer>,
    slot: usize,
    scheduled: &ExpandedEpisodeV1,
    attempt: u32,
    attempt_seed: u64,
) -> Option<ActiveAttempt> {
    // A supervised game that can't be recorded must not play unwatched.
    #[cfg(feature = "eternal-fixtures")]
    if let Some(batch) = observer.and_then(Observer::batch) {
        return batch.begin(slot, || {
            begin_at(
                observer?,
                slot,
                scheduled,
                attempt,
                attempt_seed,
                Instant::now(),
            )
        });
    }
    begin_at(
        observer?,
        slot,
        scheduled,
        attempt,
        attempt_seed,
        Instant::now(),
    )
}

fn begin_at(
    observer: &Observer,
    slot: usize,
    scheduled: &ExpandedEpisodeV1,
    attempt: u32,
    attempt_seed: u64,
    started_at: Instant,
) -> Option<ActiveAttempt> {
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
        learner_seat: scheduled.learner_seat,
        state: Mutex::new(Sample {
            physical_decisions: 0,
            last_progress: started_at,
            end: None,
            ended_at: None,
            first_expiry: None,
            last_action: None,
            expired: false,
            #[cfg(feature = "eternal-fixtures")]
            terminal_at: None,
            #[cfg(feature = "eternal-fixtures")]
            expiry_action: None,
            #[cfg(feature = "eternal-fixtures")]
            driver_decisions: 0,
            #[cfg(feature = "eternal-fixtures")]
            expiry_driver_decisions: 0,
        }),
    });
    observer.starts.send(Arc::clone(&handle)).ok()?;
    Some(ActiveAttempt {
        handle,
        end: End::Error, // early return, including failed hook setup
        last_action: None,
        #[cfg(feature = "eternal-fixtures")]
        batch: observer.batch.clone(),
        #[cfg(feature = "eternal-fixtures")]
        cancelled: false,
        #[cfg(feature = "eternal-fixtures")]
        failure: None,
    })
}

impl ActiveAttempt {
    // Keep this local until the outer collector has classified the attempt.
    // Even a failed step has a submission, but it cannot renew progress.
    pub(super) fn submitted(&mut self, action: (Option<u16>, u8)) {
        self.last_action = Some(action);
        // Supervision has to name it while a step stands still.
        #[cfg(feature = "eternal-fixtures")]
        if self.batch.is_some() {
            let mut state = self.handle.state();
            *state = state.at(Instant::now());
            state.last_action = Some(action);
        }
    }

    pub(super) fn after_step(&self, initial: u64, physical: u64) {
        #[cfg(feature = "eternal-fixtures")]
        if self.batch.as_ref().is_some_and(|batch| batch.is_panel()) {
            // `advance` has nothing to add then.
            let physical_decisions = physical.saturating_sub(initial);
            self.handle
                .state()
                .accept(physical_decisions, Instant::now());
        }
        self.handle
            .state()
            .advance(physical.saturating_sub(initial), Instant::now());
        #[cfg(all(test, feature = "eternal-fixtures"))]
        if let Some(batch) = &self.batch {
            batch.reached(Moment::Counted(self.handle.game.slot));
        }
    }

    /// The game is over. Its clock ends here, before the collector checks it.
    #[cfg(feature = "eternal-fixtures")]
    pub(super) fn game_over(&self) {
        let mut state = self.handle.state();
        let now = Instant::now();
        *state = state.at(now);
        state.terminal_at.get_or_insert(now);
    }

    /// Whether the batch has stopped, so that this game ends here.
    #[cfg(feature = "eternal-fixtures")]
    pub(super) fn ends_here(&mut self) -> bool {
        let slot = self.handle.game.slot;
        self.cancelled = self.batch.as_ref().is_some_and(|batch| batch.cancels(slot));
        self.cancelled
    }

    /// Ends the attempt now, with an outcome that its caller has classified.
    #[cfg(feature = "eternal-fixtures")]
    pub(super) fn end_as(mut self, end: End) {
        self.end = end;
    }

    /// Ends the attempt. A supervised batch does it under its own lock, so
    /// that nothing comes between the end and what follows from it.
    #[cfg(feature = "eternal-fixtures")]
    fn over(self) {
        if let Some(batch) = self.batch.clone() {
            batch.over(self);
        }
    }

    /// For the batch: ends the attempt now. Returns its slot, and what the
    /// slot failed with if this end is fatal.
    #[cfg(feature = "eternal-fixtures")]
    pub(super) fn end(mut self) -> (usize, Option<SlotFailureV1>) {
        (self.handle.game.slot, self.failure.take())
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
            #[cfg(feature = "eternal-fixtures")]
            Err(CollectEpisodeErrorV1::Other(_)) if active.cancelled => End::Cancelled,
            Err(CollectEpisodeErrorV1::Other(_)) => End::Error,
        };
        #[cfg(feature = "eternal-fixtures")]
        active.over();
    }
}

/// T15 catches inside the attempt, before the guard is dropped.
pub(super) fn caught_panic(active: Option<ActiveAttempt>) {
    if let Some(mut active) = active {
        active.end = End::Panicked;
        #[cfg(feature = "eternal-fixtures")]
        active.over();
    }
}

/// Only orders first expiries. This says nothing about stop precedence,
/// eligibility for a retry, or whether a collection succeeded.
#[cfg_attr(not(test), allow(dead_code, reason = "no supervisor wired yet"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExpiryOrder {
    Unobserved,
    /// Open stream, missing slot, unfinished, busy, raced or invalid sample.
    Incomplete,
    NoExpiryObserved,
    /// All candidates at this instant remain tied, regardless of slot order.
    Tied(Instant),
    First {
        slot: usize,
        attempt: u32,
        expiry: Expiry,
    },
}

#[cfg_attr(not(test), allow(dead_code, reason = "no supervisor wired yet"))]
pub(super) struct Snapshot {
    /// Saved slot order, then native attempt order. Each sample is a copy
    /// taken under that attempt's lock, including any simultaneous end.
    pub(super) attempts: Vec<(Arc<Attempt>, Sample)>,
    pub(super) disconnected: bool,
    pub(super) malformed: bool,
    pub(super) order: ExpiryOrder,
}

/// A single execution, checked against an independently supplied saved deal.
/// A checkpoint hit or a batch rerun cannot inherit another reader's starts.
#[cfg_attr(not(test), allow(dead_code, reason = "no supervisor wired yet"))]
pub(super) struct Receiver<'a> {
    update: u64,
    saved: &'a [ExpandedEpisodeV1],
    starts: mpsc::Receiver<Arc<Attempt>>,
    slots: Vec<Vec<Arc<Attempt>>>,
    malformed: bool,
}

#[cfg_attr(not(test), allow(dead_code, reason = "no supervisor wired yet"))]
impl<'a> Receiver<'a> {
    pub(super) fn new(
        update: u64,
        saved: &'a [ExpandedEpisodeV1],
        starts: mpsc::Receiver<Arc<Attempt>>,
    ) -> Result<Self, &'static str> {
        let mut ids = std::collections::BTreeSet::new();
        if saved.is_empty()
            || !saved.len().is_multiple_of(2)
            || saved.iter().enumerate().any(|(slot, episode)| {
                usize::from(episode.learner_seat) != slot % 2
                    || episode.id.trim().is_empty()
                    || !ids.insert(episode.id.as_str())
            })
        {
            return Err("expected adjacent seat 0/1 pairs with distinct nonempty episode IDs");
        }
        Ok(Self {
            update,
            saved,
            starts,
            slots: vec![Vec::new(); saved.len()],
            malformed: false,
        })
    }

    fn matches_start(&self, handle: &Attempt) -> bool {
        let game = &handle.game;
        let Some(saved) = self.saved.get(game.slot) else {
            return false;
        };
        let n = handle.attempt;
        let expected_seed = match n {
            1 => saved.seed,
            2..=super::NON_NATURAL_RETRY_LIMIT => {
                super::derived_retry_seed_v1(&saved.id, saved.seed, n - 1)
            }
            _ => return false,
        };
        game.update == self.update
            && game.pair_index == game.slot / 2
            && game.episode_id == saved.id
            && game.scheduled_seed == saved.seed
            && handle.learner_seat == saved.learner_seat
            && n as usize == self.slots[game.slot].len() + 1
            && handle.attempt_seed == expected_seed
    }

    pub(super) fn poll(&mut self, now: Instant) -> Snapshot {
        let disconnected = loop {
            match self.starts.try_recv() {
                Ok(handle) if self.matches_start(&handle) => {
                    self.slots[handle.game.slot].push(handle);
                }
                Ok(_) => self.malformed = true,
                Err(mpsc::TryRecvError::Empty) => break false,
                Err(mpsc::TryRecvError::Disconnected) => break true,
            }
        };

        // A worker can timestamp a start before this poll and enqueue it
        // afterwards. Keep individual expiries visible while withholding
        // a global order until every start and terminal is accounted for.
        let mut settled = disconnected;
        let mut attempts = Vec::new();
        for chain in &self.slots {
            settled &= !chain.is_empty();
            let mut previous: Option<Sample> = None;
            for handle in chain {
                // A late reader can find both attempts finished. Compare
                // actual timestamps as well as checking the predecessor.
                // A refusal alone never establishes retry eligibility.
                if previous.is_some_and(|prior| {
                    !matches!(prior.end, Some(End::NonNatural | End::EncoderRefusal))
                        || prior.ended_at.is_none_or(|at| at > handle.started_at)
                }) {
                    self.malformed = true;
                    break;
                }
                let Ok(state) = handle.state.try_lock() else {
                    settled = false;
                    break;
                };
                let sample = state.at(now);
                drop(state);
                if sample.last_progress < handle.started_at
                    || sample.ended_at.is_some_and(|at| at < sample.last_progress)
                    || sample.end.is_some() != sample.ended_at.is_some()
                {
                    self.malformed = true;
                    break;
                }
                // A start, step or finish raced the supplied sample time.
                // Keep the handle for a later poll instead of backdating it.
                if sample.last_progress > now || sample.ended_at.is_some_and(|at| at > now) {
                    settled = false;
                    break;
                }
                settled &= sample.end.is_some();
                previous = Some(sample);
                attempts.push((Arc::clone(handle), sample));
            }
        }
        let order = if self.malformed {
            ExpiryOrder::Incomplete
        } else if self.slots.iter().all(Vec::is_empty) {
            ExpiryOrder::Unobserved
        } else if !settled {
            ExpiryOrder::Incomplete
        } else {
            Self::expiry_order(&attempts)
        };
        Snapshot {
            attempts,
            disconnected,
            malformed: self.malformed,
            order,
        }
    }

    fn expiry_order(attempts: &[(Arc<Attempt>, Sample)]) -> ExpiryOrder {
        let expiries = attempts
            .iter()
            .filter_map(|(handle, sample)| sample.first_expiry.map(|expiry| (handle, expiry)));
        let Some((first, expiry)) = expiries.clone().min_by_key(|(_, e)| e.deadline) else {
            return ExpiryOrder::NoExpiryObserved;
        };
        if expiries
            .filter(|(_, e)| e.deadline == expiry.deadline)
            .nth(1)
            .is_some()
        {
            return ExpiryOrder::Tied(expiry.deadline);
        }
        ExpiryOrder::First {
            slot: first.game.slot,
            attempt: first.attempt,
            expiry,
        }
    }
}

/// Tests give a supervised game the times that the methods above read from
/// the clock.
#[cfg(all(test, feature = "eternal-fixtures"))]
pub(super) mod timed {
    use super::*;

    pub(in super::super) fn begin(
        observer: &Observer,
        slot: usize,
        scheduled: &ExpandedEpisodeV1,
        attempt: u32,
        attempt_seed: u64,
        now: Instant,
    ) -> Option<ActiveAttempt> {
        observer.batch()?.begin(slot, || {
            begin_at(observer, slot, scheduled, attempt, attempt_seed, now)
        })
    }

    /// Starts a game that the batch never hears of.
    pub(in super::super) fn begin_unseen(
        observer: &Observer,
        slot: usize,
        game: &ExpandedEpisodeV1,
    ) {
        begin_at(observer, slot, game, 1, game.seed, Instant::now()).unwrap();
    }

    pub(in super::super) fn step(active: &ActiveAttempt, count: u64, now: Instant) {
        active.handle.state().advance(count, now);
    }

    /// One accepted decision of a development read.
    pub(in super::super) fn accept(active: &ActiveAttempt, physical: u64, now: Instant) {
        active.handle.state().accept(physical, now);
    }

    pub(in super::super) fn game_over(active: &ActiveAttempt, now: Instant) {
        active.handle.state().terminal_at = Some(now);
    }

    pub(in super::super) fn end(active: ActiveAttempt, end: End, now: Instant) {
        active.handle.state().finish(end, active.last_action, now);
    }

    /// Ends an attempt together with what follows from it, as the collector
    /// does.
    pub(in super::super) fn over(
        mut active: ActiveAttempt,
        end: End,
        failure: Option<SlotFailureV1>,
        now: Instant,
    ) {
        active.handle.state().finish(end, active.last_action, now);
        active.failure = failure;
        active.over();
    }
}

#[cfg(test)]
pub(super) mod tests;
