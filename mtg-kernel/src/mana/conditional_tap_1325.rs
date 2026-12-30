use super::{can_pay_spell, ManaColor};
use crate::card_def::CARD_DEFS;
use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
use crate::ids::{ObjectId, PlayerId};
use crate::policy_observation_v6::tests::{put, ready_state_for};
use crate::state::{GameState, Zone};

const PORTAL: &str = "Portal to Phyrexia";
const COLOSSUS: &str = "Blightsteel Colossus";
const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];

fn board(actor: PlayerId, color: ManaColor, count: usize) -> (GameState, ObjectId) {
    let (land, permanent) = match color {
        ManaColor::U => ("Tolarian Academy", "Myr Enforcer"),
        ManaColor::W => ("Serra's Sanctum", "Mirri's Guile"),
        _ => unreachable!(),
    };
    let mut state = ready_state_for(actor);
    let source = put(&mut state, actor, land, Zone::Battlefield);
    for _ in 0..count {
        put(&mut state, actor, permanent, Zone::Battlefield);
    }
    put(&mut state, actor.opponent(), permanent, Zone::Battlefield);
    (state, source)
}

fn cast(state: &mut GameState, spell: ObjectId) {
    issue_and_step_for_test(state, Action::CastSpell(spell)).unwrap();
    let decision = advance_until_decision(state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{decision:?}"
    );
    assert_eq!(state.objects.get(spell).zone, Zone::Stack);
}

fn compare_payments(color: ManaColor) {
    for actor in SEATS {
        for (count, name) in [(8, PORTAL), (9, PORTAL), (12, COLOSSUS), (12, PORTAL)] {
            let (mut state, land) = board(actor, color, count);
            let spell = put(&mut state, actor, name, Zone::Hand);
            let cost = &CARD_DEFS[usize::from(state.objects.get(spell).card_def)].cost;
            if count == 8 {
                // Control: eight alone cannot cast the nine-mana Portal.
                assert!(issue_and_step_for_test(&mut state, Action::CastSpell(spell)).is_err());
                put(&mut state, actor, "Mountain", Zone::Battlefield);
            }
            let mut chosen = state.clone();
            issue_and_step_for_test(&mut chosen, Action::ActivateManaAbility(land)).unwrap();
            assert!(chosen.objects.get(land).tapped);
            let mut pool = [0; 6];
            pool[color.pool_index()] = count as u8;
            assert_eq!(chosen.players[actor.index()].mana_pool, pool);
            let mut restored: GameState =
                serde_json::from_slice(&serde_json::to_vec(&chosen).unwrap()).unwrap();
            assert_eq!(restored.players[actor.index()].mana_pool, pool);
            cast(&mut restored, spell);

            let plan = can_pay_spell(cost, 0, actor, &state, name == COLOSSUS).unwrap();
            assert!(plan.taps.contains(&(land, color)));
            assert_eq!(
                plan.tap_amount(land) + plan.surplus[color.pool_index()],
                count as u8
            );
            assert_eq!(plan.spent_from_taps(), usize::from(cost.generic));
            cast(&mut state, spell);
            assert!(state.objects.get(land).tapped);
            assert_eq!(state.players[actor.index()].mana_pool, plan.surplus);
            assert_eq!(restored.players[actor.index()].mana_pool, plan.surplus);
        }
    }
}

#[test]
fn academy_both_seats() {
    compare_payments(ManaColor::U);
}

#[test]
fn sanctum_both_seats() {
    compare_payments(ManaColor::W);
}

#[test]
fn academy_and_three_mountains_pay_twelve() {
    for actor in SEATS {
        let (mut state, land) = board(actor, ManaColor::U, 9);
        let mountains = [(); 3].map(|()| put(&mut state, actor, "Mountain", Zone::Battlefield));
        let spell = put(&mut state, actor, COLOSSUS, Zone::Hand);
        let mut chosen = state.clone();
        issue_and_step_for_test(&mut chosen, Action::ActivateManaAbility(land)).unwrap();
        cast(&mut chosen, spell);
        cast(&mut state, spell);
        for paid in [&chosen, &state] {
            assert!(paid.objects.get(land).tapped);
            assert!(mountains.iter().all(|&id| paid.objects.get(id).tapped));
            assert_eq!(paid.players[actor.index()].mana_pool, [0; 6]);
        }
    }
}

