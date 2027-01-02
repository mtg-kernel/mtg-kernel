//! A permanent that stops being a land has no land types (205.1a, 205.3d).
use super::*;
use mtg_kernel::card_def::{CardType, Subtype, Supertype};
use mtg_kernel::engine::UnsupportedMechanic;

#[path = "old_saves.rs"]
mod old_saves;
#[path = "skipped_windows.rs"]
mod skipped_windows;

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

/// The basic land types that `object` has, in WUBRG order.
fn basic_types(state: &GameState, object: ObjectId) -> Vec<Subtype> {
    [
        Subtype::Plains,
        Subtype::Island,
        Subtype::Swamp,
        Subtype::Mountain,
        Subtype::Forest,
    ]
    .into_iter()
    .filter(|&subtype| engine::has_effective_subtype(state, object, subtype))
    .collect()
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

/// Badgermole Cub enters, makes `actor`'s only land a creature and dies.
fn animate_with_cub(state: &mut GameState, actor: PlayerId, land: ObjectId) {
    let cub = put(state, actor, "Badgermole Cub", Zone::Hand);
    pool(state, actor, &[ManaColor::G], 1);
    cast(state, cub, &[]);
    settled_choosing_first(state);
    remove_setter(state, actor, cub);
    assert!(engine::object_has_type(state, land, CardType::Creature));
}

/// `player`'s Liquimetal Coating makes `target` an artifact this turn.
fn coat(state: &mut GameState, player: PlayerId, target: ObjectId) {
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
}

/// `player`'s coated `target` becomes Oko's Elk, which has no abilities.
fn coat_and_make_elk(state: &mut GameState, player: PlayerId, target: ObjectId) {
    coat(state, player, target);
    let oko = cast_oko(state, player);
    make_elk(state, oko, target);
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

/// `actor`'s Multiversal Passage, an untapped Island that Badgermole Cub made
/// a creature, on `actor`'s next turn. The Cub is gone, so tapping the
/// Passage adds only its own mana.
fn animated_passage(actor: PlayerId) -> (GameState, ObjectId) {
    animated_passage_with(actor, 1, (Subtype::Island, ManaColor::U))
}

/// The same with the basic land type `chosen`, given by its place in WUBRG order
/// and with the color of its mana.
fn animated_passage_with(
    actor: PlayerId,
    option: u16,
    chosen: (Subtype, ManaColor),
) -> (GameState, ObjectId) {
    let (mut state, passage) = played_passage(actor, option, chosen);
    animate_with_cub(&mut state, actor, passage);
    to_next_own_main(&mut state, actor);
    (state, passage)
}

/// `actor` just played that Passage and paid 2 life.
fn played_passage(
    actor: PlayerId,
    option: u16,
    (chosen, color): (Subtype, ManaColor),
) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let passage = put(&mut state, actor, "Multiversal Passage", Zone::Hand);
    act(&mut state, Action::PlayLand(passage));
    // The type, then pay 2 life so it enters untapped.
    for (count, answer) in [(5, option), (2, 1)] {
        match next(&mut state) {
            Decision::ChooseEffectOption {
                source,
                option_count,
                ..
            } => assert_eq!((source, option_count), (passage, count)),
            other => panic!("expected the Passage's choice, got {other:?}"),
        }
        act(&mut state, Action::ChooseEffectOption(answer));
    }
    settled(&mut state);
    check_land(&mut state, passage, &[chosen], &[color], "as it entered");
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

const SAHEELI: &str = "Saheeli, Sublime Artificer";

/// `actor`'s permanent `name` leaves, if there is one. What a Saheeli copied or a
/// Nissa animated stays that way.
fn dismiss(state: &mut GameState, actor: PlayerId, name: &str) {
    let battlefield = &state.players[actor.index()].battlefield;
    let earlier = battlefield
        .iter()
        .copied()
        .find(|&id| state.objects.get(id).name == name);
    if let Some(earlier) = earlier {
        event::propose_and_commit(state, ProposedEvent::zone_change(earlier, Zone::Graveyard));
    }
}

/// A new Saheeli of `actor` makes the artifact `host` a copy of `model` this
/// turn. The ability waits on the stack. The Saheeli before her leaves first.
fn saheeli_copies(state: &mut GameState, actor: PlayerId, host: ObjectId, model: ObjectId) {
    dismiss(state, actor, SAHEELI);
    let colors = [ManaColor::U, ManaColor::R];
    let saheeli = cast_from_pool(state, actor, SAHEELI, &colors, 1, &[]);
    act(state, Action::ActivateAbility(saheeli, 0));
    act(state, Action::ChooseTarget(Target::Object(host)));
    act(state, Action::ChooseTarget(Target::Object(model)));
    next(state);
    assert_eq!(state.stack.len(), 1);
}

/// Vision Charm changed a Harbinger of the Seas while it was a copy of Seat of
/// the Synod. It is a Harbinger again and keeps the Charm's type, as before
/// #1496. Viridian Longbow on it becomes a Seat of the Synod. Asking what each
/// of the two is now must come to an end. The former Longbow falls off, and the
/// other Harbinger makes it an Island.
#[test]
fn issue1496_an_equipment_that_becomes_a_land_falls_off_a_charmed_harbinger() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let seat = put(&mut state, actor, SEAT, Zone::Battlefield);
        let harbinger = cast_setter(&mut state, actor, HARBINGER);
        let other = cast_setter(&mut state, actor, HARBINGER);
        coat(&mut state, actor, harbinger);
        saheeli_copies(&mut state, actor, harbinger, seat);
        settled(&mut state);
        check_subtypes(&state, harbinger, &[Subtype::Island], "a Seat");
        // Islands into Mountains.
        charm_lands(&mut state, actor, [1, 3]);
        check_subtypes(&state, harbinger, &[Subtype::Mountain], "charmed");
        saheeli_copies(&mut state, actor, harbinger, other);
        settled(&mut state);
        assert!(!engine::object_has_type(&state, harbinger, CardType::Land));
        let types = engine::effective_subtype_ids(&state, harbinger);
        assert!(types.contains(&Subtype::Mountain.stable_id()));
        let bow = equip_longbow(&mut state, actor, harbinger);

        saheeli_copies(&mut state, actor, bow, seat);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            settled(&mut branch);
            assert_eq!(branch.objects.get(bow).v4.attached_to, None);
            assert!(branch.objects.get(harbinger).attachments.is_empty());
            assert_eq!(branch.objects.get(harbinger).zone, Zone::Battlefield);
            check_land(&mut branch, bow, &[Subtype::Island], &[ManaColor::U], "bow");
        }
    }
}

/// Temporary Lockdown exiled a Mogg Fanatic. Then it was a copy of Seat of the
/// Synod, and Vision Charm changed that land. Now it is a copy of Agatha's Soul
/// Cauldron or Assimilation Aegis. It still has none of that card's abilities, as
/// before #1496, only the mana of the Charm's type. So it lends or copies no
/// Fanatic, which another ability exiled (607.2a, 607.5).
/// The same goes for a Shifting Woodland that exiled the Fanatic as a copy of the
/// Cauldron, and two turns later is one again after Vision Charm changed it.
#[test]
fn issue1496_a_copy_that_was_a_charmed_land_uses_no_card_exiled_before() {
    const CAULDRON: &str = "Agatha's Soul Cauldron";
    for actor in [P0, P1] {
        for name in [CAULDRON, "Assimilation Aegis"] {
            let mut state = game(actor);
            let fanatic = put(&mut state, actor, "Mogg Fanatic", Zone::Battlefield);
            let white = [ManaColor::W; 2];
            let lockdown = cast_from_pool(&mut state, actor, "Temporary Lockdown", &white, 1, &[]);
            assert_eq!(state.objects.get(fanatic).zone, Zone::Exile);

            let host = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
            let seat = put(&mut state, actor, SEAT, Zone::Battlefield);
            let model = put(&mut state, actor, name, Zone::Battlefield);
            if name == CAULDRON {
                // Its counter lets the Angler borrow abilities.
                borrow_from_cauldron(&mut state, actor, model, host, "Gurmag Angler");
            }
            coat(&mut state, actor, lockdown);
            saheeli_copies(&mut state, actor, lockdown, seat);
            settled(&mut state);
            assert!(engine::object_has_type(&state, lockdown, CardType::Land));
            let own = [ManaColor::U];
            give_land_type(&mut state, actor, lockdown, &own, CHARM);
            check_subtypes(&state, lockdown, &[Subtype::Mountain], "charmed");

            saheeli_copies(&mut state, actor, lockdown, model);
            check_idle_copy(&state, (lockdown, name), host, fanatic);
        }

        let mut state = game(actor);
        let host = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
        let woodland = put(&mut state, actor, "Shifting Woodland", Zone::Battlefield);
        for name in ["Lightning Bolt", "Spreading Seas", "Island"] {
            put(&mut state, actor, name, Zone::Graveyard);
        }
        let card = put(&mut state, actor, CAULDRON, Zone::Graveyard);
        woodland_copies(&mut state, actor, woodland, card);
        settled(&mut state);
        let fanatic = borrow_from_cauldron(&mut state, actor, woodland, host, "Mogg Fanatic");
        assert_eq!(saga_slots(&mut state, host), [1]);

        to_next_own_main(&mut state, actor);
        assert!(engine::object_has_type(&state, woodland, CardType::Land));
        compass_adds(&mut state, actor, woodland, 3);
        woodland_copies(&mut state, actor, woodland, card);
        // Mountains into Islands, in response. Then the copy resolves too.
        charm_lands(&mut state, actor, [3, 1]);
        check_idle_copy(&state, (woodland, CAULDRON), host, fanatic);
    }
}

/// `actor`'s `woodland` starts to become a copy of `card` in the graveyard. The
/// ability waits on the stack.
fn woodland_copies(state: &mut GameState, actor: PlayerId, woodland: ObjectId, card: ObjectId) {
    pool(state, actor, &[ManaColor::G; 2], 2);
    act(state, Action::ActivateAbility(woodland, 0));
    act(state, Action::ChooseTarget(Target::Object(card)));
    next(state);
    assert_eq!(state.stack.len(), 1);
}

