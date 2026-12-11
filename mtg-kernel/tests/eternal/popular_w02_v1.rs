//! Engine-level tests for the December field extension, lane 02.
#![cfg(feature = "popular-202612-fixtures")]
use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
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
        0x5046_0000_0000 + 0x3263,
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

fn life(state: &GameState, player: PlayerId) -> i32 {
    state.players[player.index()].life
}

fn power_toughness(state: &GameState, object: ObjectId) -> (i32, i32) {
    (
        engine::effective_power(state, object),
        engine::effective_toughness(state, object),
    )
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

#[test]
fn persist_own_nonlegendary_enters_with_counter() {
    let mut st = plains();
    let spell = put(&mut st, P0, "Persist", Zone::Hand);
    put(&mut st, P0, "Ragavan, Nimble Pilferer", Zone::Graveyard);
    put(&mut st, P1, "Wild Mongrel", Zone::Graveyard);
    put(&mut st, P0, "Plains", Zone::Graveyard);
    let bear = put(&mut st, P0, "Wild Mongrel", Zone::Graveyard);
    pool(&mut st, P0, &[ManaColor::B], 1);
    act(&mut st, Action::CastSpell(spell));
    let Decision::ChooseTargets { legal_targets, .. } = next(&mut st) else {
        panic!("expected creature target")
    };
    assert_eq!(legal_targets, vec![Target::Object(bear)]);
    act(&mut st, Action::ChooseTarget(Target::Object(bear)));
    settled(&mut st);
    assert_eq!(zone(&st, bear), Zone::Battlefield);
    assert_eq!(st.objects.get(bear).counters.minus1_minus1, 1);
    assert_eq!(power_toughness(&st, bear), (1, 1));
    assert_eq!(life(&st, P0), 20);
}

#[test]
fn fiery_islet_pays_life_for_each_color_or_sacrifices_to_draw() {
    for color in [ManaColor::U, ManaColor::R] {
        let mut st = plains();
        let land = put(&mut st, P0, "Fiery Islet", Zone::Battlefield);
        act(&mut st, Action::ActivateManaAbilityChoice(land, color));
        assert_eq!(st.players[0].mana_pool[color.pool_index()], 1);
        assert_eq!(life(&st, P0), 19);
        assert!(st.objects.get(land).tapped);
    }
    let mut st = plains();
    let land = put(&mut st, P0, "Fiery Islet", Zone::Battlefield);
    pool(&mut st, P0, &[], 1);
    let before = st.players[0].hand.len();
    act(&mut st, Action::ActivateAbility(land, 0));
    // Advance through payment to the priority window before the draw resolves.
    assert!(matches!(next(&mut st), Decision::CastSpellOrPass { .. }));
    assert_eq!(st.stack.len(), 1);
    assert_eq!(zone(&st, land), Zone::Graveyard);
    assert_eq!(st.players[0].mana_pool[ManaColor::C.pool_index()], 0);
    assert_eq!(st.players[0].hand.len(), before);
    settled(&mut st);
    assert_eq!(st.players[0].hand.len(), before + 1);
    assert_eq!(life(&st, P0), 20);
}
fn delirium_graveyard(st: &mut GameState, four: bool) {
    for name in ["Wild Mongrel", "Plains", "Sol Ring"] {
        put(st, P0, name, Zone::Graveyard);
    }
    if four {
        put(st, P0, "Persist", Zone::Graveyard);
    }
}
#[test]
fn violent_urge_delirium_adds_double_strike_to_first_strike() {
    use mtg_kernel::card_def::Keywords;
    for four in [false, true] {
        let mut st = plains();
        delirium_graveyard(&mut st, four);
        let bear = put(&mut st, P1, "Wild Mongrel", Zone::Battlefield);
        let spell = put(&mut st, P0, "Violent Urge", Zone::Hand);
        pool(&mut st, P0, &[ManaColor::R], 0);
        act(&mut st, Action::CastSpell(spell));
        act(&mut st, Action::ChooseTarget(Target::Object(bear)));
        settled(&mut st);
        assert_eq!(power_toughness(&st, bear), (3, 2));
        assert!(engine::has_effective_keyword(
            &st,
            bear,
            Keywords::FIRST_STRIKE
        ));
        assert_eq!(
            engine::has_effective_keyword(&st, bear, Keywords::DOUBLE_STRIKE),
            four
        );
    }
}

#[test]
fn pest_control_destroys_both_sides_nonlands_through_one_or_cycles() {
    let mut st = plains();
    let victims = [
        put(&mut st, P0, "Sol Ring", Zone::Battlefield),
        put(&mut st, P1, "Jackal Pup", Zone::Battlefield),
        put(&mut st, P1, "Seal of Fire", Zone::Battlefield),
    ];
    let land = put(&mut st, P1, "Island", Zone::Battlefield);
    let large = put(&mut st, P0, "Wild Mongrel", Zone::Battlefield);
    let spell = put(&mut st, P0, "Pest Control", Zone::Hand);
    pool(&mut st, P0, &[ManaColor::W, ManaColor::B], 0);
    act(&mut st, Action::CastSpell(spell));
    settled(&mut st);
    for id in victims {
        assert_eq!(zone(&st, id), Zone::Graveyard);
    }
    for id in [land, large] {
        assert_eq!(zone(&st, id), Zone::Battlefield);
    }
    let mut st = plains();
    let survivor = put(&mut st, P1, "Jackal Pup", Zone::Battlefield);
    let card = put(&mut st, P0, "Pest Control", Zone::Hand);
    pool(&mut st, P0, &[], 2);
    act(&mut st, Action::ActivateAbility(card, 0));
    settled(&mut st);
    assert_eq!(zone(&st, card), Zone::Graveyard);
    assert_eq!(zone(&st, survivor), Zone::Battlefield);
    assert_eq!(st.players[0].hand.len(), 1);
}
