//! Native rules tests for the December 2026 extension, lane 09.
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
        0x5046_0000_0000 + 0x3261,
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

fn activatable(state: &mut GameState, source: ObjectId, index: u8) -> bool {
    priority(state).1.contains(&(source, index))
}

#[test]
fn okiba_gang_shinobi_enters_tapped_attacking_and_the_damaged_player_discards_two() {
    for short_hand in [false, true] {
        let mut state = plains();
        let attacker = put(&mut state, P0, "Ninja of the Deep Hours", Zone::Battlefield);
        let ninja = put(&mut state, P0, "Okiba-Gang Shinobi", Zone::Hand);
        let first = put(&mut state, P1, "Forest", Zone::Hand);
        let second = (!short_hand).then(|| put(&mut state, P1, "Swamp", Zone::Hand));
        let spare = (!short_hand).then(|| put(&mut state, P1, "Plains", Zone::Hand));
        pool(&mut state, P0, &[ManaColor::B], 3);
        assert!(!activatable(&mut state, ninja, 0));
        state.step = Step::DeclareBlockers;
        state.engine.combat.attackers_declared = true;
        state.engine.combat.blockers_declared = true;
        state.engine.combat.attackers = vec![attacker];
        state.objects.get_mut(attacker).tapped = true;
        assert!(activatable(&mut state, ninja, 0));
        act(&mut state, Action::ActivateAbility(ninja, 0));
        if let Decision::ChooseCostTargets { candidates, .. } = next(&mut state) {
            assert_eq!(candidates, vec![attacker]);
            act(&mut state, Action::ChooseCostTarget(attacker));
        }
        assert_eq!(zone(&state, attacker), Zone::Hand);
        assert_eq!(zone(&state, ninja), Zone::Hand);
        settled(&mut state);
        assert!(state.objects.get(ninja).tapped);
        assert_eq!(state.engine.combat.attackers, vec![ninja]);
        assert_eq!(state.players[0].mana_pool.iter().sum::<u8>(), 0);
        act(&mut state, Action::Pass);
        act(&mut state, Action::Pass);
        if let Some(second) = second {
            let Some(Decision::Discard {
                player,
                count,
                choices,
            }) = settle(&mut state)
            else {
                panic!("two-card discard");
            };
            assert_eq!((player, count, choices.len()), (P1, 2, 3));
            act(&mut state, Action::Discard(vec![first, second]));
            assert_eq!(zone(&state, second), Zone::Graveyard);
        }
        settled(&mut state);
        assert_eq!(state.players[1].life, 17);
        assert_eq!(zone(&state, first), Zone::Graveyard);
        assert_eq!(state.players[1].hand, spare.into_iter().collect::<Vec<_>>());
        assert_eq!(state.players[0].hand, vec![attacker]);
    }
}

fn cast(state: &mut GameState, spell: ObjectId) {
    assert!(priority(state).0.contains(&spell));
    act(state, Action::CastSpell(spell));
}

fn choose_target(state: &mut GameState, target: Target) {
    let Decision::ChooseTargets { legal_targets, .. } = next(state) else {
        panic!("target decision")
    };
    assert!(legal_targets.contains(&target));
    act(state, Action::ChooseTarget(target));
}

fn choose_option(state: &mut GameState, count: u16, option: u16) {
    assert!(
        matches!(settle(state), Some(Decision::ChooseEffectOption { player: P0, option_count, .. }) if option_count == count)
    );
    act(state, Action::ChooseEffectOption(option));
}

fn jolted(state: &mut GameState) {
    let spell = put(state, P0, "Jolted Awake", Zone::Hand);
    pool(state, P0, &[ManaColor::W], 0);
    cast(state, spell);
}

