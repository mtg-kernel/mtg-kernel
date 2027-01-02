//! Land types apply before creatures lose abilities (613.1d, 613.1f).
use super::*;
use mtg_kernel::card_def::Subtype::{Dryad, Forest, Island, Mountain, Swamp};
use mtg_kernel::engine::UnsupportedMechanic;
use mtg_kernel::mana::ManaColor::{B, G, R, U, W};
use mtg_kernel::state::FaceDownV1;

const MAGUS: &str = "Magus of the Moon";
const HARBINGER: &str = "Harbinger of the Seas";
const BLOOD: &str = "Blood Moon";
const DRESS: &str = "Dress Down";
const TROPICAL: &str = "Tropical Island";
const PASSAGE: &str = "Multiversal Passage";
const SETTERS: [(&str, &str, Subtype, ManaColor); 2] = [
    (MAGUS, TROPICAL, Mountain, R),
    (HARBINGER, "Taiga", Island, U),
];

fn main_phase(player: PlayerId) -> GameState {
    let mut state = islands();
    state.active_player = player;
    state.priority_player = player;
    state
}

fn branches(state: &GameState) -> [GameState; 2] {
    let saved = serde_json::to_vec(state).unwrap();
    [state.clone(), serde_json::from_slice(&saved).unwrap()]
}

fn permanent(state: &mut GameState, name: &str) -> ObjectId {
    let player = state.active_player;
    let card = put(state, player, name, Zone::Hand);
    match name {
        MAGUS | BLOOD => pool(state, player, &[R], 2),
        HARBINGER => pool(state, player, &[U, U], 1),
        "Oko, Thief of Crowns" => pool(state, player, &[G, U], 1),
        _ => panic!("{name}"),
    }
    cast(state, card, &[]);
    settled(state);
    assert_eq!(zone(state, card), Zone::Battlefield);
    assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
    card
}

fn dress_down(state: &mut GameState) -> ObjectId {
    let player = state.active_player.opponent();
    let hand = state.players[player.index()].hand.len();
    let dress = put(state, player, DRESS, Zone::Hand);
    act(state, Action::Pass);
    pool(state, player, &[U], 1);
    cast(state, dress, &[]);
    settled(state);
    assert_eq!(zone(state, dress), Zone::Battlefield);
    assert_eq!(state.players[player.index()].hand.len(), hand + 1);
    dress
}

fn types(state: &GameState, land: ObjectId, expected: &[Subtype]) {
    let mut ids: Vec<_> = expected.iter().map(|t| t.stable_id()).collect();
    ids.sort_unstable();
    assert_eq!(engine::effective_subtype_ids(state, land), ids);
}

/// Compare the priority menu, the planner and actual taps from the same position.
fn check(state: &mut GameState, land: ObjectId, expected: &[Subtype], colors: &[ManaColor]) {
    types(state, land, expected);
    let Decision::CastSpellOrPass {
        player,
        mana_abilities,
        ..
    } = next(state)
    else {
        panic!("expected priority");
    };
    assert_eq!(player, state.objects.get(land).controller);
    assert_eq!(mana_abilities.contains(&land), !colors.is_empty());
    let planned = mtg_kernel::mana::gather_sources(player, state)
        .into_iter()
        .find(|source| source.id == land);
    if colors.is_empty() {
        assert!(planned.is_none());
        assert!(engine::step(&mut state.clone(), Action::ActivateManaAbility(land)).is_err());
    } else {
        let source = planned.expect("a planned tap");
        assert_eq!(source.yield_per_tap, 1);
        assert_eq!(source.choices.len(), colors.len());
        for &color in colors {
            assert!(source.choices.contains(&color));
            let mut tapped = state.clone();
            let action = if colors.len() == 1 {
                Action::ActivateManaAbility(land)
            } else {
                Action::ActivateManaAbilityChoice(land, color)
            };
            act(&mut tapped, action);
            assert!(tapped.objects.get(land).tapped);
            let mut pool = state.players[player.index()].mana_pool;
            pool[color.pool_index()] += 1;
            assert_eq!(tapped.players[player.index()].mana_pool, pool);
        }
    }
    for color in ManaColor::ALL {
        if !colors.contains(&color) {
            let action = Action::ActivateManaAbilityChoice(land, color);
            assert!(engine::step(&mut state.clone(), action).is_err());
        }
    }
}

