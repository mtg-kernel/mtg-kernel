//! A permanent that stops being a land has no land types (205.1a, 205.3d).
//! Dress Down takes the abilities of a land that is a creature, but not the
//! land types that effects set or add in layer 4 (613.1, 613.6). Beside a second
//! Dress Down, or once it lost its own ability, it does what it did before #1540.
use super::*;
use mtg_kernel::card_def::{CardType, Subtype};
use mtg_kernel::engine::UnsupportedMechanic;
use mtg_kernel::state::{FaceDownV1, ObjectLinkV4};

#[path = "old_saves.rs"]
mod old_saves;

const OKO: &str = "Oko, Thief of Crowns";
const SEAT: &str = "Seat of the Synod";
const ARBOR: &str = "Dryad Arbor";
const MOON: &str = "Blood Moon";
const MAGUS: &str = "Magus of the Moon";
const HARBINGER: &str = "Harbinger of the Seas";
const SETTERS: [&str; 3] = [MOON, MAGUS, HARBINGER];
const URBORG: &str = "Urborg, Tomb of Yawgmoth";
const YAVIMAYA: &str = "Yavimaya, Cradle of Growth";
const COMPASS: &str = "Navigator's Compass";
const CHARM: &str = "Vision Charm";
const SWIFT: &str = "Swift Reconfiguration";
const TAR_PIT: &str = "Creeping Tar Pit";
const COLONNADE: &str = "Celestial Colonnade";
const LAIR: &str = "Valgavoth's Lair";

/// The land type `setter` sets, with the color of its mana.
fn sets(setter: &str) -> (Subtype, ManaColor) {
    match setter {
        MOON | MAGUS => (Subtype::Mountain, ManaColor::R),
        HARBINGER => (Subtype::Island, ManaColor::U),
        other => panic!("{other}"),
    }
}

fn cast_setter(state: &mut GameState, player: PlayerId, setter: &str) -> ObjectId {
    match setter {
        MOON | MAGUS => cast_from_pool(state, player, setter, &[ManaColor::R], 2, &[]),
        HARBINGER => cast_from_pool(state, player, setter, &[ManaColor::U, ManaColor::U], 1, &[]),
        other => panic!("{other}"),
    }
}

fn cast_dress_down(state: &mut GameState, player: PlayerId) -> ObjectId {
    cast_from_pool(state, player, "Dress Down", &[ManaColor::U], 1, &[])
}

/// Destroys Blood Moon, Dress Down or Swift Reconfiguration with Disenchant,
/// or kills any other (a creature) with Lightning Bolt.
fn remove_setter(state: &mut GameState, player: PlayerId, setter: ObjectId) {
    let (name, color, colorless) = match state.objects.get(setter).name.as_str() {
        MOON | SWIFT | "Dress Down" => ("Disenchant", ManaColor::W, 1),
        _ => ("Lightning Bolt", ManaColor::R, 0),
    };
    let spell = put(state, player, name, Zone::Hand);
    pool(state, player, &[color], colorless);
    cast(state, spell, &[Target::Object(setter)]);
    settled(state);
    assert_eq!(state.objects.get(setter).zone, Zone::Graveyard);
    assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
}

/// Oko's +1 on `target`.
fn make_elk(state: &mut GameState, oko: ObjectId, target: ObjectId) {
    act(state, Action::ActivateAbility(oko, 1));
    match next(state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(target)));
            act(state, Action::ChooseTarget(Target::Object(target)));
        }
        other => panic!("expected Oko's target, got {other:?}"),
    }
    settled(state);
    assert_eq!(mtg_kernel::planeswalker_v1::loyalty(state, oko), Some(5));
}

fn cast_oko(state: &mut GameState, player: PlayerId) -> ObjectId {
    cast_from_pool(state, player, OKO, &[ManaColor::G, ManaColor::U], 1, &[])
}

fn check_subtypes(state: &GameState, object: ObjectId, expected: &[Subtype], what: &str) {
    let mut expected: Vec<u16> = expected.iter().map(|subtype| subtype.stable_id()).collect();
    expected.sort_unstable();
    assert_eq!(
        engine::effective_subtype_ids(state, object),
        expected,
        "{what}: subtypes of {}",
        state.objects.get(object).name
    );
}

/// An untapped land of the priority player's that is exactly `subtypes` and
/// taps for exactly one mana of one of `colors`.
fn check_land(
    state: &mut GameState,
    land: ObjectId,
    subtypes: &[Subtype],
    colors: &[ManaColor],
    what: &str,
) {
    assert!(engine::object_has_type(state, land, CardType::Land));
    check_subtypes(state, land, subtypes, what);
    assert_offers(state, land, colors, what);
    if let [color] = colors {
        let player = state.priority_player;
        let mut tapped = state.clone();
        let events = tap_events(&mut tapped, Action::ActivateManaAbility(land));
        assert_eq!(
            events,
            [CommittedEvent::Tap { object: land }, added(player, *color)],
            "{what}"
        );
        assert!(tapped.objects.get(land).tapped);
        assert!(tapped.stack.is_empty());
    }
}

/// A green 3/3 Elk creature that is no other card type.
fn check_elk(state: &GameState, elk: ObjectId, what: &str) {
    for (card_type, expected) in [
        (CardType::Creature, true),
        (CardType::Artifact, false),
        (CardType::Land, false),
    ] {
        assert_eq!(
            engine::object_has_type(state, elk, card_type),
            expected,
            "{what}: {card_type:?}"
        );
    }
    check_subtypes(state, elk, &[Subtype::Elk], what);
    assert_eq!(
        (
            engine::effective_power(state, elk),
            engine::effective_toughness(state, elk)
        ),
        (3, 3),
        "{what}"
    );
}

/// The Elk gets no land type and no mana ability, whichever of the setter
/// and the +1 came first. An animated Mishra's Factory is still a land, so
/// it is set like any other nonbasic land.
#[test]
fn issue1496_land_type_setters_ignore_okos_elk() {
    for actor in [P0, P1] {
        for setter in SETTERS {
            let (land_type, color) = sets(setter);
            for setter_first in [false, true] {
                let what = format!("{setter}, first: {setter_first}");
                let mut state = game(actor);
                let seat = put(&mut state, actor, SEAT, Zone::Battlefield);
                let volcanic = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
                let swamp = put(&mut state, actor, "Swamp", Zone::Battlefield);
                let factory = put(&mut state, actor, "Mishra's Factory", Zone::Battlefield);
                pool(&mut state, actor, &[], 1);
                act(&mut state, Action::ActivateAbility(factory, 0));
                settled(&mut state);
                assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
                check_subtypes(&state, factory, &[Subtype::AssemblyWorker], "animated");

                if setter_first {
                    cast_setter(&mut state, actor, setter);
                    check_land(&mut state, seat, &[land_type], &[color], &what);
                }
                let oko = cast_oko(&mut state, actor);
                make_elk(&mut state, oko, seat);
                if !setter_first {
                    check_elk(&state, seat, "before the setter");
                    assert_offers(&mut state, seat, &[], "before the setter");
                    cast_setter(&mut state, actor, setter);
                }

                for mut branch in [state.clone(), reload_mana_game(&state)] {
                    check_land(&mut branch, volcanic, &[land_type], &[color], &what);
                    check_land(
                        &mut branch,
                        swamp,
                        &[Subtype::Swamp],
                        &[ManaColor::B],
                        &what,
                    );
                    assert!(engine::object_has_type(
                        &branch,
                        factory,
                        CardType::Creature
                    ));
                    check_land(
                        &mut branch,
                        factory,
                        &[Subtype::AssemblyWorker, land_type],
                        &[color],
                        &what,
                    );
                    check_elk(&branch, seat, &what);
                    assert_offers(&mut branch, seat, &[], &what);
                    reject_tap(&branch, Action::ActivateManaAbility(seat));
                }
            }
        }
    }
}

/// Casts Life, which makes the lands `player` controls 1/1 creatures this turn.
fn cast_life(state: &mut GameState, player: PlayerId) {
    let life = put(state, player, "Life // Death", Zone::Hand);
    pool(state, player, &[ManaColor::G], 0);
    act(state, Action::CastSpell(life));
    while let Some(decision) = settle(state) {
        let action = match decision {
            Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(0),
            Decision::ChooseCastMode { options, .. } => Action::ChooseCastMode(options[0]),
            other => panic!("unexpected choice: {other:?}"),
        };
        act(state, action);
    }
    assert_eq!(state.objects.get(life).zone, Zone::Graveyard);
    assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
}

/// Whether the planner pays for a one-mana spell of `color` with `land`, the
/// priority player's only source.
fn check_payment(state: &GameState, land: ObjectId, color: ManaColor, pays: bool, what: &str) {
    let mut paid = state.clone();
    let player = paid.priority_player;
    let (name, targets) = match color {
        ManaColor::U => ("Brainstorm", Vec::new()),
        ManaColor::R => ("Lightning Bolt", vec![Target::Player(opponent_of(player))]),
        ManaColor::B => ("Dark Ritual", Vec::new()),
        ManaColor::G => ("Llanowar Elves", Vec::new()),
        other => panic!("{other:?}"),
    };
    let spell = put(&mut paid, player, name, Zone::Hand);
    assert_eq!(castable(&mut paid, spell), pays, "{what}: {name}");
    if pays {
        cast(&mut paid, spell, &targets);
        next(&mut paid);
        assert!(paid.objects.get(land).tapped, "{what}: {name}");
        assert_eq!(paid.stack.len(), 1, "{what}: {name}");
    }
}

/// `land`, a creature, has `types` and no mana by hand or in a payment while
/// `dress`, a Dress Down, is there. It has `colors` again once that is gone,
/// in the same turn.
fn check_dressed_down(
    state: &GameState,
    actor: PlayerId,
    (land, dress): (ObjectId, ObjectId),
    (types, colors): (&[Subtype], &[ManaColor]),
    what: &str,
) {
    for mut branch in [state.clone(), reload_mana_game(state)] {
        assert!(engine::object_has_type(&branch, land, CardType::Creature));
        check_land(&mut branch, land, types, &[], what);
        reject_tap(&branch, Action::ActivateManaAbility(land));
        for &color in colors {
            reject_tap(&branch, Action::ActivateManaAbilityChoice(land, color));
        }
        check_payment(&branch, land, colors[0], false, what);
        remove_setter(&mut branch, actor, dress);
        assert!(engine::object_has_type(&branch, land, CardType::Creature));
        check_land(&mut branch, land, types, colors, what);
        check_payment(&branch, land, colors[0], true, what);
    }
}

/// Badgermole Cub enters, makes `actor`'s only land a creature and dies.
fn animate_with_cub(state: &mut GameState, actor: PlayerId, land: ObjectId) {
    let cub = put(state, actor, "Badgermole Cub", Zone::Hand);
    pool(state, actor, &[ManaColor::G], 1);
    cast(state, cub, &[]);
    settled_choosing_first(state);
    remove_setter(state, actor, cub);
    assert!(engine::object_has_type(state, land, CardType::Creature));
}

/// A land that Life made a creature loses all abilities under Dress Down, its
/// own mana abilities as well as the one Blood Moon gave it.
#[test]
fn issue1540_a_land_animated_by_life_pays_for_nothing_under_dress_down() {
    use ManaColor::{G, R, U};
    let own = [Subtype::Forest, Subtype::Island];
    let cases: [(&str, bool, &[Subtype], &[ManaColor]); 3] = [
        ("Tropical Island", false, &own, &[U, G]),
        ("Tropical Island", true, &[Subtype::Mountain], &[R]),
        ("Maze of Ith", true, &[Subtype::Mountain], &[R]),
    ];
    for actor in [P0, P1] {
        for (name, moon, types, colors) in cases {
            for dress_first in [false, true] {
                let what = format!("{name}, Blood Moon: {moon}, Dress Down first: {dress_first}");
                let mut state = game(actor);
                let land = put(&mut state, actor, name, Zone::Battlefield);
                if moon {
                    cast_setter(&mut state, actor, MOON);
                }
                let dress = if dress_first {
                    let dress = cast_dress_down(&mut state, actor);
                    check_land(&mut state, land, types, colors, &what);
                    cast_life(&mut state, actor);
                    dress
                } else {
                    cast_life(&mut state, actor);
                    check_land(&mut state, land, types, colors, &what);
                    cast_dress_down(&mut state, actor)
                };
                check_dressed_down(&state, actor, (land, dress), (types, colors), &what);

                // A land that entered after Life is no creature.
                let later = put(&mut state, actor, "Tropical Island", Zone::Battlefield);
                for mut branch in [state.clone(), reload_mana_game(&state)] {
                    let (types, colors): (&[Subtype], &[ManaColor]) = if moon {
                        (&[Subtype::Mountain], &[R])
                    } else {
                        (&own, &[U, G])
                    };
                    assert!(!engine::object_has_type(&branch, later, CardType::Creature));
                    check_land(&mut branch, later, types, colors, &what);
                }
            }
        }
    }
}

