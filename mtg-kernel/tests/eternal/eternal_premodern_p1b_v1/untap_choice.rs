//! "Untap up to three lands" offers what is a land now (#1827): the land side
//! of a double-faced card, but no former land and no face-down card.

use super::*;
use mtg_kernel::effect::{
    EffectFrame, EffectObjectBinding, EffectTargetCandidate, EffectTargetSelectionPurpose,
    PendingEffectChoice,
};
use mtg_kernel::engine::UnsupportedMechanic;

fn turn_of(player: PlayerId) -> GameState {
    let mut state = islands();
    state.active_player = player;
    state.priority_player = player;
    state
}

fn is_land(state: &GameState, object: ObjectId) -> bool {
    engine::object_has_type(state, object, CardType::Land)
}

/// `player` plays the land on the back of `name` and doesn't pay the 3 life,
/// so it enters tapped.
fn play_tapped_side(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let card = put(state, player, name, Zone::Hand);
    next(state);
    act(state, Action::PlayLand(card));
    assert!(matches!(
        next(state),
        Decision::ChooseEffectOption { player: chooser, source, .. }
            if chooser == player && source == card
    ));
    act(state, Action::ChooseEffectOption(0));
    next(state);
    let live = state.objects.get(card);
    assert_eq!((live.v4.face_index, live.tapped), (1, true));
    assert!(is_land(state, card));
    card
}

/// `player` taps a Dryad Arbor for mana, and Oko makes it an Elk creature.
fn tapped_elk(state: &mut GameState, player: PlayerId) -> ObjectId {
    let arbor = put(state, player, "Dryad Arbor", Zone::Battlefield);
    next(state);
    act(state, Action::ActivateManaAbility(arbor));
    let oko = put(state, player, "Oko, Thief of Crowns", Zone::Hand);
    pool(state, player, &[ManaColor::U], 1);
    cast(state, oko, &[]);
    settled(state);
    activate(state, oko, 1, &[Target::Object(arbor)]);
    settled(state);
    assert!(is_creature(state, arbor) && !is_land(state, arbor));
    assert!(state.objects.get(arbor).tapped);
    arbor
}

/// `player` taps a Dryad Arbor for mana, and Swift Reconfiguration makes it a
/// Vehicle artifact.
fn tapped_vehicle(state: &mut GameState, player: PlayerId) -> ObjectId {
    let arbor = put(state, player, "Dryad Arbor", Zone::Battlefield);
    next(state);
    act(state, Action::ActivateManaAbility(arbor));
    let aura = put(state, player, "Swift Reconfiguration", Zone::Hand);
    pool(state, player, &[ManaColor::W], 0);
    cast(state, aura, &[Target::Object(arbor)]);
    settled(state);
    assert!(engine::object_has_type(state, arbor, CardType::Artifact));
    assert!(!is_creature(state, arbor) && !is_land(state, arbor));
    assert!(state.objects.get(arbor).tapped);
    arbor
}

/// Frantic Search in `caster`'s hand and three Islands to pay for it.
fn search_and_islands(state: &mut GameState, caster: PlayerId) -> (ObjectId, [ObjectId; 3]) {
    let search = put(state, caster, "Frantic Search", Zone::Hand);
    let islands = [(); 3].map(|()| put(state, caster, "Island", Zone::Battlefield));
    (search, islands)
}

/// Pays for `search` with `islands` and casts it.
fn cast_search(state: &mut GameState, search: ObjectId, islands: &[ObjectId]) {
    next(state);
    for &island in islands {
        act(state, Action::ActivateManaAbility(island));
    }
    cast(state, search, &[]);
}

fn objects(targets: &[Target]) -> Vec<ObjectId> {
    targets
        .iter()
        .map(|target| match target {
            Target::Object(object) => *object,
            other => panic!("not a permanent: {other:?}"),
        })
        .collect()
}

/// The permanents that `search` offers `caster` to untap, in their order.
fn offered(state: &mut GameState, caster: PlayerId, search: ObjectId) -> Vec<ObjectId> {
    match settle(state) {
        Some(Decision::ChooseEffectTargets {
            player,
            source,
            selected_count: 0,
            legal_targets,
            can_finish: true,
            ..
        }) => {
            assert_eq!((player, source), (caster, search));
            objects(&legal_targets)
        }
        other => panic!("expected the untap choice, got {other:?}"),
    }
}

/// Untaps `picks`, ends the choice if more could be picked, and resolves the
/// rest of Frantic Search.
fn untap(state: &mut GameState, picks: &[ObjectId]) {
    for &land in picks {
        act(state, Action::ChooseEffectTarget(Target::Object(land)));
    }
    settle_with(state, |_, decision| first_answer(decision));
}

