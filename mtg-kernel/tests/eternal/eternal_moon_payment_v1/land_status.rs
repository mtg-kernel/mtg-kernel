//! A permanent that stops being a land has no land types (205.1a, 205.3d).
//! Dress Down takes the abilities of every land that is a creature, but not
//! the land types that effects set or add in layer 4 (613.1, 613.6).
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
/// so it takes nothing from a land (613.8a), whichever came first: Life or the
/// +1. A second Dress Down that still has its ability does.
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
                let second = cast_dress_down(&mut branch, actor);
                check_dressed_down(&branch, actor, (land, second), (&dual, &[U, G]), &what);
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

/// Opalescence makes two Dress Downs creatures. Neither counts as one that
/// lost its ability: an animated land still has no mana.
#[test]
fn issue1540_dress_downs_that_are_creatures_still_take_a_lands_mana() {
    use ManaColor::{G, U, W};
    let dual = [Subtype::Forest, Subtype::Island];
    for actor in [P0, P1] {
        for second in [false, true] {
            let what = format!("Opalescence, two Dress Downs: {second}");
            let mut state = game(actor);
            let land = put(&mut state, actor, "Tropical Island", Zone::Battlefield);
            cast_from_pool(&mut state, actor, "Opalescence", &[W, W], 2, &[]);
            let dress = cast_dress_down(&mut state, actor);
            if second {
                cast_dress_down(&mut state, actor);
            }
            cast_life(&mut state, actor);
            assert!(engine::object_has_type(&state, dress, CardType::Creature));
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                check_land(&mut branch, land, &dual, &[], &what);
                for color in [U, G] {
                    reject_tap(&branch, Action::ActivateManaAbilityChoice(land, color));
                }
                check_payment(&branch, land, U, false, &what);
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
/// Vehicle it is no land but keeps the type and the mana. Once the Aura is
/// gone it is a land again.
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
        check_subtypes(&branch, land, &[Subtype::Vehicle, land_type], what);
        assert_offers(&mut branch, land, colors, what);

        // Its own animation is still there to activate.
        let mut funded = branch.clone();
        pool(&mut funded, actor, own, 3);
        assert!(first_ability_offered(&mut funded, land), "{what}");

        remove_setter(&mut branch, actor, swift);
        check_land(&mut branch, land, &types, colors, what);
    }
}

/// By the rules an animated land that becomes a Vehicle loses an added land
/// type and its mana. It keeps them here, as before #1496.
#[test]
fn issue1496_a_reconfigured_creature_land_keeps_added_land_types_as_before() {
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

/// Under Dress Down a creature Urborg or Yavimaya still adds its land type to
/// lands (613.6), but not to a land that became a Vehicle, as before #1540.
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
            assert_offers(&mut state, land, &[W, U, color], "before Dress Down");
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
                assert_offers(&mut branch, land, &[W, U, color], "Dress Down gone");
            }
        }
    }
}

/// An Urza's Saga whose first chapter was countered has no mana of its own. As
/// a Vehicle it gets none from an Urborg or Yavimaya under Dress Down either,
/// neither by hand nor in a payment.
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
            cast_dress_down(&mut state, actor);
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                assert!(!engine::object_has_type(&branch, saga, CardType::Land));
                assert_offers(&mut branch, saga, &[], name);
                reject_tap(&branch, Action::ActivateManaAbility(saga));
                check_payment(&branch, saga, color, false, name);
            }
        }
    }
}

/// By the rules a Tropical Island that became a Vehicle has no mana at all:
/// its abilities came with the land types it lost (305.6). Without Harbinger
/// it still taps for both colors here. Harbinger leaves it blue, as before
/// #1496, and gives it no green to cast Llanowar Elves with.
#[test]
fn issue1496_harbinger_leaves_a_reconfigured_dual_land_only_blue() {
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
            cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            if !setter_first {
                assert_offers(&mut state, tropical, &[U, G], "before Harbinger");
                cast_setter(&mut state, actor, HARBINGER);
            }
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                assert!(!engine::object_has_type(&branch, tropical, CardType::Land));
                assert_offers(&mut branch, tropical, &[U], &what);
                check_payment(&branch, tropical, U, true, &what);
                let elves = put(&mut branch, actor, "Llanowar Elves", Zone::Hand);
                assert!(!castable(&mut branch, elves), "{what}");
            }
        }
    }
}

/// Harbinger makes a Creeping Tar Pit an Island, and a later Compass adds
/// Swamp. As a Vehicle it keeps both colors, as before #1496. By the rules it
/// has them too, from its own ability. A game saved while Deathrite Shaman's
/// target is chosen, with that land to pay for it, plays on.
#[test]
fn issue1496_a_reconfigured_land_keeps_the_mana_of_harbinger_and_compass() {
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
/// don't take that question away.
#[test]
fn issue1540_a_lair_that_returned_with_blood_moon_still_chooses_under_dress_down() {
    for actor in [P0, P1] {
        for reload in [false, true] {
            let mut state = game(actor);
            let [moon, lair] =
                [MOON, LAIR].map(|name| put(&mut state, actor, name, Zone::Graveyard));
            let replenish = put(&mut state, actor, "Replenish", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::W], 3);
            cast(&mut state, replenish, &[]);
            settled(&mut state);
            cast_life(&mut state, actor);
            cast_dress_down(&mut state, actor);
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
            assert_eq!(state.objects.get(lair).v4.chosen_color, Some(ManaColor::B));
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

/// Longbow attached after Dress Down came in is the newer effect, so the
/// Forest keeps the ability (613.7). A save plays on at the target choice and
/// with the ability on the stack.
#[test]
fn issue1540_longbow_attached_after_dress_down_still_works() {
    for actor in [P0, P1] {
        let shot = Action::ChooseTarget(Target::Player(actor.opponent()));
        let mut state = game(actor);
        let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
        cast_life(&mut state, actor);
        cast_dress_down(&mut state, actor);
        equip_longbow(&mut state, actor, forest);
        assert_eq!(saga_slots(&mut state, forest), [0]);
        act(&mut state, Action::ActivateAbility(forest, 0));
        assert!(matches!(next(&mut state), Decision::ChooseTargets { .. }));

        let mut chosen = reload_mana_game(&state);
        act(&mut chosen, shot);
        next(&mut chosen);
        assert_eq!(chosen.stack.len(), 1);
        let mut resolved = reload_mana_game(&chosen);
        settled(&mut resolved);
        assert!(resolved.objects.get(forest).tapped);
        assert_eq!(resolved.players[actor.opponent().index()].life, 19);
    }
}