/// The same for an artifact land that Zoetic Glyph made a creature.
#[test]
fn issue1540_a_land_animated_by_zoetic_glyph_has_no_mana_under_dress_down() {
    for actor in [P0, P1] {
        for moon in [false, true] {
            let what = format!("Zoetic Glyph, Blood Moon: {moon}");
            let mut state = game(actor);
            let seat = put(&mut state, actor, SEAT, Zone::Battlefield);
            if moon {
                cast_setter(&mut state, actor, MOON);
            }
            let targets = [Target::Object(seat)];
            cast_from_pool(
                &mut state,
                actor,
                "Zoetic Glyph",
                &[ManaColor::U],
                2,
                &targets,
            );
            let (types, colors): (&[Subtype], &[ManaColor]) = if moon {
                (&[Subtype::Golem, Subtype::Mountain], &[ManaColor::R])
            } else {
                (&[Subtype::Golem], &[ManaColor::U])
            };
            check_land(&mut state, seat, types, colors, &what);
            let dress = cast_dress_down(&mut state, actor);
            check_dressed_down(&state, actor, (seat, dress), (types, colors), &what);
        }
    }
}

/// `player`'s Liquimetal Coating makes `target` an artifact this turn, and
/// their Oko makes it an Elk, which has no abilities.
fn coat_and_make_elk(state: &mut GameState, player: PlayerId, target: ObjectId) {
    let coating = put(state, player, "Liquimetal Coating", Zone::Battlefield);
    act(state, Action::ActivateAbility(coating, 0));
    match next(state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(target)));
            act(state, Action::ChooseTarget(Target::Object(target)));
        }
        other => panic!("expected the Coating's target, got {other:?}"),
    }
    settled(state);
    let oko = cast_oko(state, player);
    make_elk(state, oko, target);
}

/// A Dress Down that is Oko's Elk has lost the ability its effect comes from,
/// so it takes nothing from a land that Life made a creature (613.8a), whichever
/// came first: Life or the +1. A Dryad Arbor keeps the mana of the type that
/// Spreading Seas set.
#[test]
fn issue1540_a_dress_down_without_its_ability_leaves_lands_alone() {
    use ManaColor::{G, U};
    let dual = [Subtype::Forest, Subtype::Island];
    let arbor_island = [Subtype::Dryad, Subtype::Island];
    for actor in [P0, P1] {
        for elk_first in [false, true] {
            let what = format!("Tropical Island, the Elk first: {elk_first}");
            let mut state = game(actor);
            let land = put(&mut state, actor, "Tropical Island", Zone::Battlefield);
            let dress = cast_dress_down(&mut state, actor);
            if elk_first {
                coat_and_make_elk(&mut state, actor, dress);
                cast_life(&mut state, actor);
            } else {
                cast_life(&mut state, actor);
                check_land(&mut state, land, &dual, &[], &what);
                coat_and_make_elk(&mut state, actor, dress);
            }
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                assert!(engine::object_has_type(&branch, land, CardType::Creature));
                check_land(&mut branch, land, &dual, &[U, G], &what);
                check_payment(&branch, land, U, true, &what);
            }

            let what = format!("Spreading Seas, the Elk first: {elk_first}");
            let mut state = game(actor);
            let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
            let dress = cast_dress_down(&mut state, actor);
            if elk_first {
                coat_and_make_elk(&mut state, actor, dress);
            }
            let targets = [Target::Object(arbor)];
            cast_from_pool(&mut state, actor, "Spreading Seas", &[U], 1, &targets);
            if !elk_first {
                check_land(&mut state, arbor, &arbor_island, &[], &what);
                coat_and_make_elk(&mut state, actor, dress);
            }
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                check_land(&mut branch, arbor, &arbor_island, &[U], &what);
                check_payment(&branch, arbor, U, true, &what);
            }
        }
    }
}

/// A Dress Down that is an Elk still takes the abilities of creatures that it
/// already reached before #1540 (#1603): Llanowar Elves and Dryad Arbor have no
/// mana beside it, and have it again once the Elk is gone.
#[test]
fn issue1540_an_elk_dress_down_still_takes_the_mana_of_elves_and_arbor() {
    use ManaColor::{G, R};
    for actor in [P0, P1] {
        let mut state = game(actor);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
        assert_offers(&mut state, elves, &[G], "before Dress Down");
        let dress = cast_dress_down(&mut state, actor);
        coat_and_make_elk(&mut state, actor, dress);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            for source in [elves, arbor] {
                assert_offers(&mut branch, source, &[], "beside the Elk");
            }
            let bolt = put(&mut branch, actor, "Lightning Bolt", Zone::Hand);
            pool(&mut branch, actor, &[R], 0);
            cast(&mut branch, bolt, &[Target::Object(dress)]);
            settled(&mut branch);
            assert_eq!(branch.objects.get(dress).zone, Zone::Graveyard);
            for source in [elves, arbor] {
                assert_offers(&mut branch, source, &[G], "without the Elk");
            }
        }
    }
}

/// A Dress Down that Opalescence made a creature still has its ability: a land
/// that Life made a creature has no mana. Beside a second Dress Down that land
/// keeps its mana as before #1540, with or without Opalescence, although it
/// should have none. So does a Dryad Arbor the mana of Spreading Seas.
#[test]
fn issue1540_only_a_single_dress_down_takes_the_mana_of_an_animated_land() {
    use ManaColor::{G, U, W};
    let dual = [Subtype::Forest, Subtype::Island];
    let arbor_island = [Subtype::Dryad, Subtype::Island];
    for actor in [P0, P1] {
        for opalescence in [false, true] {
            let mut state = game(actor);
            let land = put(&mut state, actor, "Tropical Island", Zone::Battlefield);
            let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
            let targets = [Target::Object(arbor)];
            cast_from_pool(&mut state, actor, "Spreading Seas", &[U], 1, &targets);
            if opalescence {
                cast_from_pool(&mut state, actor, "Opalescence", &[W, W], 2, &[]);
            }
            let dress = cast_dress_down(&mut state, actor);
            cast_life(&mut state, actor);
            assert_eq!(
                engine::object_has_type(&state, dress, CardType::Creature),
                opalescence
            );
            let mut both = state.clone();
            cast_dress_down(&mut both, actor);
            let games: [(GameState, &[ManaColor], &[ManaColor]); 2] =
                [(state, &[], &[]), (both, &[U, G], &[U])];
            for (game, colors, seas) in games {
                let one = colors.is_empty();
                let what = format!("Opalescence: {opalescence}, one Dress Down: {one}");
                for mut branch in [game.clone(), reload_mana_game(&game)] {
                    assert!(engine::object_has_type(&branch, land, CardType::Creature));
                    check_land(&mut branch, land, &dual, colors, &what);
                    check_payment(&branch, land, G, !one, &what);
                    check_land(&mut branch, arbor, &arbor_island, seas, &what);
                    if one {
                        for color in [U, G] {
                            reject_tap(&branch, Action::ActivateManaAbilityChoice(land, color));
                        }
                    }
                }
            }
        }
    }
}

/// Lands that their own ability or Badgermole Cub made creatures already lost
/// their mana under Dress Down, and a land that is no creature kept it.
#[test]
fn issue1540_other_animated_lands_have_no_mana_under_dress_down_as_before() {
    use ManaColor::{B, G, U};
    for actor in [P0, P1] {
        let mut state = game(actor);
        let pit = put(&mut state, actor, TAR_PIT, Zone::Battlefield);
        pool(&mut state, actor, &[U, B], 1);
        act(&mut state, Action::ActivateAbility(pit, 0));
        settled(&mut state);
        let dress = cast_dress_down(&mut state, actor);
        let elemental = (&[Subtype::Elemental][..], &[U, B][..]);
        check_dressed_down(&state, actor, (pit, dress), elemental, TAR_PIT);

        let mut state = game(actor);
        let tropical = put(&mut state, actor, "Tropical Island", Zone::Battlefield);
        animate_with_cub(&mut state, actor, tropical);
        let dress = cast_dress_down(&mut state, actor);
        let dual = (&[Subtype::Forest, Subtype::Island][..], &[U, G][..]);
        check_dressed_down(&state, actor, (tropical, dress), dual, "Badgermole Cub");

        let mut state = game(actor);
        let tropical = put(&mut state, actor, "Tropical Island", Zone::Battlefield);
        cast_dress_down(&mut state, actor);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            check_land(&mut branch, tropical, dual.0, dual.1, "no creature");
            check_payment(&branch, tropical, U, true, "no creature");
        }
    }
}

/// Urborg and Yavimaya add a land type in layer 4, so one that is a creature
/// still adds it after losing its abilities to Dress Down (613.6), but has no
/// mana itself. Under Blood Moon it lost that ability to its new land type
/// (305.7), and a face-down one has none. Magus of the Moon would take it too
/// but loses its own effect to Dress Down here, and Urborg's type goes with it.
#[test]
fn issue1540_urborg_and_yavimaya_add_their_type_through_dress_down() {
    use ManaColor::{B, G, R, U, W};
    let cases: [(&str, Subtype, ManaColor, &[ManaColor]); 2] = [
        (URBORG, Subtype::Swamp, B, &[W, U, B]),
        (YAVIMAYA, Subtype::Forest, G, &[W, U, G]),
    ];
    for actor in [P0, P1] {
        for (name, land_type, color, all) in cases {
            for (cub, dress_first) in [(false, false), (false, true), (true, false)] {
                let what = format!("{name}, Cub: {cub}, Dress Down first: {dress_first}");
                let mut state = game(actor);
                let source = put(&mut state, actor, name, Zone::Battlefield);
                let early = dress_first.then(|| cast_dress_down(&mut state, actor));
                if cub {
                    animate_with_cub(&mut state, actor, source);
                } else {
                    cast_life(&mut state, actor);
                }
                let dress = early.unwrap_or_else(|| cast_dress_down(&mut state, actor));
                // This land is no creature.
                let tundra = put(&mut state, actor, "Tundra", Zone::Battlefield);
                let types = [Subtype::Plains, Subtype::Island, land_type];
                for mut branch in [state.clone(), reload_mana_game(&state)] {
                    assert!(engine::object_has_type(&branch, source, CardType::Creature));
                    check_land(&mut branch, tundra, &types, all, &what);
                    check_land(&mut branch, source, &[land_type], &[], &what);
                    reject_tap(&branch, Action::ActivateManaAbility(source));

                    let mut hidden = branch.clone();
                    hidden.objects.get_mut(source).v4.face_down_v1 = Some(FaceDownV1 {
                        disguised: true,
                        lookers: 0,
                        hidden_by: None,
                        hidden_by_source: None,
                    });
                    check_land(&mut hidden, tundra, &types[..2], &[W, U], &what);

                    let mut moon = branch.clone();
                    cast_setter(&mut moon, actor, MOON);
                    let island = put(&mut moon, actor, "Island", Zone::Battlefield);
                    check_land(&mut moon, island, &[Subtype::Island], &[U], &what);
                    check_land(&mut moon, tundra, &[Subtype::Mountain], &[R], &what);

                    let mut magus = branch.clone();
                    cast_setter(&mut magus, actor, MAGUS);
                    check_land(&mut magus, tundra, &types[..2], &[W, U], &what);

                    remove_setter(&mut branch, actor, dress);
                    check_land(&mut branch, tundra, &types, all, &what);
                    check_land(&mut branch, source, &[land_type], &[color], &what);
                }
            }
        }
    }
}

/// Vision Charm's second mode: each land of the first type becomes the
/// second until end of turn. Both are given by their place in WUBRG order.
fn charm_lands(state: &mut GameState, player: PlayerId, types: [u16; 2]) {
    let charm = put(state, player, CHARM, Zone::Hand);
    pool(state, player, &[ManaColor::U], 0);
    act(state, Action::CastSpell(charm));
    let mut options = types.into_iter();
    while let Some(decision) = settle(state) {
        let action = match decision {
            Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(1),
            Decision::ChooseEffectOption { .. } => {
                Action::ChooseEffectOption(options.next().expect("two choices"))
            }
            other => panic!("unexpected choice: {other:?}"),
        };
        act(state, action);
    }
    assert_eq!(options.next(), None);
    assert_eq!(state.objects.get(charm).zone, Zone::Graveyard);
}