/// Resolves Frantic Search, which must not ask for lands.
fn no_untap_choice(state: &mut GameState) {
    settle_with(state, |_, decision| match decision {
        Decision::Discard { .. } => first_answer(decision),
        other => panic!("unexpected choice: {other:?}"),
    });
}

fn tapped<const N: usize>(state: &GameState, permanents: [ObjectId; N]) -> [bool; N] {
    permanents.map(|object| state.objects.get(object).tapped)
}

fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// Plays on in the game and in a saved and loaded copy, which must agree.
fn replay(state: &GameState, play: impl Fn(&mut GameState)) -> GameState {
    let mut live = state.clone();
    let mut loaded = reload(state);
    play(&mut live);
    play(&mut loaded);
    assert_eq!(live, loaded);
    assert_eq!(live.state_hash(), loaded.state_hash());
    live
}

/// Witch-Blessed Meadow and Soporific Springs, yours or the opponent's.
#[test]
fn issue1827_a_tapped_land_side_is_offered_and_untaps() {
    for caster in [P0, P1] {
        for owner in [caster, caster.opponent()] {
            for name in ["Witch Enchanter", "Sink into Stupor"] {
                let mut state = turn_of(owner);
                let side = play_tapped_side(&mut state, owner, name);
                if owner != caster {
                    run_until(
                        &mut state,
                        |state| state.active_player == caster && state.step == Step::Main1,
                        |_, _| None,
                    );
                }
                let (search, [a, b, c]) = search_and_islands(&mut state, caster);
                cast_search(&mut state, search, &[a, b, c]);
                assert_eq!(
                    offered(&mut state, caster, search),
                    [side, a, b, c],
                    "{name} of {owner:?}, Frantic Search by {caster:?}"
                );
                let done = replay(&state, |state| untap(state, &[side, a]));
                assert_eq!(tapped(&done, [side, a, b, c]), [false, false, true, true]);
                assert_eq!(zone(&done, search), Zone::Graveyard);
            }
        }
    }
}

/// Witch Enchanter itself is a creature. The ordinary lands beside it, one of
/// them the opponent's, keep their order.
#[test]
fn issue1827_the_creature_side_is_not_offered_and_ordinary_lands_keep_their_order() {
    for caster in [P0, P1] {
        let mut state = turn_of(caster);
        let theirs = put(&mut state, caster.opponent(), "Forest", Zone::Battlefield);
        let witch = put(&mut state, caster, "Witch Enchanter", Zone::Battlefield);
        run_until(
            &mut state,
            |state| state.step == Step::DeclareAttackers,
            |_, _| None,
        );
        act(&mut state, Action::DeclareAttackers(vec![witch]));
        run_until(
            &mut state,
            |state| state.step == Step::Main2 && state.priority_player == caster,
            |_, _| None,
        );
        assert!(state.objects.get(witch).tapped && !is_land(&state, witch));

        let (search, [a, b, c]) = search_and_islands(&mut state, caster);
        cast_search(&mut state, search, &[a, b, c]);
        // The opponent taps their Forest in response.
        act(&mut state, Action::Pass);
        act(&mut state, Action::ActivateManaAbility(theirs));
        assert_eq!(offered(&mut state, caster, search), [theirs, a, b, c]);
        let done = replay(&state, |state| untap(state, &[c, theirs]));
        assert_eq!(
            tapped(&done, [witch, theirs, a, b, c]),
            [true, false, true, true, false]
        );
    }
}

/// Dryad Arbor stops being a land under Oko's ability and under Swift
/// Reconfiguration.
#[test]
fn issue1827_a_former_land_is_not_offered() {
    for caster in [P0, P1] {
        for change in [tapped_elk, tapped_vehicle] {
            let mut state = turn_of(caster);
            let former = change(&mut state, caster);
            let (search, [a, b, c]) = search_and_islands(&mut state, caster);
            cast_search(&mut state, search, &[a, b, c]);
            assert_eq!(offered(&mut state, caster, search), [a, b, c]);
            let done = replay(&state, |state| untap(state, &[a, b, c]));
            assert_eq!(
                tapped(&done, [former, a, b, c]),
                [true, false, false, false]
            );
        }
    }
}