/// `copy` becomes, or already is, a copy of `name`. It exiled `fanatic` earlier,
/// but has no printed abilities now, and `host` borrows none. A set land type
/// still gives `copy` its mana. If the legend rule asks, `copy` stays.
fn check_idle_copy(
    state: &GameState,
    (copy, name): (ObjectId, &str),
    host: ObjectId,
    fanatic: ObjectId,
) {
    for mut branch in [state.clone(), reload_mana_game(state)] {
        if let Some(decision) = settle(&mut branch) {
            assert!(matches!(decision, Decision::ChooseLegendPermanent { .. }));
            act(&mut branch, Action::ChooseLegendPermanent(copy));
        }
        settled(&mut branch);
        let live = branch.objects.get(copy);
        assert_eq!(live.zone, Zone::Battlefield);
        assert_eq!(live.card_def, card_id_by_name(name).unwrap());
        assert!(!engine::object_has_type(&branch, copy, CardType::Land));
        let actor = branch.priority_player;
        pool(&mut branch, actor, &[], 9);
        for mut played in [branch.clone(), reload_mana_game(&branch)] {
            let card = played.objects.get(fanatic);
            assert_eq!(card.zone, Zone::Exile);
            assert_eq!(card.v4.exiled_by.unwrap().object, copy);
            assert!(!first_ability_offered(&mut played, copy), "{name}");
            assert!(saga_slots(&mut played, host).is_empty(), "{name}");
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

/// A Vehicle that still has the set and added land types `set` and taps for
/// `colors`, as before #1519. Its own first ability isn't back.
fn check_set_vehicle(state: &GameState, vehicle: ObjectId, set: &[Subtype], colors: &[ManaColor]) {
    let mut state = state.clone();
    let name = state.objects.get(vehicle).name.clone();
    assert!(engine::object_has_type(&state, vehicle, CardType::Artifact));
    assert!(!engine::object_has_type(&state, vehicle, CardType::Land));
    let mut types = vec![Subtype::Vehicle];
    types.extend_from_slice(set);
    check_subtypes(&state, vehicle, &types, "a Vehicle with a set type");
    assert_offers(&mut state, vehicle, colors, "a Vehicle with a set type");
    let actor = state.priority_player;
    pool(&mut state, actor, colors, 2);
    assert!(!first_ability_offered(&mut state, vehicle), "{name}");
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
/// Swamp. As a Vehicle it keeps both types and their mana, as before #1519, and
/// has none of its own abilities. A game saved while Deathrite Shaman's target is
/// chosen, with that land to pay for it, plays on.
#[test]
fn issue1519_a_reconfigured_tar_pit_stays_as_it_was_beside_harbinger_and_compass() {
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
            let types = [Subtype::Island, Subtype::Swamp];
            check_set_vehicle(&branch, tar_pit, &types, &[U, B]);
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

// ---- Lands that became Vehicles (#1519) -----------------------------------------------

const NISSA: &str = "Nissa, Who Shakes the World";

/// Crew 5, which Swift Reconfiguration gives.
const CREW_5: u8 = 253;

/// `actor`'s Nissa makes `land` a creature with her +1.
fn animate_with_nissa(state: &mut GameState, actor: PlayerId, land: ObjectId) {
    let nissa = cast_from_pool(state, actor, NISSA, &[ManaColor::G; 2], 3, &[]);
    act(state, Action::ActivateAbility(nissa, 0));
    act(state, Action::ChooseEffectTarget(Target::Object(land)));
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

/// Passage sets its own type in layer 4. It stays an Island while Dress Down
/// removes its intrinsic mana ability in layer 6 (305.6, 613.1d, 613.1f).
#[test]
fn issue1451_passage_under_dress_down() {
    for actor in [P0, P1] {
        let (mut state, passage) = animated_passage(actor);
        let island = &[Subtype::Island];
        let blue = &[ManaColor::U];
        check_land(&mut state, passage, island, blue, "before Dress Down");
        let dress = cast_dress_down(&mut state, actor);
        for mut game in [state.clone(), reload_mana_game(&state)] {
            assert!(engine::object_has_type(&game, passage, CardType::Creature));
            assert!(!game.objects.get(passage).summoning_sick);
            assert!(!game.objects.get(passage).tapped);
            check_land(&mut game, passage, island, &[], "under Dress Down");
            reject_tap(&game, Action::ActivateManaAbility(passage));
            assert!(planned(&game, actor, passage).is_none());

            to_next_own_main(&mut game, actor);
            assert_eq!(game.objects.get(dress).zone, Zone::Graveyard);
            check_land(&mut game, passage, island, blue, "after Dress Down");
        }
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

/// If `charmed`, Navigator's Compass makes a Creeping Tar Pit a Mountain and
/// Vision Charm makes that an Island. A later Urborg adds Swamp. Life animates
/// both lands, and Swift Reconfiguration makes the Tar Pit a Vehicle under Dress
/// Down. Returns the Tar Pit and the other player's Gurmag Angler.
fn tar_pit_vehicle(actor: PlayerId, charmed: bool) -> (GameState, ObjectId, ObjectId) {
    use ManaColor::{B, U, W};
    let mut state = game(actor);
    let tar_pit = put(&mut state, actor, TAR_PIT, Zone::Battlefield);
    let opponent = opponent_of(actor);
    let angler = put(&mut state, opponent, "Gurmag Angler", Zone::Battlefield);
    let mut types = Vec::new();
    if charmed {
        compass_adds(&mut state, actor, tar_pit, 3);
        charm_lands(&mut state, actor, [3, 1]);
        types.push(Subtype::Island);
        check_land(&mut state, tar_pit, &types, &[U], "charmed");
    }
    play_land(&mut state, actor, URBORG);
    types.push(Subtype::Swamp);
    check_land(&mut state, tar_pit, &types, &[U, B], "with Urborg");
    cast_life(&mut state, actor);
    let targets = [Target::Object(tar_pit)];
    cast_from_pool(&mut state, actor, SWIFT, &[W], 0, &targets);
    cast_dress_down(&mut state, actor);
    (state, tar_pit, angler)
}

/// The charmed Vehicle keeps both land types and their mana, as before #1519. The
/// Swamp pays the {B} of Bitter Triumph, also after a reload at the choice of the
/// discard.
#[test]
fn issue1519_a_reconfigured_tar_pit_pays_black_after_vision_charm() {
    use mtg_kernel::engine::CastMode;
    use ManaColor::{B, U};
    for actor in [P0, P1] {
        let (mut state, tar_pit, angler) = tar_pit_vehicle(actor, true);
        for branch in [state.clone(), reload_mana_game(&state)] {
            let types = [Subtype::Island, Subtype::Swamp];
            check_set_vehicle(&branch, tar_pit, &types, &[U, B]);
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

/// Without the Charm the Vehicle isn't Urborg's Swamp. Crewed, it is a 1/1
/// artifact creature, the size Life gave it, and Dress Down takes its mana. It
/// attacks and deals its damage to the player or to a blocker. On its controller's
/// next turn it is only a Vehicle again, with its own mana.
#[test]
fn issue1519_a_crewed_tar_pit_attacks_under_dress_down() {
    use ManaColor::{B, U};
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        let (mut state, tar_pit, angler) = tar_pit_vehicle(actor, false);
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

/// Blood Moon came before Valgavoth's Lair, so the Lair chose no color. As a
/// Vehicle it stays without its abilities, as before #1519: it doesn't ask now,
/// long after it entered (614.12a). A later color question is Painter's Servant's,
/// and an answer sent right after loading goes there.
#[test]
fn issue1519_a_reconfigured_lair_under_blood_moon_asks_for_no_color() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        cast_setter(&mut state, actor, MOON);
        let lair = play_land(&mut state, actor, "Valgavoth's Lair");
        cast_life(&mut state, actor);
        let swift = put(&mut state, actor, SWIFT, Zone::Hand);
        pool(&mut state, actor, &[ManaColor::W], 0);
        cast(&mut state, swift, &[Target::Object(lair)]);
        next(&mut state);
        assert_eq!(state.stack.len(), 1);

        for mut branch in [state.clone(), reload_mana_game(&state)] {
            settled(&mut branch);
            assert_eq!(branch.objects.get(swift).zone, Zone::Battlefield);
            assert!(!engine::object_has_type(&branch, lair, CardType::Land));
            let types = [Subtype::Vehicle, Subtype::Mountain];
            check_subtypes(&branch, lair, &types, "the Lair");

            let painter = put(&mut branch, actor, "Painter's Servant", Zone::Hand);
            pool(&mut branch, actor, &[], 2);
            cast(&mut branch, painter, &[]);
            match settle(&mut branch) {
                Some(Decision::ChooseEffectOption {
                    player,
                    source,
                    option_count,
                }) => assert_eq!((player, source, option_count), (actor, painter, 5)),
                other => panic!("expected Painter's color, got {other:?}"),
            }
            let mut loaded = reload_mana_game(&branch);
            engine::step(&mut loaded, Action::ChooseEffectOption(2)).unwrap();
            settled(&mut loaded);
            let color = |object| loaded.objects.get(object).v4.chosen_color;
            assert_eq!(color(painter), Some(ManaColor::B));
            assert_eq!(color(lair), None);
        }
    }
}

/// Urborg or Yavimaya under Blood Moon is a Vehicle without its ability, as before
/// #1519. So Life's Island is no Swamp or Forest beside Dress Down, and pays for no
/// Dark Ritual or Llanowar Elves.
#[test]
fn issue1519_a_reconfigured_urborg_under_blood_moon_adds_no_mana() {
    for actor in [P0, P1] {
        for (source, color) in [(URBORG, ManaColor::B), (YAVIMAYA, ManaColor::G)] {
            let mut state = game(actor);
            let island = put(&mut state, actor, "Island", Zone::Battlefield);
            let vehicle = put(&mut state, actor, source, Zone::Battlefield);
            cast_setter(&mut state, actor, MOON);
            cast_life(&mut state, actor);
            let targets = [Target::Object(vehicle)];
            cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            check_set_vehicle(&state, vehicle, &[Subtype::Mountain], &[ManaColor::R]);
            // Only the Island is left to pay with.
            state.objects.get_mut(vehicle).tapped = true;
            let dress = put(&mut state, actor, "Dress Down", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::U], 1);
            cast(&mut state, dress, &[]);
            next(&mut state);
            assert_eq!(state.stack.len(), 1);

            for mut branch in [state.clone(), reload_mana_game(&state)] {
                settled(&mut branch);
                assert_eq!(branch.objects.get(dress).zone, Zone::Battlefield);
                assert!(!branch.objects.get(island).tapped);
                for after in [branch.clone(), reload_mana_game(&branch)] {
                    check_subtypes(&after, island, &[Subtype::Island], source);
                    reject_tap(&after, Action::ActivateManaAbilityChoice(island, color));
                    check_payment(&after, island, color, false, source);
                }
            }
        }
    }
}

/// A Thespian's Stage that is a copy of Volcanic Island has one more ability than
/// that card. Under Blood Moon it doesn't get it back as a Vehicle either, and
/// still taps for {R}, as before #1519.
#[test]
fn issue1519_a_reconfigured_stage_copy_stays_as_it_was_under_blood_moon() {
    use ManaColor::{R, W};
    for actor in [P0, P1] {
        let mut state = game(actor);
        let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
        let opponent = opponent_of(actor);
        let volcanic = put(&mut state, opponent, "Volcanic Island", Zone::Battlefield);
        pool(&mut state, actor, &[], 2);
        copy_land_with_stage(&mut state, stage, 0, volcanic);
        settled(&mut state);
        to_next_own_main(&mut state, actor);
        cast_life(&mut state, actor);
        let targets = [Target::Object(stage)];
        let swift = cast_from_pool(&mut state, actor, SWIFT, &[W], 0, &targets);
        cast_setter(&mut state, actor, MOON);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            check_set_vehicle(&branch, stage, &[Subtype::Mountain], &[R]);
            check_payment(&branch, stage, R, true, "a Vehicle");
            remove_setter(&mut branch, actor, swift);
            check_land(&mut branch, stage, &[Subtype::Mountain], &[R], "a land");
        }
    }
}

/// `actor`'s Phantasmal Image enters as a copy of the Dryad Arbor that is the only
/// creature.
fn image_of_the_only_arbor(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let image = put(state, actor, "Phantasmal Image", Zone::Hand);
    pool(state, actor, &[ManaColor::U], 1);
    cast(state, image, &[]);
    match settle(state) {
        Some(Decision::ChooseEffectOption { source, .. }) => assert_eq!(source, image),
        other => panic!("expected the Image's choice, got {other:?}"),
    }
    act(state, Action::ChooseEffectOption(1));
    settled(state);
    assert_eq!(state.objects.get(image).name, ARBOR);
    image
}

/// A Phantasmal Image that copied Dryad Arbor has its sacrifice trigger as well,
/// and so has a Vehicle that Saheeli makes a copy of it (707.9a). Blood Moon still
/// takes that trigger from the Vehicle, as before #1519, so Liquimetal Coating
/// can target it. Karn's +1 comes after Swift Reconfiguration or before it. In the
/// first order the Vehicle is a creature by the rules, and Dress Down takes the
/// trigger. The engine misses that creature.
#[test]
fn issue1519_a_vehicle_that_copies_phantasmal_image_stays_as_it_was_under_blood_moon() {
    for actor in [P0, P1] {
        for karn_first in [false, true] {
            let mut state = game(actor);
            put(&mut state, opponent_of(actor), ARBOR, Zone::Battlefield);
            let image = image_of_the_only_arbor(&mut state, actor);
            cast_setter(&mut state, actor, MOON);
            // Karn can't target Ballista while it is a creature.
            let host = if karn_first {
                put(&mut state, actor, "Sol Ring", Zone::Battlefield)
            } else {
                let ballista = put(&mut state, actor, "Walking Ballista", Zone::Battlefield);
                state.objects.get_mut(ballista).counters.plus1_plus1 = 2;
                ballista
            };
            let targets = [Target::Object(host)];
            let karn = "Karn, the Great Creator";
            let karn = cast_from_pool(&mut state, actor, karn, &[], 4, &[]);
            if !karn_first {
                cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            }
            act(&mut state, Action::ActivateAbility(karn, 0));
            act(&mut state, Action::ChooseEffectTarget(targets[0]));
            settled(&mut state);
            if karn_first {
                assert!(engine::object_has_type(&state, host, CardType::Creature));
                cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            }
            saheeli_copies(&mut state, actor, host, image);
            settled(&mut state);
            assert_eq!(state.objects.get(host).name, ARBOR);
            check_set_vehicle(&state, host, &[Subtype::Mountain], &[ManaColor::R]);

            let dress = put(&mut state, actor, "Dress Down", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::U], 1);
            cast(&mut state, dress, &[]);
            next(&mut state);
            assert_eq!(state.objects.get(dress).zone, Zone::Stack);
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                settled(&mut branch);
                assert_eq!(branch.objects.get(dress).zone, Zone::Battlefield);
                for mut after in [branch.clone(), reload_mana_game(&branch)] {
                    coat(&mut after, actor, host);
                    let zone = after.objects.get(host).zone;
                    assert_eq!(zone, Zone::Battlefield, "Karn first: {karn_first}");
                }
            }
        }
    }
}

/// A Dryad Arbor that is a Vehicle has no land type under Blood Moon. Once Saheeli
/// makes it a copy of that Phantasmal Image, it keeps the Mountain as on `main`,
/// also after the copy ended. By the rules it loses that then. The game leaves every
/// permanent that was a copy as it is on `main`, because in an older save it can be
/// the wrong card (#1211). When the card has left and come back as a new Vehicle, it
/// has no land type again.
#[test]
fn issue1519_a_dryad_arbor_that_was_a_copy_keeps_a_set_type_until_it_leaves() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
        let image = image_of_the_only_arbor(&mut state, actor);
        // The Image is a land and must not pay in the checks below.
        state.objects.get_mut(image).tapped = true;
        cast_setter(&mut state, actor, MOON);
        let targets = [Target::Object(arbor)];
        let swift = cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
        check_vehicle_without_mana(&mut state, arbor, "the card itself");
        saheeli_copies(&mut state, actor, arbor, image);
        settled(&mut state);
        for branch in [state.clone(), reload_mana_game(&state)] {
            check_set_vehicle(&branch, arbor, &[Subtype::Mountain], &[ManaColor::R]);

            let mut ended = branch.clone();
            to_next_own_main(&mut ended, actor);
            ended.objects.get_mut(image).tapped = true;
            assert_eq!(ended.objects.get(swift).zone, Zone::Battlefield);
            for after in [ended.clone(), reload_mana_game(&ended)] {
                assert_eq!(after.objects.get(arbor).name, ARBOR);
                check_set_vehicle(&after, arbor, &[Subtype::Mountain], &[ManaColor::R]);
            }

            let mut back = branch;
            let basics = put(&mut back, actor, "Boomerang Basics", Zone::Hand);
            pool(&mut back, actor, &[ManaColor::U], 0);
            cast(&mut back, basics, &targets);
            settled(&mut back);
            assert_eq!(back.objects.get(arbor).zone, Zone::Hand);
            assert_eq!(back.objects.get(swift).zone, Zone::Graveyard);
            act(&mut back, Action::PlayLand(arbor));
            settled(&mut back);
            assert!(engine::object_has_type(&back, arbor, CardType::Land));
            cast_from_pool(&mut back, actor, SWIFT, &[ManaColor::W], 0, &targets);
            for mut after in [back.clone(), reload_mana_game(&back)] {
                check_vehicle_without_mana(&mut after, arbor, "back again");
            }
        }
    }
}

/// `actor`'s Assimilation Aegis enters and exiles an opponent's creature `name`.
fn aegis_with(state: &mut GameState, actor: PlayerId, name: &str) -> ObjectId {
    let exiled = put(state, opponent_of(actor), name, Zone::Battlefield);
    let aegis = put(state, actor, "Assimilation Aegis", Zone::Hand);
    pool(state, actor, &[ManaColor::W, ManaColor::U], 1);
    cast(state, aegis, &[]);
    match settle(state) {
        Some(Decision::ChooseTargets { legal_targets, .. }) => {
            assert!(legal_targets.contains(&Target::Object(exiled)));
        }
        other => panic!("expected Aegis's target, got {other:?}"),
    }
    act(state, Action::ChooseTarget(Target::Object(exiled)));
    settled(state);
    assert_eq!(state.objects.get(exiled).zone, Zone::Exile);
    aegis
}

/// `actor` equips `host` with that Aegis. It becomes a copy of the exiled `name`.
fn equip_aegis(
    state: &mut GameState,
    actor: PlayerId,
    aegis: ObjectId,
    host: ObjectId,
    name: &str,
) {
    pool(state, actor, &[], 2);
    act(state, Action::ActivateAbility(aegis, 0));
    act(state, Action::ChooseTarget(Target::Object(host)));
    settled(state);
    assert_eq!(state.objects.get(host).name, name);
}

/// `actor` destroys that Aegis with Disenchant.
fn destroy_aegis(state: &mut GameState, actor: PlayerId, aegis: ObjectId) {
    let disenchant = put(state, actor, "Disenchant", Zone::Hand);
    pool(state, actor, &[ManaColor::W], 1);
    cast(state, disenchant, &[Target::Object(aegis)]);
    settled(state);
    assert_eq!(state.objects.get(aegis).zone, Zone::Graveyard);
}

/// Whether the game was saved and loaded while two copies ran on one permanent.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Saved {
    No,
    Now,
    /// A modeled save, no real older file: the test drops the order of the copies, which
    /// older versions didn't save. Such a game plays on as it did then. When the older
    /// copy ends, the permanent looks as it did before that copy. When the newer one
    /// ends after that, the older one's look comes back, although no copy is left
    /// (#1211).
    Older,
}

impl Saved {
    fn load(self, state: GameState) -> GameState {
        match self {
            Self::No => state,
            Self::Now => reload_mana_game(&state),
            Self::Older => load_older(without_copy_order(&state)),
        }
    }
}

/// A modeled older save: that of `state` without the order of its copies, which older
/// versions didn't save.
fn without_copy_order(state: &GameState) -> serde_json::Value {
    let mut save = serde_json::to_value(state).unwrap();
    let eternal = save["eternal_v1"].as_object_mut().unwrap();
    assert!(eternal.remove("copy_order").is_some());
    save
}

fn load_older(save: serde_json::Value) -> GameState {
    let mut state: GameState = serde_json::from_value(save).unwrap();
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    state
}

/// Nissa animated `actor`'s land `name`. Saheeli made it the land `shown`, and then
/// Assimilation Aegis made it Llanowar Elves. Saheeli's copy ended first, and in
/// `actor`'s next turn Aegis was destroyed. The land is itself again. But a game from
/// an older save takes it for `shown`. Returns the land and the real `shown`.
fn land_left_as(
    actor: PlayerId,
    name: &str,
    shown: &str,
    saved: Saved,
) -> (GameState, ObjectId, ObjectId) {
    let (mut state, land, model, aegis) =
        land_with_aegis(actor, name, shown, "Llanowar Elves", saved);
    destroy_aegis(&mut state, actor, aegis);
    let now = if saved == Saved::Older { shown } else { name };
    assert_eq!(state.objects.get(land).name, now);
    (state, land, model)
}

/// The same before Aegis is destroyed, with the creature `exiled` on it. Returns
/// Aegis as well.
fn land_with_aegis(
    actor: PlayerId,
    name: &str,
    shown: &str,
    exiled: &str,
    saved: Saved,
) -> (GameState, ObjectId, ObjectId, ObjectId) {
    let mut state = game(actor);
    let land = put(&mut state, actor, name, Zone::Battlefield);
    let model = put(&mut state, actor, shown, Zone::Battlefield);
    let aegis = aegis_with(&mut state, actor, exiled);

    // This animation lasts, so Aegis stays attached through cleanup.
    animate_with_nissa(&mut state, actor, land);
    if !engine::object_has_type(&state, land, CardType::Artifact) {
        coat(&mut state, actor, land);
    }
    // Saheeli copies an artifact or a creature.
    if !engine::object_has_type(&state, model, CardType::Creature) {
        coat(&mut state, actor, model);
    }
    saheeli_copies(&mut state, actor, land, model);
    settled(&mut state);
    assert_eq!(state.objects.get(land).name, shown);
    equip_aegis(&mut state, actor, aegis, land, exiled);
    state = saved.load(state);

    to_next_own_main(&mut state, actor);
    let host = state.objects.get(aegis).v4.attached_to;
    assert_eq!(host.unwrap().object, land);
    (state, land, model, aegis)
}

/// The Vehicle `land` taps for one mana of `color` by hand, and alone pays for
/// `name`.
fn check_only_source(
    state: &GameState,
    actor: PlayerId,
    land: ObjectId,
    color: ManaColor,
    (name, targets): (&str, &[Target]),
) {
    assert!(!engine::object_has_type(state, land, CardType::Land));
    assert_offers(&mut state.clone(), land, &[color], name);
    let mut by_hand = state.clone();
    act(&mut by_hand, Action::ActivateManaAbility(land));
    assert!(by_hand.objects.get(land).tapped);
    assert_eq!(mana(&by_hand, actor, color), 1);

    let mut paid = state.clone();
    let spell = put(&mut paid, actor, name, Zone::Hand);
    cast(&mut paid, spell, targets);
    next(&mut paid);
    assert!(paid.objects.get(land).tapped);
    settled(&mut paid);
    assert_ne!(paid.objects.get(spell).zone, Zone::Hand);
}

/// By the rules that land is a Great Furnace or a Treetop Village, and as a Vehicle
/// it taps for its own {R} or {G}. In a modeled older save the game takes it for a
/// Dryad Arbor (#1211) and finds that color only by accident: the Furnace has it from
/// Blood Moon's type, and the Village from the Arbor it isn't. It keeps it, as before
/// #1519, also after the card has left and come back.
#[test]
fn issue1519_a_land_that_two_copies_left_as_an_arbor_keeps_its_mana_as_a_vehicle() {
    for actor in [P0, P1] {
        let bolted = [Target::Player(opponent_of(actor))];
        for (name, color, spell) in [
            (
                "Great Furnace",
                ManaColor::R,
                ("Lightning Bolt", &bolted[..]),
            ),
            ("Treetop Village", ManaColor::G, ("Llanowar Elves", &[][..])),
        ] {
            for saved in [Saved::No, Saved::Now, Saved::Older] {
                let (mut state, land, arbor) = land_left_as(actor, name, ARBOR, saved);
                if saved != Saved::No {
                    state = reload_mana_game(&state);
                }
                let shown = state.objects.get(land).name.clone();
                let targets = [Target::Object(land)];
                cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
                if name == "Great Furnace" {
                    cast_setter(&mut state, actor, MOON);
                }
                // The real Arbor must not pay.
                state.objects.get_mut(arbor).tapped = true;
                for ready in [state.clone(), reload_mana_game(&state)] {
                    check_only_source(&ready, actor, land, color, spell);
                }

                let basics = put(&mut state, actor, "Boomerang Basics", Zone::Hand);
                pool(&mut state, actor, &[ManaColor::U], 0);
                cast(&mut state, basics, &targets);
                settled(&mut state);
                assert_eq!(state.objects.get(land).zone, Zone::Hand);
                act(&mut state, Action::PlayLand(land));
                settled(&mut state);
                assert_eq!(state.objects.get(land).zone, Zone::Battlefield);
                assert_eq!(state.objects.get(land).name, shown);
                // The Village enters tapped. Life makes the real land a creature.
                to_next_own_main(&mut state, actor);
                cast_life(&mut state, actor);
                cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
                state.objects.get_mut(arbor).tapped = true;
                for ready in [state.clone(), reload_mana_game(&state)] {
                    check_only_source(&ready, actor, land, color, spell);
                }
            }
        }
    }
}

/// A real Dryad Arbor that was a copy of Llanowar Elves for a turn is itself again.
/// As a Vehicle it keeps its {G}, as on `main`, until it leaves. By the rules it has
/// no mana. It has none before the copy, and none after it has left and come back.
#[test]
fn issue1519_a_dryad_arbor_that_was_a_copy_keeps_its_mana_until_it_leaves() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        // The Elves must not pay in the checks below.
        state.objects.get_mut(elves).tapped = true;
        let targets = [Target::Object(arbor)];
        cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
        check_vehicle_without_mana(&mut state, arbor, "before the copy");
        saheeli_copies(&mut state, actor, arbor, elves);
        settled(&mut state);
        assert_eq!(state.objects.get(arbor).name, "Llanowar Elves");
        to_next_own_main(&mut state, actor);
        assert_eq!(state.objects.get(arbor).name, ARBOR);
        state.objects.get_mut(elves).tapped = true;
        check_subtypes(&state, arbor, &[Subtype::Vehicle], "after the copy");
        check_nonland_mana(&state, arbor, &[ManaColor::G], "after the copy");

        let basics = put(&mut state, actor, "Boomerang Basics", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 0);
        cast(&mut state, basics, &targets);
        settled(&mut state);
        act(&mut state, Action::PlayLand(arbor));
        settled(&mut state);
        cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
        for mut after in [state.clone(), reload_mana_game(&state)] {
            check_vehicle_without_mana(&mut after, arbor, "back again");
        }
    }
}

/// `vehicle` is no land and taps for one mana of each of `colors` by hand, and alone
/// pays for a spell of each. Other sources have to be tapped.
fn check_nonland_mana(state: &GameState, vehicle: ObjectId, colors: &[ManaColor], what: &str) {
    for mut branch in [state.clone(), reload_mana_game(state)] {
        assert!(!engine::object_has_type(&branch, vehicle, CardType::Land));
        assert_offers(&mut branch, vehicle, colors, what);
        for &color in colors {
            assert_eq!(tapped_for(&branch, vehicle, color), Some(1), "{what}");
            check_payment(&branch, vehicle, color, true, what);
        }
    }
}

/// #1519 isn't repaired for copies. A Thespian's Stage that is a copy of Volcanic
/// Island still taps for {U} and {R} as a Vehicle, as on `main`. By the rules it
/// has no mana. It is a Swamp under Urborg as well, with {B}. The Volcanic Island
/// beside it has none of that. Without the Auras both are lands with that mana.
#[test]
fn issue1519_a_stage_as_volcanic_island_keeps_its_mana_as_a_vehicle() {
    use ManaColor::{B, R, U};
    for actor in [P0, P1] {
        let mut state = game(actor);
        let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
        let island = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
        let opponent = opponent_of(actor);
        let model = put(&mut state, opponent, "Volcanic Island", Zone::Battlefield);
        pool(&mut state, actor, &[], 2);
        copy_land_with_stage(&mut state, stage, 0, model);
        settled(&mut state);
        to_next_own_main(&mut state, actor);
        cast_life(&mut state, actor);
        let auras = [stage, island].map(|land| {
            let targets = [Target::Object(land)];
            cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets)
        });

        for (urborg, types, colors) in [
            (false, &[Subtype::Vehicle][..], &[U, R][..]),
            (
                true,
                &[Subtype::Vehicle, Subtype::Swamp][..],
                &[U, B, R][..],
            ),
        ] {
            let mut only_stage = state.clone();
            if urborg {
                let urborg = put(&mut only_stage, actor, URBORG, Zone::Battlefield);
                only_stage.objects.get_mut(urborg).tapped = true;
            }
            let mut only_island = only_stage.clone();
            only_stage.objects.get_mut(island).tapped = true;
            check_subtypes(&only_stage, stage, types, "the copy");
            check_nonland_mana(&only_stage, stage, colors, "the copy");
            only_island.objects.get_mut(stage).tapped = true;
            for mut branch in [only_island.clone(), reload_mana_game(&only_island)] {
                check_vehicle_without_mana(&mut branch, island, "the card itself");
            }
        }

        for aura in auras {
            remove_setter(&mut state, actor, aura);
        }
        for land in [stage, island] {
            assert!(engine::object_has_type(&state, land, CardType::Land));
            assert_offers(&mut state, land, &[U, R], "a land again");
        }
    }
}