/// Spreading Seas and Vision Charm set a land type the same way: Dress Down
/// takes the mana ability of the creature land's new type and leaves the
/// type. The mana comes back when Dress Down leaves.
#[test]
fn issue1540_seas_and_charm_give_an_arbor_no_mana_under_dress_down() {
    for actor in [P0, P1] {
        for setter in ["Spreading Seas", "Vision Charm"] {
            for dress_first in [false, true] {
                let what = format!("{setter}, Dress Down first: {dress_first}");
                let island = [Subtype::Dryad, Subtype::Island];
                let mut state = game(actor);
                let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
                let mut dress = None;
                if dress_first {
                    dress = Some(cast_dress_down(&mut state, actor));
                }
                if setter == "Vision Charm" {
                    // Forests into Islands.
                    charm_lands(&mut state, actor, [4, 1]);
                } else {
                    let targets = [Target::Object(arbor)];
                    cast_from_pool(&mut state, actor, setter, &[ManaColor::U], 1, &targets);
                }
                if !dress_first {
                    check_land(&mut state, arbor, &island, &[ManaColor::U], &what);
                }
                let dress = dress.unwrap_or_else(|| cast_dress_down(&mut state, actor));
                for mut branch in [state.clone(), reload_mana_game(&state)] {
                    check_land(&mut branch, arbor, &island, &[], &what);
                    reject_tap(&branch, Action::ActivateManaAbility(arbor));
                    remove_setter(&mut branch, actor, dress);
                    check_land(&mut branch, arbor, &island, &[ManaColor::U], &what);
                }
            }
        }
    }
}

/// `actor`'s Multiversal Passage, an untapped Island that Badgermole Cub made
/// a creature, on `actor`'s next turn. The Cub is gone, so tapping the
/// Passage adds only its own mana.
fn animated_passage(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let passage = put(&mut state, actor, "Multiversal Passage", Zone::Hand);
    act(&mut state, Action::PlayLand(passage));
    // Island, then pay 2 life so it enters untapped.
    for count in [5, 2] {
        match next(&mut state) {
            Decision::ChooseEffectOption {
                source,
                option_count,
                ..
            } => assert_eq!((source, option_count), (passage, count)),
            other => panic!("expected the Passage's choice, got {other:?}"),
        }
        act(&mut state, Action::ChooseEffectOption(1));
    }
    settled(&mut state);
    check_land(
        &mut state,
        passage,
        &[Subtype::Island],
        &[ManaColor::U],
        "as it entered",
    );
    animate_with_cub(&mut state, actor, passage);
    to_next_own_main(&mut state, actor);
    (state, passage)
}

fn to_next_own_main(state: &mut GameState, actor: PlayerId) {
    for player in [opponent_of(actor), actor] {
        pass_until(state, |state| {
            state.active_player == player && state.step == Step::Main1
        });
    }
}

/// Gives `actor`'s `land`, which taps for `own`, a basic land type through
/// `source`. Returns the type and the colors the land taps for with it.
/// Vision Charm takes the land's own abilities; the others add to them.
fn give_land_type(
    state: &mut GameState,
    actor: PlayerId,
    land: ObjectId,
    own: &[ManaColor],
    source: &str,
) -> (Subtype, Vec<ManaColor>) {
    let (land_type, color) = match source {
        URBORG | YAVIMAYA => {
            put(state, actor, source, Zone::Battlefield);
            settled(state);
            if source == URBORG {
                (Subtype::Swamp, ManaColor::B)
            } else {
                (Subtype::Forest, ManaColor::G)
            }
        }
        COMPASS => {
            compass_adds(state, actor, land, 3);
            (Subtype::Mountain, ManaColor::R)
        }
        CHARM => {
            // The Compass makes it an Island, the Charm then a Mountain.
            compass_adds(state, actor, land, 1);
            charm_lands(state, actor, [1, 3]);
            return (Subtype::Mountain, vec![ManaColor::R]);
        }
        other => panic!("{other}"),
    };
    let mut colors = own.to_vec();
    colors.push(color);
    (land_type, sorted(&colors))
}

/// Oko makes the other player's artifact land an Elk. Urborg makes only
/// lands Swamps, and an object has no subtypes of a card type it lost
/// (205.1a, 205.3d), so that player's Defile counts one Swamp fewer.
#[test]
fn issue1496_defile_does_not_count_an_elk_under_urborg() {
    for actor in [P0, P1] {
        for elk in [false, true] {
            let player = opponent_of(actor);
            let mut state = game(actor);
            put(&mut state, player, URBORG, Zone::Battlefield);
            let vault = put(&mut state, player, "Vault of Whispers", Zone::Battlefield);
            let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
            let oko = cast_oko(&mut state, actor);
            check_subtypes(&state, vault, &[Subtype::Swamp], "before the +1");
            if elk {
                make_elk(&mut state, oko, vault);
            }

            for mut branch in [state.clone(), reload_mana_game(&state)] {
                if elk {
                    check_elk(&branch, vault, "under Urborg");
                }
                let defile = put(&mut branch, player, "Defile", Zone::Hand);
                pool(&mut branch, player, &[ManaColor::B], 0);
                act(&mut branch, Action::Pass);
                let offered: &[ManaColor] = if elk { &[] } else { &[ManaColor::B] };
                assert_offers(&mut branch, vault, offered, "under Urborg");
                assert_eq!(branch.priority_player, player);
                cast(&mut branch, defile, &[Target::Object(angler)]);
                settled(&mut branch);
                assert_eq!(branch.objects.get(defile).zone, Zone::Graveyard);
                let left = if elk { 4 } else { 3 };
                assert_eq!(
                    (
                        engine::effective_power(&branch, angler),
                        engine::effective_toughness(&branch, angler)
                    ),
                    (left, left),
                    "a 5/5 after Defile, Elk: {elk}"
                );
            }
        }
    }
}

/// An Elk keeps no land type another effect gave the land, and gets none from
/// one that applies later.
#[test]
fn issue1496_an_elk_has_no_added_or_set_land_type() {
    for actor in [P0, P1] {
        for source in [URBORG, YAVIMAYA, COMPASS, CHARM] {
            let mut state = game(actor);
            let seat = put(&mut state, actor, SEAT, Zone::Battlefield);
            let (land_type, colors) =
                give_land_type(&mut state, actor, seat, &[ManaColor::U], source);
            check_land(&mut state, seat, &[land_type], &colors, source);
            let oko = cast_oko(&mut state, actor);
            make_elk(&mut state, oko, seat);
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                check_elk(&branch, seat, source);
                assert_offers(&mut branch, seat, &[], source);
                reject_tap(&branch, Action::ActivateManaAbility(seat));
            }
        }
        for source in [URBORG, YAVIMAYA] {
            let mut state = game(actor);
            let seat = put(&mut state, actor, SEAT, Zone::Battlefield);
            let oko = cast_oko(&mut state, actor);
            make_elk(&mut state, oko, seat);
            put(&mut state, actor, source, Zone::Battlefield);
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                check_elk(&branch, seat, source);
                assert_offers(&mut branch, seat, &[], source);
            }
        }

        let (mut state, passage) = animated_passage(actor);
        let oko = cast_oko(&mut state, actor);
        make_elk(&mut state, oko, passage);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            assert!(!engine::object_has_type(&branch, passage, CardType::Land));
            check_subtypes(&branch, passage, &[Subtype::Elk], "the Passage");
            assert_offers(&mut branch, passage, &[], "the Passage");
        }
    }
}

/// An Island that Vision Charm made a Mountain and Liquimetal Coating an
/// artifact becomes an Elk. It is neither an Island nor a Mountain.
#[test]
fn issue1496_an_elk_that_was_a_charmed_island_is_no_mountain() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        let coating = put(&mut state, actor, "Liquimetal Coating", Zone::Battlefield);
        act(&mut state, Action::ActivateAbility(coating, 0));
        match next(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(island)));
                act(&mut state, Action::ChooseTarget(Target::Object(island)));
            }
            other => panic!("expected the Coating's target, got {other:?}"),
        }
        settled(&mut state);
        assert!(engine::object_has_type(&state, island, CardType::Artifact));
        // Islands into Mountains.
        charm_lands(&mut state, actor, [1, 3]);
        check_land(
            &mut state,
            island,
            &[Subtype::Mountain],
            &[ManaColor::R],
            "after the Charm",
        );
        let oko = cast_oko(&mut state, actor);
        make_elk(&mut state, oko, island);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            check_elk(&branch, island, "a charmed Island");
            assert_offers(&mut branch, island, &[], "a charmed Island");
        }
    }
}

/// Swift Reconfiguration on `actor`'s animated Elemental land, which has the
/// added `land_type`, taps for `colors` and is animated with `own`. As a
/// Vehicle it is no land. It has neither the type nor its mana, but keeps its
/// own mana. Once the Aura is gone it is a land again with everything.
fn check_reconfigured(
    mut state: GameState,
    actor: PlayerId,
    land: ObjectId,
    (land_type, colors): (Subtype, &[ManaColor]),
    own: &[ManaColor],
    what: &str,
) {
    let types = [Subtype::Elemental, land_type];
    check_land(&mut state, land, &types, colors, what);
    let targets = [Target::Object(land)];
    let swift = cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
    for mut branch in [state.clone(), reload_mana_game(&state)] {
        for (card_type, expected) in [
            (CardType::Artifact, true),
            (CardType::Creature, false),
            (CardType::Land, false),
        ] {
            assert_eq!(
                engine::object_has_type(&branch, land, card_type),
                expected,
                "{what}: {card_type:?}"
            );
        }
        check_subtypes(&branch, land, &[Subtype::Vehicle], what);
        assert_offers(&mut branch, land, &sorted(own), what);

        // Its own animation is still there to activate.
        let mut funded = branch.clone();
        pool(&mut funded, actor, own, 3);
        assert!(first_ability_offered(&mut funded, land), "{what}");

        remove_setter(&mut branch, actor, swift);
        check_land(&mut branch, land, &types, colors, what);
    }
}

/// An animated land that becomes a Vehicle loses an added land type and its
/// mana (205.1a, 305.6).
#[test]
fn issue1519_a_reconfigured_creature_land_has_no_added_land_type() {
    for actor in [P0, P1] {
        for (name, own, generic) in [
            (TAR_PIT, [ManaColor::U, ManaColor::B], 1),
            (COLONNADE, [ManaColor::W, ManaColor::U], 3),
        ] {
            for source in [URBORG, YAVIMAYA, COMPASS] {
                let mut state = game(actor);
                let land = put(&mut state, actor, name, Zone::Battlefield);
                pool(&mut state, actor, &own, generic);
                act(&mut state, Action::ActivateAbility(land, 0));
                settled(&mut state);
                assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
                let (land_type, colors) = give_land_type(&mut state, actor, land, &own, source);
                let what = format!("{name}, {source}");
                check_reconfigured(state, actor, land, (land_type, &colors), &own, &what);
            }
        }
    }
}

/// `actor`'s only land is an Urborg or Yavimaya, `name`, that Badgermole Cub
/// made a creature.
fn animated_type_source(actor: PlayerId, name: &str) -> GameState {
    let mut state = game(actor);
    let source = put(&mut state, actor, name, Zone::Battlefield);
    animate_with_cub(&mut state, actor, source);
    state
}

/// A creature Urborg or Yavimaya adds its land type to lands, under Dress Down
/// too (613.6), but never to a land that became a Vehicle.
#[test]
fn issue1540_a_dressed_down_urborg_adds_nothing_to_a_reconfigured_land() {
    use ManaColor::{B, G, U, W};
    for actor in [P0, P1] {
        for (name, land_type, color) in
            [(URBORG, Subtype::Swamp, B), (YAVIMAYA, Subtype::Forest, G)]
        {
            let mut state = animated_type_source(actor, name);
            let land = put(&mut state, actor, COLONNADE, Zone::Battlefield);
            pool(&mut state, actor, &[W, U], 3);
            act(&mut state, Action::ActivateAbility(land, 0));
            settled(&mut state);
            let targets = [Target::Object(land)];
            cast_from_pool(&mut state, actor, SWIFT, &[W], 0, &targets);
            check_subtypes(&state, land, &[Subtype::Vehicle], "before Dress Down");
            assert_offers(&mut state, land, &[W, U], "before Dress Down");
            let dress = cast_dress_down(&mut state, actor);
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                assert!(!engine::object_has_type(&branch, land, CardType::Land));
                check_subtypes(&branch, land, &[Subtype::Vehicle], name);
                assert_offers(&mut branch, land, &[W, U], name);
                reject_tap(&branch, Action::ActivateManaAbilityChoice(land, color));
                check_payment(&branch, land, color, false, name);
                check_payment(&branch, land, U, true, name);

                let mut with_land = branch.clone();
                let tundra = put(&mut with_land, actor, "Tundra", Zone::Battlefield);
                let types = [Subtype::Plains, Subtype::Island, land_type];
                check_land(&mut with_land, tundra, &types, &[W, U, color], name);

                remove_setter(&mut branch, actor, dress);
                assert_offers(&mut branch, land, &[W, U], "Dress Down gone");
            }
        }
    }
}