#[test]
fn issue1827_a_land_side_can_be_the_only_choice() {
    for caster in [P0, P1] {
        let mut state = turn_of(caster);
        let side = play_tapped_side(&mut state, caster, "Witch Enchanter");
        let search = put(&mut state, caster, "Frantic Search", Zone::Hand);
        pool(&mut state, caster, &[ManaColor::U], 2);
        cast(&mut state, search, &[]);
        assert_eq!(offered(&mut state, caster, search), [side]);
        let done = replay(&state, |state| untap(state, &[side]));
        assert_eq!(tapped(&done, [side]), [false]);
        assert_eq!(zone(&done, search), Zone::Graveyard);
    }
}

/// With an untapped Island there is nothing to untap, also beside a tapped
/// Elk that was a land.
#[test]
fn issue1827_without_a_tapped_land_nothing_is_asked() {
    for caster in [P0, P1] {
        for elk in [false, true] {
            let mut state = turn_of(caster);
            let former = elk.then(|| tapped_elk(&mut state, caster));
            let search = put(&mut state, caster, "Frantic Search", Zone::Hand);
            pool(&mut state, caster, &[ManaColor::U], 2);
            cast(&mut state, search, &[]);
            next(&mut state);
            put(&mut state, caster, "Island", Zone::Battlefield);
            let done = replay(&state, no_untap_choice);
            assert_eq!(zone(&done, search), Zone::Graveyard);
            assert!(former.is_none_or(|former| done.objects.get(former).tapped));
        }
    }
}

/// Abhorrent Oculus manifests `hidden` for `owner`, who attacks with it. Then
/// `caster` casts Frantic Search. Returns the manifested card, the spell and
/// the Islands that paid for it.
fn beside_a_tapped_manifest(
    owner: PlayerId,
    caster: PlayerId,
    hidden: &str,
) -> (GameState, ObjectId, ObjectId, [ObjectId; 3]) {
    let mut state = turn_of(owner);
    state.public_shroud_v1 = true;
    put(&mut state, owner, "Abhorrent Oculus", Zone::Battlefield);
    let card = put(&mut state, owner, hidden, Zone::Library);
    let (search, islands) = search_and_islands(&mut state, caster);
    run_until(
        &mut state,
        |state| {
            zone(state, card) == Zone::Battlefield
                && state.active_player == owner
                && state.step == Step::DeclareAttackers
        },
        |_, decision| match decision {
            Decision::ChooseEffectTargets {
                player,
                legal_targets,
                ..
            } if *player == owner && legal_targets.contains(&Target::Object(card)) => {
                Some(Action::ChooseEffectTarget(Target::Object(card)))
            }
            _ => None,
        },
    );
    act(&mut state, Action::DeclareAttackers(vec![card]));
    run_until(
        &mut state,
        |state| state.step == Step::Main2 && state.priority_player == caster,
        |_, _| None,
    );
    let live = state.objects.get(card);
    assert!(live.tapped && live.v4.face_down_v1.is_some());
    cast_search(&mut state, search, &islands);
    (state, card, search, islands)
}

/// A manifested Island is a face-down creature. If it were offered, the other
/// player would learn that it is a land. So the choice, and all that the other
/// player sees, is the same as with a manifested Llanowar Elves.
#[test]
fn issue1827_a_manifested_land_is_not_offered_and_stays_hidden() {
    use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
    use mtg_kernel::rl::observe_policy_v5;

    let view = |state: &GameState, viewer: PlayerId| {
        observe_policy_v5(state, &PolicySurfaceV5::new(), viewer, 0, 0, 0, 1).unwrap()
    };
    for owner in [P0, P1] {
        for caster in [owner, owner.opponent()] {
            let mut seen = Vec::new();
            for hidden in ["Island", "Llanowar Elves"] {
                let (mut state, card, search, islands) =
                    beside_a_tapped_manifest(owner, caster, hidden);
                assert_eq!(
                    offered(&mut state, caster, search),
                    islands,
                    "{hidden} of {owner:?}, Frantic Search by {caster:?}"
                );
                let known = view(&state, owner).known_face_down_cards;
                assert_eq!(known.len(), 1);
                assert_eq!(known[0].card_db_id, id(hidden));
                let other = view(&state, owner.opponent());
                assert!(other.known_face_down_cards.is_empty());
                seen.push((next(&mut state), other));

                let done = replay(&state, |state| untap(state, &islands));
                assert_eq!(tapped(&done, islands), [false; 3]);
                assert!(done.objects.get(card).tapped);
                assert!(done.objects.get(card).v4.face_down_v1.is_some());
            }
            assert_eq!(seen[0], seen[1]);
        }
    }
}