/// `actor`'s land `name` is a Vehicle through Swift Reconfiguration, and Zoetic
/// Glyph makes it a creature again. So it can wear Aegis.
fn creature_vehicle(state: &mut GameState, actor: PlayerId, name: &str) -> ObjectId {
    let land = put(state, actor, name, Zone::Battlefield);
    if !engine::object_has_type(state, land, CardType::Creature) {
        cast_life(state, actor);
    }
    let targets = [Target::Object(land)];
    cast_from_pool(state, actor, SWIFT, &[ManaColor::W], 0, &targets);
    cast_from_pool(state, actor, "Zoetic Glyph", &[ManaColor::U], 2, &targets);
    assert!(engine::object_has_type(state, land, CardType::Creature));
    assert!(!engine::object_has_type(state, land, CardType::Land));
    land
}

/// Saheeli makes a Vehicle a copy of Dryad Arbor this turn, and Assimilation Aegis
/// makes it Llanowar Elves. By the rules it is what the later one says.
/// - Aegis later: it is Llanowar Elves and taps for {G}, this turn and after it.
///   In a modeled older save the game puts its own card back when Saheeli's copy
///   ends, although Aegis still makes it Llanowar Elves (#1211). Taiga then has {R} as
///   well.
/// - Saheeli later: this turn it is an Arbor without mana. After that it is
///   Llanowar Elves again.
///
/// `main` gives {G} in each of these cases, and so does the game now.
#[test]
fn issue1519_a_vehicle_with_two_copies_keeps_its_mana() {
    use ManaColor::{G, R};
    const ELVES: &str = "Llanowar Elves";
    const TAIGA: &str = "Taiga";
    for actor in [P0, P1] {
        // The last two are for an older save, once Saheeli's copy has ended.
        for (name, aegis_later, shown, older_after, older_colors) in [
            (ARBOR, true, ELVES, ARBOR, &[G][..]),
            (TAIGA, true, ELVES, TAIGA, &[R, G][..]),
            (TAIGA, false, ARBOR, ELVES, &[G][..]),
        ] {
            let what = format!("{name}, Aegis later: {aegis_later}");
            let mut state = game(actor);
            let vehicle = creature_vehicle(&mut state, actor, name);
            let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
            let aegis = aegis_with(&mut state, actor, ELVES);
            if !aegis_later {
                equip_aegis(&mut state, actor, aegis, vehicle, ELVES);
            }
            saheeli_copies(&mut state, actor, vehicle, arbor);
            settled(&mut state);
            assert_eq!(state.objects.get(vehicle).name, ARBOR, "{what}");
            if aegis_later {
                equip_aegis(&mut state, actor, aegis, vehicle, ELVES);
            }
            assert_eq!(state.objects.get(vehicle).name, shown, "{what}");
            // The other Arbor must not pay, now or later.
            state.objects.get_mut(arbor).tapped = true;
            check_nonland_mana(&state, vehicle, &[G], &format!("{what}, both run"));

            for saved in [Saved::No, Saved::Now, Saved::Older] {
                let what = format!("{what}, saved: {saved:?}");
                let (after, colors): (&str, &[ManaColor]) = if saved == Saved::Older {
                    (older_after, older_colors)
                } else {
                    (ELVES, &[G])
                };
                let mut ended = saved.load(state.clone());
                to_next_own_main(&mut ended, actor);
                let host = ended.objects.get(aegis).v4.attached_to;
                assert_eq!(host.unwrap().object, vehicle, "{what}");
                assert_eq!(ended.objects.get(vehicle).name, after, "{what}");
                // Her trigger for a noncreature spell isn't part of this.
                dismiss(&mut ended, actor, SAHEELI);
                ended.objects.get_mut(arbor).tapped = true;
                check_nonland_mana(&ended, vehicle, colors, &format!("{what}, one runs"));
            }
        }
    }
}

