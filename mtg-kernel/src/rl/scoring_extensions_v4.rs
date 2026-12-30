//! Share a successful frozen extension build across the action slice, the
//! observation and V7 registration in one ordinary FlatV4 score. The game
//! state is borrowed for the entire call. Its address is only compared,
//! never dereferenced, and no entry survives that borrow.

use super::{GameState, PlayerId, PolicyObservationExtensionsV6};
use std::cell::RefCell;

struct Frame {
    state: *const GameState,
    actor: PlayerId,
    rows: Option<PolicyObservationExtensionsV6>,
}

thread_local! {
    static SCORE: RefCell<Option<Frame>> = const { RefCell::new(None) };
    #[cfg(test)]
    static COUNTS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

struct Restore(Option<Frame>);

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = SCORE.try_with(|slot| slot.replace(self.0.take()));
    }
}

fn ordinary_scope() -> bool {
    !crate::flat_policy_v6::in_v9_scope_v1() && !crate::flat_policy_v6::relaxed_v1()
}

pub(crate) fn during_score<T>(
    state: &GameState,
    actor: PlayerId,
    cube: bool,
    run: impl FnOnce() -> T,
) -> T {
    // Discard scoring can use a separate post-expiration board. Even a
    // disabled nested call must hide its caller's entry until it returns.
    let frame =
        (!cube && state.engine.pending_discard.is_none() && ordinary_scope()).then_some(Frame {
            state,
            actor,
            rows: None,
        });
    let _restore = SCORE.try_with(|slot| Restore(slot.replace(frame))).ok();
    run()
}

// Never hold a TLS borrow while building or validating an observation.
fn access<T>(state: &GameState, actor: PlayerId, f: impl FnOnce(&mut Frame) -> T) -> Option<T> {
    SCORE
        .try_with(|slot| {
            let mut slot = slot.borrow_mut();
            let frame = slot.as_mut()?;
            if std::ptr::eq(frame.state, state) && frame.actor == actor && ordinary_scope() {
                Some(f(frame))
            } else {
                None
            }
        })
        .ok()
        .flatten()
}

pub(super) fn lookup(state: &GameState, actor: PlayerId) -> Option<PolicyObservationExtensionsV6> {
    access(state, actor, |frame| {
        let rows = frame.rows.as_ref()?;
        #[cfg(test)]
        COUNTS.with(|c| c.set((c.get().0, c.get().1 + 1)));
        Some(rows.clone())
    })
    .flatten()
}

pub(super) fn remember(state: &GameState, actor: PlayerId, rows: &PolicyObservationExtensionsV6) {
    let _ = access(state, actor, |frame| {
        #[cfg(test)]
        COUNTS.with(|c| c.set((c.get().0 + 1, c.get().1)));
        frame.rows = Some(rows.clone());
    });
}