/// The game goes on in the same way from the open choice and after one land
/// is picked: played on or loaded, and answered at once or after the game has
/// asked again.
#[test]
fn issue1827_the_choice_can_be_saved_and_answered_at_each_pick() {
    let ways = [(false, false), (false, true), (true, false), (true, true)];
    let branch = |state: &GameState, (loaded, asked_again): (bool, bool)| {
        let mut game = if loaded { reload(state) } else { state.clone() };
        if asked_again {
            next(&mut game);
        }
        game
    };
    for caster in [P0, P1] {
        let mut state = turn_of(caster);
        let side = play_tapped_side(&mut state, caster, "Witch Enchanter");
        let (search, [a, b, c]) = search_and_islands(&mut state, caster);
        cast_search(&mut state, search, &[a, b, c]);
        assert_eq!(offered(&mut state, caster, search), [side, a, b, c]);

        let mut ends = Vec::new();
        for first in ways {
            let mut game = branch(&state, first);
            engine::step(&mut game, Action::ChooseEffectTarget(Target::Object(side))).unwrap();
            match next(&mut game) {
                Decision::ChooseEffectTargets {
                    selected_count: 1,
                    legal_targets,
                    ..
                } => assert_eq!(objects(&legal_targets), [a, b, c]),
                other => panic!("expected the second pick, got {other:?}"),
            }
            // A pick alone untaps nothing.
            assert_eq!(tapped(&game, [side, a, b, c]), [true; 4]);
            for second in ways {
                let mut game = branch(&game, second);
                engine::step(&mut game, Action::ChooseEffectTarget(Target::Object(b))).unwrap();
                untap(&mut game, &[]);
                assert_eq!(tapped(&game, [side, a, b, c]), [false, true, false, true]);
                ends.push(game);
            }
        }
        assert!(ends.iter().all(|end| *end == ends[0]));
    }
}

fn bindings(state: &GameState, permanents: &[ObjectId]) -> Vec<EffectObjectBinding> {
    permanents
        .iter()
        .map(|&object| EffectObjectBinding {
            object,
            expected_zone: Zone::Battlefield,
            expected_zone_change_count: state.objects.get(object).zone_change_count,
        })
        .collect()
}

/// Models a save of an older version: the open choice of `state`, but with
/// `lands` as the list it was asked with. What is picked already stays picked.
fn older_save(state: &GameState, lands: &[ObjectId]) -> GameState {
    let bindings = bindings(state, lands);
    let mut older = state.clone();
    let pending = older.engine.pending_effect.as_mut().unwrap();
    let Some(PendingEffectChoice::SelectTargets {
        selected,
        legal,
        purpose:
            EffectTargetSelectionPurpose::UntapLands {
                original_candidates,
                ..
            },
        ..
    }) = pending.choice.as_mut()
    else {
        panic!("not at the untap choice");
    };
    *legal = bindings
        .iter()
        .map(|&binding| EffectTargetCandidate {
            target: Target::Object(binding.object),
            expected_object: Some(binding),
        })
        .filter(|candidate| !selected.contains(candidate))
        .collect();
    *original_candidates = bindings;
    reload(&older)
}

/// What the land list of an older save lacks or has too much.
#[derive(Debug, Clone, Copy, PartialEq)]
enum OlderList {
    LacksTheLandSide,
    HasAnElk,
    /// Both, so the number of options is the same.
    HasAnElkInstead,
}

/// An older save with another list stops before its answer counts, and nothing
/// untaps. With the same list it plays on. These saves are modeled, not made
/// by an older version.
#[test]
fn issue1827_an_older_save_plays_on_only_with_the_same_lands() {
    for caster in [P0, P1] {
        for older in [
            OlderList::LacksTheLandSide,
            OlderList::HasAnElk,
            OlderList::HasAnElkInstead,
        ] {
            let mut state = turn_of(caster);
            let side = (older != OlderList::HasAnElk)
                .then(|| play_tapped_side(&mut state, caster, "Witch Enchanter"));
            let elk =
                (older != OlderList::LacksTheLandSide).then(|| tapped_elk(&mut state, caster));
            let (search, islands) = search_and_islands(&mut state, caster);
            let [a, b, c] = islands;
            cast_search(&mut state, search, &islands);
            let now = offered(&mut state, caster, search);
            let then: Vec<ObjectId> = elk.into_iter().chain(islands).collect();
            let all: Vec<ObjectId> = side.into_iter().chain(then.iter().copied()).collect();
            let all_tapped =
                |state: &GameState| all.iter().all(|&land| state.objects.get(land).tapped);

            for picked in [false, true] {
                if picked {
                    act(&mut state, Action::ChooseEffectTarget(Target::Object(a)));
                    next(&mut state);
                }
                let mut same = older_save(&state, &now);
                assert_eq!(same, state);
                untap(&mut same, &[a, b][usize::from(picked)..]);
                assert_eq!(tapped(&same, [a, b, c]), [false, false, true]);

                let mut answered = older_save(&state, &then);
                let answer = Action::ChooseEffectTarget(Target::Object(b));
                assert!(
                    engine::step(&mut answered, answer).is_err(),
                    "{older:?}, one picked before: {picked}"
                );
                assert!(all_tapped(&answered));

                let mut asked = older_save(&state, &then);
                assert_eq!(
                    engine::advance_until_decision(&mut asked),
                    Decision::Halted {
                        mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                        source: search,
                    }
                );
                assert!(all_tapped(&asked));
            }
        }
    }
}

