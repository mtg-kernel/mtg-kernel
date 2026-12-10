//! Native gameplay tests for the December 2026 extension, W08.
#![cfg(feature = "popular-202612-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, Keywords, Subtype, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

fn game(library: &[&str]) -> GameState {
    let ids: Vec<u16> = library.iter().map(|name| id(name)).collect();
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x4355_4245_0000 + 0x3862,
    );
    state.active_player = P0;
    state.priority_player = P0;
    state.step = Step::Main1;
    state
}

fn plains() -> GameState {
    game(&["Plains"; 20])
}

fn put(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = id(name);
    let object = state.objects.push(GameObject {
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
        Zone::Hand => seat.hand.push(object),
        Zone::Battlefield => seat.battlefield.push(object),
        Zone::Graveyard => seat.graveyard.push(object),
        Zone::Exile => state.exile.push(object),
        Zone::Library => seat.library.insert(0, object),
        _ => panic!("helper zone"),
    }
    object
}

fn token(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let object = put(state, player, name, Zone::Battlefield);
    state.objects.get_mut(object).v4.is_token = true;
    object
}

fn pool(state: &mut GameState, player: PlayerId, colored: &[ManaColor], colorless: u8) {
    let pool = &mut state.players[player.index()].mana_pool;
    for color in colored {
        pool[color.pool_index()] += 1;
    }
    pool[ManaColor::C.pool_index()] += colorless;
}

fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
}

fn power_toughness(state: &GameState, object: ObjectId) -> (i32, i32) {
    (
        engine::effective_power(state, object),
        engine::effective_toughness(state, object),
    )
}

fn keyword(state: &GameState, object: ObjectId, keyword: Keywords) -> bool {
    engine::has_effective_keyword(state, object, keyword)
}

fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(
        !matches!(decision, Decision::Halted { .. }),
        "{decision:?}\nstack: {:#?}\npending triggers: {:#?}",
        state.stack,
        state.engine.pending_triggers
    );
    decision
}

fn act(state: &mut GameState, action: Action) {
    // The answer replies to the decision the driver issues for this world.
    let _ = engine::advance_until_decision(state);
    engine::step(state, action.clone()).unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

fn settle(state: &mut GameState) -> Option<Decision> {
    for _ in 0..200 {
        match next(state) {
            Decision::OrderTriggers { pending, .. } => {
                act(state, Action::OrderTriggers((0..pending.len()).collect()))
            }
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                return None
            }
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            other => return Some(other),
        }
    }
    panic!("did not settle");
}

fn settled(state: &mut GameState) {
    if let Some(other) = settle(state) {
        panic!("unexpected choice: {other:?}");
    }
}

fn has_subtype(state: &GameState, object: ObjectId, subtype: Subtype) -> bool {
    engine::effective_subtype_ids(state, object).contains(&subtype.stable_id())
}

fn choose_target(state: &mut GameState, target: Target) {
    match next(state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(
                legal_targets.contains(&target),
                "{target:?} not in {legal_targets:?}"
            );
            act(state, Action::ChooseTarget(target));
        }
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert!(
                legal_targets.contains(&target),
                "{target:?} not in {legal_targets:?}"
            );
            act(state, Action::ChooseEffectTarget(target));
        }
        other => panic!("expected targets, got {other:?}"),
    }
}

fn copy_option(state: &mut GameState, object: ObjectId, count: u16, option: u16) {
    let decision = settle(state).expect("as-enters copy");
    assert!(
        matches!(decision, Decision::ChooseEffectOption { source, option_count, .. }
        if source == object && option_count == count),
        "{decision:?}"
    );
    act(state, Action::ChooseEffectOption(option));
    settled(state);
}

#[test]
fn mockingbird_one_mana_filters_and_copiable_exceptions_survive_another_copy() {
    let mut state = plains();
    put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
    put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let bird = put(&mut state, P0, "Mockingbird", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    act(&mut state, Action::CastSpell(bird));

    let mut decline = state.clone();
    copy_option(&mut decline, bird, 2, 0);
    assert_eq!(engine::effective_name(&decline, bird), "Mockingbird");
    assert!(has_subtype(&decline, bird, Subtype::Bard));
    assert!(keyword(&decline, bird, Keywords::FLYING));
    assert_eq!(power_toughness(&decline, bird), (1, 1));

    copy_option(&mut state, bird, 2, 1);
    let image = put(&mut state, P0, "Phantasmal Image", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    act(&mut state, Action::CastSpell(image));
    // P0's Strix, then the Bird, then P1's Elves.
    copy_option(&mut state, image, 4, 2);
    for object in [bird, image] {
        assert_eq!(engine::effective_name(&state, object), "Llanowar Elves");
        assert!(has_subtype(&state, object, Subtype::Elf));
        assert!(has_subtype(&state, object, Subtype::Bird));
        assert!(!has_subtype(&state, object, Subtype::Bard));
        assert!(keyword(&state, object, Keywords::FLYING));
    }
    assert!(has_subtype(&state, image, Subtype::Illusion));
}

#[test]
fn mockingbird_counts_x_or_a_tax_and_triggers_the_copied_etb() {
    for tax in [false, true] {
        let mut state = plains();
        if tax {
            put(&mut state, P1, "Sphere of Resistance", Zone::Battlefield);
        }
        put(&mut state, P1, "Baleful Strix", Zone::Battlefield);
        let bird = put(&mut state, P0, "Mockingbird", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::U], 1);
        act(&mut state, Action::CastSpell(bird));
        if !tax {
            assert!(matches!(
                next(&mut state),
                Decision::ChooseEffectOption {
                    option_count: 2,
                    ..
                }
            ));
            act(&mut state, Action::ChooseEffectOption(1));
        }
        copy_option(&mut state, bird, 2, 1);
        assert_eq!(engine::effective_name(&state, bird), "Baleful Strix");
        assert!(keyword(&state, bird, Keywords::DEATHTOUCH));
        assert_eq!(state.players[0].hand.len(), 1);
    }
}

#[test]
fn mockingbird_reanimated_can_copy_only_a_zero_mana_creature() {
    let mut state = plains();
    put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let robot = token(&mut state, P1, "Robot Token");
    let bird = put(&mut state, P0, "Mockingbird", Zone::Graveyard);
    let spell = put(&mut state, P0, "Reanimate", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    act(&mut state, Action::CastSpell(spell));
    choose_target(&mut state, Target::Object(bird));
    match settle(&mut state).expect("noncast copy") {
        Decision::ChooseEffectOption {
            option_count: 2, ..
        } => act(&mut state, Action::ChooseEffectOption(1)),
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert_eq!(legal_targets, vec![Target::Object(robot)]);
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(robot)),
            );
        }
        other => panic!("{other:?}"),
    }
    settled(&mut state);
    assert_eq!(zone(&state, bird), Zone::Battlefield);
    assert_eq!(power_toughness(&state, bird), (2, 2));
    assert!(has_subtype(&state, bird, Subtype::Robot));
    assert!(has_subtype(&state, bird, Subtype::Bird));
    assert!(keyword(&state, bird, Keywords::FLYING));
    assert!(!state.objects.get(bird).v4.is_token);
}
