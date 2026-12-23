use super::super::tests::group_bytes;
use super::*;
use crate::expanded_deck_training_v1::tests::replay_fixture;
use std::cell::Cell;
use std::sync::Condvar;
use std::time::Duration;

const NOT_REPRODUCED: &str = "stored tensor does not reproduce rollout outputs";

/// Makes the checks of one collection independent of timing and of what the
/// parse-ahead store keeps: every game stays held, and the job that adds the
/// last of `games` ends only after a worker without a job has checked all it
/// could, so at least every other game.
pub(super) struct HeldGamesV1 {
    games: usize,
    held: Mutex<Vec<Arc<ExpandedTrajectoryV1>>>,
    checked: (Mutex<bool>, Condvar),
}

thread_local! {
    static HOLD_NEXT_V1: Cell<Option<usize>> = const { Cell::new(None) };
}

impl FinishedGamesV1<'_> {
    /// Holds the next collection this thread starts, which plays `games`
    /// games on two or more workers ([`HeldGamesV1`]).
    pub(in crate::expanded_deck_training_v1) fn hold_next_for_test_v1(games: usize) {
        HOLD_NEXT_V1.set(Some(games));
    }
}

impl HeldGamesV1 {
    pub(super) fn requested_v1() -> Option<Self> {
        HOLD_NEXT_V1.take().map(|games| Self {
            games,
            held: Mutex::default(),
            checked: Default::default(),
        })
    }

    pub(super) fn add_v1(&self, game: &Arc<ExpandedTrajectoryV1>) {
        let added = {
            let mut held = self.held.lock().unwrap();
            held.push(Arc::clone(game));
            held.len()
        };
        if added == self.games {
            // The limit only ends a run in which another job failed.
            let (checked, changed) = &self.checked;
            let limit = Duration::from_secs(600);
            let waited = changed
                .wait_timeout_while(checked.lock().unwrap(), limit, |checked| !*checked)
                .unwrap()
                .1;
            assert!(!waited.timed_out(), "no idle worker checked the games");
        }
    }

    pub(super) fn checked_v1(&self) {
        *self.checked.0.lock().unwrap() = true;
        self.checked.1.notify_all();
    }
}

/// A made-up game of one-row decisions by `ACTORS`, seat 0 the learner's, and
/// the models that played it.
struct GameV1 {
    policy: FrozenPlayPolicyV1,
    opponents: OpponentCacheV1,
    learner: ExpandedSeatBehaviorV1,
    trajectory: ExpandedTrajectoryV1,
}

const ACTORS: [u8; 6] = [0, 1, 0, 1, 1, 0];

impl GameV1 {
    fn new_v1() -> Self {
        let mut policy = FrozenPlayPolicyV1::training_fixture_v3();
        let mut opponent = FrozenPlayPolicyV1::training_fixture_v3();
        let (trajectory, learner, other) =
            replay_fixture(&mut policy, Some(&mut opponent), 0, &ACTORS);
        let mut opponents = OpponentCacheV1::default();
        assert!(opponents.insert(LoadedOpponentV1 {
            policy: opponent,
            behavior: other.unwrap(),
        }));
        Self {
            policy,
            opponents,
            learner,
            trajectory,
        }
    }

    /// The game with the lowest bit of one decision's stored value changed.
    fn changed_v1(&self, decision: usize) -> ExpandedTrajectoryV1 {
        let mut changed = self.trajectory.clone();
        changed.decisions[decision].value ^= 1;
        changed
    }

    /// The passes of `trajectory`, checked as a finished game named `name`.
    fn passes_v1(
        &self,
        name: &str,
        trajectory: &ExpandedTrajectoryV1,
        playing: &dyn Fn() -> bool,
    ) -> PassedGameV1 {
        let games = FinishedGamesV1::new_v1(&self.learner);
        let trajectory = Arc::new(trajectory.clone());
        games.add_v1(name, &trajectory);
        games.check_while_v1(&self.policy, &self.opponents, playing);
        self.take_v1(name)
    }

    fn take_v1(&self, name: &str) -> PassedGameV1 {
        take_passed_games_v1(&[pin_v1(name)], &self.learner.identity.state_sha256)[0]
    }