/// Chandra taps a Dryad Arbor of `player` and puts a stun counter on it.
fn stunned_arbor(state: &mut GameState, player: PlayerId) -> ObjectId {
    let arbor = put(state, player, "Dryad Arbor", Zone::Battlefield);
    let chandra = put(state, player, "Chandra, Chill of Compliance", Zone::Hand);
    pool(state, player, &[ManaColor::U, ManaColor::U], 1);
    cast(state, chandra, &[]);
    settled(state);
    assert!(activatable(state, chandra, 2));
    act(state, Action::ActivateAbility(chandra, 2));
    settle_with(state, |_, decision| match decision {
        // X is 1.
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(arbor)),
        other => panic!("unexpected choice: {other:?}"),
    });
    assert!(is_land(state, arbor) && state.objects.get(arbor).tapped);
    assert_eq!(state.objects.get(arbor).counters.stun, 1);
    arbor
}

/// Picks `picks` and ends the choice. The game notes the answer. The lands
/// untap only on the way to the next decision, so a game can be saved here.
fn answer(state: &mut GameState, picks: &[ObjectId]) {
    for &land in picks {
        act(state, Action::ChooseEffectTarget(Target::Object(land)));
    }
    act(state, Action::FinishEffectSelection);
    // The model of an older save changes nothing but the noted lands.
    assert_eq!(older_answer(state, picks), *state);
}

/// Models a save of an older version: the noted answer of `state`, but with
/// `lands` as the picked lands.
fn older_answer(state: &GameState, lands: &[ObjectId]) -> GameState {
    let mut older = state.clone();
    let pending = older.engine.pending_effect.as_mut().unwrap();
    let Some(EffectFrame::UntapObjectsBatch { objects, .. }) = pending.frames.last_mut() else {
        panic!("no noted answer");
    };
    *objects = bindings(state, lands);
    reload(&older)
}

/// An older answer can hold a former land beside a real one. The game stops
/// with the existing error and changes nothing else, whichever was picked
/// first. A stun counter on the real land stays too. These saves are modeled.
/// The same answer without the Elk is a real save: it untaps the land, or
/// removes its stun counter.
#[test]
fn issue1827_an_older_answer_with_a_former_land_changes_nothing() {
    for caster in [P0, P1] {
        for stunned in [false, true] {
            let mut state = turn_of(caster);
            let elk = tapped_elk(&mut state, caster);
            let arbor = stunned.then(|| stunned_arbor(&mut state, caster));
            let (search, [a, b, c]) = search_and_islands(&mut state, caster);
            cast_search(&mut state, search, &[a, b, c]);
            let lands: Vec<ObjectId> = arbor.into_iter().chain([a, b, c]).collect();
            assert_eq!(offered(&mut state, caster, search), lands);
            let land = lands[0];
            let stun = |state: &GameState| state.objects.get(land).counters.stun;
            answer(&mut state, &[land]);

            let halt = (UnsupportedMechanic::InvalidEffectContinuation, search);
            for picks in [[land, elk], [elk, land]] {
                let older = older_answer(&state, &picks);
                let stopped = replay(&older, |state| {
                    assert_eq!(
                        engine::advance_until_decision(state),
                        Decision::Halted {
                            mechanic: halt.0,
                            source: halt.1,
                        }
                    );
                });
                assert_eq!(tapped(&stopped, [elk, land, a, b, c]), [true; 5]);
                assert_eq!(stun(&stopped), i16::from(stunned));
                // The halt takes the place of the noted answer.
                let mut expected = older;
                expected.engine.pending_effect = None;
                expected.engine.halted = Some(halt);
                assert_eq!(stopped, expected);
            }

            let done = replay(&state, |state| untap(state, &[]));
            assert_eq!(
                tapped(&done, [elk, land, b, c]),
                [true, stunned, true, true]
            );
            assert_eq!(stun(&done), 0);
            assert_eq!(zone(&done, search), Zone::Graveyard);
        }
    }
}