#[test]
fn issue1451_dress_down_keeps_land_types_and_taps_in_either_order() {
    for player in [P0, P1] {
        for (setter, dual, kind, color) in SETTERS {
            for dress_first in [false, true] {
                let mut state = main_phase(player);
                let land = put(&mut state, player, dual, Zone::Battlefield);
                let basic = put(&mut state, player, "Forest", Zone::Battlefield);
                if dress_first {
                    dress_down(&mut state);
                }
                permanent(&mut state, setter);
                if !dress_first {
                    dress_down(&mut state);
                }
                for mut game in branches(&state) {
                    check(&mut game, land, &[kind], &[color]);
                    check(&mut game, basic, &[Forest], &[G]);
                }
            }
        }
    }
}

#[test]
fn issue1451_only_the_setters_departure_restores_the_dual() {
    for player in [P0, P1] {
        for (setter, dual, kind, color) in SETTERS {
            let mut state = main_phase(player);
            let land = put(&mut state, player, dual, Zone::Battlefield);
            let source = permanent(&mut state, setter);
            let dress = dress_down(&mut state);
            for mut game in branches(&state) {
                check(&mut game, land, &[kind], &[color]);
                let mut without_dress = game.clone();
                to_graveyard(&mut without_dress, dress);
                check(&mut without_dress, land, &[kind], &[color]);
                to_graveyard(&mut game, source);
                assert_eq!(zone(&game, dress), Zone::Battlefield);
                if setter == MAGUS {
                    check(&mut game, land, &[Forest, Island], &[G, U]);
                } else {
                    check(&mut game, land, &[Forest, Mountain], &[G, R]);
                }
            }
        }
    }
}

#[test]
fn issue1451_latest_setter_wins_until_it_leaves() {
    for player in [P0, P1] {
        let [magus, harbinger] = SETTERS;
        for (first, second) in [(magus, harbinger), (harbinger, magus)] {
            let (earlier, _, first_type, first_color) = first;
            let (later, _, last_type, last_color) = second;
            let mut state = main_phase(player);
            let land = put(&mut state, player, TROPICAL, Zone::Battlefield);
            permanent(&mut state, earlier);
            let later = permanent(&mut state, later);
            dress_down(&mut state);
            for mut game in branches(&state) {
                check(&mut game, land, &[last_type], &[last_color]);
                to_graveyard(&mut game, later);
                check(&mut game, land, &[first_type], &[first_color]);
            }
        }
    }
}

#[test]
fn issue1451_inactive_setter_records_do_not_set_types() {
    for player in [P0, P1] {
        for (setter, ..) in SETTERS {
            let mut state = main_phase(player);
            let land = put(&mut state, player, TROPICAL, Zone::Battlefield);
            let source = permanent(&mut state, setter);
            for game in branches(&state) {
                let mut down = game.clone();
                down.objects.get_mut(source).v4.face_down_v1 = Some(FaceDownV1 {
                    disguised: true,
                    lookers: 0,
                    hidden_by: None,
                    hidden_by_source: None,
                });
                types(&down, land, &[Forest, Island]);
                let mut back = game.clone();
                back.objects.get_mut(source).v4.face_index = 1;
                types(&back, land, &[Forest, Island]);
                let mut stale = game;
                stale.objects.get_mut(source).zone_change_count += 1;
                types(&stale, land, &[Forest, Island]);
            }
        }
    }
}

#[test]
fn issue1451_arbor_keeps_its_type_but_no_intrinsic_or_printed_mana() {
    for player in [P0, P1] {
        let [magus, harbinger] = SETTERS;
        for (setter, dual, kind, color) in [(BLOOD, TROPICAL, Mountain, R), magus, harbinger] {
            for dress_first in [true, false] {
                let mut state = main_phase(player);
                let arbor = put(&mut state, player, "Dryad Arbor", Zone::Battlefield);
                let dual = put(&mut state, player, dual, Zone::Battlefield);
                if dress_first {
                    dress_down(&mut state);
                }
                permanent(&mut state, setter);
                if !dress_first {
                    dress_down(&mut state);
                }
                for mut game in branches(&state) {
                    check(&mut game, arbor, &[kind, Dryad], &[]);
                    check(&mut game, dual, &[kind], &[color]);
                }
            }
        }
    }
}