    /// The prepared groups and the receipt's numbers without its times.
    fn prepare_v1(
        &self,
        trajectory: &ExpandedTrajectoryV1,
        row_cache: ReplayRowCacheV1,
        passed: &[PassedGameV1],
    ) -> Result<(Vec<u8>, Value), String> {
        let held = &self.opponents.entries[0];
        prepare_counting_v1(
            std::slice::from_ref(trajectory),
            &self.policy,
            &self.learner,
            2,
            DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES,
            MAX_GROUPS,
            LearnerRowsV1::Replay(row_cache),
            passed,
            |_| {
                Ok(LoadedOpponentV1 {
                    policy: held.policy.fork_for_collection_v3()?,
                    behavior: held.behavior.clone(),
                })
            },
        )
        .map(|prepared| {
            let mut numbers = serde_json::to_value(&prepared.telemetry).unwrap();
            numbers
                .as_object_mut()
                .unwrap()
                .retain(|name, _| !name.ends_with("_seconds") && name != "worker_timings");
            (group_bytes(&prepared.groups), numbers)
        })
    }
}

fn pin_v1(name: &str) -> PinnedFileV1 {
    PinnedFileV1 {
        path: "game.json".into(),
        sha256: name.into(),
    }
}

/// A checked game gives the groups and the receipt numbers of an unchecked
/// one. That its forwards are really left out shows on a changed stored bit,
/// which only a forward can find: it is found again as soon as a pass does
/// not reach the decision or came from the row cache where the update keeps
/// the reference forward.
#[test]
fn passed_decisions_are_not_replayed_again_and_nothing_else_changes() {
    let game = GameV1::new_v1();
    let passes = game.passes_v1("finished-game-whole", &game.trajectory, &|| true);
    assert_eq!(passes, [ACTORS.len(); 2]);
    for row_cache in [
        ReplayRowCacheV1::Off,
        ReplayRowCacheV1::LearnerRows,
        ReplayRowCacheV1::AllRows,
    ] {
        let plain = game.prepare_v1(&game.trajectory, row_cache, &[]).unwrap();
        let checked = game
            .prepare_v1(&game.trajectory, row_cache, &[passes])
            .unwrap();
        assert_eq!(checked, plain);
    }

    let error = |decision| Err(format!("preparation group {decision}: {NOT_REPRODUCED}"));
    for (decision, actor) in ACTORS.into_iter().enumerate() {
        let changed = game.changed_v1(decision);
        for row_cache in [ReplayRowCacheV1::Off, ReplayRowCacheV1::LearnerRows] {
            let outcome =
                |passed: &[PassedGameV1]| game.prepare_v1(&changed, row_cache, passed).map(|_| ());
            let left_out = actor == 1 || row_cache == ReplayRowCacheV1::LearnerRows;
            assert_eq!(outcome(&[]), error(decision));
            assert_eq!(
                outcome(&[passes]),
                if left_out { Ok(()) } else { error(decision) }
            );
            assert_eq!(outcome(&[[decision; 2]]), error(decision));
        }
    }
}

/// A worker stops between two decisions when the last game ends, and keeps
/// what passed until then.
#[test]
fn a_check_stops_when_no_game_is_left_and_keeps_the_decisions_before() {
    let game = GameV1::new_v1();
    let asked = Cell::new(0);
    // Asked once for the game, then before each decision: four are replayed.
    let playing = || {
        asked.set(asked.get() + 1);
        asked.get() <= 5
    };
    let passes = game.passes_v1("finished-game-stopped", &game.trajectory, &playing);
    assert_eq!(passes, [4, 0]);
    let outcome = |decision| {
        game.prepare_v1(
            &game.changed_v1(decision),
            ReplayRowCacheV1::LearnerRows,
            &[passes],
        )
        .map(|_| ())
    };
    assert_eq!(outcome(3), Ok(()));
    for decision in [2, 4] {
        assert_eq!(
            outcome(decision),
            Err(format!("preparation group {decision}: {NOT_REPRODUCED}"))
        );
    }
    let none = game.passes_v1("finished-game-none-left", &game.trajectory, &|| false);
    assert_eq!(none, PassedGameV1::default());
}