/// Two picked Islands untap and nothing else changes, compared with the same
/// game without a pick (modeled). No event tells in which order they untap.
#[test]
fn issue1827_an_ordinary_answer_untaps_just_the_picked_lands() {
    for caster in [P0, P1] {
        for picks in [[0, 2], [2, 0]] {
            let mut state = turn_of(caster);
            let (search, islands) = search_and_islands(&mut state, caster);
            cast_search(&mut state, search, &islands);
            assert_eq!(offered(&mut state, caster, search), islands);
            let picks = picks.map(|pick| islands[pick]);
            answer(&mut state, &picks);
            assert_eq!(tapped(&state, islands), [true; 3]);

            let mut expected = older_answer(&state, &[]);
            untap(&mut expected, &[]);
            assert_eq!(tapped(&expected, islands), [true; 3]);
            assert_eq!(zone(&expected, search), Zone::Graveyard);
            for land in picks {
                expected.objects.get_mut(land).tapped = false;
            }
            let done = replay(&state, |state| untap(state, &[]));
            assert_eq!(done, expected);
        }
    }
}

/// Only the picked lands are noted, not what else was offered. So this is also
/// the save of an older version that had offered the Elk too, and it plays on.
/// It does so too if an Island that wasn't picked is no longer tapped, which
/// is set by hand.
#[test]
fn issue1827_an_answer_plays_on_when_the_unpicked_options_differ() {
    for caster in [P0, P1] {
        let mut state = turn_of(caster);
        let elk = tapped_elk(&mut state, caster);
        let (search, [a, b, c]) = search_and_islands(&mut state, caster);
        cast_search(&mut state, search, &[a, b, c]);
        assert_eq!(offered(&mut state, caster, search), [a, b, c]);
        answer(&mut state, &[a]);
        for b_tapped in [true, false] {
            state.objects.get_mut(b).tapped = b_tapped;
            let done = replay(&state, |state| untap(state, &[]));
            assert_eq!(tapped(&done, [elk, a, b, c]), [true, false, b_tapped, true]);
            assert_eq!(zone(&done, search), Zone::Graveyard);
        }
    }
}

/// The list an older version asked with: every tapped permanent whose card is
/// a land, in the order of the objects, face down or not.
fn older_list(state: &GameState) -> Vec<ObjectId> {
    state
        .objects
        .iter()
        .filter(|(_, live)| {
            live.zone == Zone::Battlefield
                && live.tapped
                && CARD_DEFS[live.card_def as usize].has_type(CardType::Land)
        })
        .map(|(object, _)| object)
        .collect()
}

/// The open choice `state` with `picks` as what is picked so far, in this
/// order. The other options keep their order.
fn with_picks(state: &GameState, picks: &[ObjectId]) -> GameState {
    let mut state = state.clone();
    let pending = state.engine.pending_effect.as_mut().unwrap();
    let Some(PendingEffectChoice::SelectTargets {
        selected, legal, ..
    }) = pending.choice.as_mut()
    else {
        panic!("not at the untap choice");
    };
    assert!(selected.is_empty());
    for &pick in picks {
        let position = legal
            .iter()
            .position(|candidate| candidate.target == Target::Object(pick))
            .unwrap();
        selected.push(legal.remove(position));
    }
    reload(&state)
}

/// Answers a loaded game directly. It refuses with an error that names no
/// card, and it is unchanged.
fn refuses(older: &GameState, answer: Action) {
    let mut state = reload(older);
    assert_eq!(
        engine::step(&mut state, answer).unwrap_err(),
        "the world is not at the decision its driver issues: advance the driver first"
    );
    assert_eq!(state, *older);
}

/// Asks a loaded game for its next decision. It has to stop, and after that
/// it takes no answer. Returns the stopped game.
fn stopped(older: &GameState, search: ObjectId) -> GameState {
    let mut state = reload(older);
    let halt = Decision::Halted {
        mechanic: UnsupportedMechanic::InvalidEffectContinuation,
        source: search,
    };
    assert_eq!(engine::advance_until_decision(&mut state), halt);
    let after = state.clone();
    assert!(engine::step(&mut state, Action::FinishEffectSelection).is_err());
    assert_eq!(engine::advance_until_decision(&mut state), halt);
    assert_eq!(state, after);
    state
}