/// How a Vehicle became a copy of a Dryad Arbor.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ArborCopy {
    /// Saheeli made a Gurmag Angler one.
    OfTheCard,
    /// The same, but the model is a Razorverge Thicket that two copies left as an
    /// Arbor in a modeled older save (#1211).
    OfAThicket,
    /// Reflection of Kiki-Jiki made a token copy of that Thicket.
    TokenOfTheThicket,
}

/// Such a Vehicle taps for {G}, as on `main`. A copy of the real Arbor has no mana
/// by the rules, which #1519 leaves open. A copy of the Thicket is a Thicket and has
/// its {G}. But if an older save left that Thicket as an Arbor, its copy shows one too.
/// The game can't tell it from the first, because nothing is recorded for the copy but
/// the Arbor.
#[test]
fn issue1519_a_copy_of_dryad_arbor_keeps_its_mana_as_a_vehicle() {
    for actor in [P0, P1] {
        for kind in [
            ArborCopy::OfTheCard,
            ArborCopy::OfAThicket,
            ArborCopy::TokenOfTheThicket,
        ] {
            let what = format!("{kind:?}");
            let (mut state, model, arbor) = if kind == ArborCopy::OfTheCard {
                let mut state = game(actor);
                let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
                (state, arbor, arbor)
            } else {
                land_left_as(actor, "Razorverge Thicket", ARBOR, Saved::Older)
            };
            let host = if kind == ArborCopy::TokenOfTheThicket {
                let fable = "Fable of the Mirror-Breaker";
                let fable = put(&mut state, actor, fable, Zone::Battlefield);
                event::propose_and_commit(&mut state, ProposedEvent::transform_in_place(fable, 1));
                pool(&mut state, actor, &[], 1);
                act(&mut state, Action::ActivateAbility(fable, 0));
                act(&mut state, Action::ChooseTarget(Target::Object(model)));
                settled(&mut state);
                let mut battlefield = state.players[actor.index()].battlefield.iter().copied();
                let token = battlefield.find(|&id| {
                    let live = state.objects.get(id);
                    live.v4.is_token && live.name == ARBOR
                });
                // By the rules the token is a Thicket and no creature yet.
                cast_life(&mut state, actor);
                token.expect("the token")
            } else {
                put(&mut state, actor, "Gurmag Angler", Zone::Battlefield)
            };
            let targets = [Target::Object(host)];
            cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            if kind != ArborCopy::TokenOfTheThicket {
                saheeli_copies(&mut state, actor, host, model);
                settled(&mut state);
            }
            assert_eq!(state.objects.get(host).name, ARBOR, "{what}");
            for other in [model, arbor] {
                state.objects.get_mut(other).tapped = true;
            }
            check_nonland_mana(&state, host, &[ManaColor::G], &what);
        }
    }
}

/// Saheeli makes a Dryad Arbor that is a Vehicle a copy of Thespian's Stage this
/// turn. Its Stage ability makes it a copy of Shifting Woodland, and Woodland's own
/// ability a copy of Gurmag Angler this turn. The effect of the Stage ability has no
/// end (611.2a). So after cleanup it still is a Shifting Woodland and taps for that
/// card's {G}, although the card itself is an Arbor, which would have no mana.
#[test]
fn issue1519_a_vehicle_that_is_still_a_shifting_woodland_keeps_its_green() {
    for actor in [P0, P1] {
        for reload in [false, true] {
            let mut state = game(actor);
            let vehicle = put(&mut state, actor, ARBOR, Zone::Battlefield);
            let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
            let woodland = put(&mut state, actor, "Shifting Woodland", Zone::Battlefield);
            for name in ["Lightning Bolt", "Spreading Seas", "Island"] {
                put(&mut state, actor, name, Zone::Graveyard);
            }
            let angler = put(&mut state, actor, "Gurmag Angler", Zone::Graveyard);
            let targets = [Target::Object(vehicle)];
            cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            // Saheeli copies an artifact or a creature.
            coat(&mut state, actor, stage);
            saheeli_copies(&mut state, actor, vehicle, stage);
            settled(&mut state);
            assert_eq!(state.objects.get(vehicle).name, "Thespian's Stage");
            pool(&mut state, actor, &[], 2);
            copy_land_with_stage(&mut state, vehicle, 0, woodland);
            settled(&mut state);
            assert_eq!(state.objects.get(vehicle).name, "Shifting Woodland");
            woodland_copies(&mut state, actor, vehicle, angler);
            settled(&mut state);
            assert_eq!(state.objects.get(vehicle).name, "Gurmag Angler");
            if reload {
                state = reload_mana_game(&state);
            }

            to_next_own_main(&mut state, actor);
            assert_eq!(state.objects.get(vehicle).name, "Shifting Woodland");
            for other in [stage, woodland] {
                state.objects.get_mut(other).tapped = true;
            }
            check_nonland_mana(&state, vehicle, &[ManaColor::G], "still a Woodland");
        }
    }
}

