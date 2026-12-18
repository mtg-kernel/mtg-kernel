//! Exercise concurrent collection at the process cache with an isolated
//! cache per test. Synchronization comes from the two miss paths, never
//! from a delay, file size or a threshold on elapsed load time.

use super::*;
use crate::expanded_deck_training_v1::{
    loaded_source_cache_v1, loaded_source_profile_v1::LoadRoleV1, no_state_digest_v1,
    ordered_update_preparation::ProcessOpponentCacheV1, pool_fixture_v1, read_pinned,
    tests::deck_format_tests::episode, verify_collection_opponent_sources_v1, ExpandedDeckListV1,
    LoadedOpponentV1, OpponentCacheV1,
};
use crate::test_temp_dir_v1::TempTestDir;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::thread;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(30);

// A collector reports after dropping the cache lock. Pause the very
// first loader before it opens the source, letting other threads enter.
struct Gate {
    cache: Arc<ProcessOpponentCacheV1>,
    events: mpsc::Receiver<bool>,
    resume: mpsc::Sender<bool>,
}

impl Gate {
    fn new() -> Self {
        Self::with_waiter(None)
    }

    fn with_waiter(waiter: Option<mpsc::Receiver<()>>) -> Self {
        let waiter = Mutex::new(waiter);
        let mut cache = ProcessOpponentCacheV1::new_v1(8, 256 << 20);
        let (notify, events) = mpsc::channel();
        let (resume, release) = mpsc::channel::<bool>();
        let release = Mutex::new(release);
        let first = AtomicBool::new(true);
        cache.collection_probe = Some(Box::new(move |leading| {
            let pause = leading && first.swap(false, Ordering::Relaxed);
            notify.send(leading).unwrap();
            if pause {
                let proceed = release.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
                assert!(proceed, "interrupted loader");
            } else if !leading {
                if let Some(release) = waiter.lock().unwrap().take() {
                    release.recv_timeout(TIMEOUT).unwrap();
                }
            }
        }));
        Self {
            cache: Arc::new(cache),
            events,
            resume,
        }
    }

    fn start(&self, source: &ExpandedModelSourceV1, lead: bool) -> Worker {
        let worker = self.spawn(source, false, false);
        assert_eq!(self.events.recv_timeout(TIMEOUT).unwrap(), lead);
        worker
    }

    fn spawn(&self, source: &ExpandedModelSourceV1, revalidate: bool, check: bool) -> Worker {
        let cache = Arc::clone(&self.cache);
        let source = source.clone();
        let (finished, end) = mpsc::channel();
        let run = thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                // Disconnect signals return or unwind. Counters are thread-local.
                let _finished = finished;
                let result = no_state_digest_v1::with_check_for_test_v1(check, || {
                    loaded_source_cache_v1::bypassed_for_test_v1(|| {
                        cache.load_v1(&source, revalidate, LoadRoleV1::Opponent)
                    })
                });
                let counters = counters_v1();
                let stats = &counters.process_opponent;
                Box::new(Outcome {
                    result,
                    counts: [
                        stats.lookups.get(),
                        stats.full_loads.get(),
                        stats.kept.get(),
                        stats.hits_trusted.get(),
                        stats.forks.get(),
                        stats.replaced.get(),
                    ],
                    decoded: (
                        counters.checkpoint_decodes.decodes.get(),
                        counters.checkpoint_decodes.bytes.get(),
                    ),
                })
            })
            .unwrap();
        Worker { end, run }
    }
}

struct Outcome {
    result: Result<(LoadedOpponentV1, bool), String>,
    counts: [u64; 6],
    decoded: (u64, u64),
}

struct Worker {
    end: mpsc::Receiver<()>,
    run: thread::JoinHandle<Box<Outcome>>,
}