#[test]
fn academy_credits_the_rest_after_a_blue_pip() {
    let actor = PlayerId::P0;
    let (mut state, land) = board(actor, ManaColor::U, 12);
    let spell = put(&mut state, actor, "Time Walk", Zone::Hand);
    let cost = &CARD_DEFS[usize::from(state.objects.get(spell).card_def)].cost;
    let plan = can_pay_spell(cost, 0, actor, &state, false).unwrap();
    assert_eq!(plan.taps, [(land, ManaColor::U)]);
    assert_eq!(plan.tap_amount(land), 1);
    assert_eq!(plan.surplus[ManaColor::U.pool_index()], 11);
    assert_eq!(plan.pool_used[ManaColor::U.pool_index()], 1);
    cast(&mut state, spell);
    assert_eq!(state.players[0].mana_pool[ManaColor::U.pool_index()], 10);
}

#[test]
fn byte_limit_and_one_above() {
    let actor = PlayerId::P0;
    for color in [ManaColor::U, ManaColor::W] {
        for count in [255, 256] {
            let (mut state, land) = board(actor, color, count);
            let spell = put(&mut state, actor, PORTAL, Zone::Hand);
            let mut chosen = state.clone();
            issue_and_step_for_test(&mut chosen, Action::ActivateManaAbility(land)).unwrap();
            assert_eq!(chosen.players[0].mana_pool[color.pool_index()], u8::MAX);
            let mut empty = state.clone();
            cast(&mut empty, spell);
            assert_eq!(empty.players[0].mana_pool[color.pool_index()], u8::MAX - 9);

            // A payment may spend floating mana before crediting the tap.
            state.players[0].mana_pool[color.pool_index()] = 1;
            cast(&mut state, spell);
            assert!(state.objects.get(land).tapped);
            assert_eq!(state.players[0].mana_pool[color.pool_index()], u8::MAX - 8);
        }
    }
}

fn workshop(actor: PlayerId, artifacts: usize) -> (GameState, ObjectId) {
    let mut state = ready_state_for(actor);
    let land = put(&mut state, actor, "Urza's Workshop", Zone::Battlefield);
    for _ in 0..8 {
        let tower = put(&mut state, actor, "Urza's Tower", Zone::Battlefield);
        state.objects.get_mut(tower).tapped = true;
    }
    for _ in 0..artifacts {
        put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    }
    (state, land)
}

#[test]
fn contamination_checks_the_replaced_output() {
    for actor in SEATS {
        for ((mut state, land), amount) in [
            (board(actor, ManaColor::U, 9), 1_u8),
            (board(actor, ManaColor::W, 9), 1),
            (workshop(actor, 3), 1),
            (board(actor, ManaColor::U, 0), 0),
        ] {
            put(
                &mut state,
                actor.opponent(),
                "Contamination",
                Zone::Battlefield,
            );
            let sources = super::gather_sources(actor, &state);
            let mut pool = [u8::MAX; 6];
            assert_eq!(sources.len(), usize::from(amount));
            if amount == 1 {
                assert_eq!(sources[0].id, land);
                assert_eq!(sources[0].choices, [ManaColor::B]);
                assert_eq!(sources[0].yield_per_tap, 1);
            }
            pool[ManaColor::B.pool_index()] -= amount;
            state.players[actor.index()].mana_pool = pool;
            issue_and_step_for_test(&mut state, Action::ActivateManaAbility(land)).unwrap();
            assert!(state.objects.get(land).tapped);
            assert!(state.engine.halted.is_none());
            assert_eq!(state.players[actor.index()].mana_pool, [u8::MAX; 6]);
        }
    }
}

#[test]
fn sphere_checks_colorless_room_for_academy_and_sanctum() {
    for actor in SEATS {
        for color in [ManaColor::U, ManaColor::W] {
            let (mut state, land) = board(actor, color, 9);
            put(
                &mut state,
                actor.opponent(),
                "Damping Sphere",
                Zone::Battlefield,
            );
            let sources = super::gather_sources(actor, &state);
            assert_eq!(sources.len(), 1);
            assert_eq!(sources[0].id, land);
            assert_eq!(sources[0].choices, [ManaColor::C]);
            assert_eq!(sources[0].yield_per_tap, 1);

            let mut full = state.clone();
            full.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 255;
            assert_tap_refused(&mut full, land);

            state.players[actor.index()].mana_pool = [255, 255, 255, 255, 255, 254];
            issue_and_step_for_test(&mut state, Action::ActivateManaAbility(land)).unwrap();
            assert!(state.objects.get(land).tapped);
            assert!(state.engine.halted.is_none());
            assert_eq!(state.players[actor.index()].mana_pool, [255; 6]);
        }
    }
}