/// A Thespian's Stage became a Shifting Woodland, and through Woodland's ability a
/// Gurmag Angler this turn. Swift Reconfiguration made it a Vehicle. An older save has
/// one record for both copies, so the modeled one here loses the second record as well
/// as the order. Both copies then end at cleanup and the game shows the Stage again
/// (#1211). By the rules it still is a Shifting Woodland and taps for {G} (611.2a). On
/// `main` that {G} comes from Yavimaya, and it still does.
#[test]
fn issue1519_an_older_save_that_ends_a_stage_copy_too_early_keeps_its_green() {
    const STAGE: &str = "Thespian's Stage";
    for actor in [P0, P1] {
        let mut state = game(actor);
        let vehicle = put(&mut state, actor, STAGE, Zone::Battlefield);
        let woodland = put(&mut state, actor, "Shifting Woodland", Zone::Battlefield);
        for name in ["Lightning Bolt", "Spreading Seas", "Island"] {
            put(&mut state, actor, name, Zone::Graveyard);
        }
        let angler = put(&mut state, actor, "Gurmag Angler", Zone::Graveyard);
        pool(&mut state, actor, &[], 2);
        copy_land_with_stage(&mut state, vehicle, 0, woodland);
        settled(&mut state);
        assert_eq!(state.objects.get(vehicle).name, "Shifting Woodland");
        woodland_copies(&mut state, actor, vehicle, angler);
        settled(&mut state);
        assert_eq!(state.objects.get(vehicle).name, "Gurmag Angler");
        let targets = [Target::Object(vehicle)];
        cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);

        let mut save = without_copy_order(&state);
        let records = save["eternal_v1"]["e7a"]["copies"].as_array_mut().unwrap();
        assert_eq!(records.len(), 2, "the Stage's record, then Woodland's");
        records.pop();
        let mut older = load_older(save);
        to_next_own_main(&mut older, actor);
        assert_eq!(older.objects.get(vehicle).name, STAGE);
        let yavimaya = put(&mut older, actor, YAVIMAYA, Zone::Battlefield);
        for other in [woodland, yavimaya] {
            older.objects.get_mut(other).tapped = true;
        }
        for mut ready in [older.clone(), reload_mana_game(&older)] {
            next(&mut ready);
            assert!(!engine::object_has_type(&ready, vehicle, CardType::Land));
            check_subtypes(&ready, vehicle, &[Subtype::Vehicle, Subtype::Forest], STAGE);
            assert_eq!(tapped_for(&ready, vehicle, ManaColor::G), Some(1));
            check_payment(&ready, vehicle, ManaColor::G, true, STAGE);

            dismiss(&mut ready, actor, YAVIMAYA);
            next(&mut ready);
            check_subtypes(&ready, vehicle, &[Subtype::Vehicle], STAGE);
            check_payment(&ready, vehicle, ManaColor::G, false, STAGE);
        }
    }
}

/// In a modeled older save two copies left a land as Misty Rainforest, which has no mana
/// of its own (#1211). By the rules it is still itself, and as a Vehicle it has its own
/// mana. On `main` the color comes from the land type that another effect adds to the
/// Rainforest, and it still does. It goes with that effect.
#[test]
fn issue1519_a_vehicle_that_can_be_another_card_keeps_added_land_types() {
    use ManaColor::{B, G, R};
    for actor in [P0, P1] {
        for (source, name, land_type, color) in [
            (YAVIMAYA, "Treetop Village", Subtype::Forest, G),
            (URBORG, "Vault of Whispers", Subtype::Swamp, B),
            (COMPASS, "Great Furnace", Subtype::Mountain, R),
        ] {
            let what = format!("{name} beside {source}");
            let (mut state, land, model) =
                land_left_as(actor, name, "Misty Rainforest", Saved::Older);
            if source == COMPASS {
                compass_adds(&mut state, actor, land, 3);
            } else {
                put(&mut state, actor, source, Zone::Battlefield);
            }
            let targets = [Target::Object(land)];
            cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            // Nissa would add to a Forest's mana, and Saheeli triggers for a spell.
            for name in [NISSA, SAHEELI] {
                dismiss(&mut state, actor, name);
            }
            // Only the Vehicle can pay.
            let others = state.players[actor.index()].battlefield.clone();
            for other in others {
                state.objects.get_mut(other).tapped = other != land;
            }
            assert!(state.objects.get(model).tapped, "{what}");
            check_subtypes(&state, land, &[Subtype::Vehicle, land_type], &what);
            check_nonland_mana(&state, land, &[color], &what);

            if source == COMPASS {
                to_next_own_main(&mut state, actor);
            } else {
                dismiss(&mut state, actor, source);
            }
            for mut after in [state.clone(), reload_mana_game(&state)] {
                check_subtypes(&after, land, &[Subtype::Vehicle], &what);
                assert_offers(&mut after, land, &[], &what);
            }
        }
    }
}

/// A Thespian's Stage that is a copy of Volcanic Island has no land type and no mana
/// once Oko makes it an Elk or Witness Protection makes it a Citizen. Whatever card
/// it is, it has no abilities. The same goes for a copy of Dryad Arbor that shows
/// Gurmag Angler in a modeled older save (#1211) and has a type from Navigator's
/// Compass.
#[test]
fn issue1496_a_copy_without_abilities_has_no_added_land_type() {
    use ManaColor::{B, G, R, U, W};
    for actor in [P0, P1] {
        for (elk, shows_land) in [(true, true), (false, true), (true, false), (false, false)] {
            let what = format!("an Elk: {elk}, shows a land: {shows_land}");
            let (mut state, copy) = if shows_land {
                let mut state = game(actor);
                let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
                let opponent = opponent_of(actor);
                let model = put(&mut state, opponent, "Volcanic Island", Zone::Battlefield);
                pool(&mut state, actor, &[], 2);
                copy_land_with_stage(&mut state, stage, 0, model);
                settled(&mut state);
                to_next_own_main(&mut state, actor);
                for name in [URBORG, YAVIMAYA] {
                    put(&mut state, actor, name, Zone::Battlefield);
                }
                compass_adds(&mut state, actor, stage, 0);
                (state, stage)
            } else {
                let (state, angler, aegis) = angler_as_an_arbor(actor);
                let mut state = Saved::Older.load(state);
                destroy_aegis(&mut state, actor, aegis);
                assert_eq!(state.objects.get(angler).name, "Gurmag Angler");
                (state, angler)
            };
            let before: &[ManaColor] = if shows_land { &[W, U, B, R, G] } else { &[R] };
            assert_offers(&mut state, copy, before, &what);
            if elk {
                coat_and_make_elk(&mut state, actor, copy);
            } else {
                cast_life(&mut state, actor);
                let targets = [Target::Object(copy)];
                cast_from_pool(&mut state, actor, "Witness Protection", &[U], 0, &targets);
            }
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                if elk {
                    check_elk(&branch, copy, &what);
                } else {
                    assert!(!engine::object_has_type(&branch, copy, CardType::Land));
                    check_subtypes(&branch, copy, &[Subtype::Citizen], &what);
                }
                assert_offers(&mut branch, copy, &[], &what);
            }
        }
    }
}

/// `actor`'s Gurmag Angler wears Assimilation Aegis and is an opponent's Myr
/// Enforcer. Saheeli makes that artifact a Dryad Arbor this turn, and Navigator's
/// Compass makes it a Mountain as well. No other mana source is untapped. Returns
/// the Angler and Aegis.
fn angler_as_an_arbor(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    use ManaColor::{G, R};
    let mut state = game(actor);
    let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
    let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
    let aegis = aegis_with(&mut state, actor, "Myr Enforcer");
    equip_aegis(&mut state, actor, aegis, angler, "Myr Enforcer");
    saheeli_copies(&mut state, actor, angler, arbor);
    settled(&mut state);
    assert_eq!(state.objects.get(angler).name, ARBOR);
    assert!(engine::object_has_type(&state, angler, CardType::Land));
    compass_adds(&mut state, actor, angler, 3);
    dismiss(&mut state, actor, SAHEELI);
    state.objects.get_mut(arbor).tapped = true;
    assert_offers(&mut state, angler, &[R, G], "both copies run");
    (state, angler, aegis)
}

/// When Aegis leaves, the permanent is still the Arbor that Saheeli made it after
/// that, with the Compass's {R}. In a modeled older save the game shows the Angler
/// instead (#1211). It keeps that {R} there, as before #1496. The effect ends with the
/// turn, and when the permanent leaves.
#[test]
fn issue1496_a_copy_that_shows_a_nonland_card_keeps_the_compass_type() {
    use ManaColor::{G, R};
    for actor in [P0, P1] {
        for saved in [Saved::No, Saved::Now, Saved::Older] {
            let (state, angler, aegis) = angler_as_an_arbor(actor);
            check_payment(&state, angler, R, true, "before");
            let mut state = saved.load(state);
            destroy_aegis(&mut state, actor, aegis);
            if saved == Saved::Older {
                assert_eq!(state.objects.get(angler).name, "Gurmag Angler");
                check_nonland_mana(&state, angler, &[R], "after");
                check_payment(&state, angler, G, false, "after");
            } else {
                for mut after in [state.clone(), reload_mana_game(&state)] {
                    assert_eq!(after.objects.get(angler).name, ARBOR);
                    assert!(engine::object_has_type(&after, angler, CardType::Land));
                    assert_offers(&mut after, angler, &[R, G], "after");
                    for color in [R, G] {
                        check_payment(&after, angler, color, true, "after");
                    }
                }
            }

            let mut back = state.clone();
            for zone in [Zone::Hand, Zone::Battlefield] {
                event::propose_and_commit(&mut back, ProposedEvent::zone_change(angler, zone));
            }
            settled(&mut back);
            // It isn't summoning sick, so only the type decides.
            back.objects.get_mut(angler).summoning_sick = false;
            to_next_own_main(&mut state, actor);
            for (mut after, what) in [(back, "back again"), (state, "the next turn")] {
                assert_offers(&mut after, angler, &[], what);
                assert_offers(&mut reload_mana_game(&after), angler, &[], what);
            }
        }
    }
}

/// Saheeli made a Great Furnace that Nissa animated a Gurmag Angler, and Assimilation
/// Aegis made it a Dryad Arbor after that. In the next turn Navigator's Compass makes
/// it a Mountain, Aegis is destroyed and the permanent becomes a Vehicle. In a modeled
/// older save the game shows the Angler (#1211). By the rules it is the Furnace with its
/// own {R}. On `main` that {R} comes from the Compass, and it still does.
#[test]
fn issue1519_a_vehicle_that_shows_a_nonland_card_keeps_the_compass_type() {
    use ManaColor::R;
    const ANGLER: &str = "Gurmag Angler";
    for actor in [P0, P1] {
        let (mut state, land, _, aegis) =
            land_with_aegis(actor, "Great Furnace", ANGLER, ARBOR, Saved::Older);
        compass_adds(&mut state, actor, land, 3);
        destroy_aegis(&mut state, actor, aegis);
        assert_eq!(state.objects.get(land).name, ANGLER);
        let targets = [Target::Object(land)];
        cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
        for name in [NISSA, SAHEELI] {
            dismiss(&mut state, actor, name);
        }
        check_subtypes(&state, land, &[Subtype::Vehicle, Subtype::Mountain], ANGLER);
        check_nonland_mana(&state, land, &[R], ANGLER);

        to_next_own_main(&mut state, actor);
        for mut after in [state.clone(), reload_mana_game(&state)] {
            check_subtypes(&after, land, &[Subtype::Vehicle], ANGLER);
            assert_offers(&mut after, land, &[], ANGLER);
        }
    }
}

/// A Witch-Blessed Meadow, the back of Witch Enchanter, is a land only as long as it
/// is no Vehicle. Beside Urborg it is a Swamp with {B} as a land. As a Vehicle it has
/// neither, only its own {W}.
#[test]
fn issue1519_a_witch_blessed_meadow_is_no_swamp_as_a_vehicle() {
    use ManaColor::{B, W};
    for actor in [P0, P1] {
        let mut state = game(actor);
        let meadow = put(&mut state, actor, "Witch Enchanter", Zone::Hand);
        act(&mut state, Action::PlayLand(meadow));
        // Pay 3 life, so it enters untapped.
        act(&mut state, Action::ChooseEffectOption(1));
        settled(&mut state);
        assert_eq!(state.objects.get(meadow).name, "Witch-Blessed Meadow");
        put(&mut state, opponent_of(actor), URBORG, Zone::Battlefield);
        to_next_own_main(&mut state, actor);
        cast_life(&mut state, actor);
        check_land(&mut state, meadow, &[Subtype::Swamp], &[W, B], "a land");
        let targets = [Target::Object(meadow)];
        let swift = cast_from_pool(&mut state, actor, SWIFT, &[W], 0, &targets);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            check_subtypes(&branch, meadow, &[Subtype::Vehicle], "a Vehicle");
            assert_offers(&mut branch, meadow, &[W], "a Vehicle");
            check_payment(&branch, meadow, B, false, "a Vehicle");
            remove_setter(&mut branch, actor, swift);
            check_land(
                &mut branch,
                meadow,
                &[Subtype::Swamp],
                &[W, B],
                "a land again",
            );
        }
    }
}

const KATILDA: &str = "Katilda, Dawnhart Prime";

/// `actor`'s land `name` is a Vehicle through Swift Reconfiguration. Agatha's Soul
/// Cauldron put a counter on it before that, and exiled Figure of Fable and then
/// Kellan, Planar Trailblazer. While the Vehicle is crewed, the Figure's first ability
/// makes it a Scout, and Kellan's first ability makes that a Human. Painter's Servant
/// makes everything blue. Returns the Vehicle and the Aura.
fn human_vehicle(actor: PlayerId, name: &str) -> (GameState, ObjectId, ObjectId) {
    human_vehicle_under(actor, name, None)
}

