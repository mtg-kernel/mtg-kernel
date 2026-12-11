//! December challenge lands. Check entry and mana through actual plays and taps.
#![cfg(feature = "popular-202612-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CardCapability, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor::{self, B, C, G, R, U, W};
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn ready() -> GameState {
    let plains = card_id_by_name("Plains").unwrap();
    let mut state =
        GameState::new_from_libraries(&[plains; 30], &[plains; 30], |_| "Plains".into(), 0x5705);
    state.active_player = P0;
    state.priority_player = P0;
    state.step = Step::Main1;
    state
}

fn put(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = card_id_by_name(name).unwrap_or_else(|| panic!("{name}"));
    let obj = state.objects.push(GameObject {
        card_def,
        name: CARD_DEFS[card_def as usize].object_name.into(),
        owner: player,
        controller: player,
        zone,
        tapped: false,
        summoning_sick: false,
        damage: 0,
        counters: Default::default(),
        attachments: Vec::new(),
        v4: ObjectStateV4::from_card_def(card_def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 0,
    });
    let seat = &mut state.players[player.index()];
    match zone {
        Zone::Battlefield => seat.battlefield.push(obj),
        Zone::Hand => seat.hand.push(obj),
        _ => panic!("helper zone"),
    }
    obj
}

fn priority(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{decision:?}"
    );
    decision
}

fn play(state: &mut GameState, name: &str) -> ObjectId {
    let land = put(state, P0, name, Zone::Hand);
    let def = &CARD_DEFS[state.objects.get(land).card_def as usize];
    assert!(
        def.is_land && def.capability == CardCapability::Full,
        "{name}"
    );
    priority(state);
    engine::step(state, Action::PlayLand(land)).unwrap();
    assert_eq!(state.objects.get(land).zone, Zone::Battlefield);
    land
}

fn check_mana(state: &GameState, land: ObjectId, choices: &[ManaColor]) {
    for color in [W, U, B, R, G, C] {
        let mut probe = state.clone();
        priority(&mut probe);
        let action = if choices == [color] {
            Action::ActivateManaAbility(land)
        } else {
            Action::ActivateManaAbilityChoice(land, color)
        };
        let result = engine::step(&mut probe, action);
        assert_eq!(
            result.is_ok(),
            choices.contains(&color),
            "{} {color:?} {result:?}",
            state.objects.get(land).name
        );
        if result.is_ok() {
            assert!(probe.objects.get(land).tapped);
            let mut expected = state.players[0].mana_pool;
            expected[color.pool_index()] += 1;
            assert_eq!(probe.players[0].mana_pool, expected);
        }
    }
}

fn slowland(name: &str, colors: [ManaColor; 2]) {
    for others in 0..=3 {
        let mut state = ready();
        put(&mut state, P1, "Island", Zone::Battlefield);
        put(&mut state, P1, "Island", Zone::Battlefield);
        for _ in 0..others {
            put(&mut state, P0, "Forest", Zone::Battlefield);
        }
        let land = play(&mut state, name);
        assert_eq!(state.objects.get(land).tapped, others < 2);
        if others >= 2 {
            check_mana(&state, land, &colors);
        }
    }
}

#[test]
fn shattered_sanctum() {
    slowland("Shattered Sanctum", [W, B]);
}
#[test]
fn shipwreck_marsh() {
    slowland("Shipwreck Marsh", [U, B]);
}
#[test]
fn stormcarved_coast() {
    slowland("Stormcarved Coast", [U, R]);
}
#[test]
fn sundown_pass() {
    slowland("Sundown Pass", [R, W]);
}

#[test]
fn sunbillow_verge_red_requires_either_land_type() {
    for (other, enabled) in [
        ("Forest", false),
        ("Plains", true),
        ("Mountain", true),
        ("Elegant Parlor", true),
    ] {
        let mut state = ready();
        put(&mut state, P1, "Mountain", Zone::Battlefield);
        put(&mut state, P0, other, Zone::Battlefield);
        let land = play(&mut state, "Sunbillow Verge");
        assert!(!state.objects.get(land).tapped);
        check_mana(&state, land, if enabled { &[W, R] } else { &[W] });
    }
}
