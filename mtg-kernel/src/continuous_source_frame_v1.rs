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
//!
//! Most static abilities belong to one named card, and most of those cards
//! are not on the battlefield. A frame therefore also collects, on first use,
//! the names of its permanents, so a search for one card can end at once when
//! [`absent`] says that no permanent has its name.

use crate::card_def::CARD_DEFS;
use crate::ids::ObjectId;
use crate::state::{GameObject, GameState, Zone};
use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourceKindV1 {
    ControlledCreatureGrant,
    ControlledCreatureBoost,
    /// One controller's battlefield list, by player index.
    ControlledSubtypeBoost(usize),
    ChosenColorCreatureBoost,
    GarruksUprising,
    /// Objects of the graveyard-return family in any zone, and every
    /// face-down object, whose definition the list does not read.
    GraveyardReturnFamily,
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

const NAME_WORDS: usize = 8;

/// A framed state (null without a frame), whether its names were collected,
/// and the collected names. Each name sets two bits, so a clear bit proves
/// that no permanent has the name; names that share bits only cost a search.
type NamesV1 = (*const GameState, bool, [u64; NAME_WORDS]);

struct NameCellsV1 {
    state: Cell<*const GameState>,
    collected: Cell<bool>,
    bits: [Cell<u64>; NAME_WORDS],
}

thread_local! {
    static NAMES: NameCellsV1 = const {
        NameCellsV1 {
            state: Cell::new(std::ptr::null()),
            collected: Cell::new(false),
            bits: [const { Cell::new(0) }; NAME_WORDS],
        }
    };
}

/// The two bits of `name`: equal names always have equal bits.
#[inline(always)]
fn name_bits(name: &str) -> [usize; 2] {
    let bytes = name.as_bytes();
    let (head, tail) = match (bytes.first_chunk::<8>(), bytes.last_chunk::<8>()) {
        (Some(head), Some(tail)) => (u64::from_le_bytes(*head), u64::from_le_bytes(*tail)),
        _ => {
            let short = |word: u64, &byte: &u8| (word << 8) | u64::from(byte);
            (bytes.iter().fold(0, short), 0)
        }
    };
    let mixed = (head ^ tail.rotate_left(29) ^ ((bytes.len() as u64) << 56))
        .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    [(mixed >> 55) as usize, (mixed >> 46) as usize & 511]
}

impl NameCellsV1 {
    fn replace(&self, (state, collected, bits): NamesV1) -> NamesV1 {
        #[cfg(test)]
        CHECKED.with_borrow_mut(Vec::clear);
        (
            self.state.replace(state),
            self.collected.replace(collected),
            std::array::from_fn(|word| self.bits[word].replace(bits[word])),
        )
    }

    /// Collects the names of every permanent, by both players' battlefield
    /// lists and by zone, so that a search over either is covered. Only the
    /// definition an object has now counts, as in the searches: a copy has
    /// the copied one. A face-down permanent's definition is never read. With
    /// one, or with damaged data (a list, definition, owner or controller that
    /// points outside its table), every name counts as present, so each search
    /// runs, or stops, as it always did.
    #[cold]
    #[inline(never)]
    fn collect(&self, state: &GameState) {
        let add = |object: &GameObject| {
            if object.v4.face_down_v1.is_some() {
                return None;
            }
            state.players.get(object.owner.index())?;
            state.players.get(object.controller.index())?;
            let def = CARD_DEFS.get(usize::from(object.card_def))?;
            for bit in name_bits(def.name) {
                let word = &self.bits[bit / 64];
                word.set(word.get() | (1 << (bit % 64)));
            }
            Some(())
        };
        let complete = state
            .players
            .iter()
            .flat_map(|player| &player.battlefield)
            .try_for_each(|&id| add(state.objects.try_get(id)?))
            .and_then(|()| {
                state
                    .objects
                    .iter()
                    .filter(|(_, object)| object.zone == Zone::Battlefield)
                    .try_for_each(|(_, object)| add(object))
            });
        if complete.is_none() {
            self.bits.iter().for_each(|word| word.set(u64::MAX));
        }
        self.collected.set(true);
    }
}

/// Whether an open frame on `state` shows that no object in a battlefield
/// list or in the battlefield zone has a definition named `name`. A search of
/// the permanents for that name then finds nothing. False without a frame on
/// `state`, where the search has to run.
#[inline]
pub(crate) fn absent(state: &GameState, name: &str) -> bool {
    NAMES.with(|names| {
        if !std::ptr::eq(names.state.get(), state) {
            return false;
        }
        if !names.collected.get() {
            names.collect(state);
        }
        let absent = name_bits(name)
            .into_iter()
            .any(|bit| names.bits[bit / 64].get() & (1 << (bit % 64)) == 0);
        #[cfg(test)]
        if absent {
            if SEARCH_ALL.get() {
                return false;
            }
            check_absent(state, name);
        }
        absent
    })
}

#[cfg(test)]
thread_local! {
    /// The names whose absence the open frame has already checked.
    static CHECKED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Set while a test wants every search to run, inside frames too.
    static SEARCH_ALL: Cell<bool> = const { Cell::new(false) };
}

/// Test builds compare each "not there" with the full search, once per frame
/// and name.
#[cfg(test)]
fn check_absent(state: &GameState, name: &str) {
    if CHECKED.with_borrow(|checked| checked.iter().any(|known| known == name)) {
        return;
    }
    let named = |id: ObjectId| {
        let object = state.objects.get(id);
        assert!(
            object.v4.face_down_v1.is_none(),
            "a frame skipped {name} beside a face-down permanent"
        );
        CARD_DEFS[usize::from(object.card_def)].name == name
    };
    let listed = state
        .players
        .iter()
        .flat_map(|player| &player.battlefield)
        .any(|&id| named(id));
    let placed = state
        .objects
        .iter()
        .any(|(id, object)| object.zone == Zone::Battlefield && named(id));
    assert!(!listed && !placed, "a frame missed the permanent {name}");
    CHECKED.with_borrow_mut(|checked| checked.push(name.to_owned()));
}

/// Keeps a frame open on a borrowed state until dropped, then restores the
/// enclosing frame (or none), including on unwind. A joined frame restores
/// nothing. Bind it to a local, so that frames end in reverse order.
#[must_use = "the frame ends when this is dropped"]
pub(crate) struct OpenFrame<'a> {
    previous: Option<(Option<Frame>, NamesV1)>,
    state: PhantomData<&'a GameState>,
}
impl Drop for OpenFrame<'_> {
    fn drop(&mut self) {
        if let Some((frame, names)) = self.previous.take() {
            NAMES.with(|cells| cells.replace(names));
            let _ = FRAME.try_with(|open| *open.borrow_mut() = frame);
        }
    }
}