/// The same, with a `setter` that `actor` casts before Swift Reconfiguration.
fn human_vehicle_under(
    actor: PlayerId,
    name: &str,
    setter: Option<&str>,
) -> (GameState, ObjectId, ObjectId) {
    let mut state = game(actor);
    let land = put(&mut state, actor, name, Zone::Battlefield);
    if !engine::object_has_type(&state, land, CardType::Creature) {
        cast_life(&mut state, actor);
    }
    let cauldron = "Agatha's Soul Cauldron";
    let cauldron = put(&mut state, actor, cauldron, Zone::Battlefield);
    let figure = borrow_from_cauldron(&mut state, actor, cauldron, land, "Figure of Fable");
    if let Some(setter) = setter {
        cast_setter(&mut state, actor, setter);
    }
    let targets = [Target::Object(land)];
    let swift = cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);

    to_next_own_main(&mut state, actor);
    make_human(&mut state, actor, land, cauldron, figure);
    (state, land, swift)
}

/// `actor`'s `cauldron` exiles a creature card `name` from the opponent's graveyard
/// and puts its counter on the first creature that is offered.
fn exile_with_cauldron(
    state: &mut GameState,
    actor: PlayerId,
    cauldron: ObjectId,
    name: &str,
) -> ObjectId {
    let card = put(state, opponent_of(actor), name, Zone::Graveyard);
    act(state, Action::ActivateAbility(cauldron, 0));
    act(state, Action::ChooseTarget(Target::Object(card)));
    settled_choosing_first(state);
    assert_eq!(state.objects.get(card).zone, Zone::Exile);
    card
}

/// The second half of `human_vehicle`, all in one main phase. The Vehicle `land` has
/// a counter, and `cauldron` exiled `figure` in an earlier turn.
fn make_human(
    state: &mut GameState,
    actor: PlayerId,
    land: ObjectId,
    cauldron: ObjectId,
    figure: ObjectId,
) {
    use ManaColor::{G, R};
    let pilot = put(state, actor, "Gurmag Angler", Zone::Battlefield);
    let kellan = exile_with_cauldron(state, actor, cauldron, "Kellan, Planar Trailblazer");
    crew(state, land, pilot);
    // One slot is reserved, then come the Figure's three abilities and Kellan's.
    for (slot, donor, color, colorless) in [(1, figure, G, 0), (4, kellan, R, 1)] {
        pool(state, actor, &[color], colorless);
        act(state, Action::ActivateAbility(land, slot));
        next(state);
        assert_eq!(state.stack.len(), 1);
        let grant = state.stack[0].v4.cauldron_grant.0.expect("a borrowed one");
        assert_eq!((grant.donor.source, grant.local_index), (donor, 0));
        settled(state);
    }
    assert!(engine::has_effective_subtype(state, land, Subtype::Human));

    let painter = put(state, actor, "Painter's Servant", Zone::Hand);
    pool(state, actor, &[], 2);
    cast(state, painter, &[]);
    let choice = settle(state);
    assert!(matches!(choice, Some(Decision::ChooseEffectOption { .. })));
    act(state, Action::ChooseEffectOption(1));
    settled(state);
    let color = state.objects.get(painter).v4.chosen_color;
    assert_eq!(color, Some(ManaColor::U));
    assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
    assert!(!state.objects.get(land).tapped);
    assert!(!engine::object_has_type(state, land, CardType::Land));
}

/// `actor` has a Katilda that is tapped herself.
fn with_katilda(state: &GameState, actor: PlayerId) -> GameState {
    let mut state = state.clone();
    let katilda = put(&mut state, actor, KATILDA, Zone::Battlefield);
    state.objects.get_mut(katilda).tapped = true;
    state
}

/// The events since `start` tapped `vehicle` once and added one {U}, nothing else.
/// Only `green` {G} is left in the pool.
fn check_one_blue_tap(
    state: &GameState,
    actor: PlayerId,
    vehicle: ObjectId,
    start: usize,
    green: u8,
) {
    let events = state.engine.event_history.range_v2(start..);
    let mana: Vec<CommittedEvent> = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                CommittedEvent::Tap { .. } | CommittedEvent::ManaAdded { .. }
            )
        })
        .cloned()
        .collect();
    let blue = added(actor, ManaColor::U);
    assert_eq!(mana, [CommittedEvent::Tap { object: vehicle }, blue]);
    let mut left = [0; 6];
    left[ManaColor::G.pool_index()] = green;
    assert_eq!(state.players[actor.index()].mana_pool, left);
}

/// `actor`'s crewed `vehicle` has exactly one mana of one of `colors` from Katilda, by
/// hand and in a payment, live and after a reload. {U} pays for one Brainstorm and not
/// for a second one.
fn check_katildas_mana(
    state: &GameState,
    actor: PlayerId,
    vehicle: ObjectId,
    colors: &[ManaColor],
    what: &str,
) {
    use ManaColor::{B, G, R, U};
    check_nonland_mana(state, vehicle, colors, what);
    for color in [U, B, R, G] {
        check_payment(state, vehicle, color, colors.contains(&color), what);
    }
    if !colors.contains(&U) {
        return;
    }
    for mut paid in [state.clone(), reload_mana_game(state)] {
        let spells = [(); 2].map(|()| put(&mut paid, actor, "Brainstorm", Zone::Hand));
        next(&mut paid);
        let start = paid.engine.event_history.len();
        cast(&mut paid, spells[0], &[]);
        assert!(!castable(&mut paid, spells[1]), "{what}");
        check_one_blue_tap(&paid, actor, vehicle, start, 0);
        settled_choosing_first(&mut paid);
        assert_eq!(paid.objects.get(spells[0]).zone, Zone::Graveyard);
    }
}

/// Katilda gives each Human creature mana of its colors. A crewed Dryad Arbor that is
/// a blue and green Human pays {U} or {G} with that, as before #1519. Clarion
/// Conqueror stops it, and it needs an untapped Arbor without summoning sickness.
#[test]
fn issue1519_a_crewed_dryad_arbor_pays_with_katildas_mana() {
    use ManaColor::{G, U};
    for actor in [P0, P1] {
        let (state, arbor, _) = human_vehicle(actor, ARBOR);
        let state = with_katilda(&state, actor);
        check_katildas_mana(&state, actor, arbor, &[U, G], "Katilda");

        let mut locked = state.clone();
        let opponent = opponent_of(actor);
        let conqueror = put(
            &mut locked,
            opponent,
            "Clarion Conqueror",
            Zone::Battlefield,
        );
        check_katildas_mana(&locked, actor, arbor, &[], "locked");
        event::propose_and_commit(
            &mut locked,
            ProposedEvent::zone_change(conqueror, Zone::Graveyard),
        );
        settled(&mut locked);
        check_katildas_mana(&locked, actor, arbor, &[U, G], "no lock any more");

        let mut tapped = state.clone();
        tapped.objects.get_mut(arbor).tapped = true;
        check_katildas_mana(&tapped, actor, arbor, &[], "tapped");
        let mut sick = state;
        sick.objects.get_mut(arbor).summoning_sick = true;
        check_katildas_mana(&sick, actor, arbor, &[], "summoning sick");
    }
}

/// The Vehicle has nothing but Katilda's mana: no {G} of the Arbor and no {U} or {R}
/// of a Volcanic Island, and none of Blood Moon's {R}. Without Katilda it has none at
/// all. Blood Moon doesn't make it a Mountain, so Katilda's mana is there as well.
/// Kellan's ability leaves the printed land types, as on `main`. Blood Moon takes them.
#[test]
fn issue1519_a_human_vehicle_has_only_katildas_mana() {
    use ManaColor::{G, U};
    for actor in [P0, P1] {
        for (name, colors, printed) in [
            (ARBOR, &[U, G][..], &[Subtype::Forest][..]),
            (
                "Volcanic Island",
                &[U][..],
                &[Subtype::Island, Subtype::Mountain][..],
            ),
        ] {
            let (mut state, vehicle, _) = human_vehicle(actor, name);
            for moon in [false, true] {
                let what = format!("{name}, Blood Moon: {moon}");
                if moon {
                    cast_setter(&mut state, actor, MOON);
                }
                let printed: &[Subtype] = if moon { &[] } else { printed };
                for branch in [&state, &reload_mana_game(&state)] {
                    assert_eq!(basic_types(branch, vehicle), printed, "{what}");
                }
                check_katildas_mana(&state, actor, vehicle, &[], &what);
                let state = with_katilda(&state, actor);
                check_katildas_mana(&state, actor, vehicle, colors, &what);
            }
        }
    }
}

/// Each effect that gives a land a type, before the land becomes a Vehicle. It has the
/// type and its mana as a land, and has them again without the Aura, so the effect is
/// still in force. As a Vehicle it has neither. On `main` it keeps that mana, and
/// Katilda's is missing. Now her mana is all it has, unless Clarion Conqueror locks
/// it. Kellan's ability leaves the printed land types, as on `main`, unless the effect
/// sets the type. Then the Vehicle has none. The effect and all after it happen in one
/// main phase, because Vision Charm and Navigator's Compass last for a turn. Only the
/// Passage chose its type before that, as it entered.
#[test]
fn issue1519_katildas_mana_replaces_that_of_each_land_type_effect() {
    use ManaColor::{B, G, R, U};
    use Subtype::{Forest, Island, Mountain, Swamp};
    const PASSAGE: &str = "Multiversal Passage";
    const VOLCANIC: &str = "Volcanic Island";
    const NONE: &[Subtype] = &[];
    let volcanic = &[Island, Mountain, Forest][..];
    // The effect and the land, its basic types and colors as a land, and its basic
    // types and Katilda's colors as a Human Vehicle.
    let rows = [
        (MOON, ARBOR, &[Mountain][..], &[R][..], NONE, &[U, G][..]),
        (MAGUS, ARBOR, &[Mountain][..], &[R][..], NONE, &[U, G][..]),
        (HARBINGER, ARBOR, &[Island][..], &[U][..], NONE, &[U, G][..]),
        (CHARM, ARBOR, &[Mountain][..], &[R][..], NONE, &[U, G][..]),
        (
            URBORG,
            ARBOR,
            &[Swamp, Forest][..],
            &[B, G][..],
            &[Forest][..],
            &[U, G][..],
        ),
        // A Dryad Arbor is a Forest already.
        (
            YAVIMAYA,
            VOLCANIC,
            volcanic,
            &[U, R, G][..],
            &volcanic[..2],
            &[U][..],
        ),
        (
            COMPASS,
            ARBOR,
            &[Mountain, Forest][..],
            &[R, G][..],
            &[Forest][..],
            &[U, G][..],
        ),
        // It sets its own type, and has none printed.
        (PASSAGE, PASSAGE, &[Mountain][..], &[R][..], NONE, &[U][..]),
    ];
    for actor in [P0, P1] {
        for (effect, name, land_types, as_land, kept, katildas) in rows {
            let (mut state, land) = if name == PASSAGE {
                animated_passage_with(actor, 3, (Mountain, R))
            } else {
                let mut state = game(actor);
                let land = put(&mut state, actor, name, Zone::Battlefield);
                (state, land)
            };
            // Only a creature can get the counter now, and the Aura later.
            if name == VOLCANIC {
                cast_life(&mut state, actor);
            }
            let cauldron = "Agatha's Soul Cauldron";
            let cauldron = put(&mut state, actor, cauldron, Zone::Battlefield);
            let figure = exile_with_cauldron(&mut state, actor, cauldron, "Figure of Fable");
            assert!(state.objects.get(land).counters.plus1_plus1 > 0);
            to_next_own_main(&mut state, actor);

            match effect {
                MOON | MAGUS | HARBINGER => {
                    cast_setter(&mut state, actor, effect);
                }
                // Forests into Mountains.
                CHARM => charm_lands(&mut state, actor, [4, 3]),
                COMPASS => compass_adds(&mut state, actor, land, 3),
                URBORG | YAVIMAYA => {
                    put(&mut state, actor, effect, Zone::Battlefield);
                }
                _ => assert_eq!(effect, PASSAGE),
            }
            let turn = state.turn;
            assert!(engine::object_has_type(&state, land, CardType::Land));
            assert_eq!(basic_types(&state, land), land_types, "{effect}");
            assert_offers(&mut state, land, as_land, effect);
            if name == VOLCANIC {
                cast_life(&mut state, actor);
            }
            let targets = [Target::Object(land)];
            let swift = cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            check_subtypes(&state, land, &[Subtype::Vehicle], effect);
            assert_offers(&mut state, land, &[], effect);
            make_human(&mut state, actor, land, cauldron, figure);
            assert_eq!((state.turn, state.step), (turn, Step::Main1));

            // Only the Vehicle can pay.
            let others = state.players[actor.index()].battlefield.clone();
            for other in others {
                state.objects.get_mut(other).tapped = other != land;
            }
            for branch in [&state, &reload_mana_game(&state)] {
                assert_eq!(basic_types(branch, land), kept, "{effect}");
            }
            check_katildas_mana(&state, actor, land, &[], effect);
            let mut granted = with_katilda(&state, actor);
            check_katildas_mana(&granted, actor, land, katildas, effect);
            let conqueror = "Clarion Conqueror";
            put(
                &mut granted,
                opponent_of(actor),
                conqueror,
                Zone::Battlefield,
            );
            check_katildas_mana(&granted, actor, land, &[], effect);

            for mut back in [state.clone(), reload_mana_game(&state)] {
                remove_setter(&mut back, actor, swift);
                assert!(engine::object_has_type(&back, land, CardType::Land));
                assert_eq!(basic_types(&back, land), land_types, "{effect}");
                assert_offers(&mut back, land, as_land, effect);
            }
        }
    }
}