#[test]
fn jolted_awake_optional_target_is_only_an_artifact_or_creature_in_your_graveyard() {
    let mut state = plains();
    let artifact = put(&mut state, P0, "Tormod's Crypt", Zone::Graveyard);
    let creature = put(&mut state, P0, "Ninja of the Deep Hours", Zone::Graveyard);
    put(&mut state, P0, "Forest", Zone::Graveyard);
    put(&mut state, P0, "Counterspell", Zone::Graveyard);
    put(&mut state, P1, "Tormod's Crypt", Zone::Graveyard);
    jolted(&mut state);
    let Decision::ChooseTargets {
        can_finish: true,
        legal_targets,
        ..
    } = next(&mut state)
    else {
        panic!("optional target");
    };
    assert_eq!(legal_targets.len(), 2);
    for id in [artifact, creature] {
        assert!(legal_targets.contains(&Target::Object(id)));
    }
    act(&mut state, Action::FinishEffectSelection);
    settled(&mut state);
    assert_eq!(mtg_kernel::eternal_cards_v1::energy(&state, P0), 2);
    jolted(&mut state);
    choose_target(&mut state, Target::Object(creature));
    choose_option(&mut state, 2, 0);
    settled(&mut state);
    assert_eq!(mtg_kernel::eternal_cards_v1::energy(&state, P0), 0);
    assert_eq!(zone(&state, creature), Zone::Battlefield);
    assert!(!state.objects.get(creature).tapped);
}

#[test]
fn jolted_awake_can_decline_even_zero_and_cannot_pay_more_than_available() {
    for (name, answer, expected) in [
        ("Tormod's Crypt", Some(1), Zone::Graveyard),
        ("Tormod's Crypt", Some(0), Zone::Battlefield),
        ("Ninja of the Deep Hours", None, Zone::Graveyard),
    ] {
        let mut state = plains();
        let card = put(&mut state, P0, name, Zone::Graveyard);
        jolted(&mut state);
        choose_target(&mut state, Target::Object(card));
        if let Some(answer) = answer {
            choose_option(&mut state, 2, answer);
        }
        settled(&mut state);
        assert_eq!(zone(&state, card), expected);
        assert_eq!(mtg_kernel::eternal_cards_v1::energy(&state, P0), 2);
    }
}

#[test]
fn jolted_awake_losing_the_target_stops_the_energy_gain() {
    let mut state = plains();
    let crypt = put(&mut state, P0, "Tormod's Crypt", Zone::Battlefield);
    let card = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    jolted(&mut state);
    choose_target(&mut state, Target::Object(card));
    act(&mut state, Action::ActivateAbility(crypt, 0));
    choose_target(&mut state, Target::Player(P0));
    settled(&mut state);
    assert_eq!(zone(&state, card), Zone::Exile);
    assert_eq!(mtg_kernel::eternal_cards_v1::energy(&state, P0), 0);
}

#[test]
fn jolted_awake_cycles_for_two_without_gaining_energy() {
    let mut state = plains();
    let spell = put(&mut state, P0, "Jolted Awake", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    assert!(!activatable(&mut state, spell, 0));
    pool(&mut state, P0, &[], 1);
    act(&mut state, Action::ActivateAbility(spell, 0));
    next(&mut state);
    assert_eq!(zone(&state, spell), Zone::Graveyard);
    settled(&mut state);
    assert_eq!(state.players[0].hand.len(), 1);
    assert_eq!(state.players[0].library.len(), 19);
    assert_eq!(mtg_kernel::eternal_cards_v1::energy(&state, P0), 0);
}

#[test]
fn aviary_mechanic_offers_another_permanent_only_on_resolution_and_may_decline() {
    for accept in [true, false] {
        let mut state = plains();
        let land = put(&mut state, P0, "Forest", Zone::Battlefield);
        let enchantment = put(&mut state, P0, "Hopeless Nightmare", Zone::Battlefield);
        put(&mut state, P1, "Swamp", Zone::Battlefield);
        let mechanic = put(&mut state, P0, "Aviary Mechanic", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::W], 1);
        cast(&mut state, mechanic);
        let Some(Decision::ChooseEffectTargets {
            player: P0,
            legal_targets,
            can_finish: true,
            max_targets: 1,
            ..
        }) = settle(&mut state)
        else {
            panic!("optional resolution choice");
        };
        assert_eq!(
            legal_targets,
            vec![Target::Object(land), Target::Object(enchantment)]
        );
        act(
            &mut state,
            if accept {
                Action::ChooseEffectTarget(Target::Object(enchantment))
            } else {
                Action::FinishEffectSelection
            },
        );
        settled(&mut state);
        assert_eq!(zone(&state, mechanic), Zone::Battlefield);
        assert_eq!(
            zone(&state, enchantment),
            if accept {
                Zone::Hand
            } else {
                Zone::Battlefield
            }
        );
    }
}