/// An Urza's Saga whose first chapter was countered has no mana of its own. As
/// a Vehicle it gets none from an Urborg or Yavimaya either, with or without
/// Dress Down, neither by hand nor in a payment.
#[test]
fn issue1540_a_dressed_down_urborg_gives_a_reconfigured_saga_no_mana() {
    for actor in [P0, P1] {
        for (name, color) in [(URBORG, ManaColor::B), (YAVIMAYA, ManaColor::G)] {
            let mut state = animated_type_source(actor, name);
            let saga = put(&mut state, actor, "Urza's Saga", Zone::Hand);
            act(&mut state, Action::PlayLand(saga));
            finish_saga_chapter(&mut state, actor, true);
            assert_offers(&mut state, saga, &[color], "a land");
            cast_life(&mut state, actor);
            let targets = [Target::Object(saga)];
            cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            let before = state.clone();
            cast_dress_down(&mut state, actor);
            for mut branch in [
                before.clone(),
                reload_mana_game(&before),
                state.clone(),
                reload_mana_game(&state),
            ] {
                assert!(!engine::object_has_type(&branch, saga, CardType::Land));
                assert_offers(&mut branch, saga, &[], name);
                reject_tap(&branch, Action::ActivateManaAbility(saga));
                check_payment(&branch, saga, color, false, name);
            }
        }
    }
}

/// A Tropical Island that became a Vehicle has no mana: its abilities came
/// with the land types it lost (305.6). Harbinger, before or after the Aura,
/// gives it none. Once the Aura is gone Harbinger's Island is back.
#[test]
fn issue1519_harbinger_gives_a_reconfigured_dual_land_no_mana() {
    use ManaColor::{G, U};
    for actor in [P0, P1] {
        for setter_first in [false, true] {
            let what = format!("Harbinger first: {setter_first}");
            let mut state = game(actor);
            let tropical = put(&mut state, actor, "Tropical Island", Zone::Battlefield);
            if setter_first {
                cast_setter(&mut state, actor, HARBINGER);
            }
            cast_life(&mut state, actor);
            let targets = [Target::Object(tropical)];
            let swift = cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            if !setter_first {
                assert_offers(&mut state, tropical, &[], "before Harbinger");
                cast_setter(&mut state, actor, HARBINGER);
            }
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                assert!(!engine::object_has_type(&branch, tropical, CardType::Land));
                check_subtypes(&branch, tropical, &[Subtype::Vehicle], &what);
                assert_offers(&mut branch, tropical, &[], &what);
                check_payment(&branch, tropical, U, false, &what);
                check_payment(&branch, tropical, G, false, &what);
                remove_setter(&mut branch, actor, swift);
                check_land(&mut branch, tropical, &[Subtype::Island], &[U], &what);
            }
        }
    }
}

/// Harbinger makes a Creeping Tar Pit an Island, and a later Compass adds
/// Swamp. As a Vehicle it has neither type, but both colors from its own
/// ability. A game saved while Deathrite Shaman's target is chosen, with that
/// land to pay for it, plays on.
#[test]
fn issue1519_a_reconfigured_tar_pit_keeps_its_own_mana_beside_harbinger_and_compass() {
    use ManaColor::{B, U};
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let mut state = game(actor);
        let tar_pit = put(&mut state, actor, TAR_PIT, Zone::Battlefield);
        let shaman = put(&mut state, actor, "Deathrite Shaman", Zone::Battlefield);
        let [bolt, _] = ["Lightning Bolt", "Brainstorm"]
            .map(|name| put(&mut state, opponent, name, Zone::Graveyard));
        pool(&mut state, actor, &[U, B], 1);
        act(&mut state, Action::ActivateAbility(tar_pit, 0));
        settled(&mut state);
        cast_setter(&mut state, actor, HARBINGER);
        compass_adds(&mut state, actor, tar_pit, 2);
        let targets = [Target::Object(tar_pit)];
        cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);

        for mut branch in [state.clone(), reload_mana_game(&state)] {
            assert!(!engine::object_has_type(&branch, tar_pit, CardType::Land));
            check_subtypes(&branch, tar_pit, &[Subtype::Vehicle], "a Vehicle");
            assert_offers(&mut branch, tar_pit, &[U, B], "a Vehicle");
            check_payment(&branch, tar_pit, U, true, "a Vehicle");

            // {B}, {T}: exile an instant or sorcery card, 2 life lost.
            act(&mut branch, Action::ActivateAbility(shaman, 1));
            match next(&mut branch) {
                Decision::ChooseTargets { legal_targets, .. } => {
                    assert_eq!(legal_targets.len(), 2);
                }
                other => panic!("expected Deathrite Shaman's target, got {other:?}"),
            }
            let mut loaded = reload_mana_game(&branch);
            act(&mut loaded, Action::ChooseTarget(Target::Object(bolt)));
            settled(&mut loaded);
            assert!(loaded.objects.get(tar_pit).tapped);
            assert_eq!(loaded.objects.get(bolt).zone, Zone::Exile);
            assert_eq!(loaded.players[opponent.index()].life, 18);
        }
    }
}

/// Lands, a creature land among them, have the added types and their mana. A
/// creature that was never a land has neither and keeps its own mana.
#[test]
fn issue1496_lands_keep_added_types_and_a_nonland_keeps_its_mana() {
    use ManaColor::{B, G, R, U};
    for actor in [P0, P1] {
        let mut state = game(actor);
        let volcanic = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
        let seat = put(&mut state, actor, SEAT, Zone::Battlefield);
        let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        put(&mut state, actor, URBORG, Zone::Battlefield);
        put(&mut state, actor, YAVIMAYA, Zone::Battlefield);
        let (swamp, forest) = (Subtype::Swamp, Subtype::Forest);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            let dual = [Subtype::Island, Subtype::Mountain, swamp, forest];
            check_land(&mut branch, volcanic, &dual, &[U, B, R, G], "a dual land");
            let added = [swamp, forest];
            check_land(&mut branch, seat, &added, &[U, B, G], "an artifact land");
            let dryad = [Subtype::Dryad, swamp, forest];
            check_land(&mut branch, arbor, &dryad, &[B, G], "a creature land");
            let elf = [Subtype::Elf, Subtype::Druid];
            check_subtypes(&branch, elves, &elf, "a creature");
            assert_offers(&mut branch, elves, &[G], "a creature");
        }
    }
}

/// Replenish returns Opalescence and Valgavoth's Lair together under Dress
/// Down. What enters with the Lair can't make it a creature in time (614.12),
/// so it still chooses its color. Cosmium Kiln keeps the 0/0 alive.
#[test]
fn issue1540_a_lair_that_enters_with_opalescence_still_chooses_under_dress_down() {
    for actor in [P0, P1] {
        for reload in [false, true] {
            let mut state = game(actor);
            let kiln = put(&mut state, actor, "Clay-Fired Bricks", Zone::Battlefield);
            state.objects.get_mut(kiln).v4.face_index = 1;
            cast_dress_down(&mut state, actor);
            let returned =
                ["Opalescence", LAIR].map(|name| put(&mut state, actor, name, Zone::Graveyard));
            let lair = returned[1];
            let replenish = put(&mut state, actor, "Replenish", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::W], 3);
            cast(&mut state, replenish, &[]);
            match settle(&mut state) {
                Some(Decision::ChooseEffectOption {
                    source,
                    option_count,
                    ..
                }) => assert_eq!((source, option_count), (lair, 5)),
                other => panic!("expected the Lair's color, got {other:?}"),
            }
            if reload {
                state = reload_mana_game(&state);
            }
            // Black, in WUBRG order.
            act(&mut state, Action::ChooseEffectOption(2));
            settled(&mut state);
            for object in returned {
                assert_eq!(state.objects.get(object).zone, Zone::Battlefield);
            }
            assert!(engine::object_has_type(&state, lair, CardType::Creature));
            assert_eq!(state.objects.get(lair).v4.chosen_color, Some(ManaColor::B));
        }
    }
}

/// Blood Moon returned together with the Lair, so the Lair still has to choose
/// its color (614.12). It is asked once Blood Moon is gone. Life and Dress Down
/// don't take that question away, also when Dress Down is Oko's Elk. On its
/// player's next turn the Lair pays with that color as a creature, but not
/// under a new Dress Down. If the Elk is still there, that is the second one, and
/// the Lair keeps its mana as before #1540.
#[test]
fn issue1540_a_lair_that_returned_with_blood_moon_still_chooses_under_dress_down() {
    use ManaColor::B;
    for actor in [P0, P1] {
        for (reload, elk) in [(false, false), (true, false), (false, true), (true, true)] {
            let what = format!("Dress Down is an Elk: {elk}");
            let mut state = game(actor);
            let [moon, lair] =
                [MOON, LAIR].map(|name| put(&mut state, actor, name, Zone::Graveyard));
            let replenish = put(&mut state, actor, "Replenish", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::W], 3);
            cast(&mut state, replenish, &[]);
            settled(&mut state);
            cast_life(&mut state, actor);
            let dress = cast_dress_down(&mut state, actor);
            if elk {
                coat_and_make_elk(&mut state, actor, dress);
            }
            assert!(engine::object_has_type(&state, lair, CardType::Creature));
            assert_eq!(state.objects.get(lair).v4.chosen_color, None);

            let disenchant = put(&mut state, actor, "Disenchant", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::W], 1);
            cast(&mut state, disenchant, &[Target::Object(moon)]);
            if reload {
                next(&mut state);
                state = reload_mana_game(&state);
            }
            match settle(&mut state) {
                Some(Decision::ChooseEffectOption {
                    player,
                    source,
                    option_count,
                }) => assert_eq!((player, source, option_count), (actor, lair, 5)),
                other => panic!("expected the Lair's color, got {other:?}"),
            }
            assert_eq!(state.objects.get(moon).zone, Zone::Graveyard);
            if reload {
                state = reload_mana_game(&state);
            }
            // Black, in WUBRG order.
            act(&mut state, Action::ChooseEffectOption(2));
            settled(&mut state);
            assert_eq!(state.objects.get(lair).zone, Zone::Battlefield);
            assert_eq!(state.objects.get(lair).v4.chosen_color, Some(B));

            to_next_own_main(&mut state, actor);
            let there = state.objects.get(dress).zone == Zone::Battlefield;
            assert_eq!(there, elk, "{what}");
            cast_life(&mut state, actor);
            assert!(engine::object_has_type(&state, lair, CardType::Creature));
            assert_offers(&mut state, lair, &[B], &what);
            check_payment(&state, lair, B, true, &what);
            cast_dress_down(&mut state, actor);
            let colors: &[ManaColor] = if elk { &[B] } else { &[] };
            assert_offers(&mut state, lair, colors, &what);
            check_payment(&state, lair, B, elk, &what);
        }
    }
}

/// The game's records of the Dress Downs whose effect applies.
fn dress_downs(state: &mut GameState) -> &mut Vec<(ObjectLinkV4, u64)> {
    &mut state
        .eternal_v1
        .as_mut()
        .expect("Dress Down entered")
        .e7a
        .dress_downs
}

/// A game saved before #1540 in the middle of an activation that only lands
/// under Dress Down can pay for. They have no mana now, so the loaded game
/// stops at once, with nothing paid or changed.
#[test]
fn issue1540_an_old_save_that_counts_on_lands_without_mana_stops() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let lands =
            ["Tropical Island"; 2].map(|name| put(&mut state, actor, name, Zone::Battlefield));
        let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
        let spear = put(&mut state, actor, "Shadowspear", Zone::Battlefield);
        cast_dress_down(&mut state, actor);
        cast_life(&mut state, actor);

        // Without Dress Down's record the lands pay, as they did before.
        let mut old = state;
        let record = std::mem::take(dress_downs(&mut old));
        assert_eq!(record.len(), 1);
        // Equip {2}.
        act(&mut old, Action::ActivateAbility(spear, 1));
        match next(&mut old) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(angler)));
            }
            other => panic!("expected the equip target, got {other:?}"),
        }
        let mut continued = reload_mana_game(&old);
        act(&mut continued, Action::ChooseTarget(Target::Object(angler)));
        settled(&mut continued);
        assert_eq!(continued.objects.get(angler).attachments, [spear]);

        *dress_downs(&mut old) = record;
        let mut loaded = reload_mana_game(&old);
        for _ in 0..2 {
            assert_eq!(
                engine::advance_until_decision(&mut loaded),
                Decision::Halted {
                    mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                    source: spear,
                }
            );
        }
        let answer = Action::ChooseTarget(Target::Object(angler));
        assert!(engine::step(&mut loaded, answer).is_err());
        assert!(loaded.stack.is_empty());
        assert_eq!(loaded.objects.get(spear).v4.attached_to, None);
        for land in lands {
            assert!(!loaded.objects.get(land).tapped);
        }
    }
}