/// Nissa adds {G} when her controller taps a Forest. A Dryad Arbor that is a Human
/// Vehicle keeps its printed Forest, as on `main`, and she adds to Katilda's mana.
/// Under Harbinger of the Seas it is no Forest and no Island, so she adds nothing.
#[test]
fn issue1519_nissa_adds_nothing_for_a_human_vehicle_under_harbinger() {
    use ManaColor::{G, U};
    for actor in [P0, P1] {
        for setter in [None, Some(HARBINGER)] {
            let (state, arbor, _) = human_vehicle_under(actor, ARBOR, setter);
            let mut state = with_katilda(&state, actor);
            cast_from_pool(&mut state, actor, NISSA, &[G; 2], 3, &[]);
            if setter.is_some() {
                assert!(basic_types(&state, arbor).is_empty());
                check_katildas_mana(&state, actor, arbor, &[U, G], "Harbinger");
                continue;
            }
            assert_eq!(basic_types(&state, arbor), [Subtype::Forest]);
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                let events = tap_events(&mut branch, Action::ActivateManaAbilityChoice(arbor, U));
                let tap = CommittedEvent::Tap { object: arbor };
                assert_eq!(events, [tap, added(actor, U), added(actor, G)]);
            }
        }
    }
}

/// Daze returns an Island and costs {1} more beside Thorn of Amethyst. A Volcanic
/// Island that is a Human Vehicle has one mana from Katilda for that. Without Blood
/// Moon it is also an Island to return, as on `main`. Under Blood Moon it is none, and
/// Daze needs a real one. The Vehicle still pays the {1}, and stays.
#[test]
fn issue1519_daze_cannot_return_a_human_vehicle_under_blood_moon() {
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        for moon in [false, true] {
            let (mut state, vehicle, _) = human_vehicle(actor, "Volcanic Island");
            if moon {
                cast_setter(&mut state, actor, MOON);
            }
            let mut state = with_katilda(&state, actor);
            put(&mut state, actor, "Thorn of Amethyst", Zone::Battlefield);
            let daze = put(&mut state, actor, "Daze", Zone::Hand);
            let bolt = put(&mut state, opponent, "Lightning Bolt", Zone::Hand);
            act(&mut state, Action::Pass);
            pool(&mut state, opponent, &[ManaColor::R], 1);
            cast(&mut state, bolt, &[Target::Player(actor)]);
            act(&mut state, Action::Pass);
            next(&mut state);
            assert_eq!(state.priority_player, actor);
            assert_eq!(state.stack.len(), 1);
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                assert_eq!(castable(&mut branch, daze), !moon);
            }
            if !moon {
                continue;
            }

            let island = put(&mut state, actor, "Island", Zone::Battlefield);
            state.objects.get_mut(island).tapped = true;
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                cast(&mut branch, daze, &[Target::Object(bolt)]);
                let now = next(&mut branch);
                assert!(matches!(now, Decision::CastSpellOrPass { .. }), "{now:?}");
                assert_eq!(branch.stack.last().unwrap().source, daze);
                assert_eq!(branch.objects.get(island).zone, Zone::Hand);
                let live = branch.objects.get(vehicle);
                assert_eq!((live.zone, live.tapped), (Zone::Battlefield, true));
                assert_eq!(branch.players[actor.index()].mana_pool, [0; 6]);
            }
        }
    }
}

/// `actor`'s Volcanic Island is a Human Vehicle, and Blood Moon may come after that.
/// Beside it are `count` Mountains, and Fireblast is in hand. Returns the Vehicle, the
/// Moon, the Mountains and Fireblast.
fn fireblast_board(
    actor: PlayerId,
    moon: bool,
    count: usize,
) -> (
    GameState,
    ObjectId,
    Option<ObjectId>,
    Vec<ObjectId>,
    ObjectId,
) {
    let (mut state, vehicle, _) = human_vehicle(actor, "Volcanic Island");
    let moon = moon.then(|| cast_setter(&mut state, actor, MOON));
    let mountains = (0..count)
        .map(|_| put(&mut state, actor, "Mountain", Zone::Battlefield))
        .collect();
    let fireblast = put(&mut state, actor, "Fireblast", Zone::Hand);
    (state, vehicle, moon, mountains, fireblast)
}

/// What Fireblast can sacrifice now, with `left` Mountains still to choose.
fn fireblast_choice(state: &mut GameState, left: u8) -> Vec<ObjectId> {
    match next(state) {
        Decision::ChooseCostTargets {
            remaining,
            candidates,
            ..
        } => {
            assert_eq!(remaining, left);
            candidates
        }
        other => panic!("expected the Mountains for Fireblast, got {other:?}"),
    }
}

/// Fireblast resolved, and `sacrificed` paid for it.
fn check_fireblast(state: &mut GameState, actor: PlayerId, sacrificed: &[ObjectId]) {
    settled(state);
    for &land in sacrificed {
        assert_eq!(state.objects.get(land).zone, Zone::Graveyard);
    }
    assert_eq!(state.players[opponent_of(actor).index()].life, 16);
}

/// On `main` a Volcanic Island that is a Human Vehicle is a Mountain under Blood Moon,
/// and Fireblast can sacrifice it. It is no land, so that payment was wrong and is
/// gone. Without Blood Moon it keeps its printed Mountain, as on `main`. Fireblast can
/// sacrifice it there, also in a game saved during that choice.
#[test]
fn issue1519_fireblast_cannot_sacrifice_a_human_vehicle_under_blood_moon() {
    for actor in [P0, P1] {
        let opponent = Target::Player(opponent_of(actor));
        let (state, _, _, _, fireblast) = fireblast_board(actor, true, 1);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            assert!(!castable(&mut branch, fireblast));
        }

        let (mut state, vehicle, _, mountains, fireblast) = fireblast_board(actor, false, 1);
        cast(&mut state, fireblast, &[opponent]);
        let both = [vehicle, mountains[0]];
        assert_eq!(fireblast_choice(&mut state, 2), both);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            assert_eq!(fireblast_choice(&mut branch, 2), both);
            act(&mut branch, Action::ChooseCostTarget(vehicle));
            check_fireblast(&mut branch, actor, &both);
        }
    }
}