impl Worker {
    fn finish(self) -> thread::Result<Box<Outcome>> {
        assert_eq!(
            self.end.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        self.run.join()
    }
}

fn verify(source: &ExpandedModelSourceV1) -> Vec<ExpandedModelSourceV1> {
    let decks = ["Affinity", "Terror"].map(|id| {
        let deck = crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
        let c = deck.registered_configuration();
        ExpandedDeckListV1 {
            label: id.into(),
            mainboard: c.mainboard().to_vec(),
            sideboard: c.sideboard().to_vec(),
        }
    });
    let mut game = episode(decks, false, None);
    game.opponent = Some(source.clone());
    let verified = verify_collection_opponent_sources_v1(&[game]).unwrap();
    assert_eq!(verified, std::slice::from_ref(source));
    verified
}

#[test]
fn concurrent_collection_decodes_once_and_forks_private_policies() {
    on_large_stack_v1(|| {
        let dir = TempTestDir::new_v1("collection-shared");
        let root = dir.canonicalize().unwrap();
        let (import, _) = fresh_source_v1(&root);
        let source = loaded_source_cache_v1::bypassed_for_test_v1(|| {
            pool_fixture_v1::write_members_v1(&root.join("pool"), &import, 1)
        })
        .unwrap()
        .pop()
        .unwrap()
        .source;
        let checkpoint_len = fs::metadata(&source.checkpoint.as_ref().unwrap().path)
            .unwrap()
            .len();
        let verified = verify(&source);
        let (other, _) = fresh_source_variant_v1(&root, "other", 0.0625);
        let _ = verify(&other);

        let gate = Gate::new();
        let first = gate.start(&source, true);
        let second = gate.start(&source, false);
        let third = gate.start(&source, false);
        // A different descriptor must complete before the first one resumes.
        let unrelated = gate.start(&other, true).finish().unwrap();
        let (unrelated, hit) = unrelated.result.unwrap();
        assert!(!hit);
        assert_eq!(unrelated.behavior.source, other);
        gate.resume.send(true).unwrap();
        let first = first.finish().unwrap();
        assert_eq!(first.counts, [1, 1, 1, 0, 1, 0]);
        assert_eq!(first.decoded, (1, checkpoint_len));
        let (mut initial, hit) = first.result.unwrap();
        assert!(!hit);
        assert_ne!(parameter_bits_v1(&initial), parameter_bits_v1(&unrelated));
        let mut followers = [second, third].map(|worker| {
            let outcome = worker.finish().unwrap();
            assert_eq!(outcome.counts, [1, 0, 0, 1, 1, 0]);
            assert_eq!(outcome.decoded, (0, 0));
            let (opponent, hit) = outcome.result.unwrap();
            assert!(hit);
            assert_same_opponent_v1(&opponent, &initial);
            opponent
        });
        let original = parameter_bits_v1(&initial);
        let rng = initial.policy.sampling_stream_snapshot_for_test_v1();
        let mut parameters = initial.policy.training_parameters_v3();
        parameters
            .iter_mut()
            .find(|p| p.name == "card_embedding.weight")
            .unwrap()
            .values[16] += 0.125;
        initial
            .policy
            .replace_training_parameters_v3(&parameters)
            .unwrap();
        followers[0].policy.reset_sampling_v1([73, 911]);
        assert_ne!(parameter_bits_v1(&initial), original);
        assert_ne!(
            followers[0].policy.sampling_stream_snapshot_for_test_v1(),
            rng
        );
        assert_eq!(
            followers[1].policy.sampling_stream_snapshot_for_test_v1(),
            rng
        );
        let (again, hit) = gate
            .cache
            .load_v1(&source, false, LoadRoleV1::Opponent)
            .unwrap();
        assert!(hit);
        assert_eq!(parameter_bits_v1(&again), original);
        assert_eq!(again.policy.sampling_stream_snapshot_for_test_v1(), rng);
        for sibling in &followers {
            assert_same_opponent_v1(&again, sibling);
        }

        // Also pin the boundary-to-collection route, independent of the local
        // process cache used to force the interleaving above.
        let misses = &counters_v1().collection_opponent.misses_verified;
        let before = misses.get();
        let mut collection = OpponentCacheV1::for_collection(verified);
        assert_same_opponent_v1(collection.load(&source).unwrap(), &again);
        assert_eq!(misses.get(), before + 1);
    });
}

#[test]
fn a_refused_or_interrupted_load_wakes_its_followers() {
    on_large_stack_v1(|| {
        let dir = TempTestDir::new_v1("collection-refusal");
        let (source, _) = fresh_source_v1(&dir.canonicalize().unwrap());
        let _ = verify(&source);
        let file = &source.play_import.path;
        let bytes = fs::read(file).unwrap();

        // Let the first attempt finish before the waiter even begins its
        // wait. The waiter must load the repaired input independently.
        let (proceed, hold) = mpsc::channel();
        let gate = Gate::with_waiter(Some(hold));
        let loader = gate.start(&source, true);
        let waiter = gate.start(&source, false);
        fs::write(file, b"changed").unwrap();
        gate.resume.send(true).unwrap();
        let failure = loader.finish().unwrap().result.err().unwrap();
        let refusal = loaded_source_cache_v1::bypassed_for_test_v1(|| {
            crate::expanded_deck_training_v1::load_expanded_inference_any_math_v1(&source)
        })
        .err()
        .unwrap();
        assert_eq!(failure, refusal);
        assert_eq!(gate.cache.held_v1().entries, 0);
        fs::write(file, bytes).unwrap();
        proceed.send(()).unwrap();
        let retry = waiter.finish().unwrap();
        assert!(!retry.result.unwrap().1);
        assert_eq!(retry.counts, [1, 1, 1, 0, 1, 0]);
        gate.cache.configure_v1(Some(0), None);
        gate.cache.configure_v1(Some(8), None);
        assert!(
            !gate
                .start(&source, true)
                .finish()
                .unwrap()
                .result
                .unwrap()
                .1
        );

        let gate = Gate::new();
        let loader = gate.start(&source, true);
        let waiter = gate.start(&source, false);
        gate.resume.send(false).unwrap();
        let panic = loader.finish().err().unwrap();
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"interrupted loader"));
        let retried = waiter.finish().unwrap();
        assert!(!retried.result.unwrap().1);
        assert_eq!(retried.counts, [1, 1, 1, 0, 1, 0]);
        assert!(
            gate.cache
                .load_v1(&source, false, LoadRoleV1::Opponent)
                .unwrap()
                .1
        );
    });
}