/// Run `run` while `state` stays borrowed, inside [`open_frame`].
pub(crate) fn with_frame<T>(state: &GameState, run: impl FnOnce() -> T) -> T {
    let _frame = open_frame(state);
    run()
}

/// Open a frame for as long as the returned guard keeps `state` borrowed. A
/// frame already open on the same state is joined, so its lists stay shared;
/// a frame on another state is set aside until this one ends.
pub(crate) fn open_frame(state: &GameState) -> OpenFrame<'_> {
    let previous = FRAME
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
        .flatten()
        .map(|frame| {
            let names = (std::ptr::from_ref(state), false, [0; NAME_WORDS]);
            (frame, NAMES.with(|cells| cells.replace(names)))
        });
    OpenFrame {
        previous,
        state: PhantomData,
    }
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
    use crate::card_def::card_id_by_name;
    use crate::ids::PlayerId;
    use crate::policy_observation_v6::tests::{put, ready_state};

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn creature_queries_follow_the_borrow_even_for_nested_states_and_bestow() {
        use crate::card_def::CardType::{Creature, Land};
        use crate::engine::object_has_type;
        use crate::state::{FaceDownV1, ObjectLinkV4};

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

    const NAMED: &str = "Island";
    const OTHER: &str = "Mountain";

    fn framed_absent(state: &GameState, name: &str) -> bool {
        with_frame(state, || absent(state, name))
    }

    #[test]
    fn a_card_is_absent_only_inside_a_frame_and_only_while_it_is_away() {
        let mut state = ready_state();
        let card = put(&mut state, PlayerId::P0, NAMED, Zone::Hand);
        put(&mut state, PlayerId::P1, OTHER, Zone::Battlefield);
        assert!(!absent(&state, NAMED));
        assert!(framed_absent(&state, NAMED));
        assert!(!framed_absent(&state, OTHER));
        // Enters and leaves between two frames on the same state.
        state.players[0].hand.clear();
        state.players[0].battlefield.push(card);
        state.objects.get_mut(card).zone = Zone::Battlefield;
        assert!(!framed_absent(&state, NAMED));
        state.players[0].battlefield.clear();
        state.players[0].graveyard.push(card);
        state.objects.get_mut(card).zone = Zone::Graveyard;
        assert!(framed_absent(&state, NAMED));
        assert!(!absent(&state, NAMED));
    }

    #[test]
    fn a_battlefield_list_and_a_battlefield_zone_each_count() {
        let mut listed = ready_state();
        let card = put(&mut listed, PlayerId::P1, NAMED, Zone::Battlefield);
        listed.objects.get_mut(card).zone = Zone::Graveyard;
        assert!(!framed_absent(&listed, NAMED));
        let mut placed = ready_state();
        put(&mut placed, PlayerId::P1, NAMED, Zone::Battlefield);
        placed.players[1].battlefield.clear();
        assert!(!framed_absent(&placed, NAMED));
        placed.players[0].battlefield.push(ObjectId(u32::MAX));
        // A list pointing outside the table leaves every search to run.
        assert!(!framed_absent(&placed, OTHER));
    }

    #[test]
    fn names_count_by_the_current_definition_shared_or_copied() {
        let mut state = ready_state();
        let card = put(&mut state, PlayerId::P0, NAMED, Zone::Battlefield);
        for (id, def) in CARD_DEFS.iter().enumerate() {
            state.objects.get_mut(card).card_def = u16::try_from(id).unwrap();
            assert!(!framed_absent(&state, def.name), "{}", def.name);
        }
        // A copy replaced the definition; the object's own text did not change.
        state.objects.get_mut(card).card_def = card_id_by_name(OTHER).unwrap();
        assert_eq!(&*state.objects.get(card).name, NAMED);
        assert!(framed_absent(&state, NAMED));
        assert!(!framed_absent(&state, OTHER));
    }

    fn turn_face_down(state: &mut GameState, id: ObjectId) {
        state.objects.get_mut(id).v4.face_down_v1 = Some(crate::state::FaceDownV1 {
            disguised: true,
            lookers: 0,
            hidden_by: None,
            hidden_by_source: None,
        });
    }

    #[test]
    fn a_face_down_permanent_makes_every_search_run() {
        for (zone, listed) in [
            (Zone::Battlefield, true),
            (Zone::Battlefield, false),
            (Zone::Graveyard, true),
        ] {
            let mut state = ready_state();
            put(&mut state, PlayerId::P0, OTHER, Zone::Battlefield);
            let hidden = put(&mut state, PlayerId::P1, NAMED, Zone::Battlefield);
            state.objects.get_mut(hidden).zone = zone;
            if !listed {
                state.players[1].battlefield.clear();
            }
            assert!(framed_absent(&state, "Swamp"));
            turn_face_down(&mut state, hidden);
            // The answers do not depend on which card is hidden.
            for def in [NAMED, OTHER, "Swamp"] {
                state.objects.get_mut(hidden).card_def = card_id_by_name(def).unwrap();
                for name in [NAMED, OTHER, "Swamp"] {
                    assert!(!framed_absent(&state, name));
                }
            }
        }
        // A face-down card elsewhere is no permanent.
        let mut state = ready_state();
        let exiled = put(&mut state, PlayerId::P1, NAMED, Zone::Exile);
        turn_face_down(&mut state, exiled);
        assert!(framed_absent(&state, NAMED));
    }

    #[test]
    fn nested_frames_keep_the_names_of_their_own_states() {
        let mut state = ready_state();
        put(&mut state, PlayerId::P0, NAMED, Zone::Battlefield);
        let mut other = ready_state();
        put(&mut other, PlayerId::P0, OTHER, Zone::Battlefield);
        let ask = |state: &GameState| [NAMED, OTHER].map(|name| absent(state, name));
        with_frame(&state, || {
            assert_eq!(ask(&state), [false, true]);
            assert_eq!(ask(&other), [false, false]);
            with_frame(&other, || {
                assert_eq!(ask(&other), [true, false]);
                assert_eq!(ask(&state), [false, false]);
                with_frame(&state, || assert_eq!(ask(&state), [false, true]));
                assert_eq!(ask(&other), [true, false]);
            });
            assert_eq!(ask(&state), [false, true]);
            // An unwinding frame restores the outer one too.
            let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                with_frame(&other, || assert!(ask(&other)[1], "unwinds"))
            }));
            assert!(unwound.is_err());
            assert_eq!(ask(&state), [false, true]);
        });
        assert_eq!(ask(&state), [false, false]);
    }

    /// A permanent that lost its abilities reads no condition of its own. A
    /// damaged saved state can hold a controller outside the two seats, which
    /// would stop two of the conditions.
    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn a_suppressed_permanent_reads_no_condition_of_its_own() {
        use crate::card_def::Keywords;
        use crate::standard_statics_v1::conditional_self_keywords;
        for (name, keyword) in [
            ("Djeru and Hazoret", Keywords::HASTE),
            ("Essence Channeler", Keywords::FLYING),
            ("Razorkin Needlehead", Keywords::FIRST_STRIKE),
            ("Teething Wurmlet", Keywords::DEATHTOUCH),
            ("Warden of the Inner Sky", Keywords::VIGILANCE),
        ] {
            // Every condition holds.
            let mut state = ready_state();
            let id = put(&mut state, PlayerId::P0, name, Zone::Battlefield);
            for _ in 0..3 {
                put(&mut state, PlayerId::P0, "Mox Pearl", Zone::Battlefield);
            }
            let source = put(&mut state, PlayerId::P1, OTHER, Zone::Battlefield);
            state.players[0].hand.clear();
            state.active_player = PlayerId::P0;
            state.record_life_loss_v1(PlayerId::P0);
            state.objects.get_mut(id).counters.plus1_plus1 = 3;
            let ask = |state: &GameState| {
                let searched = conditional_self_keywords(state, id);
                assert!(with_frame(state, || conditional_self_keywords(state, id)) == searched);
                searched
            };
            assert!(ask(&state).has(keyword), "{name}");
            let source = crate::state::ObjectLinkV4 {
                object: source,
                zone_change_count: state.objects.get(source).zone_change_count,
            };
            state.objects.get_mut(id).v4.creature_upgrade =
                Some(crate::standard_creatures_v1::CreatureUpgradeV1 {
                    suppressed_by: vec![crate::standard_creatures_v1::TidebinderSuppressionV1 {
                        source,
                        timestamp: 8,
                    }],
                    ..Default::default()
                });
            assert!(ask(&state) == Keywords::NONE, "{name}");
            state.objects.get_mut(id).controller = PlayerId(2);
            assert!(ask(&state) == Keywords::NONE, "{name}");
        }
    }

    /// `run`'s result with every search done in full, inside frames too.
    #[cfg(feature = "eternal-fixtures")]
    fn searching_all<T>(run: impl FnOnce() -> T) -> T {
        SEARCH_ALL.set(true);
        let result = run();
        SEARCH_ALL.set(false);
        result
    }

    /// A damaged saved state can hold a permanent of a seat that does not
    /// exist. Jodah's count of legendary creatures then stops at the Ring's
    /// levels, even without a Jodah, so a frame must not leave it out.
    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn a_permanent_outside_the_two_seats_makes_every_search_run() {
        use std::panic::{catch_unwind, AssertUnwindSafe};
        const JODAH: &str = "Jodah, the Unifier";
        let mut state = ready_state();
        state.eternal_v1 = Some(Default::default());
        let djeru = put(
            &mut state,
            PlayerId::P0,
            "Djeru and Hazoret",
            Zone::Battlefield,
        );
        let elves = put(
            &mut state,
            PlayerId::P0,
            "Llanowar Elves",
            Zone::Battlefield,
        );
        // Djeru's power, or `None` if the question stops.
        let ask = |state: &GameState| {
            let power = || {
                catch_unwind(AssertUnwindSafe(|| {
                    crate::engine::checked_effective_pt(state, djeru)
                }))
                .ok()
            };
            let full = searching_all(power);
            assert_eq!(power(), full);
            assert_eq!(with_frame(state, power), full);
            full
        };
        assert!(framed_absent(&state, JODAH));
        assert!(matches!(ask(&state), Some(Ok(_))));
        state.objects.get_mut(elves).owner = PlayerId(2);
        assert!(!framed_absent(&state, JODAH));
        state.objects.get_mut(elves).owner = PlayerId::P0;
        assert!(framed_absent(&state, JODAH));
        state.objects.get_mut(elves).controller = PlayerId(2);
        assert!(!framed_absent(&state, JODAH));
        assert!(ask(&state).is_none());
        // Djeru's own error comes after that count, too.
        state.objects.get_mut(djeru).counters.plus1_plus1 = i32::MAX;
        assert!(ask(&state).is_none());
        state.objects.get_mut(elves).controller = PlayerId::P0;
        assert!(matches!(ask(&state), Some(Err(_))));
    }

    /// Everything the shortened searches feed, for every object.
    #[cfg(feature = "eternal-fixtures")]
    fn layer_answers(state: &GameState) -> Vec<String> {
        use crate::card_def::{CardType, Keywords};
        use crate::engine;
        state
            .objects
            .iter()
            .map(|(id, _)| {
                let types = [
                    CardType::Artifact,
                    CardType::Creature,
                    CardType::Enchantment,
                    CardType::Land,
                    CardType::Planeswalker,
                ]
                .map(|card_type| engine::object_has_type(state, id, card_type));
                let keywords: Vec<bool> = (0..u32::BITS)
                    .map(|bit| engine::has_effective_keyword(state, id, Keywords(1 << bit)))
                    .collect();
                format!(
                    "{types:?} {:?} {} {:?} {keywords:?} {} {} {} {:?} {:?}",
                    engine::effective_subtype_ids(state, id),
                    engine::object_color_mask(state, id),
                    engine::checked_effective_pt(state, id),
                    crate::eternal_vintage_v1::activations_prohibited(state, id),
                    crate::eternal_legacy_e9a_v1::statics::must_attack(state, id),
                    crate::eternal_sideboard_s1g_v1::damps(state, id),
                    engine::available_mana_ability_choices(PlayerId::P0, id, state),
                    engine::available_mana_ability_choices(PlayerId::P1, id, state),
                )
            })
            .collect()
    }

    /// The answers of the full searches, after comparing them with those of
    /// the shortened ones: in frames the asked functions open themselves, and
    /// in one frame around them all.
    #[cfg(feature = "eternal-fixtures")]
    fn compared_answers(state: &GameState, what: &str) -> Vec<String> {
        let full = searching_all(|| layer_answers(state));
        assert_eq!(layer_answers(state), full, "{what}");
        assert_eq!(
            with_frame(state, || layer_answers(state)),
            full,
            "{what}, in one frame"
        );
        full
    }

    /// Each special card, alone and beside the others, gives the same types,
    /// subtypes, colors, power, keywords and mana with shortened searches as
    /// with full ones.
    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn every_shortened_search_answers_the_same_with_and_without_a_frame() {
        let named = [
            "Yavimaya, Cradle of Growth",
            "Urborg, Tomb of Yawgmoth",
            "Mycosynth Lattice",
            "Painter's Servant",
            "Goblin Warchief",
            "Goblin Rabblemaster",
            "Deranged Hermit",
            "Dread of Night",
            "Samut, Hazoret's Champion",
            "Marwyn, the Preserver",
            "Tuktuk Rubblefort",
            "It That Heralds the End",
            "Clarion Conqueror",
            "Karn, the Great Creator",
            "Collector Ouphe",
            "Null Rod",
            "Stony Silence",
            "Cursed Totem",
            "Contamination",
            "Damping Sphere",
            "Gloom",
            "Absolute Law",
            "Jodah, the Unifier",
            "Kaito, Bane of Nightmares",
            "Warleader's Call",
            "Coppercoat Vanguard",
            "Evolving Adaptive",
            "Razorkin Needlehead",
        ];
        let mut board = ready_state();
        for owner in [PlayerId::P0, PlayerId::P1] {
            for name in [
                "Mountain",
                "Ancient Tomb",
                "Llanowar Elves",
                "Mox Pearl",
                "Mother of Runes",
            ] {
                put(&mut board, owner, name, Zone::Battlefield);
            }
        }
        let recipients = board.objects.len();
        let plain = compared_answers(&board, "no special card");
        let away = |name| with_frame(&board, || absent(&board, name));
        assert!(away("Null Rod"));
        assert!(!searching_all(|| away("Null Rod")));
        // Also every card of this build whose search these answers skipped.
        let mut cards = with_frame(&board, || {
            layer_answers(&board);
            CHECKED.with_borrow(Vec::clone)
        });
        cards.retain(|name| card_id_by_name(name).is_some());
        assert!(cards.iter().any(|name| name == "Null Rod"), "{cards:?}");
        cards.extend(named.map(String::from));
        cards.sort();
        cards.dedup();
        let mut crowded = board.clone();
        let mut changing = Vec::new();
        for name in &cards {
            for owner in [PlayerId::P0, PlayerId::P1] {
                let mut state = board.clone();
                put(&mut state, owner, name, Zone::Battlefield);
                let answers = compared_answers(&state, name);
                if answers[..recipients] != plain[..] {
                    changing.push(name.as_str());
                }
            }
            put(&mut crowded, PlayerId::P0, name, Zone::Battlefield);
        }
        compared_answers(&crowded, "every special card");
        for hidden in ["Mycosynth Lattice", "Goblin Warchief", "Mountain"] {
            let mut state = crowded.clone();
            let id = put(&mut state, PlayerId::P1, hidden, Zone::Battlefield);
            turn_face_down(&mut state, id);
            compared_answers(&state, &format!("face-down {hidden}"));
        }
        // The board is not a vacuous witness: these change other permanents.
        for name in [
            "Yavimaya, Cradle of Growth",
            "Urborg, Tomb of Yawgmoth",
            "Mycosynth Lattice",
            "Samut, Hazoret's Champion",
            "Coppercoat Vanguard",
            "Null Rod",
        ] {
            assert!(changing.contains(&name), "{name} changed nothing");
        }
    }
}
