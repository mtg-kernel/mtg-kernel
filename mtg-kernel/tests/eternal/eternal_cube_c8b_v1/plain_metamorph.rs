//! A returned Phyrexian Metamorph copies a Metamorph that copied nothing, or a
//! permanent that copied nothing as it entered and is a copy since (#1766).
//! Cosmium Kiln gives its controller's creatures +1/+1, so they live.

use super::*;

const METAMORPH: &str = "Phyrexian Metamorph";
const STRIX: &str = "Baleful Strix";

/// `actor`'s main phase with Saheeli and Cosmium Kiln.
fn with_kiln(actor: PlayerId) -> (GameState, ObjectId) {
    let (mut state, saheeli) = with_saheeli(actor);
    let kiln = put(&mut state, actor, "Clay-Fired Bricks", Zone::Battlefield);
    event::propose_and_commit(&mut state, ProposedEvent::transform_in_place(kiln, 1));
    settle_first(&mut state);
    (state, saheeli)
}

/// `actor`'s Metamorph that copied nothing.
fn plain_metamorph(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let plain = put(state, actor, METAMORPH, Zone::Battlefield);
    is_plain(state, actor, plain);
    plain
}

fn is_plain(state: &GameState, actor: PlayerId, metamorph: ObjectId) {
    shows(state, actor, metamorph, METAMORPH);
    assert_eq!(power_toughness(state, metamorph), (1, 1));
}

fn leaves(state: &mut GameState, object: ObjectId) {
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Graveyard));
    settled(state);
    assert_eq!(zone(state, object), Zone::Graveyard);
}

/// Reanimate returns a Metamorph. Its menu has the plain Metamorph and also what
/// that one could have copied. As a copy of the plain one it is a Metamorph too
/// and asks nothing more. The save loads at the menu, after the entry, and when
/// the plain one has left.
#[test]
fn issue1766_returned_metamorph_copies_one_that_copied_nothing() {
    for actor in [P0, P1] {
        let (mut state, _) = with_kiln(actor);
        let plain = plain_metamorph(&mut state, actor);
        let opponent = actor.opponent();
        let stone = put(&mut state, opponent, "Mind Stone", Zone::Battlefield);
        let metamorph = put(&mut state, actor, METAMORPH, Zone::Graveyard);
        let reanimate = put(&mut state, actor, "Reanimate", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::B], 0);
        cast(&mut state, reanimate, &[Target::Object(metamorph)]);
        let legal_targets = match settle(&mut state) {
            Some(Decision::ChooseEffectTargets { legal_targets, .. }) => legal_targets,
            other => panic!("expected what to copy, got {other:?}"),
        };
        for (model, name) in [(plain, METAMORPH), (stone, "Mind Stone")] {
            let model = Target::Object(model);
            assert!(legal_targets.contains(&model), "{name}");
            live_and_reloaded(state.clone(), |state| {
                next(state);
                act(state, Action::ChooseEffectTarget(model));
                settled(state);
                shows(state, actor, metamorph, name);
                live_and_reloaded(state.clone(), |state| {
                    next(state);
                    leaves(state, plain);
                    *state = reload(state);
                    to_next_main(state, actor);
                    shows(state, actor, metamorph, name);
                    if name == METAMORPH {
                        is_plain(state, actor, metamorph);
                    }
                });
            });
        }
    }
}

/// Image, Metamorph (cast or returned), Saheeli's target or Nantuko's token
/// copies the plain Metamorph. A returned Metamorph copies that copy, and
/// another one copies the returned one. The save loads, also when the first two
/// have left.
#[test]
fn issue1766_copies_of_a_plain_metamorph_are_copied_too() {
    for (actor, copier) in [P0, P1]
        .into_iter()
        .flat_map(|actor| COPIERS.map(|copier| (actor, copier)))
    {
        let (mut state, saheeli) = with_kiln(actor);
        let plain = plain_metamorph(&mut state, actor);
        let copy = copy_with(&mut state, actor, saheeli, copier, plain);
        is_plain(&state, actor, copy);
        let returned = metamorph_returns_as(&mut state, actor, copy);
        live_and_reloaded(state, |state| {
            next(state);
            is_plain(state, actor, returned);
            event::propose_and_commit(state, ProposedEvent::zone_change(copy, Zone::Graveyard));
            settled(state);
            leaves(state, plain);
            *state = reload(state);
            next(state);
            let again = metamorph_returns_as(state, actor, returned);
            *state = reload(state);
            to_next_main(state, actor);
            is_plain(state, actor, returned);
            is_plain(state, actor, again);
        });
    }
}

/// The plain Metamorph was Llanowar Elves for a while, through Saheeli until end
/// of turn or through an Aegis that has left. Then a returned Metamorph copies
/// it. The save loads, also when the plain one has left.
#[test]
fn issue1766_load_accepts_a_copy_of_a_plain_metamorph_that_was_a_copy() {
    for (actor, by_saheeli) in [(P0, true), (P0, false), (P1, true), (P1, false)] {
        let (mut state, saheeli) = with_kiln(actor);
        let plain = plain_metamorph(&mut state, actor);
        let owner = if by_saheeli { actor } else { actor.opponent() };
        let elves = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
        if by_saheeli {
            saheeli_copies(&mut state, saheeli, plain, elves);
            to_next_main(&mut state, actor);
        } else {
            let aegis = aegis_exiling(&mut state, actor, elves);
            equip_aegis(&mut state, actor, aegis, plain, elves);
            disenchant_by(&mut state, actor, aegis);
        }
        is_plain(&state, actor, plain);
        let returned = metamorph_returns_as(&mut state, actor, plain);
        live_and_reloaded(state, |state| {
            next(state);
            is_plain(state, actor, returned);
            leaves(state, plain);
            *state = reload(state);
            to_next_main(state, actor);
            is_plain(state, actor, returned);
        });
    }
}

/// `host` copied nothing as it entered. An Aegis makes it the exiled Baleful
/// Strix, and a returned Metamorph copies that. The save loads, also when the
/// Aegis and the host have left, in either order.
fn returned_metamorph_copies_a_strix_that_was(host: &str) {
    for actor in [P0, P1] {
        let (mut state, _) = with_kiln(actor);
        let host = put(&mut state, actor, host, Zone::Battlefield);
        let strix = put(&mut state, actor.opponent(), STRIX, Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, strix);
        equip_aegis(&mut state, actor, aegis, host, strix);
        let returned = metamorph_returns_as(&mut state, actor, host);
        live_and_reloaded(state, |state| {
            next(state);
            shows(state, actor, returned, STRIX);
            for order in [[aegis, host], [host, aegis]] {
                live_and_reloaded(state.clone(), |state| {
                    for object in order {
                        leaves(state, object);
                        *state = reload(state);
                        next(state);
                        shows(state, actor, returned, STRIX);
                    }
                });
            }
        });
    }
}

#[test]
fn issue1766_metamorph_copies_an_aegis_copy_on_an_image_that_copied_nothing() {
    returned_metamorph_copies_a_strix_that_was("Phantasmal Image");
}

#[test]
fn issue1766_metamorph_copies_an_aegis_copy_on_a_spider_man_that_copied_nothing() {
    returned_metamorph_copies_a_strix_that_was("Superior Spider-Man");
}

#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1766_popular_metamorph_copies_an_aegis_copy_on_a_mockingbird_that_copied_nothing() {
    returned_metamorph_copies_a_strix_that_was("Mockingbird");
}