#[test]
fn aviary_mechanic_is_not_a_candidate_itself_and_returns_a_borrowed_land_to_its_owner() {
    for borrowed in [false, true] {
        let mut state = plains();
        let mechanic = put(&mut state, P0, "Aviary Mechanic", Zone::Hand);
        let land = borrowed.then(|| {
            let id = put(&mut state, P0, "Island", Zone::Battlefield);
            state.objects.get_mut(id).owner = P1;
            id
        });
        pool(&mut state, P0, &[ManaColor::W], 1);
        cast(&mut state, mechanic);
        if let Some(id) = land {
            let Some(Decision::ChooseEffectTargets {
                legal_targets,
                can_finish: true,
                ..
            }) = settle(&mut state)
            else {
                panic!("borrowed land")
            };
            assert_eq!(legal_targets, vec![Target::Object(id)]);
            act(&mut state, Action::ChooseEffectTarget(Target::Object(id)));
        }
        settled(&mut state);
        assert_eq!(zone(&state, mechanic), Zone::Battlefield);
        assert_eq!(state.players[1].hand, land.into_iter().collect::<Vec<_>>());
    }
}

#[test]
fn hopeless_nightmare_opponent_discards_then_loses_two_even_if_empty() {
    for empty in [false, true] {
        let mut state = plains();
        let nightmare = put(&mut state, P0, "Hopeless Nightmare", Zone::Hand);
        let discarded = (!empty).then(|| {
            put(&mut state, P1, "Forest", Zone::Hand);
            put(&mut state, P1, "Swamp", Zone::Hand)
        });
        pool(&mut state, P0, &[ManaColor::B], 0);
        cast(&mut state, nightmare);
        if let Some(card) = discarded {
            assert!(matches!(
                settle(&mut state),
                Some(Decision::Discard {
                    player: P1,
                    count: 1,
                    ..
                })
            ));
            let mut missing = state.clone();
            missing.engine.pending_discard = None;
            assert!(mtg_kernel::effect::validate_pending_effect_choice(&missing).is_err());
            assert_eq!(state.players[1].life, 20);
            act(&mut state, Action::Discard(vec![card]));
            assert_eq!(zone(&state, card), Zone::Graveyard);
        }
        settled(&mut state);
        assert_eq!(state.players[1].life, 18);
        assert_eq!(state.players[0].life, 20);
        assert_eq!(zone(&state, nightmare), Zone::Battlefield);

        // Play through the separate death trigger with only one activation,
        // as in the G07/G08 public game. Restore the prompt and the answer.
        let first = state.players[0].library[0];
        let second = state.players[0].library[1];
        pool(&mut state, P0, &[ManaColor::B], 2);
        act(&mut state, Action::ActivateAbility(nightmare, 0));
        assert!(matches!(
            settle(&mut state),
            Some(Decision::ChooseEffectTargets {
                player: P0,
                max_targets: 2,
                ..
            })
        ));
        assert_eq!(zone(&state, nightmare), Zone::Graveyard);
        let mut restored: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        for game in [&mut state, &mut restored] {
            act(game, Action::ChooseEffectTarget(Target::Object(second)));
            act(game, Action::FinishEffectSelection);
        }
        restored = serde_json::from_slice(&serde_json::to_vec(&restored).unwrap()).unwrap();
        settled(&mut restored);
        settled(&mut state);
        assert_eq!(state.players[0].library[0], first);
        assert_eq!(state.players[0].library.last(), Some(&second));
        assert_eq!(restored.players, state.players);
    }
}