/// A Forest that Life made a creature, with Viridian Longbow. Dress Down is
/// newer than the attachment, so it takes Longbow's ability away. A game saved
/// before #1540 can be in the middle of using it. At the target choice the
/// loaded game stops with nothing paid. On the stack the ability no longer
/// depends on its source (113.7a), so it resolves.
#[test]
fn issue1540_an_old_save_with_longbows_ability_on_the_stack_plays_on() {
    for actor in [P0, P1] {
        let shot = Action::ChooseTarget(Target::Player(actor.opponent()));
        let mut state = game(actor);
        let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
        cast_life(&mut state, actor);
        equip_longbow(&mut state, actor, forest);
        cast_dress_down(&mut state, actor);
        assert!(saga_slots(&mut state, forest).is_empty());

        // Without Dress Down's record the Forest keeps the ability, as before.
        let mut old = state;
        let record = std::mem::take(dress_downs(&mut old));
        assert_eq!(saga_slots(&mut old, forest), [0]);
        act(&mut old, Action::ActivateAbility(forest, 0));
        assert!(matches!(next(&mut old), Decision::ChooseTargets { .. }));
        let mut choosing = old.clone();
        *dress_downs(&mut choosing) = record.clone();
        let mut loaded = reload_mana_game(&choosing);
        assert_eq!(
            engine::advance_until_decision(&mut loaded),
            Decision::Halted {
                mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                source: forest,
            }
        );
        assert!(!loaded.objects.get(forest).tapped);
        assert!(loaded.stack.is_empty());

        act(&mut old, shot);
        next(&mut old);
        assert_eq!(old.stack.len(), 1);
        *dress_downs(&mut old) = record;
        let mut loaded = reload_mana_game(&old);
        settled(&mut loaded);
        assert!(loaded.objects.get(forest).tapped);
        assert_eq!(loaded.players[actor.opponent().index()].life, 19);
    }
}

/// Uses Longbow's shot from `forest` on the other player, live and with a save
/// loaded at the target choice and with the shot on the stack.
fn check_longbow_shot(state: &GameState, actor: PlayerId, forest: ObjectId, what: &str) {
    let opponent = opponent_of(actor);
    for reload in [false, true] {
        let mut state = state.clone();
        assert_eq!(saga_slots(&mut state, forest), [0], "{what}");
        act(&mut state, Action::ActivateAbility(forest, 0));
        assert!(matches!(next(&mut state), Decision::ChooseTargets { .. }));
        if reload {
            state = reload_mana_game(&state);
        }
        act(&mut state, Action::ChooseTarget(Target::Player(opponent)));
        next(&mut state);
        assert_eq!(state.stack.len(), 1, "{what}");
        if reload {
            state = reload_mana_game(&state);
        }
        settled(&mut state);
        assert!(state.objects.get(forest).tapped, "{what}");
        assert_eq!(state.players[opponent.index()].life, 19, "{what}");
    }
}

/// Longbow attached after Dress Down came in is the newer effect, so the
/// Forest keeps the ability (613.7). A save plays on at the target choice and
/// with the ability on the stack.
#[test]
fn issue1540_longbow_attached_after_dress_down_still_works() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
        cast_life(&mut state, actor);
        cast_dress_down(&mut state, actor);
        equip_longbow(&mut state, actor, forest);
        check_longbow_shot(&state, actor, forest, "one Dress Down");
    }
}

/// Two Dress Downs, both creatures through Opalescence, except as named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pair {
    Creatures,
    OlderIsVehicle,
    NewerIsVehicle,
    /// Shifting Woodland became a copy of Dress Down, which leaves no record.
    OlderIsWoodland,
}

/// `actor`'s Shifting Woodland becomes a copy of Dress Down until end of turn.
fn woodland_as_dress_down(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let woodland = put(state, actor, "Shifting Woodland", Zone::Battlefield);
    for name in ["Lightning Bolt", "Mind Stone", "Island"] {
        put(state, actor, name, Zone::Graveyard);
    }
    let card = put(state, actor, "Dress Down", Zone::Graveyard);
    pool(state, actor, &[ManaColor::G; 2], 2);
    act(state, Action::ActivateAbility(woodland, 0));
    act(state, Action::ChooseTarget(Target::Object(card)));
    settled(state);
    assert_eq!(
        state.objects.get(woodland).card_def,
        state.objects.get(card).card_def
    );
    assert!(!engine::object_has_type(state, woodland, CardType::Land));
    woodland
}

/// A Forest that Life made a creature gets Longbow between two Dress Downs. If
/// Opalescence made both creatures, each takes the other's ability. That is a
/// loop, so the older one applies first and the newer one takes nothing
/// (613.8b): the Forest keeps Longbow's shot. The game doesn't work out which of
/// two Dress Downs applies to such a land. The Forest keeps the shot in every
/// case, as before #1540, also where the newer one should take it because only
/// that one is a Vehicle.
#[test]
fn issue1540_two_dress_downs_leave_the_longbow_between_them() {
    use ManaColor::W;
    for actor in [P0, P1] {
        for pair in [
            Pair::Creatures,
            Pair::OlderIsVehicle,
            Pair::NewerIsVehicle,
            Pair::OlderIsWoodland,
        ] {
            let what = format!("{pair:?}");
            let mut state = game(actor);
            let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
            cast_from_pool(&mut state, actor, "Opalescence", &[W, W], 2, &[]);
            let older = if pair == Pair::OlderIsWoodland {
                woodland_as_dress_down(&mut state, actor)
            } else {
                cast_dress_down(&mut state, actor)
            };
            cast_life(&mut state, actor);
            equip_longbow(&mut state, actor, forest);
            let newer = cast_dress_down(&mut state, actor);
            let recorded = if pair == Pair::OlderIsWoodland { 1 } else { 2 };
            assert_eq!(dress_downs(&mut state).len(), recorded, "{what}");
            let vehicle = match pair {
                Pair::OlderIsVehicle => Some(older),
                Pair::NewerIsVehicle => Some(newer),
                Pair::Creatures | Pair::OlderIsWoodland => None,
            };
            if let Some(vehicle) = vehicle {
                let targets = [Target::Object(vehicle)];
                cast_from_pool(&mut state, actor, SWIFT, &[W], 0, &targets);
            }
            for dress in [older, newer] {
                assert_eq!(
                    engine::object_has_type(&state, dress, CardType::Creature),
                    vehicle != Some(dress),
                    "{what}"
                );
            }
            check_longbow_shot(&state, actor, forest, &what);
        }
    }
}

// ---- Lands that became Vehicles (#1519) -----------------------------------------------

const NISSA: &str = "Nissa, Who Shakes the World";

/// Crew 5, which Swift Reconfiguration gives.
const CREW_5: u8 = 253;

/// `actor`'s Nissa makes `land` a creature with her +1.
fn animate_with_nissa(state: &mut GameState, actor: PlayerId, land: ObjectId) {
    let nissa = cast_from_pool(state, actor, NISSA, &[ManaColor::G; 2], 3, &[]);
    act(state, Action::ActivateAbility(nissa, 0));
    act(state, Action::ChooseTarget(Target::Object(land)));
    if matches!(next(state), Decision::ChooseTargets { .. }) {
        act(state, Action::FinishEffectSelection);
    }
    settled(state);
    assert!(engine::object_has_type(state, land, CardType::Creature));
}

/// Crews `vehicle` with `pilot` alone.
fn crew(state: &mut GameState, vehicle: ObjectId, pilot: ObjectId) {
    act(state, Action::ActivateAbility(vehicle, CREW_5));
    match next(state) {
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(pilot)));
        }
        other => panic!("expected the crew choice, got {other:?}"),
    }
    act(state, Action::ChooseEffectTarget(Target::Object(pilot)));
    act(state, Action::FinishEffectSelection);
    settled(state);
    assert!(state.objects.get(pilot).tapped);
    assert!(engine::object_has_type(state, vehicle, CardType::Creature));
}

/// The priority player's untapped land that became a Vehicle and has no mana
/// ability: no tap is offered or accepted, and no payment uses it.
fn check_vehicle_without_mana(state: &mut GameState, land: ObjectId, what: &str) {
    assert!(!state.objects.get(land).tapped, "{what}");
    assert!(engine::object_has_type(state, land, CardType::Artifact));
    assert!(!engine::object_has_type(state, land, CardType::Land));
    check_subtypes(state, land, &[Subtype::Vehicle], what);
    assert_offers(state, land, &[], what);
    reject_tap(state, Action::ActivateManaAbility(land));
    for color in COLORS {
        reject_tap(state, Action::ActivateManaAbilityChoice(land, color));
    }
    for color in [ManaColor::U, ManaColor::B, ManaColor::R, ManaColor::G] {
        check_payment(state, land, color, false, what);
    }
}

/// `land` loses its mana as a Vehicle, crewed or not. Once the Aura is gone it
/// has `types` and `colors` again.
fn check_mana_needs_a_land(
    (mut state, land): (GameState, ObjectId),
    actor: PlayerId,
    types: &[Subtype],
    colors: &[ManaColor],
    what: &str,
) {
    check_land(&mut state, land, types, colors, what);
    let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
    let targets = [Target::Object(land)];
    let swift = cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
    let mut crewed = state.clone();
    crew(&mut crewed, land, angler);
    for (game, creature) in [(state, false), (crewed, true)] {
        let what = format!("{what}, crewed: {creature}");
        for mut branch in [game.clone(), reload_mana_game(&game)] {
            assert_eq!(
                engine::object_has_type(&branch, land, CardType::Creature),
                creature,
                "{what}"
            );
            check_vehicle_without_mana(&mut branch, land, &what);
            remove_setter(&mut branch, actor, swift);
            check_land(&mut branch, land, types, colors, &what);
        }
    }
}

/// The mana of a basic land type needs a land (305.6). A Volcanic Island that
/// Nissa animated loses it as a Vehicle.
#[test]
fn issue1519_a_volcanic_island_has_no_mana_as_a_vehicle() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let land = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
        animate_with_nissa(&mut state, actor, land);
        let types = [Subtype::Elemental, Subtype::Island, Subtype::Mountain];
        let colors = [ManaColor::U, ManaColor::R];
        check_mana_needs_a_land((state, land), actor, &types, &colors, "Volcanic Island");
    }
}

/// The same for a land that is a creature by itself, and for an animated basic
/// land.
#[test]
fn issue1519_an_arbor_and_a_mountain_have_no_mana_as_vehicles() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
        let types = [Subtype::Dryad, Subtype::Forest];
        check_mana_needs_a_land((state, arbor), actor, &types, &[ManaColor::G], ARBOR);

        let mut state = game(actor);
        let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
        animate_with_cub(&mut state, actor, mountain);
        let types = [Subtype::Mountain];
        let red = [ManaColor::R];
        check_mana_needs_a_land((state, mountain), actor, &types, &red, "Mountain");
    }
}

/// The same for a Multiversal Passage that chose Island. It sets its own type.
#[test]
fn issue1519_a_multiversal_passage_has_no_mana_as_a_vehicle() {
    for actor in [P0, P1] {
        let passage = animated_passage(actor);
        let types = [Subtype::Island];
        check_mana_needs_a_land(passage, actor, &types, &[ManaColor::U], "Passage");
    }
}

/// Gush can return two Islands instead of its mana cost. That Passage is one
/// of them only while it is a land.
#[test]
fn issue1519_gush_cannot_return_a_multiversal_passage_that_is_a_vehicle() {
    for actor in [P0, P1] {
        let (mut state, passage) = animated_passage(actor);
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        state.objects.get_mut(island).tapped = true;
        let gush = put(&mut state, actor, "Gush", Zone::Hand);
        assert!(castable(&mut state, gush));
        let targets = [Target::Object(passage)];
        let swift = cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            assert!(!castable(&mut branch, gush));
            remove_setter(&mut branch, actor, swift);
            assert!(castable(&mut branch, gush));
        }
    }
}

/// `actor` plays the land `name`. Unlike a land that a test puts there, it has
/// the timestamp of its entry.
fn play_land(state: &mut GameState, actor: PlayerId, name: &str) -> ObjectId {
    let land = put(state, actor, name, Zone::Hand);
    act(state, Action::PlayLand(land));
    settled(state);
    let live = state.objects.get(land);
    assert_eq!(live.zone, Zone::Battlefield);
    assert!(live.v4.layer_timestamp.is_some());
    land
}