#[test]
fn refusing_the_template_never_hands_a_waiter_the_original_policy() {
    on_large_stack_v1(|| {
        let dir = TempTestDir::new_v1("collection-capacity");
        let (source, _) = fresh_source_v1(&dir.canonicalize().unwrap());
        let _ = verify(&source);
        let gate = Gate::new();
        let loader = gate.start(&source, true);
        let waiter = gate.start(&source, false);
        gate.cache.configure_v1(None, Some(0));
        gate.resume.send(true).unwrap();
        for worker in [loader, waiter, gate.spawn(&source, false, false)] {
            let outcome = worker.finish().unwrap();
            assert!(!outcome.result.unwrap().1);
            assert_eq!(outcome.counts, [1, 1, 0, 0, 1, 0]);
        }
        assert_eq!(gate.cache.held_v1().charged_bytes, 0);
        assert!(gate.events.try_recv().is_err());
        gate.cache.configure_v1(None, Some(256));
        assert!(
            !gate
                .start(&source, true)
                .finish()
                .unwrap()
                .result
                .unwrap()
                .1
        );
        assert!(
            gate.cache
                .load_v1(&source, false, LoadRoleV1::Opponent)
                .unwrap()
                .1
        );
    });
}

#[test]
fn a_different_check_mode_and_replay_never_wait_for_collection() {
    on_large_stack_v1(|| {
        let dir = TempTestDir::new_v1("collection-checks");
        let root = dir.canonicalize().unwrap();
        let (import, _) = fresh_source_v1(&root);
        let path = root.join("input.json");
        fs::write(&path, serde_json::to_vec(&import).unwrap()).unwrap();
        let outputs =
            no_state_digest_v1::convert_no_state_digest_v1(&path, &root.join("output")).unwrap();
        let source: ExpandedModelSourceV1 = read_pinned(&outputs.source).unwrap();
        let _ = verify(&source);
        let gate = Gate::new();
        let first = gate.start(&source, true);
        let checked = gate.spawn(&source, false, true);
        assert!(gate.events.recv_timeout(TIMEOUT).unwrap());
        let checked = checked.finish().unwrap();
        let (other, hit) = checked.result.unwrap();
        assert!(!hit && other.policy.no_state_digest_check_v1());

        // A revalidated caller with the original setting cannot use the
        // checked template and must finish its own load before release.
        let replay = gate.spawn(&source, true, false).finish().unwrap();
        let (replayed, hit) = replay.result.unwrap();
        assert!(!hit && !replayed.policy.no_state_digest_check_v1());
        assert!(gate.events.try_recv().is_err());
        gate.resume.send(true).unwrap();
        let (initial, hit) = first.finish().unwrap().result.unwrap();
        assert!(!hit && !initial.policy.no_state_digest_check_v1());
        assert_same_opponent_v1(&initial, &replayed);
        let checked = gate.spawn(&source, false, true).finish().unwrap();
        let (again, hit) = checked.result.unwrap();
        assert!(!hit && again.policy.no_state_digest_check_v1());
        assert_same_opponent_v1(&other, &again);
    });
}