#[test]
fn hopeless_nightmare_sacrifices_on_resolution_only_once_and_scries_two() {
    let mut state = plains();
    let nightmare = put(&mut state, P0, "Hopeless Nightmare", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::B], 4);
    for _ in 0..2 {
        assert!(activatable(&mut state, nightmare, 0));
        act(&mut state, Action::ActivateAbility(nightmare, 0));
        next(&mut state);
        assert_eq!(zone(&state, nightmare), Zone::Battlefield);
    }
    let top = state.players[0].library[0];
    let second = state.players[0].library[1];
    let Some(Decision::ChooseEffectTargets {
        player: P0,
        max_targets: 2,
        legal_targets,
        ..
    }) = settle(&mut state)
    else {
        panic!("scry 2");
    };
    assert_eq!(zone(&state, nightmare), Zone::Graveyard);
    assert_eq!(
        legal_targets,
        vec![Target::Object(top), Target::Object(second)]
    );
    // The entry trigger on the same printing has a required discard.
    // Neither its program nor a missing answer may stand in for this scry.
    use mtg_kernel::effect::{validate_pending_effect_choice, EffectOp, PlayerRef};
    let mut missing = state.clone();
    missing.engine.pending_effect.as_mut().unwrap().choice = None;
    assert!(validate_pending_effect_choice(&missing).is_err());
    let mut altered = state.clone();
    let other = EffectOp::Scry {
        player: PlayerRef::Controller,
        count: 1,
    };
    altered.stack.last_mut().unwrap().inline_effect = Some(other.clone());
    altered
        .engine
        .pending_effect
        .as_mut()
        .unwrap()
        .resolving_item
        .inline_effect = Some(other);
    assert!(validate_pending_effect_choice(&altered).is_err());

    act(&mut state, Action::ChooseEffectTarget(Target::Object(top)));
    act(&mut state, Action::FinishEffectSelection);
    validate_pending_effect_choice(&state).unwrap();
    settled(&mut state);
    assert_eq!(state.players[0].library[0], second);
    assert_eq!(state.players[0].library.last(), Some(&top));
}

fn cast_ritual(state: &mut GameState) {
    let ritual = put(state, P0, "Culling Ritual", Zone::Hand);
    pool(state, P0, &[ManaColor::B, ManaColor::G], 2);
    cast(state, ritual);
}

#[test]
fn culling_ritual_destroys_small_nonlands_on_both_sides_and_offers_every_mana_split() {
    for green in 0..=3 {
        let mut state = plains();
        let artifact = put(&mut state, P0, "Tormod's Crypt", Zone::Battlefield);
        let creature = put(&mut state, P1, "Aviary Mechanic", Zone::Battlefield);
        let replacement = put(&mut state, P1, "Rest in Peace", Zone::Battlefield);
        let land = put(&mut state, P1, "Dryad Arbor", Zone::Battlefield);
        let large = put(&mut state, P1, "Crypt Rats", Zone::Battlefield);
        cast_ritual(&mut state);
        choose_option(&mut state, 4, green);
        settled(&mut state);
        for id in [artifact, creature, replacement] {
            assert_eq!(zone(&state, id), Zone::Exile);
        }
        for id in [land, large] {
            assert_eq!(zone(&state, id), Zone::Battlefield);
        }
        let pool = state.players[0].mana_pool;
        assert_eq!(u16::from(pool[ManaColor::G.pool_index()]), green);
        assert_eq!(u16::from(pool[ManaColor::B.pool_index()]), 3 - green);
    }
}

#[test]
fn culling_ritual_gives_nothing_for_regeneration_or_indestructible() {
    let mut state = plains();
    let safe = put(&mut state, P0, "Aviary Mechanic", Zone::Battlefield);
    let regenerating = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let spell = put(&mut state, P0, "Tamiyo's Safekeeping", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, spell);
    choose_target(&mut state, Target::Object(safe));
    settled(&mut state);
    mtg_kernel::eternal_vintage_e7b_v1::statics::add_regeneration_shield(&mut state, regenerating);
    cast_ritual(&mut state);
    settled(&mut state);
    assert_eq!(state.players[0].mana_pool, [0; 6]);
    assert_eq!(zone(&state, safe), Zone::Battlefield);
    assert_eq!(zone(&state, regenerating), Zone::Battlefield);
    assert!(state.objects.get(regenerating).tapped);
}

#[test]
fn extinction_event_chooses_on_resolution_and_zero_is_even() {
    for odd in [true, false] {
        let mut state = plains();
        let zero = put(&mut state, P1, "Dryad Arbor", Zone::Battlefield);
        let one = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let two = put(&mut state, P0, "Aviary Mechanic", Zone::Battlefield);
        let three = put(&mut state, P1, "Crypt Rats", Zone::Battlefield);
        let noncreature = put(&mut state, P1, "Tormod's Crypt", Zone::Battlefield);
        let spell = put(&mut state, P0, "Extinction Event", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::B], 3);
        cast(&mut state, spell);
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        choose_option(&mut state, 2, if odd { 0 } else { 1 });
        settled(&mut state);
        for (id, is_odd) in [(zero, false), (one, true), (two, false), (three, true)] {
            assert_eq!(
                zone(&state, id),
                if is_odd == odd {
                    Zone::Exile
                } else {
                    Zone::Battlefield
                }
            );
        }
        assert_eq!(zone(&state, noncreature), Zone::Battlefield);
    }
}