/// No effect gives a Tundra that became a Vehicle a land type or its mana,
/// whether it came before the Aura or after it. Without the Aura the Tundra
/// has what the effect gives a land.
#[test]
fn issue1519_added_and_set_land_types_do_not_reach_a_vehicle() {
    use ManaColor::{U, W};
    for actor in [P0, P1] {
        for (source, source_first) in [
            (URBORG, false),
            (URBORG, true),
            (YAVIMAYA, false),
            (YAVIMAYA, true),
            (MOON, false),
            (MOON, true),
            (MAGUS, false),
            (MAGUS, true),
            (HARBINGER, false),
            (HARBINGER, true),
            // These two need a land when they resolve.
            (COMPASS, true),
            (CHARM, true),
        ] {
            let what = format!("{source}, before the Aura: {source_first}");
            let mut state = game(actor);
            let tundra = put(&mut state, actor, "Tundra", Zone::Battlefield);
            let apply = |state: &mut GameState| {
                if SETTERS.contains(&source) {
                    cast_setter(state, actor, source);
                    let (land_type, color) = sets(source);
                    return (vec![land_type], vec![color]);
                }
                if source == URBORG || source == YAVIMAYA {
                    play_land(state, actor, source);
                    let (land_type, color) = if source == URBORG {
                        (Subtype::Swamp, ManaColor::B)
                    } else {
                        (Subtype::Forest, ManaColor::G)
                    };
                    let types = vec![Subtype::Plains, Subtype::Island, land_type];
                    return (types, sorted(&[W, U, color]));
                }
                let (land_type, colors) = give_land_type(state, actor, tundra, &[W, U], source);
                if source == CHARM {
                    (vec![land_type], colors)
                } else {
                    (vec![Subtype::Plains, Subtype::Island, land_type], colors)
                }
            };
            let early = source_first.then(|| apply(&mut state));
            cast_life(&mut state, actor);
            let targets = [Target::Object(tundra)];
            let swift = cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            let (types, colors) = match early {
                Some(given) => given,
                None => apply(&mut state),
            };
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                assert!(!engine::object_has_type(&branch, tundra, CardType::Land));
                check_subtypes(&branch, tundra, &[Subtype::Vehicle], &what);
                assert_offers(&mut branch, tundra, &[], &what);
                remove_setter(&mut branch, actor, swift);
                check_land(&mut branch, tundra, &types, &colors, &what);
            }
        }
    }
}

/// Navigator's Compass makes a Creeping Tar Pit a Mountain, Vision Charm makes
/// that an Island, and a later Urborg adds Swamp. Life animates both lands, and
/// Swift Reconfiguration makes the Tar Pit a Vehicle under Dress Down. Returns
/// the Tar Pit and the other player's Gurmag Angler.
fn charmed_tar_pit_vehicle(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    use ManaColor::{B, U, W};
    let mut state = game(actor);
    let tar_pit = put(&mut state, actor, TAR_PIT, Zone::Battlefield);
    let opponent = opponent_of(actor);
    let angler = put(&mut state, opponent, "Gurmag Angler", Zone::Battlefield);
    compass_adds(&mut state, actor, tar_pit, 3);
    charm_lands(&mut state, actor, [3, 1]);
    check_land(&mut state, tar_pit, &[Subtype::Island], &[U], "charmed");
    play_land(&mut state, actor, URBORG);
    let both = [Subtype::Island, Subtype::Swamp];
    check_land(&mut state, tar_pit, &both, &[U, B], "with Urborg");
    cast_life(&mut state, actor);
    let targets = [Target::Object(tar_pit)];
    cast_from_pool(&mut state, actor, SWIFT, &[W], 0, &targets);
    cast_dress_down(&mut state, actor);
    (state, tar_pit, angler)
}

/// That Vehicle has none of the land types, but both colors of its own ability.
/// That pays the {B} of Bitter Triumph, also after a reload at the choice of
/// the discard.
#[test]
fn issue1519_a_reconfigured_tar_pit_pays_black_after_vision_charm() {
    use mtg_kernel::engine::CastMode;
    use ManaColor::{B, U};
    for actor in [P0, P1] {
        let (mut state, tar_pit, angler) = charmed_tar_pit_vehicle(actor);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            assert!(!engine::object_has_type(&branch, tar_pit, CardType::Land));
            check_subtypes(&branch, tar_pit, &[Subtype::Vehicle], "a Vehicle");
            assert_offers(&mut branch, tar_pit, &[U, B], "a Vehicle");
            for color in [U, B] {
                check_payment(&branch, tar_pit, color, true, "a Vehicle");
            }
        }

        let discard = put(&mut state, actor, "Forest", Zone::Hand);
        let triumph = put(&mut state, actor, "Bitter Triumph", Zone::Hand);
        pool(&mut state, actor, &[], 1);
        cast(&mut state, triumph, &[]);
        loop {
            match next(&mut state) {
                // The discard, not 3 life.
                Decision::ChooseCastMode { .. } => {
                    act(&mut state, Action::ChooseCastMode(CastMode::Normal));
                }
                Decision::ChooseTargets { .. } => {
                    act(&mut state, Action::ChooseTarget(Target::Object(angler)));
                }
                Decision::Discard { choices, .. } => {
                    assert!(choices.contains(&discard));
                    break;
                }
                other => panic!("expected the card to discard, got {other:?}"),
            }
        }
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            act(&mut branch, Action::Discard(vec![discard]));
            settled(&mut branch);
            assert!(branch.objects.get(tar_pit).tapped);
            assert_eq!(branch.players[actor.index()].mana_pool, [0; 6]);
            assert_eq!(branch.objects.get(angler).zone, Zone::Graveyard);
        }
    }
}

/// Crewed, that Vehicle is a 1/1 artifact creature, the size Life gave it, and
/// Dress Down takes its mana as well. It attacks and deals its damage to the
/// player or to a blocker. On its controller's next turn it is only a Vehicle
/// again, with its own mana.
#[test]
fn issue1519_a_crewed_tar_pit_attacks_under_dress_down() {
    use ManaColor::{B, U};
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        let (mut state, tar_pit, angler) = charmed_tar_pit_vehicle(actor);
        let pilot = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
        crew(&mut state, tar_pit, pilot);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            assert!(engine::object_has_type(
                &branch,
                tar_pit,
                CardType::Artifact
            ));
            assert!(!engine::object_has_type(&branch, tar_pit, CardType::Land));
            check_subtypes(&branch, tar_pit, &[Subtype::Vehicle], "crewed");
            assert_eq!(engine::effective_power(&branch, tar_pit), 1);
            assert_eq!(engine::effective_toughness(&branch, tar_pit), 1);
            assert_offers(&mut branch, tar_pit, &[], "crewed");

            pass_until(&mut branch, |state| state.step == Step::DeclareAttackers);
            act(&mut branch, Action::DeclareAttackers(vec![tar_pit]));
            while !matches!(next(&mut branch), Decision::DeclareBlockers { .. }) {
                act(&mut branch, Action::Pass);
            }
            for blocked in [false, true] {
                let mut combat = reload_mana_game(&branch);
                let blocks = if blocked {
                    vec![(angler, tar_pit)]
                } else {
                    Vec::new()
                };
                act(&mut combat, Action::DeclareBlockers(blocks));
                pass_until(&mut combat, |state| state.step == Step::Main2);
                let life = combat.players[opponent.index()].life;
                if blocked {
                    assert_eq!(life, 20);
                    assert_eq!(combat.objects.get(angler).damage, 1);
                    assert_eq!(combat.objects.get(tar_pit).zone, Zone::Graveyard);
                    continue;
                }
                assert_eq!(life, 19);
                assert!(combat.objects.get(tar_pit).tapped);
                to_next_own_main(&mut combat, actor);
                assert!(!engine::object_has_type(
                    &combat,
                    tar_pit,
                    CardType::Creature
                ));
                check_subtypes(&combat, tar_pit, &[Subtype::Vehicle], "next turn");
                assert_offers(&mut combat, tar_pit, &[U, B], "next turn");
            }
        }
    }
}

/// An Urborg or Yavimaya that Nissa or Badgermole Cub made a creature loses its
/// ability even to a Dress Down that is Oko's Elk (#1603), but still adds its
/// type. It makes a Tundra a Swamp or Forest, but not a Celestial Colonnade that
/// became a Vehicle.
#[test]
fn issue1519_type_sources_beside_an_elk_dress_down_add_nothing_to_a_vehicle() {
    use ManaColor::{B, G, U, W};
    for actor in [P0, P1] {
        for (name, land_type, color) in
            [(URBORG, Subtype::Swamp, B), (YAVIMAYA, Subtype::Forest, G)]
        {
            for nissa in [true, false] {
                let what = format!("{name}, animated by Nissa: {nissa}");
                let mut state = game(actor);
                let source = put(&mut state, actor, name, Zone::Battlefield);
                if nissa {
                    animate_with_nissa(&mut state, actor, source);
                } else {
                    animate_with_cub(&mut state, actor, source);
                }
                let land = put(&mut state, actor, COLONNADE, Zone::Battlefield);
                pool(&mut state, actor, &[W, U], 3);
                act(&mut state, Action::ActivateAbility(land, 0));
                settled(&mut state);
                let targets = [Target::Object(land)];
                cast_from_pool(&mut state, actor, SWIFT, &[W], 0, &targets);
                let dress = cast_dress_down(&mut state, actor);
                coat_and_make_elk(&mut state, actor, dress);
                // Only the Vehicle is left to pay with.
                state.objects.get_mut(source).tapped = true;
                for mut branch in [state.clone(), reload_mana_game(&state)] {
                    assert!(engine::object_has_type(&branch, source, CardType::Creature));
                    assert!(!engine::object_has_type(&branch, land, CardType::Land));
                    check_subtypes(&branch, land, &[Subtype::Vehicle], &what);
                    assert_offers(&mut branch, land, &[W, U], &what);
                    reject_tap(&branch, Action::ActivateManaAbilityChoice(land, color));
                    check_payment(&branch, land, color, false, &what);
                    check_payment(&branch, land, U, true, &what);

                    let tundra = put(&mut branch, actor, "Tundra", Zone::Battlefield);
                    let types = [Subtype::Plains, Subtype::Island, land_type];
                    check_land(&mut branch, tundra, &types, &[W, U, color], &what);
                }
            }
        }
    }
}

/// Nissa adds {G} when her controller taps a Forest. Beside Yavimaya that is
/// every land, but not a Celestial Colonnade that became a Vehicle.
#[test]
fn issue1519_nissa_adds_nothing_for_a_vehicle_beside_yavimaya() {
    use ManaColor::{G, U, W};
    for actor in [P0, P1] {
        let mut state = game(actor);
        let land = put(&mut state, actor, COLONNADE, Zone::Battlefield);
        put(&mut state, actor, YAVIMAYA, Zone::Battlefield);
        cast_from_pool(&mut state, actor, NISSA, &[G; 2], 3, &[]);
        pool(&mut state, actor, &[W, U], 3);
        act(&mut state, Action::ActivateAbility(land, 0));
        settled(&mut state);
        let mut vehicle = state.clone();
        let targets = [Target::Object(land)];
        cast_from_pool(&mut vehicle, actor, SWIFT, &[W], 0, &targets);
        for (game, green) in [(state, 1), (vehicle, 0)] {
            for mut branch in [game.clone(), reload_mana_game(&game)] {
                act(&mut branch, Action::ActivateManaAbilityChoice(land, W));
                assert!(branch.objects.get(land).tapped);
                assert_eq!(mana(&branch, actor, W), 1);
                assert_eq!(mana(&branch, actor, G), green);
            }
        }
    }
}

/// Chapter I of Urza's Saga gave `actor`'s Thespian's Stage "{T}: Add {C}".
/// As a copy of Volcanic Island it has that ability beside the two of its land
/// types. Life makes it a creature and Swift Reconfiguration a Vehicle.
/// Returns the Stage and the Aura.
fn saga_stage_as_vehicle(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    use ManaColor::{C, R, U};
    let (mut state, stage) = stage_waiting_for_chapter_two(actor);
    settled(&mut state);
    change_saga_copy(&mut state, actor, stage, "Volcanic Island");
    to_next_own_main(&mut state, actor);
    assert_offers(&mut state, stage, &[U, R, C], "a land");
    cast_life(&mut state, actor);
    let targets = [Target::Object(stage)];
    let swift = cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
    assert!(!engine::object_has_type(&state, stage, CardType::Land));
    (state, stage, swift)
}

/// The Stage that became a Vehicle has its {C} by hand, and it pays the {C} of
/// a Thought-Knot Seer beside three blue mana. Without `pays` neither works.
fn check_saga_mana(state: &GameState, actor: PlayerId, stage: ObjectId, pays: bool, what: &str) {
    use ManaColor::{C, R, U};
    for mut branch in [state.clone(), reload_mana_game(state)] {
        let offered: &[ManaColor] = if pays { &[C] } else { &[] };
        assert_offers(&mut branch, stage, offered, what);
        for color in [U, R] {
            reject_tap(&branch, Action::ActivateManaAbilityChoice(stage, color));
        }
        if !pays {
            reject_tap(&branch, Action::ActivateManaAbilityChoice(stage, C));
        }
        let seer = put(&mut branch, actor, "Thought-Knot Seer", Zone::Hand);
        pool(&mut branch, actor, &[U; 3], 0);
        assert_eq!(castable(&mut branch, seer), pays, "{what}");
        if pays {
            cast(&mut branch, seer, &[]);
            settled_choosing_first(&mut branch);
            assert!(branch.objects.get(stage).tapped, "{what}");
            assert_eq!(branch.objects.get(seer).zone, Zone::Battlefield);
        }
    }
}