/// A Celestial Colonnade that became a Vehicle, beside a Dress Down that is Oko's
/// Elk (#1603) and an Urborg or Yavimaya that Nissa or Badgermole Cub made a
/// creature. The Vehicle has no added type and only its own mana.
#[test]
fn issue1519_type_sources_beside_an_elk_dress_down_add_nothing_to_a_vehicle() {
    use ManaColor::{B, G, U, W};
    for actor in [P0, P1] {
        for (name, color) in [(URBORG, B), (YAVIMAYA, G)] {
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

/// The Stage that became a Vehicle has the Saga's {C} by hand, and it pays the {C}
/// of a Thought-Knot Seer beside three blue mana. It also still has the {U} and {R}
/// of Volcanic Island, because it is a copy. By the rules it has only the {C}, and
/// #1519 stays open for that. Without `pays` it has no mana at all.
fn check_saga_mana(state: &GameState, actor: PlayerId, stage: ObjectId, pays: bool, what: &str) {
    use ManaColor::{C, R, U};
    for mut branch in [state.clone(), reload_mana_game(state)] {
        let offered: &[ManaColor] = if pays { &[U, R, C] } else { &[] };
        assert_offers(&mut branch, stage, offered, what);
        for color in [U, R, C] {
            if pays {
                assert_eq!(tapped_for(&branch, stage, color), Some(1), "{what}");
            } else {
                reject_tap(&branch, Action::ActivateManaAbilityChoice(stage, color));
            }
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

/// A Vehicle keeps the ability of chapter I. It is offered by hand and pays the
/// {C} of a spell. The Stage's {U} and {R} pay as well, as on `main` (#1519).
#[test]
fn issue1519_a_vehicle_keeps_the_mana_of_urzas_sagas_first_chapter() {
    use ManaColor::{C, R, U};
    for actor in [P0, P1] {
        let (mut state, stage, swift) = saga_stage_as_vehicle(actor);
        check_saga_mana(&state, actor, stage, true, "a Vehicle");
        for color in [U, R] {
            check_payment(&state, stage, color, true, "a Vehicle");
        }
        remove_setter(&mut state, actor, swift);
        assert_offers(&mut state, stage, &[U, R, C], "a land again");
    }
}

/// Karn, the Great Creator stops the abilities of an opponent's artifacts, and
/// Clarion Conqueror those of every artifact. Then the Vehicle has no mana, by
/// hand or in a payment. Its controller's own Karn changes nothing.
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
/// mana again once it has untapped.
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
    state: GameState,
    swift: ObjectId,
    new: bool,
    cast: impl FnOnce(&mut GameState),
) -> GameState {
    saved_with_stand_in(state, swift, (!new).then_some("Rancor"), cast)
}

/// Runs `cast` while `permanent` has the definition of `stand_in`, if there is one,
/// and returns the reload with its own definition.
fn saved_with_stand_in(
    mut state: GameState,
    permanent: ObjectId,
    stand_in: Option<&str>,
    cast: impl FnOnce(&mut GameState),
) -> GameState {
    let card = state.objects.get(permanent).card_def;
    if let Some(name) = stand_in {
        state.objects.get_mut(permanent).card_def = card_id_by_name(name).unwrap();
    }
    cast(&mut state);
    state.objects.get_mut(permanent).card_def = card;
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

/// Fireblast is choosing its two Mountains, saved when a Human Vehicle under Blood
/// Moon was still one. While Blood Moon has another definition, the Vehicle has its
/// printed Mountain, and the choice is the same one. That is a fixture as above. With
/// one real Mountain the cast is taken back and nothing is paid. With two the choice
/// goes on without the Vehicle, as in a new game. If the Vehicle is already chosen,
/// the game stops with nothing sacrificed.
#[test]
fn issue1519_an_old_save_while_fireblast_sacrifices_mountains() {
    for actor in [P0, P1] {
        let opponent = Target::Player(opponent_of(actor));
        for (count, vehicle_chosen, new) in [
            (1, false, false),
            (2, false, false),
            (2, false, true),
            (2, true, false),
        ] {
            let (state, vehicle, moon, mountains, fireblast) = fireblast_board(actor, true, count);
            let stand_in = (!new).then_some(COMPASS);
            let mut loaded = saved_with_stand_in(state, moon.unwrap(), stand_in, |state| {
                cast(state, fireblast, &[opponent]);
                let offered = fireblast_choice(state, 2);
                assert_eq!(offered.contains(&vehicle), !new);
                if vehicle_chosen {
                    act(state, Action::ChooseCostTarget(vehicle));
                    assert_eq!(fireblast_choice(state, 1), mountains);
                }
            });
            let before = loaded.clone();
            let pick = Action::ChooseCostTarget(mountains[0]);
            if vehicle_chosen {
                assert_eq!(
                    engine::advance_until_decision(&mut loaded),
                    Decision::Halted {
                        mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                        source: fireblast,
                    }
                );
                assert!(engine::step(&mut loaded, pick).is_err());
                check_nothing_happened(&before, &loaded);
                continue;
            }
            if count == 1 {
                assert!(!castable(&mut loaded, fireblast));
                assert_eq!(loaded.objects.get(fireblast).zone, Zone::Hand);
                assert!(loaded.stack.is_empty());
                for land in [vehicle, mountains[0]] {
                    let live = loaded.objects.get(land);
                    assert_eq!((live.zone, live.tapped), (Zone::Battlefield, false));
                }
                continue;
            }
            assert_eq!(fireblast_choice(&mut loaded, 2), mountains);
            reject_tap(&loaded, Action::ChooseCostTarget(vehicle));
            act(&mut loaded, pick);
            check_fireblast(&mut loaded, actor, &mountains);
            assert_eq!(loaded.objects.get(vehicle).zone, Zone::Battlefield);
        }
    }
}

/// Kiora's Dismissal is choosing its targets, and only Katilda's mana on a crewed
/// Dryad Arbor can pay for it. The saved game has nothing about that payment, so the
/// older version writes this position too. That comes from the code. No save of the
/// older version was read. The answer counts at once after loading, and also when the
/// game has looked at its decision first. The Vehicle pays once. The same goes beside
/// Nissa and Harbinger of the Seas, also with 255 {G} in the pool. The Arbor is no
/// Forest there, and Nissa's {G} would have no room.
#[test]
fn issue1519_an_old_save_that_counts_on_katildas_mana_goes_on() {
    for actor in [P0, P1] {
        for (setter, green) in [(None, 0), (Some(HARBINGER), 0), (Some(HARBINGER), 255)] {
            let (state, arbor, swift) = human_vehicle_under(actor, ARBOR, setter);
            let mut state = with_katilda(&state, actor);
            if setter.is_some() {
                cast_from_pool(&mut state, actor, NISSA, &[ManaColor::G; 2], 3, &[]);
            }
            state.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = green;
            let dismissal = put(&mut state, actor, "Kiora's Dismissal", Zone::Hand);
            act(&mut state, Action::CastSpell(dismissal));
            let target = Target::Object(swift);
            match next(&mut state) {
                Decision::ChooseTargets { legal_targets, .. } => {
                    assert_eq!(legal_targets, [target]);
                }
                other => panic!("expected the targets, got {other:?}"),
            }
            for (reload, at_once) in [(true, true), (true, false), (false, false)] {
                let mut loaded = if reload {
                    reload_mana_game(&state)
                } else {
                    state.clone()
                };
                let start = loaded.engine.event_history.len();
                if !at_once {
                    next(&mut loaded);
                }
                engine::step(&mut loaded, Action::ChooseTarget(target)).unwrap();
                if matches!(next(&mut loaded), Decision::ChooseTargets { .. }) {
                    act(&mut loaded, Action::FinishEffectSelection);
                }
                next(&mut loaded);
                assert_eq!(loaded.stack.len(), 1);
                assert!(loaded.objects.get(arbor).tapped);
                check_one_blue_tap(&loaded, actor, arbor, start, green);
                settled(&mut loaded);
                assert_eq!(loaded.objects.get(swift).zone, Zone::Hand);
                assert_eq!(loaded.objects.get(dismissal).zone, Zone::Graveyard);
                assert!(engine::object_has_type(&loaded, arbor, CardType::Land));
            }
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

/// The land cards with a basic land type whose whole text was read for #1519, by
/// what they do beyond the mana of their types. As a Vehicle under a land type
/// setter such a card drops the set type, and by that has its abilities again. So
/// none of this may matter there. Theorist's Sanctum, in the Popular build only,
/// has a battlefield ability and keeps the set type instead.
const LANDS_WITH_BASIC_TYPES: [(&str, &[&str]); 5] = [
    (
        "nothing, or it only enters tapped",
        &[
            "Badlands",
            "Bayou",
            "Contaminated Aquifer",
            "Dryad Arbor",
            "Forest",
            "Glacial Floodplain",
            "Haunted Mire",
            "Highland Forest",
            "Ice Tunnel",
            "Idyllic Beachfront",
            "Island",
            "Molten Tributary",
            "Mountain",
            "Plains",
            "Plateau",
            "Radiant Grove",
            "Savannah",
            "Scrubland",
            "Snow-Covered Forest",
            "Snow-Covered Island",
            "Snow-Covered Mountain",
            "Snow-Covered Plains",
            "Snow-Covered Swamp",
            "Swamp",
            "Taiga",
            "Tangled Islet",
            "Tropical Island",
            "Tundra",
            "Underground Sea",
            "Volatile Fjord",
            "Volcanic Island",
            "Wooded Ridgeline",
        ],
    ),
    (
        "you may pay 2 life as it enters",
        &[
            "Blood Crypt",
            "Breeding Pool",
            "Godless Shrine",
            "Hallowed Fountain",
            "Overgrown Tomb",
            "Sacred Foundry",
            "Steam Vents",
            "Stomping Ground",
            "Temple Garden",
            "Watery Grave",
        ],
    ),
    (
        "surveil 1 when it enters",
        &[
            "Commercial District",
            "Elegant Parlor",
            "Hedge Maze",
            "Lush Portico",
            "Meticulous Archive",
            "Raucous Theater",
            "Shadowy Backstreet",
            "Thundering Falls",
            "Undercity Sewers",
            "Underground Mortuary",
        ],
    ),
    (
        "another trigger when it enters",
        &[
            "Gingerbread Cabin",
            "Idyllic Grange",
            "Mystic Sanctuary",
            "Witch's Cottage",
        ],
    ),
    (
        "cycling, from the hand",
        &[
            "Indatha Triome",
            "Jetmir's Garden",
            "Ketria Triome",
            "Raffine's Tower",
            "Raugrin Triome",
            "Savai Triome",
            "Spara's Headquarters",
            "Xander's Lounge",
            "Zagoth Triome",
            "Ziatora's Proving Ground",
        ],
    ),
];

/// Every land card with a basic land type is in that list. A new one fails here
/// until somebody has read what else it does. None of them, nor Multiversal
/// Passage, has an activated ability on the battlefield or a second face. The name
/// has "popular_" in it so that the Popular run selects the test too.
#[test]
fn issue1519_every_eternal_and_popular_land_with_a_basic_type_was_read() {
    const SANCTUM: &str = "Theorist's Sanctum";
    let mut read: Vec<&str> = LANDS_WITH_BASIC_TYPES
        .iter()
        .flat_map(|(_, names)| names.iter().copied())
        .collect();
    if cfg!(feature = "popular-202612-fixtures") {
        read.push(SANCTUM);
    }
    read.sort_unstable();
    let basic = [
        Subtype::Plains,
        Subtype::Island,
        Subtype::Swamp,
        Subtype::Mountain,
        Subtype::Forest,
    ];
    let mut found: Vec<&str> = CARD_DEFS
        .iter()
        .filter(|def| def.is_land && basic.iter().any(|land| def.subtypes.contains(land)))
        .map(|def| def.name)
        .collect();
    found.sort_unstable();
    assert_eq!(found, read);

    for name in read.into_iter().chain(["Multiversal Passage"]) {
        let def = &CARD_DEFS[usize::from(card_id_by_name(name).unwrap())];
        assert!(def.transform_face.is_none(), "{name}");
        let on_the_battlefield = def
            .activated_abilities
            .iter()
            .any(|ability| ability.activation_zone == Zone::Battlefield);
        assert_eq!(on_the_battlefield, name == SANCTUM, "{name}");
    }
}

/// Whether `object` left the battlefield with the record that its own abilities were
/// gone. That record stands right before its only departure and nowhere else.
fn left_without_abilities(state: &GameState, object: ObjectId) -> bool {
    let stay = state.objects.get(object).zone_change_count - 1;
    let is_mark = |event: &CommittedEvent| {
        matches!(
            event,
            CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange {
                object: marked,
                zone_change_count,
            } if (*marked, *zone_change_count) == (object, stay)
        )
    };
    let events: Vec<&CommittedEvent> = state.engine.event_history.iter().collect();
    let departures: Vec<usize> = (0..events.len())
        .filter(|&at| {
            matches!(
                events[at],
                CommittedEvent::ZoneChange { object: moved, from: Zone::Battlefield, .. }
                    if *moved == object
            )
        })
        .collect();
    let [departure] = departures[..] else {
        panic!("expected one departure, got {departures:?}");
    };
    let marked = departure > 0 && is_mark(events[departure - 1]);
    let marks = events.iter().filter(|event| is_mark(event)).count();
    assert_eq!(marks, usize::from(marked), "marks of {object:?}");
    marked
}

/// `name` as `actor`'s Vehicle. Blood Moon is there before the land, and Vision
/// Charm changes the first basic land type it has before it becomes a creature.
fn vehicle_with_set_type(
    actor: PlayerId,
    name: &str,
    setter: Option<&str>,
) -> (GameState, ObjectId) {
    let mut state = game(actor);
    if setter == Some(MOON) {
        cast_setter(&mut state, actor, MOON);
    }
    let land = put(&mut state, actor, name, Zone::Battlefield);
    if setter == Some(CHARM) {
        let own = basic_types(&state, land)[0];
        let first = [
            Subtype::Plains,
            Subtype::Island,
            Subtype::Swamp,
            Subtype::Mountain,
            Subtype::Forest,
        ]
        .into_iter()
        .zip(0..)
        .find_map(|(subtype, place)| (subtype == own).then_some(place))
        .unwrap();
        charm_lands(&mut state, actor, [first, (first + 1) % 5]);
    }
    cast_life(&mut state, actor);
    let targets = [Target::Object(land)];
    cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
    (state, land)
}

/// Disenchant destroys `vehicle` alone, Akroma's Vengeance together with every
/// other artifact, creature and enchantment. Either way it leaves with the record
/// of its lost abilities if `marked`, and without it otherwise.
fn check_departures(
    state: &GameState,
    actor: PlayerId,
    vehicle: ObjectId,
    marked: bool,
    what: &str,
) {
    assert!(!engine::object_has_type(state, vehicle, CardType::Land));
    assert!(engine::object_has_type(state, vehicle, CardType::Artifact));
    for (spell, mana, colorless, targets) in [
        (
            "Disenchant",
            vec![ManaColor::W],
            1,
            vec![Target::Object(vehicle)],
        ),
        ("Akroma's Vengeance", vec![ManaColor::W; 2], 4, Vec::new()),
    ] {
        for mut branch in [state.clone(), reload_mana_game(state)] {
            let card = put(&mut branch, actor, spell, Zone::Hand);
            pool(&mut branch, actor, &mana, colorless);
            cast(&mut branch, card, &targets);
            settled(&mut branch);
            assert_eq!(branch.objects.get(vehicle).zone, Zone::Graveyard);
            let found = left_without_abilities(&branch, vehicle);
            assert_eq!(found, marked, "{what}, {spell}");
        }
    }
}

/// A land that became a Vehicle drops a set land type if it has no other ability on
/// the battlefield than the mana of its own types. As it leaves, the game still
/// records that none of its abilities was there, exactly as before #1519. Without
/// that, Ultima would not come out the same when an older game checks it again.
///
/// Creeping Tar Pit and Theorist's Sanctum do have such an ability. They keep the
/// set type and leave with the record too, and without a set type they have their
/// ability and leave without it. The name has "popular_" in it so that the Popular
/// run, which has the Sanctum, selects the test too.
#[test]
fn issue1519_eternal_and_popular_vehicles_that_drop_a_set_type_leave_as_before() {
    let mut lands: Vec<&str> = LANDS_WITH_BASIC_TYPES
        .iter()
        .flat_map(|(_, names)| names.iter().copied())
        .chain([TAR_PIT])
        .collect();
    if cfg!(feature = "popular-202612-fixtures") {
        lands.push("Theorist's Sanctum");
    }
    for actor in [P0, P1] {
        for &name in &lands {
            let def = &CARD_DEFS[usize::from(card_id_by_name(name).unwrap())];
            // The moon sets only nonbasic lands.
            let basic = def.supertypes.contains(&Supertype::Basic);
            for (setter, marked) in [(None, false), (Some(MOON), !basic), (Some(CHARM), true)] {
                if name == TAR_PIT && setter == Some(CHARM) {
                    continue; // It has no land type that the Charm could change.
                }
                let what = format!("{name}, {setter:?}");
                let (state, vehicle) = vehicle_with_set_type(actor, name, setter);
                check_departures(&state, actor, vehicle, marked, &what);
            }
        }

        // Its own choice sets the type, with or without Blood Moon. Life animates it,
        // because a land that Badgermole Cub animated comes back when it dies.
        for moon in [false, true] {
            let (mut state, passage) = played_passage(actor, 1, (Subtype::Island, ManaColor::U));
            cast_life(&mut state, actor);
            if moon {
                cast_setter(&mut state, actor, MOON);
            }
            let targets = [Target::Object(passage)];
            cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            let what = format!("Multiversal Passage, Blood Moon: {moon}");
            check_departures(&state, actor, passage, true, &what);
        }
    }
}
