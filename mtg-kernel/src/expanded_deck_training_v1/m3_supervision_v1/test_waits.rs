//! The waits of the tests of supervised batches. Each one ends at a limit, and
//! then the test fails. A thread that is held or looks at a batch may unwind
//! already, so it goes on there without a panic: a second one would end the
//! whole test program.

use super::lock;
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

/// How long a test waits for another thread, which is more than any of them
/// needs.
pub(crate) const PATIENCE: Duration = Duration::from_secs(120);
/// How long a worker is held, looks at a batch or waits for another one to
/// meet it. The test gives up before that.
pub(crate) const HOLD: Duration = Duration::from_secs(240);

/// Waits for something that another thread does soon. It panics at its limit, so
/// only a thread that can't be unwinding may wait here.
pub(crate) fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < PATIENCE, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Two threads meet here, and either may come first. Whoever is alone at the
/// limit panics, because the other one may never have been started. So only a
/// thread that can't be unwinding may wait here.
pub(crate) struct Meeting {
    here: Mutex<usize>,
    changed: Condvar,
    limit: Duration,
}

impl Meeting {
    pub(crate) fn new(limit: Duration) -> Self {
        Self {
            here: Mutex::new(0),
            changed: Condvar::new(),
            limit,
        }
    }

    pub(crate) fn wait(&self) {
        let mut here = lock(&self.here);
        *here += 1;
        self.changed.notify_all();
        let waited = self
            .changed
            .wait_timeout_while(here, self.limit, |here| *here < 2);
        let (here, _) = waited.unwrap_or_else(PoisonError::into_inner);
        let alone = *here < 2;
        drop(here);
        assert!(!alone, "nobody has come to meet this thread");
    }
}

#[derive(Default)]
struct Door {
    open: bool,
    /// A thread has gone on before that.
    late: bool,
}

/// Holds every thread that comes here until the test drops `Release`. A
/// receiver hears that a thread is there, and what it has seen. At the limit
/// the thread goes on by itself, and the test hears of that from `Release`.
pub(crate) struct Gate<T> {
    reached: mpsc::Sender<T>,
    door: Arc<(Mutex<Door>, Condvar)>,
    limit: Duration,
}

/// Lets the threads at its `Gate` go when it is dropped. It panics if one of
/// them has gone on before, unless its own thread unwinds.
pub(crate) struct Release(Arc<(Mutex<Door>, Condvar)>);

impl<T> Gate<T> {
    pub(crate) fn new(limit: Duration) -> (Self, mpsc::Receiver<T>, Release) {
        let (reached, held) = mpsc::channel();
        let door: Arc<(Mutex<Door>, Condvar)> = Arc::default();
        let release = Release(Arc::clone(&door));
        let gate = Self {
            reached,
            door,
            limit,
        };
        (gate, held, release)
    }

    pub(crate) fn wait(&self, seen: T) {
        let _ = self.reached.send(seen);
        let (door, changed) = &*self.door;
        let waited = changed.wait_timeout_while(lock(door), self.limit, |door| !door.open);
        let (mut door, _) = waited.unwrap_or_else(PoisonError::into_inner);
        if !door.open {
            door.late = true;
        }
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        let (door, changed) = &*self.0;
        let late = {
            let mut door = lock(door);
            door.open = true;
            door.late
        };
        changed.notify_all();
        assert!(
            !late || std::thread::panicking(),
            "a held thread has gone on by itself"
        );
    }
}

/// The lock, also after a panic under it, or nothing if a thread keeps it until
/// the limit. That thread can be this one.
pub(crate) fn lock_within<T>(mutex: &Mutex<T>, limit: Duration) -> Option<MutexGuard<'_, T>> {
    let started = Instant::now();
    loop {
        match mutex.try_lock() {
            Ok(guard) => return Some(guard),
            Err(TryLockError::Poisoned(error)) => return Some(error.into_inner()),
            Err(TryLockError::WouldBlock) if started.elapsed() >= limit => return None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

/// Two threads meet in both orders, and one alone says that nobody has come. A
/// thread that nobody lets go goes on without a panic, and the test hears of it.
/// A look gives up on a lock that stays taken, and gets one that is poisoned.
#[test]
fn a_wait_of_a_test_ends_and_the_test_hears_of_it() {
    let soon = Duration::from_millis(20);
    for this_one_first in [true, false] {
        let meeting = &Meeting::new(PATIENCE);
        let come = |first: bool| {
            if !first {
                wait_until("the first one", || *lock(&meeting.here) == 1);
            }
            meeting.wait();
        };
        std::thread::scope(|scope| {
            scope.spawn(move || come(!this_one_first));
            come(this_one_first);
        });
    }
    let alone = std::panic::catch_unwind(|| Meeting::new(soon).wait()).unwrap_err();
    let said = alone.downcast_ref::<&str>();
    assert_eq!(said, Some(&"nobody has come to meet this thread"));

    let (gate, held, release) = Gate::new(soon);
    gate.wait("seen");
    assert_eq!(held.try_recv(), Ok("seen"));
    let heard = std::panic::catch_unwind(|| drop(release)).unwrap_err();
    let said = heard.downcast_ref::<&str>();
    assert_eq!(said, Some(&"a held thread has gone on by itself"));

    let mutex = Mutex::new(());
    let taken = lock(&mutex);
    assert!(lock_within(&mutex, soon).is_none());
    drop(taken);
    let panicked = std::panic::catch_unwind(|| {
        let _taken = lock(&mutex);
        panic!("made up");
    });
    assert!(panicked.is_err() && mutex.is_poisoned());
    assert!(lock_within(&mutex, soon).is_some());
}
