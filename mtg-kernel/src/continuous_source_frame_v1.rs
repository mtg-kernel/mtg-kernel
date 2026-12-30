//! Lists of the objects that can supply one scanned continuous effect, kept
//! only while one immutable `GameState` borrow is open.
//!
//! Several layer queries scan every object for the few whose definitions
//! carry one static ability, and public projections repeat those queries for
//! every card and keyword. Inside [`with_frame`] each list is collected once,
//! in the scan's own order, by the definition-only test the scan applies
//! first; a query then visits only the listed objects, which are exactly the
//! ones its scan could count. The frame's borrow keeps that whole state
//! immutable, so the list is the one the scan would see. A query on any other
//! state, outside a frame, or without thread storage runs its original scan.

use crate::ids::ObjectId;
use crate::state::GameState;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourceKindV1 {
    ControlledCreatureGrant,
    ControlledCreatureBoost,
    /// One controller's battlefield list, by player index.
    ControlledSubtypeBoost(usize),
    ChosenColorCreatureBoost,
    GarruksUprising,
}

struct Frame {
    state: *const GameState,
    lists: Vec<(SourceKindV1, Rc<[ObjectId]>)>,
    #[cfg(feature = "eternal-fixtures")]
    last_creature: Option<(ObjectId, bool)>,
}

thread_local! {
    static FRAME: RefCell<Option<Frame>> = const { RefCell::new(None) };
}

/// Restores the enclosing frame (or none) when a newly opened frame ends,
/// including on unwind. A joined frame restores nothing.
struct Restore(Option<Option<Frame>>);
impl Drop for Restore {
    fn drop(&mut self) {
        if let Some(previous) = self.0.take() {
            let _ = FRAME.try_with(|frame| *frame.borrow_mut() = previous);
        }
    }
}

/// Run `run` while `state` stays borrowed. A frame already open on the same
/// state is joined, so its lists stay shared; a frame on another state is set
/// aside until this one ends.
pub(crate) fn with_frame<T>(state: &GameState, run: impl FnOnce() -> T) -> T {
    let opened = FRAME
        .try_with(|frame| {
            let mut frame = frame.borrow_mut();
            if frame
                .as_ref()
                .is_some_and(|open| std::ptr::eq(open.state, state))
            {
                None
            } else {
                Some(frame.replace(Frame {
                    state: std::ptr::from_ref(state),
                    lists: Vec::new(),
                    #[cfg(feature = "eternal-fixtures")]
                    last_creature: None,
                }))
            }
        })
        .ok()
        .flatten();
    let _restore = Restore(opened);
    run()
}

/// Keyword grants and stat bonuses repeatedly ask about the same recipient.
/// Keep one answer per immutable borrow. Bestow can ask about a different
/// object recursively, so release the frame borrow before computing a miss.
#[cfg(feature = "eternal-fixtures")]
#[inline]
pub(crate) fn is_creature(state: &GameState, id: ObjectId, query: impl FnOnce() -> bool) -> bool {
    let cached = FRAME
        .try_with(|frame| {
            frame
                .borrow()
                .as_ref()
                .filter(|open| std::ptr::eq(open.state, state))
                .map(|open| open.last_creature)
        })
        .ok()
        .flatten();
    let Some(last) = cached else {
        return query();
    };
    if let Some((_, answer)) = last.filter(|(object, _)| *object == id) {
        return answer;
    }
    let answer = query();
    let _ = FRAME.try_with(|frame| {
        if let Some(open) = frame
            .borrow_mut()
            .as_mut()
            .filter(|open| std::ptr::eq(open.state, state))
        {
            open.last_creature = Some((id, answer));
        }
    });
    answer
}

/// What one thread's source queries cost, counted for tests only.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ScanTallyV1 {
    /// Lists collected inside a frame, each with one scan of every object.
    pub(crate) collected: u32,
    /// Queries with no frame open on their state, each its own full scan.
    pub(crate) unframed: u32,
}

#[cfg(test)]
thread_local! {
    static TALLY: std::cell::Cell<ScanTallyV1> =
        const { std::cell::Cell::new(ScanTallyV1 { collected: 0, unframed: 0 }) };
}

/// `run`'s result and the source queries it made on this thread.
#[cfg(test)]
pub(crate) fn tallied<T>(run: impl FnOnce() -> T) -> (T, ScanTallyV1) {
    let before = TALLY.replace(ScanTallyV1::default());
    let result = run();
    (result, TALLY.replace(before))
}

#[cfg(test)]
fn tally(count: impl FnOnce(&mut ScanTallyV1)) {
    let mut now = TALLY.get();
    count(&mut now);
    TALLY.set(now);
}