#[test]
fn workshop_counts_nine_urzas_lands_only_with_metalcraft() {
    for actor in SEATS {
        for (artifacts, name, amount) in [(2, "Sol Ring", 1), (3, PORTAL, 9)] {
            let (mut state, land) = workshop(actor, artifacts);
            let spell = put(&mut state, actor, name, Zone::Hand);
            let mut chosen = state.clone();
            issue_and_step_for_test(&mut chosen, Action::ActivateManaAbility(land)).unwrap();
            assert_eq!(
                chosen.players[actor.index()].mana_pool,
                [0, 0, 0, 0, 0, amount]
            );
            cast(&mut state, spell);
            assert!(state.objects.get(land).tapped);
            assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
        }
    }
}

#[test]
fn tron_keeps_its_printed_yields() {
    let actor = PlayerId::P0;
    let pieces = [
        ("Urza's Tower", 3),
        ("Urza's Mine", 2),
        ("Urza's Power Plant", 2),
    ];
    for (name, assembled) in pieces {
        for complete in [false, true] {
            let mut state = ready_state_for(actor);
            let land = put(&mut state, actor, name, Zone::Battlefield);
            if complete {
                for (other, _) in pieces {
                    if other != name {
                        let id = put(&mut state, actor, other, Zone::Battlefield);
                        state.objects.get_mut(id).tapped = true;
                    }
                }
            }
            let amount = if complete { assembled } else { 1 };
            let sources = super::gather_sources(actor, &state);
            assert_eq!(sources.len(), 1);
            assert_eq!(sources[0].yield_per_tap, amount);
            state.players[0].mana_pool[ManaColor::C.pool_index()] = u8::MAX - amount;
            issue_and_step_for_test(&mut state, Action::ActivateManaAbility(land)).unwrap();
            assert_eq!(
                state.players[0].mana_pool[ManaColor::C.pool_index()],
                u8::MAX
            );
        }
    }
}

fn check_colorless_capacity(state: &GameState, actor: PlayerId, source: ObjectId, amount: u8) {
    let slot = ManaColor::C.pool_index();
    let mut fits = state.clone();
    fits.players[actor.index()].mana_pool[slot] = u8::MAX - amount;
    issue_and_step_for_test(&mut fits, Action::ActivateManaAbility(source)).unwrap();
    assert!(fits.objects.get(source).tapped);
    assert!(fits.engine.halted.is_none());
    assert_eq!(fits.players[actor.index()].mana_pool[slot], u8::MAX);

    let mut full = state.clone();
    full.players[actor.index()].mana_pool[slot] = u8::MAX - amount + 1;
    assert_tap_refused(&mut full, source);
}

#[test]
fn fixed_taps_require_room_for_the_whole_yield() {
    for actor in SEATS {
        for (name, amount) in [("Sol Ring", 2), ("Mana Vault", 3)] {
            let mut state = ready_state_for(actor);
            let rock = put(&mut state, actor, name, Zone::Battlefield);
            check_colorless_capacity(&state, actor, rock, amount);
        }
    }
}

#[test]
fn assembled_tower_checks_room_after_contamination() {
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        let tower = put(&mut state, actor, "Urza's Tower", Zone::Battlefield);
        for name in ["Urza's Mine", "Urza's Power Plant"] {
            let land = put(&mut state, actor, name, Zone::Battlefield);
            state.objects.get_mut(land).tapped = true;
        }
        check_colorless_capacity(&state, actor, tower, 3);

        put(
            &mut state,
            actor.opponent(),
            "Contamination",
            Zone::Battlefield,
        );
        state.players[actor.index()].mana_pool = [0, 0, 254, 0, 0, 255];
        issue_and_step_for_test(&mut state, Action::ActivateManaAbility(tower)).unwrap();
        assert!(state.objects.get(tower).tapped);
        assert!(state.engine.halted.is_none());
        assert_eq!(
            state.players[actor.index()].mana_pool,
            [0, 0, 255, 0, 0, 255]
        );
    }
}

