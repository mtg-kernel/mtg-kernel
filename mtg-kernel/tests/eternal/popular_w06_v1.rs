//! December Standard spell coverage.
#![cfg(feature = "popular-202612-fixtures")]
use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor::{self, *};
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

fn priority(state: &mut GameState) -> (Vec<ObjectId>, Vec<(ObjectId, u8)>) {
    match next(state) {
        Decision::CastSpellOrPass {
            castable_spells,
            activatable_abilities,
            ..
        } => (castable_spells, activatable_abilities),
        other => panic!("expected priority, got {other:?}"),
    }
}

fn castable(state: &mut GameState, spell: ObjectId) -> bool {
    priority(state).0.contains(&spell)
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

fn cast(state: &mut GameState, spell: ObjectId, targets: &[Target]) {
    assert!(
        castable(state, spell),
        "{} not castable",
        state.objects.get(spell).name
    );
    act(state, Action::CastSpell(spell));
    for target in targets {
        choose_target(state, *target);
    }
}

#[test]
fn day_of_judgment_allows_regeneration_and_destroys_on_both_sides() {
    let mut s = plains();
    let ours = put(&mut s, P0, "Llanowar Elves", Zone::Battlefield);
    let theirs = put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
    let saved = put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
    mtg_kernel::eternal_vintage_e7b_v1::statics::add_regeneration_shield(&mut s, saved);
    let land = put(&mut s, P0, "Island", Zone::Battlefield);
    let spell = put(&mut s, P0, "Day of Judgment", Zone::Hand);
    pool(&mut s, P0, &[W, W], 2);
    cast(&mut s, spell, &[]);
    settled(&mut s);
    assert_eq!(zone(&s, ours), Zone::Graveyard);
    assert_eq!(zone(&s, theirs), Zone::Graveyard);
    assert_eq!(zone(&s, saved), Zone::Battlefield);
    assert!(s.objects.get(saved).tapped);
    assert_eq!(zone(&s, land), Zone::Battlefield);
}

#[test]
fn lightning_helix_gain_is_independent_of_damage_and_requires_legal_target() {
    for fizzle in [false, true] {
        let mut s = plains();
        let unicorn = put(&mut s, P1, "Benevolent Unicorn", Zone::Battlefield);
        let spell = put(&mut s, P0, "Lightning Helix", Zone::Hand);
        pool(&mut s, P0, &[R, W], 0);
        let target = if fizzle {
            Target::Object(unicorn)
        } else {
            Target::Player(P1)
        };
        cast(&mut s, spell, &[target]);
        if fizzle {
            let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
            pool(&mut s, P0, &[R], 0);
            cast(&mut s, bolt, &[target]);
        }
        settled(&mut s);
        assert_eq!(life(&s, P0), if fizzle { 20 } else { 23 });
        assert_eq!(life(&s, P1), if fizzle { 20 } else { 18 });
    }
}

#[test]
fn inevitable_defeat_cannot_be_countered_and_drains_the_previous_controller() {
    for controller in [P0, P1] {
        let mut s = plains();
        let victim = put(&mut s, controller, "Llanowar Elves", Zone::Battlefield);
        s.objects.get_mut(victim).owner = controller.opponent();
        put(&mut s, P1, "Island", Zone::Battlefield);
        let spell = put(&mut s, P0, "Inevitable Defeat", Zone::Hand);
        let counter = put(&mut s, P0, "Counterspell", Zone::Hand);
        pool(&mut s, P0, &[R, W, B], 1);
        act(&mut s, Action::CastSpell(spell));
        assert!(
            matches!(next(&mut s),Decision::ChooseTargets{legal_targets,..} if legal_targets == [Target::Object(victim)])
        );
        act(&mut s, Action::ChooseTarget(Target::Object(victim)));
        pool(&mut s, P0, &[U, U], 0);
        cast(&mut s, counter, &[Target::Object(spell)]);
        settled(&mut s);
        assert_eq!(zone(&s, victim), Zone::Exile);
        assert_eq!(
            (life(&s, P0), life(&s, P1)),
            if controller == P0 { (20, 20) } else { (23, 17) }
        );
    }
}
