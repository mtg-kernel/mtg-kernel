//! December challenge lands. Check entry and mana through actual plays and taps.
#![cfg(feature = "popular-202612-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CardCapability, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor::{self, B, C, G, R, U, W};
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};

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

fn pay(state: &mut GameState, player: PlayerId, colors: &[ManaColor]) {
    for color in colors {
        state.players[player.index()].mana_pool[color.pool_index()] += 1;
    }
}

fn activate(state: &mut GameState, land: ObjectId) {
    assert!(
        matches!(priority(state), Decision::CastSpellOrPass { activatable_abilities, .. } if activatable_abilities.contains(&(land,0)))
    );
    engine::step(state, Action::ActivateAbility(land, 0)).unwrap();
}

fn resolve(state: &mut GameState) {
    for _ in 0..40 {
        priority(state);
        if state.stack.is_empty() && state.engine.pending_triggers.is_empty() {
            return;
        }
        engine::step(state, Action::Pass).unwrap();
    }
    panic!("stack did not resolve");
}

fn advance_to(state: &mut GameState, player: PlayerId, step: Step) {
    for _ in 0..200 {
        let decision = engine::advance_until_decision(state);
        if state.active_player == player && state.step == step {
            return;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(vec![]),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(vec![]),
            other => panic!("unexpected {other:?}"),
        };
        engine::step(state, action).unwrap();
    }
    panic!("did not reach {player:?} {step:?}");
}

fn check_entry(name: &str, enablers: &[&str], unrelated: &str, color: ManaColor) {
    for enabling in std::iter::once(None).chain(enablers.iter().copied().map(Some)) {
        let mut state = ready();
        put(&mut state, P1, enablers[0], Zone::Battlefield);
        put(
            &mut state,
            P0,
            enabling.unwrap_or(unrelated),
            Zone::Battlefield,
        );
        let land = play(&mut state, name);
        assert_eq!(
            state.objects.get(land).tapped,
            enabling.is_none(),
            "{name} {enabling:?}"
        );
        if enabling.is_some() {
            check_mana(&state, land, &[color]);
        }
    }
}

#[test]
fn cori_mountain_monastery_allows_play_through_next_turn_only() {
    let name = "Cori Mountain Monastery";
    check_entry(name, &["Plains", "Island", "Elegant Parlor"], "Mountain", R);
    let mut state = ready();
    let land = put(&mut state, P0, name, Zone::Battlefield);
    let top = state.players[0].library[0];
    pay(&mut state, P0, &[C, C, C, R]);
    activate(&mut state, land);
    assert!(state.objects.get(land).tapped);
    resolve(&mut state);
    assert_eq!(state.exile, vec![top]);
    let mut now = state.clone();
    engine::step(&mut now, Action::PlayLand(top)).unwrap();
    assert_eq!(now.objects.get(top).zone, Zone::Battlefield);
    advance_to(&mut state, P1, Step::Main1);
    advance_to(&mut state, P0, Step::Main1);
    let mut next = state.clone();
    engine::step(&mut next, Action::PlayLand(top)).unwrap();
    assert_eq!(next.objects.get(top).zone, Zone::Battlefield);
    advance_to(&mut state, P1, Step::Main1);
    advance_to(&mut state, P0, Step::Main1);
    assert!(engine::step(&mut state, Action::PlayLand(top)).is_err());
    assert_eq!(state.objects.get(top).zone, Zone::Exile);
}

fn counter_elves(state: &mut GameState) -> Zone {
    let elves = put(state, P0, "Llanowar Elves", Zone::Hand);
    let counter = put(state, P1, "Counterspell", Zone::Hand);
    pay(state, P0, &[G]);
    pay(state, P1, &[U, U]);
    priority(state);
    engine::step(state, Action::CastSpell(elves)).unwrap();
    priority(state);
    engine::step(state, Action::Pass).unwrap();
    priority(state);
    engine::step(state, Action::CastSpell(counter)).unwrap();
    assert!(matches!(
        engine::advance_until_decision(state),
        Decision::ChooseTargets { .. }
    ));
    engine::step(state, Action::ChooseTarget(Target::Object(elves))).unwrap();
    resolve(state);
    assert_eq!(state.objects.get(counter).zone, Zone::Graveyard);
    state.objects.get(elves).zone
}

#[test]
fn mistrise_village_only_the_next_cast_this_turn() {
    let name = "Mistrise Village";
    check_entry(name, &["Mountain", "Forest", "Elegant Parlor"], "Island", U);
    let mut state = ready();
    for _ in 0..2 {
        let land = put(&mut state, P0, name, Zone::Battlefield);
        pay(&mut state, P0, &[U]);
        activate(&mut state, land);
        assert!(state.objects.get(land).tapped);
        resolve(&mut state);
    }
    let mut expired = state.clone();
    advance_to(&mut expired, P1, Step::Main1);
    advance_to(&mut expired, P0, Step::Main1);
    assert_eq!(counter_elves(&mut expired), Zone::Graveyard);
    assert_eq!(counter_elves(&mut state), Zone::Battlefield);
    assert_eq!(counter_elves(&mut state), Zone::Graveyard);
}