#[test]
fn academy_surplus_retry_keeps_the_first_island() {
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        let first = put(&mut state, actor, "Island", Zone::Battlefield);
        let academy = put(&mut state, actor, "Tolarian Academy", Zone::Battlefield);
        for _ in 0..9 {
            put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        }
        let second = put(&mut state, actor, "Island", Zone::Battlefield);
        state.players[actor.index()].mana_pool[ManaColor::U.pool_index()] = 254;
        let sources = super::gather_sources(actor, &state);
        assert_eq!(sources[1].id, academy);
        // Reserve the floating blue so the solver must tap two sources.
        let plan = super::solve_in_state(
            &[],
            2,
            &super::FloatingPool::ordinary([0; 6]),
            &sources,
            &state,
            actor,
            super::TapPayment::Other,
        )
        .unwrap();
        assert_eq!(plan.taps, [(first, ManaColor::U), (second, ManaColor::U)]);
        assert_eq!(plan.surplus, [0; 6]);
    }
}

#[test]
fn occupied_pool_reserves_room_before_tapping() {
    for color in [ManaColor::U, ManaColor::W] {
        let (mut state, land) = board(PlayerId::P0, color, 12);
        let slot = color.pool_index();
        state.players[0].mana_pool[slot] = 243;
        let mut fits = state.clone();
        issue_and_step_for_test(&mut fits, Action::ActivateManaAbility(land)).unwrap();
        assert_eq!(fits.players[0].mana_pool[slot], 255);

        state.players[0].mana_pool[slot] = 244;
        assert_tap_refused(&mut state, land);
        assert_eq!(state.players[0].mana_pool[slot], 244);
    }
}

fn assert_tap_refused(state: &mut GameState, land: ObjectId) {
    let Decision::CastSpellOrPass { mana_abilities, .. } = advance_until_decision(state) else {
        panic!("expected priority");
    };
    assert!(!mana_abilities.contains(&land));
    assert!(issue_and_step_for_test(state, Action::ActivateManaAbility(land)).is_err());
    assert!(!state.objects.get(land).tapped);
    assert!(state.engine.halted.is_none());
}

#[test]
fn restricted_tap_keeps_ordinary_mana_at_capacity() {
    for actor in SEATS {
        for initial in [254, 255] {
            let mut state = ready_state_for(actor);
            let land = put(&mut state, actor, "Rockface Village", Zone::Battlefield);
            state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = initial;
            issue_and_step_for_test(
                &mut state,
                Action::ActivateManaAbilityChoice(land, ManaColor::R),
            )
            .unwrap();
            assert!(state.engine.halted.is_none());
            assert!(state.objects.get(land).tapped);
            let player = &state.players[actor.index()];
            assert_eq!(player.mana_pool, [0, 0, 0, initial, 0, 0]);
            let units = &player.restricted_mana_pool.0;
            assert_eq!(units.len(), 1);
            assert_eq!(units[0].source.object, land);
            assert_eq!(units[0].color, ManaColor::R);
            assert_eq!(
                units[0].restriction,
                crate::card_def::ManaSpendRestrictionDef::CreatureSpell
            );
        }
    }
}

#[test]
fn mountain_checks_the_final_color_before_tapping() {
    for actor in SEATS {
        for (red, contaminated) in [(254, false), (255, false), (255, true)] {
            let mut state = ready_state_for(actor);
            let land = put(&mut state, actor, "Mountain", Zone::Battlefield);
            state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = red;
            if contaminated {
                put(
                    &mut state,
                    actor.opponent(),
                    "Contamination",
                    Zone::Battlefield,
                );
            } else if red == 255 {
                assert_tap_refused(&mut state, land);
                assert_eq!(state.players[actor.index()].mana_pool, [0, 0, 0, 255, 0, 0]);
                continue;
            }
            issue_and_step_for_test(&mut state, Action::ActivateManaAbility(land)).unwrap();
            assert!(state.objects.get(land).tapped);
            assert!(state.engine.halted.is_none());
            assert_eq!(
                state.players[actor.index()].mana_pool,
                [0, 0, u8::from(contaminated), 255, 0, 0]
            );
        }
    }
}