/// In an older version, a tapped manifested Island was on the list too. Such a
/// save stops at the open choice, after an ordinary pick and after the Island
/// was picked. Nothing but the halt changes: no land untaps and the Island
/// stays face down. These saves are modeled, not made by an older version.
#[test]
fn issue1827_a_modeled_older_choice_with_a_manifested_land_stops() {
    for owner in [P0, P1] {
        for caster in [owner, owner.opponent()] {
            let (mut open, card, search, islands) =
                beside_a_tapped_manifest(owner, caster, "Island");
            assert_eq!(offered(&mut open, caster, search), islands);
            let [a, b, c] = islands;
            let listed = older_list(&open);
            assert_eq!(listed, [card, a, b, c]);

            // The model of a pick is just what the game itself keeps of it.
            let mut one = open.clone();
            act(&mut one, Action::ChooseEffectTarget(Target::Object(a)));
            assert_eq!(with_picks(&open, &[a]), one);

            let older = older_save(&open, &listed);
            for picks in [vec![], vec![a], vec![card], vec![a, card], vec![card, a]] {
                let older = with_picks(&older, &picks);
                refuses(&older, Action::ChooseEffectTarget(Target::Object(b)));
                refuses(&older, Action::FinishEffectSelection);
                if !picks.contains(&card) {
                    refuses(&older, Action::ChooseEffectTarget(Target::Object(card)));
                }

                let stopped = stopped(&older, search);
                assert_eq!(tapped(&stopped, [card, a, b, c]), [true; 4]);
                assert!(stopped.objects.get(card).v4.face_down_v1.is_some());
                let mut expected = older;
                expected.engine.halted =
                    Some((UnsupportedMechanic::InvalidEffectContinuation, search));
                assert_eq!(stopped, expected);
            }
        }
    }
}

/// The same after the player finished with the manifested Island among the
/// picks, before anything untaps. An ordinary land that was picked before or
/// after it stays tapped too. These saves are modeled.
#[test]
fn issue1827_a_modeled_older_answer_with_a_manifested_land_stops() {
    for owner in [P0, P1] {
        for caster in [owner, owner.opponent()] {
            let (mut state, card, search, islands) =
                beside_a_tapped_manifest(owner, caster, "Island");
            assert_eq!(offered(&mut state, caster, search), islands);
            let [a, b, c] = islands;
            answer(&mut state, &[a]);
            for picks in [vec![card], vec![a, card], vec![card, a]] {
                let older = older_answer(&state, &picks);
                // No question is open, so nothing can be answered here.
                refuses(&older, Action::FinishEffectSelection);

                let stopped = stopped(&older, search);
                assert_eq!(tapped(&stopped, [card, a, b, c]), [true; 4]);
                assert!(stopped.objects.get(card).v4.face_down_v1.is_some());
                // The halt takes the place of the noted answer.
                let mut expected = older;
                expected.engine.pending_effect = None;
                expected.engine.halted =
                    Some((UnsupportedMechanic::InvalidEffectContinuation, search));
                assert_eq!(stopped, expected);
            }
        }
    }
}

/// What the players see of these stopped games. Both older games are modeled
/// with the face-down card on the list or as the pick. With manifested Llanowar
/// Elves no version ever made such a game: they are here because the player who
/// doesn't know the card has to see the same.
///
/// - At the open choice no view can be built, before the stop or after it. The
///   error names no card.
/// - After a finished answer, each player's view shows the halt in place of the
///   resolving spell's effect. Nothing else in it changes.
#[test]
fn issue1827_the_views_of_a_stopped_older_game_hide_the_manifested_card() {
    use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
    use mtg_kernel::rl::{observe_policy_v5, EngineDecisionStageV2};

    let view = |state: &GameState, viewer: PlayerId| {
        observe_policy_v5(state, &PolicySurfaceV5::new(), viewer, 0, 0, 0, 1)
    };
    for owner in [P0, P1] {
        for caster in [owner, owner.opponent()] {
            let mut seen = Vec::new();
            for hidden in ["Island", "Llanowar Elves"] {
                let (mut open, card, search, islands) =
                    beside_a_tapped_manifest(owner, caster, hidden);
                assert_eq!(offered(&mut open, caster, search), islands);
                let [a, b, c] = islands;

                let choice = older_save(&open, &[card, a, b, c]);
                let stopped_choice = stopped(&choice, search);
                for viewer in [P0, P1] {
                    for game in [&choice, &stopped_choice] {
                        assert_eq!(
                            view(game, viewer).unwrap_err().0,
                            "land-untap original candidate set changed"
                        );
                    }
                }

                answer(&mut open, &[a]);
                let finished = older_answer(&open, &[card]);
                let stopped_answer = stopped(&finished, search);
                for viewer in [P0, P1] {
                    let mut expected = view(&finished, viewer).unwrap();
                    let found = view(&stopped_answer, viewer).unwrap();
                    let context = &mut expected.projection.surface.engine_context;
                    assert!(context.pending_effect.take().is_some());
                    context.current_stage = EngineDecisionStageV2::Halted;
                    expected.visible_projection_hash = found.visible_projection_hash;
                    assert_eq!(found, expected, "{hidden} of {owner:?} for {viewer:?}");
                }
                let known = view(&stopped_answer, owner).unwrap().known_face_down_cards;
                assert_eq!(known.len(), 1);
                assert_eq!(known[0].card_db_id, id(hidden));
                let other = view(&stopped_answer, owner.opponent()).unwrap();
                assert!(other.known_face_down_cards.is_empty());
                seen.push(other);
            }
            assert_eq!(seen[0], seen[1]);
        }
    }
}