#[test]
fn issue1451_arbor_keeps_a_later_independent_grant() {
    for player in [P0, P1] {
        for (setter, _, kind, _) in SETTERS {
            let mut state = main_phase(player);
            let arbor = put(&mut state, player, "Dryad Arbor", Zone::Battlefield);
            dress_down(&mut state);
            let growth = put(&mut state, player, "Abundant Growth", Zone::Hand);
            pool(&mut state, player, &[G], 0);
            cast(&mut state, growth, &[Target::Object(arbor)]);
            settled(&mut state);
            permanent(&mut state, setter);
            for mut game in branches(&state) {
                check(&mut game, arbor, &[kind, Dryad], &[W, U, B, R, G]);
                to_graveyard(&mut game, growth);
                check(&mut game, arbor, &[kind, Dryad], &[]);
            }
        }
    }
}

fn charm(state: &mut GameState, from: u16, to: u16) {
    let player = state.active_player;
    let spell = put(state, player, "Vision Charm", Zone::Hand);
    pool(state, player, &[U], 0);
    cast(state, spell, &[]);
    let mut choices = [from, to].into_iter();
    settle_with(state, |_, decision| match decision {
        Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(1),
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(choices.next().unwrap()),
        other => panic!("unexpected choice {other:?}"),
    });
    assert_eq!(choices.next(), None);
    assert_eq!(zone(state, spell), Zone::Graveyard);
}

#[test]
fn issue1451_charm_includes_the_set_type_but_no_later_arrivals() {
    for player in [P0, P1] {
        for (setter, dual, kind, color) in SETTERS {
            let mut state = main_phase(player);
            let land = put(&mut state, player, dual, Zone::Battlefield);
            let (basic, from) = if setter == MAGUS {
                ("Mountain", 3)
            } else {
                ("Island", 1)
            };
            let basic = put(&mut state, player, basic, Zone::Battlefield);
            let source = permanent(&mut state, setter);
            dress_down(&mut state);
            charm(&mut state, from, 2); // The set type becomes Swamp.
            for mut game in branches(&state) {
                check(&mut game, land, &[Swamp], &[B]);
                check(&mut game, basic, &[Swamp], &[B]);
                let late = put(&mut game, player, dual, Zone::Hand);
                act(&mut game, Action::PlayLand(late));
                check(&mut game, late, &[kind], &[color]);
                let mut removed = game.clone();
                to_graveyard(&mut removed, source);
                check(&mut removed, land, &[Swamp], &[B]);
                pass_until(&mut game, |s| s.active_player != player);
                types(&game, land, &[kind]);
                types(&game, basic, &[kind]);
            }
        }
    }
}

#[test]
fn issue1451_charm_excludes_the_displaced_printed_type_even_after_departure() {
    for player in [P0, P1] {
        for (setter, dual, kind, color) in SETTERS {
            let mut state = main_phase(player);
            let land = put(&mut state, player, dual, Zone::Battlefield);
            let (basic, from, printed, mana) = if setter == MAGUS {
                ("Island", 1, Island, U)
            } else {
                ("Mountain", 3, Mountain, R)
            };
            let basic = put(&mut state, player, basic, Zone::Battlefield);
            let source = permanent(&mut state, setter);
            dress_down(&mut state);
            charm(&mut state, from, 2);
            for mut game in branches(&state) {
                check(&mut game, land, &[kind], &[color]);
                check(&mut game, basic, &[Swamp], &[B]);
                to_graveyard(&mut game, source);
                check(&mut game, land, &[Forest, printed], &[G, mana]);
            }
        }
    }
}