/// As a Vehicle only the ability of chapter I is left. It is offered by hand
/// and pays the {C} of a spell.
#[test]
fn issue1519_a_vehicle_keeps_the_mana_of_urzas_sagas_first_chapter() {
    use ManaColor::{C, R, U};
    for actor in [P0, P1] {
        let (mut state, stage, swift) = saga_stage_as_vehicle(actor);
        check_saga_mana(&state, actor, stage, true, "a Vehicle");
        for color in [U, R] {
            check_payment(&state, stage, color, false, "a Vehicle");
        }
        remove_setter(&mut state, actor, swift);
        assert_offers(&mut state, stage, &[U, R, C], "a land again");
    }
}

/// Karn, the Great Creator stops the abilities of an opponent's artifacts, and
/// Clarion Conqueror those of every artifact. Then the Vehicle has no {C}
/// either, by hand or in a payment. Its controller's own Karn changes nothing.
#[test]
fn issue1519_a_locked_vehicle_has_no_mana_from_the_saga() {
    const KARN: &str = "Karn, the Great Creator";
    const CONQUEROR: &str = "Clarion Conqueror";
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        let (state, stage, _) = saga_stage_as_vehicle(actor);
        for (name, controller, pays) in [
            (KARN, opponent, false),
            (KARN, actor, true),
            (CONQUEROR, opponent, false),
            (CONQUEROR, actor, false),
        ] {
            let what = format!("{name}, own: {}", controller == actor);
            let mut state = state.clone();
            // Entering gives Karn his loyalty.
            let source = put(&mut state, controller, name, Zone::Hand);
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(source, Zone::Battlefield),
            );
            settled(&mut state);
            assert_eq!(state.objects.get(source).zone, Zone::Battlefield);
            check_saga_mana(&state, actor, stage, pays, &what);
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(source, Zone::Graveyard),
            );
            settled(&mut state);
            check_saga_mana(&state, actor, stage, true, &what);
        }
    }
}

/// Braided Net taps the Vehicle and locks it while it stays tapped. It has its
/// {C} again once it has untapped.
#[test]
fn issue1519_a_tapped_vehicle_has_no_mana_from_the_saga() {
    for actor in [P0, P1] {
        let (state, stage, _) = saga_stage_as_vehicle(actor);
        for by_net in [false, true] {
            let what = format!("tapped by Braided Net: {by_net}");
            let mut state = state.clone();
            if by_net {
                let blue = [ManaColor::U];
                let net = cast_from_pool(&mut state, actor, "Braided Net", &blue, 2, &[]);
                act(&mut state, Action::ActivateAbility(net, 0));
                act(&mut state, Action::ChooseTarget(Target::Object(stage)));
                settled(&mut state);
            } else {
                state.objects.get_mut(stage).tapped = true;
            }
            assert!(state.objects.get(stage).tapped, "{what}");
            check_saga_mana(&state, actor, stage, false, &what);
            to_next_own_main(&mut state, actor);
            assert!(!state.objects.get(stage).tapped, "{what}");
            check_saga_mana(&state, actor, stage, true, &what);
        }
    }
}

/// The {C} has the tap symbol in its cost. A Vehicle that came under its
/// controller's control this turn has it until it is crewed. Then it is a
/// creature with summoning sickness. One that was there before keeps it.
#[test]
fn issue1519_a_crewed_vehicle_with_summoning_sickness_has_no_mana_from_the_saga() {
    for actor in [P0, P1] {
        let (state, stage, _) = saga_stage_as_vehicle(actor);
        for sick in [false, true] {
            let what = format!("summoning sick: {sick}");
            let mut state = state.clone();
            state.objects.get_mut(stage).summoning_sick = sick;
            let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
            check_saga_mana(&state, actor, stage, true, &what);
            crew(&mut state, stage, angler);
            let what = format!("{what}, crewed");
            check_saga_mana(&state, actor, stage, !sick, &what);
        }
    }
}

/// Spreading Seas makes a Tundra or an animated Creeping Tar Pit an Island.
/// When the land becomes a Vehicle, the Seas can't enchant it any more and
/// leaves. The Vehicle has no Island type and only mana of its own: none for
/// the Tundra, {U} and {B} for the Tar Pit.
#[test]
fn issue1519_spreading_seas_leaves_a_land_that_becomes_a_vehicle() {
    use ManaColor::{B, U, W};
    type Case<'a> = (
        &'a str,
        &'a [Subtype],
        &'a [Subtype],
        &'a [ManaColor],
        &'a [ManaColor],
    );
    // Its types, those under the Seas, its colors, those of the Vehicle.
    let tundra = [Subtype::Plains, Subtype::Island];
    let pit = [Subtype::Elemental, Subtype::Island];
    let cases: [Case; 2] = [
        ("Tundra", &tundra, &tundra[1..], &[W, U], &[]),
        (TAR_PIT, &pit[..1], &pit, &[U, B], &[U, B]),
    ];
    for actor in [P0, P1] {
        for (name, own, under_seas, colors, vehicle) in cases {
            let mut state = game(actor);
            let land = put(&mut state, actor, name, Zone::Battlefield);
            if name == TAR_PIT {
                pool(&mut state, actor, &[U, B], 1);
                act(&mut state, Action::ActivateAbility(land, 0));
                settled(&mut state);
            } else {
                cast_life(&mut state, actor);
            }
            let targets = [Target::Object(land)];
            let seas = cast_from_pool(&mut state, actor, "Spreading Seas", &[U], 1, &targets);
            check_land(&mut state, land, under_seas, &[U], name);
            let swift = cast_from_pool(&mut state, actor, SWIFT, &[W], 0, &targets);
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                assert_eq!(branch.objects.get(seas).zone, Zone::Graveyard);
                assert!(!engine::object_has_type(&branch, land, CardType::Land));
                check_subtypes(&branch, land, &[Subtype::Vehicle], name);
                assert_offers(&mut branch, land, vehicle, name);
                check_payment(&branch, land, B, name == TAR_PIT, name);
                remove_setter(&mut branch, actor, swift);
                check_land(&mut branch, land, own, colors, name);
            }
        }
    }
}

/// Daze can return an Island instead of its mana cost. The Multiversal Passage
/// that chose Island is one only while it is a land.
#[test]
fn issue1519_daze_cannot_return_a_multiversal_passage_that_is_a_vehicle() {
    for actor in [P0, P1] {
        let (mut state, passage) = animated_passage(actor);
        let castable_beside_a_spell = |state: &GameState| {
            let mut state = state.clone();
            let daze = put(&mut state, actor, "Daze", Zone::Hand);
            let ritual = put(&mut state, actor, "Dark Ritual", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::B], 0);
            cast(&mut state, ritual, &[]);
            castable(&mut state, daze)
        };
        assert!(castable_beside_a_spell(&state));
        let targets = [Target::Object(passage)];
        let swift = cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            assert!(!castable_beside_a_spell(&branch));
            remove_setter(&mut branch, actor, swift);
            assert!(castable_beside_a_spell(&branch));
        }
    }
}

// Games saved before #1519 in the middle of a cast. While Swift Reconfiguration
// has another Aura's definition, the land has the type and the mana that the
// Vehicle had before #1519. That is only a fixture. It shows what the checks do
// with such a position, and doesn't replace a save that the older version wrote.

/// Runs `cast` in a game with the older rule for the Vehicle that `swift`
/// makes, or with `new` in the game as it is, and returns its reload.
fn saved_during_a_cast(
    mut state: GameState,
    swift: ObjectId,
    new: bool,
    cast: impl FnOnce(&mut GameState),
) -> GameState {
    let swift_card = state.objects.get(swift).card_def;
    if !new {
        state.objects.get_mut(swift).card_def = card_id_by_name("Rancor").unwrap();
    }
    cast(&mut state);
    state.objects.get_mut(swift).card_def = swift_card;
    reload_mana_game(&state)
}

/// Nothing was paid, moved or committed between the two.
fn check_nothing_happened(before: &GameState, after: &GameState) {
    assert!(after.players == before.players);
    assert!(after.objects == before.objects);
    assert!(after.stack == before.stack);
    let [old, new] = [before, after].map(|state| state.engine.event_history.len());
    assert_eq!(old, new);
}

/// The loaded game gets `answer` at once, before it has looked at its decision
/// again. It refuses that, and nothing happens. Returns the game after it.
fn refuses_at_once(loaded: &GameState, answer: Action) -> GameState {
    let mut game = loaded.clone();
    let result = engine::step(&mut game, answer.clone());
    assert!(result.is_err(), "{answer:?}");
    check_nothing_happened(loaded, &game);
    game
}

/// `actor`'s Multiversal Passage that chose Island is a Vehicle. Beside it are
/// `count` tapped Islands, and `spell` is in hand.
fn passage_vehicle_beside_islands(
    actor: PlayerId,
    count: usize,
    spell: &str,
) -> (GameState, [ObjectId; 3], Vec<ObjectId>) {
    let (mut state, passage) = animated_passage(actor);
    let targets = [Target::Object(passage)];
    let swift = cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
    let islands = (0..count)
        .map(|_| {
            let island = put(&mut state, actor, "Island", Zone::Battlefield);
            state.objects.get_mut(island).tapped = true;
            island
        })
        .collect();
    let spell = put(&mut state, actor, spell, Zone::Hand);
    (state, [passage, swift, spell], islands)
}

/// The permanents that Gush can return now, with one left to choose.
fn last_gush_choice(state: &mut GameState) -> Vec<ObjectId> {
    match next(state) {
        Decision::ChooseCostTargets {
            remaining,
            candidates,
            ..
        } => {
            assert_eq!(remaining, 1);
            candidates
        }
        other => panic!("expected the Islands for Gush, got {other:?}"),
    }
}

/// The first of Gush's two Islands is chosen. If it was the Vehicle, the older
/// save stops and nothing is paid. If it was a real Island, the game goes on.
/// It no longer offers or accepts the Vehicle, and a real Island pays. The mana
/// cost is in the pool all the time, and none of it is used.
#[test]
fn issue1519_an_old_save_while_gush_returns_islands() {
    use mtg_kernel::engine::CastMode;
    for actor in [P0, P1] {
        for (vehicle_chosen, new) in [(true, false), (false, false), (false, true)] {
            let (mut state, [passage, swift, gush], islands) =
                passage_vehicle_beside_islands(actor, 3, "Gush");
            pool(&mut state, actor, &[ManaColor::U], 4);
            let first = if vehicle_chosen { passage } else { islands[0] };
            let mut loaded = saved_during_a_cast(state, swift, new, |state| {
                act(state, Action::CastSpell(gush));
                act(state, Action::ChooseCastMode(CastMode::Alternative));
                act(state, Action::ChooseCostTarget(first));
                let offered = last_gush_choice(state);
                assert_eq!(offered.contains(&passage), !vehicle_chosen && !new);
            });
            if vehicle_chosen {
                let before = loaded.clone();
                refuses_at_once(&loaded, Action::ChooseCostTarget(islands[0]));
                refuses_at_once(&loaded, Action::ChooseCastMode(CastMode::Normal));
                assert_eq!(
                    engine::advance_until_decision(&mut loaded),
                    Decision::Halted {
                        mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                        source: gush,
                    }
                );
                assert!(engine::step(&mut loaded, Action::ChooseCostTarget(islands[0])).is_err());
                check_nothing_happened(&before, &loaded);
                continue;
            }
            assert_eq!(last_gush_choice(&mut loaded), islands[1..]);
            reject_tap(&loaded, Action::ChooseCostTarget(passage));
            reject_tap(&loaded, Action::ChooseCastMode(CastMode::Normal));
            act(&mut loaded, Action::ChooseCostTarget(islands[1]));
            next(&mut loaded);
            assert_eq!(mana_left(&loaded, actor), 5);
            assert_eq!(loaded.stack.last().unwrap().source, gush);
            for (land, zone) in [
                (islands[0], Zone::Hand),
                (islands[1], Zone::Hand),
                (islands[2], Zone::Battlefield),
                (passage, Zone::Battlefield),
            ] {
                assert_eq!(loaded.objects.get(land).zone, zone);
            }
        }
    }
}

fn mana_left(state: &GameState, player: PlayerId) -> u8 {
    state.players[player.index()].mana_pool.iter().sum()
}

/// `passage_vehicle_beside_islands` with Gush, or with Daze and a Dark Ritual
/// on the stack for it. Returns the Ritual as well.
fn cost_choice_board(
    actor: PlayerId,
    count: usize,
    name: &str,
) -> (GameState, [ObjectId; 3], Vec<ObjectId>, Option<ObjectId>) {
    let (mut state, ids, islands) = passage_vehicle_beside_islands(actor, count, name);
    let ritual = (name == "Daze").then(|| {
        let ritual = put(&mut state, actor, "Dark Ritual", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::B], 0);
        cast(&mut state, ritual, &[]);
        next(&mut state);
        assert_eq!(state.stack.len(), 1);
        ritual
    });
    (state, ids, islands, ritual)
}