fn cast_ashiok(state: &mut GameState, controller: PlayerId, colors: [ManaColor; 2]) -> ObjectId {
    state.active_player = controller;
    state.priority_player = controller;
    let ashiok = put(state, controller, "Ashiok, Dream Render", Zone::Hand);
    pool(state, controller, &colors, 1);
    cast(state, ashiok);
    settled(state);
    assert_eq!(mtg_kernel::planeswalker_v1::loyalty(state, ashiok), Some(5));
    ashiok
}

fn opposing_ashiok(state: &mut GameState) -> ObjectId {
    let walker = cast_ashiok(state, P1, [ManaColor::U, ManaColor::B]);
    state.active_player = P0;
    state.priority_player = P0;
    walker
}

#[test]
fn ashiok_targets_either_player_then_exiles_only_the_opponents_graveyard() {
    for (target, color) in [(P0, ManaColor::U), (P1, ManaColor::B)] {
        let mut state = plains();
        let walker = cast_ashiok(&mut state, P0, [color; 2]);
        let mine = put(&mut state, P0, "Swamp", Zone::Graveyard);
        let theirs = put(&mut state, P1, "Forest", Zone::Graveyard);
        let milled = state.players[target.index()].library[..4].to_vec();
        assert!(activatable(&mut state, walker, 0));
        act(&mut state, Action::ActivateAbility(walker, 0));
        choose_target(&mut state, Target::Player(target));
        next(&mut state);
        assert_eq!(
            mtg_kernel::planeswalker_v1::loyalty(&state, walker),
            Some(4)
        );
        while let Some(decision) = settle(&mut state) {
            let Decision::ChooseEffectTargets {
                player,
                legal_targets,
                ..
            } = decision
            else {
                panic!("expected mill order")
            };
            assert_eq!(player, target);
            act(&mut state, Action::ChooseEffectTarget(legal_targets[0]));
        }
        assert_eq!(state.players[target.index()].library.len(), 16);
        assert_eq!(zone(&state, mine), Zone::Graveyard);
        assert_eq!(zone(&state, theirs), Zone::Exile);
        for id in milled {
            assert_eq!(
                zone(&state, id),
                if target == P0 {
                    Zone::Graveyard
                } else {
                    Zone::Exile
                }
            );
        }
        assert!(!activatable(&mut state, walker, 0));
    }
}

#[test]
fn ashiok_prevents_self_search_but_only_mandatory_searches_still_shuffle() {
    let mut state = plains();
    opposing_ashiok(&mut state);
    let original = state.players[0].library.clone();
    let mystic = put(&mut state, P0, "Stoneforge Mystic", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, mystic);
    settled(&mut state);
    assert_eq!(state.players[0].library, original);
    let tutor = put(&mut state, P0, "Demonic Tutor", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    cast(&mut state, tutor);
    settled(&mut state);
    assert_ne!(state.players[0].library, original);
    assert_eq!(state.players[0].library.len(), 20);
    assert!(state.players[0].hand.is_empty());
    let life_tutor = put(&mut state, P0, "Vampiric Tutor", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    cast(&mut state, life_tutor);
    settled(&mut state);
    assert_eq!(state.players[0].life, 18);
    assert_eq!(state.players[0].library.len(), 20);
}

#[test]
fn ashiok_allows_the_opponent_to_search_when_its_controller_casts_path_to_exile() {
    let mut state = plains();
    cast_ashiok(&mut state, P0, [ManaColor::U, ManaColor::B]);
    let victim = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let path = put(&mut state, P0, "Path to Exile", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 0);
    cast(&mut state, path);
    choose_target(&mut state, Target::Object(victim));
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectOption { player: P1, .. })
    ));
    act(&mut state, Action::ChooseEffectOption(1));
    let Some(Decision::ChooseEffectTargets {
        player: P1,
        legal_targets,
        ..
    }) = settle(&mut state)
    else {
        panic!("basic land")
    };
    let chosen = legal_targets[0];
    act(&mut state, Action::ChooseEffectTarget(chosen));
    settled(&mut state);
    assert_eq!(zone(&state, victim), Zone::Exile);
    assert_eq!(state.players[1].library.len(), 19);
    assert_eq!(state.players[1].battlefield.len(), 1);
    assert!(state.objects.get(state.players[1].battlefield[0]).tapped);
}