/// The frame's list of `kind` for `state`, collecting it on first use, or
/// `None` when no frame is open on this state. No borrow of the frame is held
/// while `collect` runs.
pub(crate) fn sources(
    state: &GameState,
    kind: SourceKindV1,
    collect: impl FnOnce() -> Vec<ObjectId>,
) -> Option<Rc<[ObjectId]>> {
    // `Arena::iter` names an object by its index as u32, so beyond that range
    // a listed id could name a different object; such states keep the scan.
    if u32::try_from(state.objects.len()).is_err() {
        return None;
    }
    let recorded = FRAME
        .try_with(|frame| {
            frame
                .borrow()
                .as_ref()
                .filter(|open| std::ptr::eq(open.state, state))
                .map(|open| {
                    open.lists
                        .iter()
                        .find(|(recorded, _)| *recorded == kind)
                        .map(|(_, list)| Rc::clone(list))
                })
        })
        .ok()
        .flatten();
    #[cfg(test)]
    if recorded.is_none() {
        tally(|now| now.unframed += 1);
    }
    let recorded = recorded?;
    if recorded.is_some() {
        return recorded;
    }
    #[cfg(test)]
    tally(|now| now.collected += 1);
    let list: Rc<[ObjectId]> = collect().into();
    let _ = FRAME.try_with(|frame| {
        if let Some(open) = frame
            .borrow_mut()
            .as_mut()
            .filter(|open| std::ptr::eq(open.state, state))
        {
            if !open.lists.iter().any(|(recorded, _)| *recorded == kind) {
                open.lists.push((kind, Rc::clone(&list)));
            }
        }
    });
    Some(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_def::{card_id_by_name, CARD_DEFS};

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn creature_queries_follow_the_borrow_even_for_nested_states_and_bestow() {
        use crate::card_def::CardType::{Creature, Land};
        use crate::engine::object_has_type;
        use crate::ids::PlayerId;
        use crate::policy_observation_v6::tests::{put, ready_state};
        use crate::state::{FaceDownV1, ObjectLinkV4, Zone};

        let mut state = ready_state();
        let owner = PlayerId::P0;
        let land = put(&mut state, owner, "Island", Zone::Battlefield);
        let aura = put(&mut state, owner, "Springheart Nantuko", Zone::Battlefield);
        let mut other = state.clone();
        // A disguised land is a creature despite its printed face. Checking
        // bestow on it asks about that host inside the Aura's type query.
        other.objects.get_mut(land).v4.face_down_v1 = Some(FaceDownV1 {
            disguised: true,
            lookers: 1,
            hidden_by: None,
            hidden_by_source: None,
        });
        other.objects.get_mut(land).attachments.push(aura);
        other.objects.get_mut(aura).v4.attached_to = Some(ObjectLinkV4 {
            object: land,
            zone_change_count: 0,
        });
        let query = |world: &GameState| {
            [land, aura, land].map(|id| {
                [
                    object_has_type(world, id, Creature),
                    object_has_type(world, id, Land),
                    object_has_type(world, id, Creature),
                ]
            })
        };
        let ordinary = query(&state);
        let disguised = query(&other);
        assert_eq!(ordinary[0], [false, true, false]);
        assert_eq!(ordinary[1], [true, false, true]);
        assert_eq!(disguised[0], [true, false, true]);
        assert_eq!(disguised[1], [false, false, false]);
        let mut meter = crate::event_history_v1::StepBudgetV1 {
            steps: 7,
            ..Default::default()
        };
        let before = meter;
        crate::step_bound_v1::with_bound_v1(7, || {
            crate::step_bound_v1::validate_with_meter_v1(&state, &mut meter, |world| {
                with_frame(world, || {
                    assert_eq!(query(world), ordinary);
                    assert!(!is_creature(world, land, || panic!("expected a hit")));
                    assert_eq!(query(&other), disguised);
                    with_frame(&other, || assert_eq!(query(&other), disguised));
                    assert!(!is_creature(world, land, || panic!("lost outer answer")));
                    with_frame(world, || assert_eq!(query(world), ordinary));
                });
                Ok(())
            })
            .unwrap();
        });
        assert_eq!(meter, before);
        state.objects.get_mut(land).v4.face_down_v1 = other.objects.get(land).v4.face_down_v1;
        with_frame(&state, || assert!(object_has_type(&state, land, Creature)));
    }

    #[test]
    fn a_frame_lists_a_kind_once_and_only_for_its_own_state() {
        let deck = vec![card_id_by_name("Island").unwrap(); 7];
        let state = GameState::new_from_libraries(
            &deck,
            &deck,
            |id| CARD_DEFS[usize::from(id)].object_name.into(),
            1,
        );
        let other = state.clone();
        let ask = |state: &GameState| sources(state, SourceKindV1::GarruksUprising, Vec::new);
        let (answered, tally) = tallied(|| {
            with_frame(&state, || {
                [ask(&state), ask(&other), ask(&state)].map(|list| list.is_some())
            })
        });
        assert_eq!(answered, [true, false, true]);
        assert_eq!((tally.collected, tally.unframed), (1, 1));
        let (answered, tally) = tallied(|| ask(&state).is_some());
        assert!(!answered);
        assert_eq!((tally.collected, tally.unframed), (0, 1));
    }
}