#[cfg(test)]
pub(crate) fn take_counts() -> (usize, usize) {
    COUNTS.with(|c| c.replace((0, 0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rl::{
        policy_observation_extensions_conqueror_inner_v49_fake_v50 as build,
        policy_observation_extensions_v6 as extensions, LimitedAppendixV1, ObservationTextModeV2,
    };
    use crate::rl_session::search_library_fixture_v3;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    fn search() -> GameState {
        search_library_fixture_v3(
            PlayerId::P0,
            0,
            &["Forest", "Forest", "Island"],
            false,
            false,
            false,
        )
    }

    #[test]
    fn foreign_state_and_actor_cannot_fill_or_read_the_scoring_slot() {
        let actor = PlayerId::P0;
        let mut a = Box::new(search());
        let mut b = a.clone();
        b.engine.pending_effect = None;
        let chooser = extensions(&a, actor).unwrap();
        let other = extensions(&a, actor.opponent()).unwrap();
        let changed = extensions(&b, actor).unwrap();
        assert!(chooser.decision_local_library.is_some());
        assert!(other.decision_local_library.is_none() && changed.decision_local_library.is_none());
        let address = std::ptr::from_ref(a.as_ref());
        take_counts();
        during_score(&a, actor, false, || {
            // A foreign first write must not populate an empty slot.
            assert_eq!(extensions(&b, actor).unwrap(), changed);
            assert_eq!(extensions(&a, actor.opponent()).unwrap(), other);
            assert_eq!(take_counts(), (0, 0));
            assert_eq!(extensions(&a, actor).unwrap(), chooser);
            assert_eq!(extensions(&a, actor).unwrap(), chooser);
            assert_eq!(extensions(&b, actor).unwrap(), changed);
            assert_eq!(extensions(&a, actor.opponent()).unwrap(), other);
            assert_eq!(take_counts(), (1, 1));
        });
        a.engine.pending_effect = None;
        assert!(std::ptr::eq(address, a.as_ref()));
        assert_eq!(extensions(&a, actor).unwrap(), changed);
        assert_eq!(take_counts(), (0, 0));
        during_score(&a, actor, false, || {
            assert_eq!(extensions(&a, actor).unwrap(), changed);
            assert_eq!(extensions(&a, actor).unwrap(), changed);
            assert_eq!(take_counts(), (1, 1));
        });
    }

    #[test]
    fn nested_scores_hide_and_restore_the_outer_entry_even_on_unwind() {
        let actor = PlayerId::P0;
        let a = search();
        let mut b = a.clone();
        b.engine.pending_effect = None;
        let fresh = extensions(&a, actor).unwrap();
        take_counts();
        let outer = catch_unwind(AssertUnwindSafe(|| {
            during_score(&a, actor, false, || {
                assert_eq!(extensions(&a, actor).unwrap(), fresh);
                assert_eq!(take_counts(), (1, 0));
                during_score(&a, actor, true, || {
                    assert_eq!(extensions(&a, actor).unwrap(), fresh);
                    assert_eq!(take_counts(), (0, 0));
                });
                for nested in [&a, &b] {
                    let inner = catch_unwind(AssertUnwindSafe(|| {
                        during_score(nested, actor, false, || {
                            let rows = extensions(nested, actor).unwrap();
                            assert_eq!(
                                rows.decision_local_library.is_some(),
                                std::ptr::eq(nested, &a)
                            );
                            assert_eq!(take_counts(), (1, 0));
                            panic!("inner return");
                        })
                    }));
                    assert_eq!(
                        inner.unwrap_err().downcast_ref::<&str>(),
                        Some(&"inner return")
                    );
                    assert_eq!(extensions(&a, actor).unwrap(), fresh);
                    assert_eq!(take_counts(), (0, 1));
                }
                panic!("outer return");
            })
        }));
        assert_eq!(
            outer.unwrap_err().downcast_ref::<&str>(),
            Some(&"outer return")
        );
        SCORE.with(|slot| assert!(slot.borrow().is_none()));
        assert_eq!(extensions(&a, actor).unwrap(), fresh);
        assert_eq!(take_counts(), (0, 0));
    }

    #[test]
    fn warm_score_cannot_bypass_proof_or_successor_checks() {
        use crate::conqueror_public_v49::ValidatedStateV49;
        let a = search();
        let b = a.clone();
        let actor = PlayerId::P0;
        let fresh = extensions(&a, actor).unwrap();
        let proof = ValidatedStateV49::new(&a).unwrap();
        let foreign = ValidatedStateV49::new(&b).unwrap();
        let read = |evidence, scope| {
            build(
                &a,
                actor,
                ObservationTextModeV2::FlatForbiddenElided,
                false,
                false,
                (false, false, false, false),
                false,
                false,
                evidence,
                scope,
            )
        };
        take_counts();
        during_score(&a, actor, false, || {
            assert_eq!(extensions(&a, actor).unwrap(), fresh);
            assert_eq!(take_counts(), (1, 0));
            assert_eq!(
                read(Some(&foreign), LimitedAppendixV1::Legacy)
                    .unwrap_err()
                    .0,
                "Conqueror validation belongs to a different original state"
            );
            assert_eq!(
                read(Some(&proof), LimitedAppendixV1::Legacy).unwrap(),
                fresh
            );
            assert_eq!(read(None, LimitedAppendixV1::Artist).unwrap(), fresh);
            assert_eq!(
                crate::rl::policy_observation_extensions_v6_accepting_life_ward(&a, actor).unwrap(),
                fresh
            );
            {
                let _scope = crate::flat_policy_v6::v9_scope_v1();
                assert_eq!(extensions(&a, actor).unwrap(), fresh);
            }
            {
                let _scope = crate::flat_policy_v6::relaxed_scope_v1();
                assert_eq!(extensions(&a, actor).unwrap(), fresh);
            }
            assert_eq!(take_counts(), (0, 0));
            assert_eq!(extensions(&a, actor).unwrap(), fresh);
            assert_eq!(take_counts(), (0, 1));
        });
    }
}