/// A failed check leaves nothing behind, not even the decisions before the
/// failure, and the update reports what it reports without any check.
#[test]
fn a_failed_check_is_thrown_away_and_the_update_reports_its_own_error() {
    let game = GameV1::new_v1();
    for (decision, expected) in [(3, [0, ACTORS.len()]), (5, [ACTORS.len(), 0])] {
        let changed = game.changed_v1(decision);
        let passes = game.passes_v1("finished-game-failed", &changed, &|| true);
        assert_eq!(passes, expected);
        for row_cache in [ReplayRowCacheV1::Off, ReplayRowCacheV1::LearnerRows] {
            let error = game.prepare_v1(&changed, row_cache, &[]).unwrap_err();
            assert_eq!(
                game.prepare_v1(&changed, row_cache, &[passes]).unwrap_err(),
                error
            );
        }
    }
}

/// Passes belong to one file and one learner state and are handed out once,
/// and a game is checked only as the learner that played it, in its math.
#[test]
fn passes_answer_only_for_their_file_and_learner() {
    let game = GameV1::new_v1();
    let state = game.learner.identity.state_sha256.clone();
    let name = "finished-game-keys";
    let check = |learner: &ExpandedSeatBehaviorV1, trajectory: &ExpandedTrajectoryV1| {
        let games = FinishedGamesV1::new_v1(learner);
        let trajectory = Arc::new(trajectory.clone());
        games.add_v1(name, &trajectory);
        games.check_while_v1(&game.policy, &game.opponents, &|| true);
    };
    let pins = [pin_v1("finished-game-other-file"), pin_v1(name)];
    let none = [[0; 2]; 2];
    check(&game.learner, &game.trajectory);
    assert_eq!(
        take_passed_games_v1(&pins, &state),
        [[0; 2], [ACTORS.len(); 2]]
    );
    assert_eq!(take_passed_games_v1(&pins, &state), none);
    let other_state = "f".repeat(64);
    check(&game.learner, &game.trajectory);
    assert_eq!(take_passed_games_v1(&pins, &other_state), none);
    let mut other = game.learner.clone();
    other.identity.state_sha256 = other_state.clone();
    check(&other, &game.trajectory);
    assert_eq!(take_passed_games_v1(&pins, &other_state), none);
    let mut other_math = game.trajectory.clone();
    other_math.training_math = TrainingMathV1::PortableV1;
    check(&game.learner, &other_math);
    assert_eq!(take_passed_games_v1(&pins, &state), none);
}

/// A worker that does not hold a game's opponent leaves those rows to one
/// that does and loads nothing, and a game nobody holds any more is skipped.
#[test]
fn a_worker_checks_only_with_models_it_holds_and_games_still_held() {
    let game = GameV1::new_v1();
    let whole = ACTORS.len();
    let none = 0;
    let games = FinishedGamesV1::new_v1(&game.learner);
    let trajectory = Arc::new(game.trajectory.clone());
    let name = "finished-game-opponents";
    games.add_v1(name, &trajectory);
    games.check_while_v1(&game.policy, &OpponentCacheV1::default(), &|| true);
    assert_eq!(game.take_v1(name), [none, whole]);
    games.check_while_v1(&game.policy, &game.opponents, &|| true);
    assert_eq!(game.take_v1(name), [whole, none]);

    // Another model under the same source is not the one the file names.
    let mut stale = OpponentCacheV1::default();
    let held = &game.opponents.entries[0];
    let mut behavior = held.behavior.clone();
    behavior.identity.state_sha256 = "e".repeat(64);
    assert!(stale.insert(LoadedOpponentV1 {
        policy: held.policy.fork_for_collection_v3().unwrap(),
        behavior,
    }));
    games.add_v1(name, &trajectory);
    games.check_while_v1(&game.policy, &stale, &|| true);
    assert_eq!(game.take_v1(name), [none, whole]);

    games.add_v1(name, &trajectory);
    assert!(Arc::into_inner(trajectory).is_some());
    games.check_while_v1(&game.policy, &game.opponents, &|| true);
    assert_eq!(game.take_v1(name), [none, none]);
}