/// Casts `spell`, Daze on the `ritual`, and returns the decision after that.
fn announce(state: &mut GameState, spell: ObjectId, ritual: Option<ObjectId>) -> Decision {
    act(state, Action::CastSpell(spell));
    if let Some(ritual) = ritual {
        act(state, Action::ChooseTarget(Target::Object(ritual)));
    }
    next(state)
}

fn check_both_costs_offered(decision: &Decision) {
    use mtg_kernel::engine::CastMode;
    match decision {
        Decision::ChooseCastMode { options, .. } => {
            assert_eq!(options.len(), 2);
            assert!(options.contains(&CastMode::Normal));
            assert!(options.contains(&CastMode::Alternative));
        }
        other => panic!("expected the choice of the cost, got {other:?}"),
    }
}

/// The choice between the mana cost and returned Islands is open for Gush or
/// Daze, and the Vehicle was one of the Islands. After loading, only the mana
/// cost can be paid. An answer that comes at once is refused and pays nothing.
/// Then the game pays the mana without asking, exactly once, as a new game does
/// in this position.
#[test]
fn issue1519_an_old_save_with_only_the_mana_cost_left_pays_it_once() {
    use mtg_kernel::engine::CastMode;
    for actor in [P0, P1] {
        for (name, count, cost) in [("Gush", 1, 5), ("Daze", 0, 2)] {
            let (mut state, [passage, swift, spell], islands, ritual) =
                cost_choice_board(actor, count, name);
            // Enough for two payments.
            pool(&mut state, actor, &[ManaColor::U; 2], 2 * (cost - 1));
            let mut fresh = state.clone();
            let loaded = saved_during_a_cast(state, swift, false, |state| {
                check_both_costs_offered(&announce(state, spell, ritual));
            });
            let now = announce(&mut fresh, spell, ritual);
            assert!(matches!(now, Decision::CastSpellOrPass { .. }), "{now:?}");

            let refused = [CastMode::Alternative, CastMode::Normal]
                .map(|mode| refuses_at_once(&loaded, Action::ChooseCastMode(mode)));
            for mut game in refused.into_iter().chain([loaded]) {
                let now = next(&mut game);
                assert!(matches!(now, Decision::CastSpellOrPass { .. }), "{now:?}");
                reject_tap(&game, Action::ChooseCastMode(CastMode::Alternative));
                check_nothing_happened(&fresh, &game);
                assert_eq!(game.stack.last().unwrap().source, spell);
                assert_eq!(mana_left(&game, actor), cost);
                for &land in islands.iter().chain([&passage]) {
                    assert_eq!(game.objects.get(land).zone, Zone::Battlefield);
                }
            }
        }
    }
}

/// With enough real Islands both costs are still there. The game asks again, or
/// takes the answer at once, and does what was chosen. The Vehicle stays.
#[test]
fn issue1519_an_old_save_with_both_costs_left_keeps_the_choice() {
    use mtg_kernel::engine::CastMode;
    for actor in [P0, P1] {
        for (name, count, cost, new) in [
            ("Gush", 2, 5, false),
            ("Gush", 2, 5, true),
            ("Daze", 1, 2, false),
            ("Daze", 1, 2, true),
        ] {
            let (mut state, [passage, swift, spell], islands, ritual) =
                cost_choice_board(actor, count, name);
            pool(&mut state, actor, &[ManaColor::U], cost - 1);
            let loaded = saved_during_a_cast(state, swift, new, |state| {
                check_both_costs_offered(&announce(state, spell, ritual));
            });
            for (mode, left, zone) in [
                (CastMode::Normal, 0, Zone::Battlefield),
                (CastMode::Alternative, cost, Zone::Hand),
            ] {
                for at_once in [true, false] {
                    let mut game = loaded.clone();
                    if !at_once {
                        check_both_costs_offered(&next(&mut game));
                    }
                    engine::step(&mut game, Action::ChooseCastMode(mode)).unwrap();
                    let now = next(&mut game);
                    assert!(matches!(now, Decision::CastSpellOrPass { .. }), "{now:?}");
                    assert_eq!(game.stack.last().unwrap().source, spell);
                    assert_eq!(mana_left(&game, actor), left);
                    assert_eq!(game.objects.get(passage).zone, Zone::Battlefield);
                    for &island in &islands {
                        assert_eq!(game.objects.get(island).zone, zone);
                    }
                }
            }
        }
    }
}

/// The Vehicle was one of the Islands and also the only source of the {U} in
/// the mana cost. No cost is left, so the game takes the announcement back: the
/// card is in hand, nothing is paid, and the spell below it stays.
#[test]
fn issue1519_an_old_save_with_no_cost_left_takes_the_cast_back() {
    use mtg_kernel::engine::CastMode;
    for actor in [P0, P1] {
        for (name, count, generic) in [("Gush", 1, 4), ("Daze", 0, 1)] {
            let (mut state, [passage, swift, spell], islands, ritual) =
                cost_choice_board(actor, count, name);
            pool(&mut state, actor, &[], generic);
            let below = state.stack.clone();
            let loaded = saved_during_a_cast(state, swift, false, |state| {
                check_both_costs_offered(&announce(state, spell, ritual));
            });
            let refused = [CastMode::Alternative, CastMode::Normal]
                .map(|mode| refuses_at_once(&loaded, Action::ChooseCastMode(mode)));
            for mut game in refused.into_iter().chain([loaded]) {
                assert!(!castable(&mut game, spell));
                assert_eq!(game.objects.get(spell).zone, Zone::Hand);
                assert!(game.stack == below);
                assert_eq!(mana_left(&game, actor), generic);
                assert!(!game.objects.get(passage).tapped);
                for &land in islands.iter().chain([&passage]) {
                    assert_eq!(game.objects.get(land).zone, Zone::Battlefield);
                }
            }
        }
    }
}

/// Returning Islands was already chosen as the cost, once with a first Island.
/// The real Islands are just enough, so the game returns them without asking.
/// It never changes to the mana cost, although that is in the pool.
#[test]
fn issue1519_an_old_save_that_chose_to_return_islands_pays_no_mana() {
    use mtg_kernel::engine::CastMode;
    for actor in [P0, P1] {
        for (name, count, cost, first) in [
            ("Gush", 2, 5, false),
            ("Gush", 2, 5, true),
            ("Daze", 1, 2, false),
        ] {
            let (mut state, [passage, swift, spell], islands, ritual) =
                cost_choice_board(actor, count, name);
            pool(&mut state, actor, &[ManaColor::U], cost - 1);
            let loaded = saved_during_a_cast(state, swift, false, |state| {
                check_both_costs_offered(&announce(state, spell, ritual));
                act(state, Action::ChooseCastMode(CastMode::Alternative));
                if first {
                    act(state, Action::ChooseCostTarget(islands[0]));
                }
                match next(state) {
                    Decision::ChooseCostTargets { candidates, .. } => {
                        assert!(candidates.contains(&passage));
                    }
                    other => panic!("expected an Island to return, got {other:?}"),
                }
            });
            let refused = [
                Action::ChooseCastMode(CastMode::Normal),
                Action::ChooseCostTarget(passage),
            ]
            .map(|answer| refuses_at_once(&loaded, answer));
            for mut game in refused.into_iter().chain([loaded]) {
                let now = next(&mut game);
                assert!(matches!(now, Decision::CastSpellOrPass { .. }), "{now:?}");
                assert_eq!(game.stack.last().unwrap().source, spell);
                assert_eq!(mana_left(&game, actor), cost);
                assert_eq!(game.objects.get(passage).zone, Zone::Battlefield);
                for &island in &islands {
                    assert_eq!(game.objects.get(island).zone, Zone::Hand);
                }
            }
        }
    }
}

/// Daze is choosing its target, and only the Vehicle could be returned for it.
/// The target is still legal. After it the game takes the announcement back,
/// as it does with every cast that can't be paid: Daze is in hand and nothing
/// is paid. With an Island the cast goes on, and so does a new save.
#[test]
fn issue1519_an_old_save_while_daze_chooses_its_target() {
    for actor in [P0, P1] {
        for (islands, new) in [(0, false), (1, false), (1, true)] {
            let (mut state, [passage, swift, daze], islands) =
                passage_vehicle_beside_islands(actor, islands, "Daze");
            let ritual = put(&mut state, actor, "Dark Ritual", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::B], 0);
            cast(&mut state, ritual, &[]);
            let mut loaded = saved_during_a_cast(state, swift, new, |state| {
                act(state, Action::CastSpell(daze));
                assert!(matches!(next(state), Decision::ChooseTargets { .. }));
            });
            act(&mut loaded, Action::ChooseTarget(Target::Object(ritual)));
            assert!(matches!(
                next(&mut loaded),
                Decision::CastSpellOrPass { .. }
            ));
            assert_eq!(loaded.objects.get(passage).zone, Zone::Battlefield);
            let Some(&island) = islands.first() else {
                assert_eq!(loaded.objects.get(daze).zone, Zone::Hand);
                assert_eq!(loaded.stack.len(), 1);
                assert!(!castable(&mut loaded, daze));
                continue;
            };
            assert_eq!(loaded.stack.last().unwrap().source, daze);
            assert_eq!(loaded.objects.get(island).zone, Zone::Hand);
        }
    }
}

/// Kiora's Dismissal is choosing its targets, and only a Volcanic Island that
/// became a Vehicle could pay for it. Saved before #1519, when it still had
/// its mana, the game stops with nothing chosen or paid. With an Island the
/// cast goes on, and so does a new save.
#[test]
fn issue1519_an_old_save_that_counts_on_the_mana_of_a_vehicle_stops() {
    for actor in [P0, P1] {
        for (island, new) in [(false, false), (true, false), (true, true)] {
            let mut state = game(actor);
            let volcanic = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
            animate_with_cub(&mut state, actor, volcanic);
            let targets = [Target::Object(volcanic)];
            let swift = cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            let island = island.then(|| put(&mut state, actor, "Island", Zone::Battlefield));
            let dismissal = put(&mut state, actor, "Kiora's Dismissal", Zone::Hand);
            let mut loaded = saved_during_a_cast(state, swift, new, |state| {
                act(state, Action::CastSpell(dismissal));
                match next(state) {
                    Decision::ChooseTargets { legal_targets, .. } => {
                        assert_eq!(legal_targets, [Target::Object(swift)]);
                    }
                    other => panic!("expected the targets, got {other:?}"),
                }
            });
            let target = Action::ChooseTarget(Target::Object(swift));
            let Some(island) = island else {
                let before = loaded.clone();
                assert_eq!(
                    engine::advance_until_decision(&mut loaded),
                    Decision::Halted {
                        mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                        source: dismissal,
                    }
                );
                assert!(engine::step(&mut loaded, target).is_err());
                assert!(loaded.players == before.players);
                assert!(loaded.objects == before.objects);
                assert!(loaded.stack == before.stack);
                continue;
            };
            act(&mut loaded, target);
            if matches!(next(&mut loaded), Decision::ChooseTargets { .. }) {
                act(&mut loaded, Action::FinishEffectSelection);
            }
            settled(&mut loaded);
            assert!(loaded.objects.get(island).tapped);
            assert!(!loaded.objects.get(volcanic).tapped);
            assert_eq!(loaded.objects.get(swift).zone, Zone::Hand);
            let types = [Subtype::Island, Subtype::Mountain];
            let colors = [ManaColor::U, ManaColor::R];
            check_land(&mut loaded, volcanic, &types, &colors, "a land again");
        }
    }
}

/// Every land card with a basic land type taps for exactly the colors of its
/// types and has no other mana ability. That is why a card that lost the types
/// has no mana left from its definition. A card that breaks this needs its own
/// rule.
#[test]
fn issue1519_lands_with_basic_types_have_only_the_mana_of_those_types() {
    let mut seen = 0;
    for def in CARD_DEFS.iter().filter(|def| def.is_land) {
        let expected: Vec<ManaColor> = [
            (Subtype::Plains, ManaColor::W),
            (Subtype::Island, ManaColor::U),
            (Subtype::Swamp, ManaColor::B),
            (Subtype::Mountain, ManaColor::R),
            (Subtype::Forest, ManaColor::G),
        ]
        .into_iter()
        .filter(|(subtype, _)| def.subtypes.contains(subtype))
        .map(|(_, color)| color)
        .collect();
        if expected.is_empty() {
            continue;
        }
        seen += 1;
        assert_eq!(sorted(def.mana_ability_choices), expected, "{}", def.name);
        assert!(def.mana_ability_def.is_none(), "{}", def.name);
        assert!(def.additional_mana_abilities.is_empty(), "{}", def.name);
        assert!(def.restricted_mana_abilities.is_empty(), "{}", def.name);
    }
    assert!(seen >= 5);
}