/// Manifested Llanowar Elves were never on the list. So the modeled older save
/// is the same as a new one, and it plays on: answered directly or after the
/// game asks again, at the open choice and after a pick.
#[test]
fn issue1827_a_modeled_older_choice_with_a_manifested_creature_plays_on() {
    for owner in [P0, P1] {
        for caster in [owner, owner.opponent()] {
            let (mut open, card, search, islands) =
                beside_a_tapped_manifest(owner, caster, "Llanowar Elves");
            assert_eq!(offered(&mut open, caster, search), islands);
            let [a, b, c] = islands;
            let listed = older_list(&open);
            assert_eq!(listed, islands);
            let older = older_save(&open, &listed);
            assert_eq!(older, open);

            let mut ends = Vec::new();
            for picks in [vec![], vec![a]] {
                for asked_again in [false, true] {
                    let mut game = with_picks(&older, &picks);
                    let answers = if picks.is_empty() {
                        vec![
                            Action::ChooseEffectTarget(Target::Object(a)),
                            Action::FinishEffectSelection,
                        ]
                    } else {
                        vec![Action::FinishEffectSelection]
                    };
                    for answer in answers {
                        game = reload(&game);
                        if asked_again {
                            next(&mut game);
                        }
                        engine::step(&mut game, answer).unwrap();
                    }
                    ends.push(replay(&game, |state| untap(state, &[])));
                }
            }
            assert_eq!(tapped(&ends[0], [card, a, b, c]), [true, false, true, true]);
            assert!(ends[0].objects.get(card).v4.face_down_v1.is_some());
            assert_eq!(zone(&ends[0], search), Zone::Graveyard);
            assert!(ends.iter().all(|end| *end == ends[0]));
        }
    }
}

/// A finished answer holds only what was picked. So a save of an older version
/// that had offered the manifested Island, but in which it wasn't picked, is
/// the same as a new one and plays on. From the open choice to the end, the
/// player who doesn't know the card sees the same as with manifested Llanowar
/// Elves.
#[test]
fn issue1827_an_answer_without_the_manifested_land_plays_on_and_hides_it() {
    use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
    use mtg_kernel::rl::observe_policy_v5;

    for owner in [P0, P1] {
        for caster in [owner, owner.opponent()] {
            let view = |state: &GameState| {
                let viewer = owner.opponent();
                let surface = PolicySurfaceV5::new();
                let view = observe_policy_v5(state, &surface, viewer, 0, 0, 0, 1).unwrap();
                assert!(view.known_face_down_cards.is_empty());
                view
            };
            let mut seen = Vec::new();
            for hidden in ["Island", "Llanowar Elves"] {
                let (mut open, card, search, islands) =
                    beside_a_tapped_manifest(owner, caster, hidden);
                assert_eq!(offered(&mut open, caster, search), islands);
                let [a, b, c] = islands;
                let mut picked = open.clone();
                act(&mut picked, Action::ChooseEffectTarget(Target::Object(a)));
                let menus = [next(&mut open), next(&mut picked)];

                let mut finished = open.clone();
                answer(&mut finished, &[a]);
                let done = replay(&finished, |state| untap(state, &[]));
                assert_eq!(tapped(&done, [card, a, b, c]), [true, false, true, true]);
                assert!(done.objects.get(card).v4.face_down_v1.is_some());
                assert_eq!(zone(&done, search), Zone::Graveyard);

                seen.push((menus, [&open, &picked, &finished, &done].map(view)));
            }
            assert_eq!(seen[0], seen[1]);
        }
    }
}