#[test]
fn ashiok_stops_wishclaw_search_but_the_artifact_still_changes_hands() {
    let mut state = plains();
    opposing_ashiok(&mut state);
    let talisman = put(&mut state, P0, "Wishclaw Talisman", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    cast(&mut state, talisman);
    settled(&mut state);
    pool(&mut state, P0, &[], 1);
    act(&mut state, Action::ActivateAbility(talisman, 0));
    settled(&mut state);
    assert!(state.players[0].hand.is_empty());
    assert_eq!(state.players[0].library.len(), 20);
    assert_eq!(state.objects.get(talisman).controller, P1);
}

#[test]
fn ashiok_allows_doomsday_to_choose_from_the_graveyard_only() {
    let mut state = plains();
    opposing_ashiok(&mut state);
    let card = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    let doomsday = put(&mut state, P0, "Doomsday", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B; 3], 0);
    cast(&mut state, doomsday);
    settled(&mut state);
    assert_eq!(state.players[0].library, vec![card]);
    assert_eq!(state.players[0].life, 10);
    assert_eq!(state.exile.len(), 20);
}

#[test]
fn ashiok_excludes_only_the_casters_own_library_from_surgical_extraction() {
    for owner in [P0, P1] {
        let mut state = game(&["Island", "Llanowar Elves", "Island"]);
        opposing_ashiok(&mut state);
        let target = put(&mut state, owner, "Llanowar Elves", Zone::Graveyard);
        let in_hand = put(&mut state, owner, "Llanowar Elves", Zone::Hand);
        let in_library = state.players[owner.index()].library[1];
        let spell = put(&mut state, P0, "Surgical Extraction", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::B], 0);
        cast(&mut state, spell);
        choose_target(&mut state, Target::Object(target));
        let Some(Decision::ChooseEffectTargets { legal_targets, .. }) = settle(&mut state) else {
            panic!("matching cards")
        };
        assert!(legal_targets.contains(&Target::Object(target)));
        assert!(legal_targets.contains(&Target::Object(in_hand)));
        assert_eq!(
            legal_targets.contains(&Target::Object(in_library)),
            owner != P0
        );
        let look = mtg_kernel::eternal_sideboard_s1a_v1::surgical_search_look_v1(&state, P0)
            .unwrap()
            .unwrap();
        assert_eq!(look.library_printings.is_empty(), owner == P0);
        act(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(target)),
        );
        act(&mut state, Action::FinishEffectSelection);
        settled(&mut state);
        assert_eq!(zone(&state, target), Zone::Exile);
        assert_eq!(zone(&state, in_library), Zone::Library);
    }
}

#[test]
fn ashiok_blocks_nissas_search_but_keeps_the_emblem_and_shuffle() {
    let mut state = game(&["Forest"; 20]);
    opposing_ashiok(&mut state);
    let nissa = put(&mut state, P0, "Nissa, Who Shakes the World", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G; 2], 3);
    cast(&mut state, nissa);
    settled(&mut state);
    mtg_kernel::planeswalker_v1::change_loyalty(&mut state, nissa, 3);
    let own_land = put(&mut state, P0, "Island", Zone::Battlefield);
    let other_land = put(&mut state, P1, "Forest", Zone::Battlefield);
    put(&mut state, P1, "Wan Shi Tong, Librarian", Zone::Battlefield);
    let before = state.players[0].library.clone();
    act(&mut state, Action::ActivateAbility(nissa, 1));
    settled(&mut state);
    assert_eq!(zone(&state, nissa), Zone::Graveyard);
    assert_ne!(state.players[0].library, before);
    assert_eq!(state.players[0].library.len(), 20);
    assert_eq!(state.players[1].library.len(), 20, "no search trigger");
    for (id, indestructible) in [(own_land, true), (other_land, false)] {
        assert_eq!(
            engine::has_effective_keyword(
                &state,
                id,
                mtg_kernel::card_def::Keywords::INDESTRUCTIBLE
            ),
            indestructible
        );
    }
}