#[test]
fn issue1451_a_later_setter_overrides_charm_only_while_present() {
    for player in [P0, P1] {
        for (setter, _, kind, color) in SETTERS {
            let mut state = main_phase(player);
            let (dual, basic, from, to, changed, mana) = if setter == MAGUS {
                ("Taiga", "Mountain", 3, 1, Island, U)
            } else {
                (TROPICAL, "Island", 1, 3, Mountain, R)
            };
            let land = put(&mut state, player, dual, Zone::Battlefield);
            let basic = put(&mut state, player, basic, Zone::Battlefield);
            dress_down(&mut state);
            charm(&mut state, from, to);
            let source = permanent(&mut state, setter);
            for mut game in branches(&state) {
                check(&mut game, land, &[kind], &[color]);
                check(&mut game, basic, &[changed], &[mana]);
                to_graveyard(&mut game, source);
                check(&mut game, land, &[changed], &[mana]);
            }
        }
    }
}

fn enters_without_choice(state: &GameState, name: &str, kind: Subtype, color: ManaColor) {
    for mut game in branches(state) {
        let player = game.active_player;
        let life = game.players[player.index()].life;
        let land = put(&mut game, player, name, Zone::Hand);
        act(&mut game, Action::PlayLand(land));
        assert!(matches!(next(&mut game), Decision::CastSpellOrPass { .. }));
        assert_eq!(zone(&game, land), Zone::Battlefield);
        assert!(!game.objects.get(land).tapped);
        assert_eq!(game.players[player.index()].life, life);
        for option in 0..2 {
            assert!(engine::step(&mut game.clone(), Action::ChooseEffectOption(option)).is_err());
        }
        check(&mut game, land, &[kind], &[color]);
    }
}

#[test]
fn issue1451_shock_and_passage_enter_without_questions_under_dress_down() {
    for player in [P0, P1] {
        for (setter, _, kind, color) in SETTERS {
            let mut state = main_phase(player);
            permanent(&mut state, setter);
            dress_down(&mut state);
            for name in ["Steam Vents", "Watery Grave", PASSAGE] {
                enters_without_choice(&state, name, kind, color);
            }
        }
    }
}

#[test]
fn issue1451_an_elk_magus_still_suppresses_the_shock_question() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let magus = permanent(&mut state, MAGUS);
        let oko = permanent(&mut state, "Oko, Thief of Crowns");
        activate(&mut state, oko, 1, &[Target::Object(magus)]);
        settled(&mut state);
        assert_eq!(loyalty(&state, oko), Some(5));
        types(&state, magus, &[Subtype::Elk]);
        enters_without_choice(&state, "Steam Vents", Mountain, R);
    }
}

/// Reproduce the old reader under Dress Down by temporarily hiding the one
/// setter record. Play to a real decision or resolution, then put back the
/// original link and timestamp before saving. Never edit a pending choice.
fn with_old_types(state: &mut GameState, play: impl FnOnce(&mut GameState)) {
    let eternal = state.eternal_v1.as_mut().unwrap();
    let moons = std::mem::take(&mut eternal.e9a.moons);
    let harbingers = std::mem::take(&mut eternal.e8a.harbingers);
    assert_eq!(moons.len() + harbingers.len(), 1);
    play(state);
    let eternal = state.eternal_v1.as_mut().unwrap();
    eternal.e9a.moons = moons;
    eternal.e8a.harbingers = harbingers;
}

#[test]
fn issue1451_an_old_charm_keeps_its_recorded_lands() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let land = put(&mut state, player, TROPICAL, Zone::Battlefield);
        let mountain = put(&mut state, player, "Mountain", Zone::Battlefield);
        permanent(&mut state, MAGUS);
        dress_down(&mut state);
        for (from, expected, color) in [(1, Swamp, B), (3, Mountain, R)] {
            let mut old = state.clone();
            with_old_types(&mut old, |s| charm(s, from, 2));
            for mut game in branches(&old) {
                check(&mut game, land, &[expected], &[color]);
                types(&game, mountain, &[if from == 3 { Swamp } else { Mountain }]);
            }
        }
    }
}

fn entry_choice(state: &mut GameState, land: ObjectId, count: u16) {
    assert_eq!(
        next(state),
        Decision::ChooseEffectOption {
            player: state.active_player,
            source: land,
            option_count: count,
        }
    );
}

#[test]
fn issue1451_pending_entry_answers_still_apply_once() {
    for player in [P0, P1] {
        for (setter, ..) in SETTERS {
            for name in ["Steam Vents", PASSAGE] {
                let mut state = main_phase(player);
                permanent(&mut state, setter);
                dress_down(&mut state);
                let land = put(&mut state, player, name, Zone::Hand);
                with_old_types(&mut state, |s| {
                    act(s, Action::PlayLand(land));
                    entry_choice(s, land, if name == PASSAGE { 5 } else { 2 });
                });
                for mut game in branches(&state) {
                    if name == PASSAGE {
                        entry_choice(&mut game, land, 5);
                        act(&mut game, Action::ChooseEffectOption(2));
                        types(&game, land, &[Swamp]);
                    }
                    entry_choice(&mut game, land, 2);
                    for pay in [false, true] {
                        let mut answer = game.clone();
                        act(&mut answer, Action::ChooseEffectOption(u16::from(pay)));
                        settled(&mut answer);
                        assert_eq!(answer.objects.get(land).tapped, !pay);
                        let life = answer.players[player.index()].life;
                        assert_eq!(life, if pay { 18 } else { 20 });
                        assert!(engine::step(&mut answer, Action::ChooseEffectOption(1)).is_err());
                    }
                }
            }
        }
    }
}

fn start_dismissal(state: &mut GameState, spell: ObjectId, dress: ObjectId) {
    cast(state, spell, &[]);
    match next(state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert_eq!(legal_targets, [Target::Object(dress)]);
        }
        other => panic!("expected Dismissal's target, got {other:?}"),
    }
}

fn finish_dismissal(state: &mut GameState, dress: ObjectId) {
    choose_target(state, Target::Object(dress));
    if matches!(next(state), Decision::ChooseTargets { .. }) {
        act(state, Action::FinishEffectSelection);
    }
    settled(state);
    assert_eq!(zone(state, dress), Zone::Hand);
}

#[test]
fn issue1451_pending_cast_cannot_spend_the_displaced_blue() {
    for player in [P0, P1] {
        for spare in [false, true] {
            let mut state = main_phase(player);
            let land = put(&mut state, player, TROPICAL, Zone::Battlefield);
            let island = spare.then(|| put(&mut state, player, "Island", Zone::Battlefield));
            permanent(&mut state, MAGUS);
            let dress = dress_down(&mut state);
            let spell = put(&mut state, player, "Kiora's Dismissal", Zone::Hand);
            with_old_types(&mut state, |s| start_dismissal(s, spell, dress));
            for mut game in branches(&state) {
                if let Some(island) = island {
                    finish_dismissal(&mut game, dress);
                    assert!(game.objects.get(island).tapped);
                    assert!(!game.objects.get(land).tapped);
                } else {
                    assert_eq!(
                        engine::advance_until_decision(&mut game),
                        Decision::Halted {
                            mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                            source: spell,
                        }
                    );
                    let answer = Action::ChooseTarget(Target::Object(dress));
                    assert!(engine::step(&mut game, answer).is_err());
                    assert!(game.objects == state.objects);
                    assert!(game.players == state.players);
                    assert!(game.stack == state.stack);
                    assert_eq!(
                        game.engine.event_history.len(),
                        state.engine.event_history.len()
                    );
                }
            }
        }
    }
}

#[test]
fn issue1451_pending_cast_can_spend_the_new_blue() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let taiga = put(&mut state, player, "Taiga", Zone::Battlefield);
        permanent(&mut state, HARBINGER);
        let dress = dress_down(&mut state);
        let spell = put(&mut state, player, "Kiora's Dismissal", Zone::Hand);
        start_dismissal(&mut state, spell, dress);
        for mut game in branches(&state) {
            finish_dismissal(&mut game, dress);
            assert!(game.objects.get(taiga).tapped);
            assert_eq!(game.players[player.index()].mana_pool, [0; 6]);
        }
    }
}
