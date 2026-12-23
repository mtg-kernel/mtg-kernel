//! T17 round 12 (PR #1070): payment paths stop at their first crossing.
//!
//! Each test puts one payment receipt (or one preview charge) at step 65,537
//! of its decision interval and checks that the call stops there: the named
//! follow-up work does not run, nothing is charged or written after the
//! crossing, and the bound halt names the first source. With the same work
//! ending at step 65,536 the call completes normally.

use super::*;
use crate::effect::{EffectContinuation, ExecCtx};
use crate::eternal_cards_v1::EternalOpV1;
use crate::eternal_cube_c8b_v1::C8bOpV1;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::state::{AbilitySourceContractV4, ObjectLinkV4, StackItem, StackItemKind};
use crate::step_bound_v1::{
    crossed_v1, late_charges_v1, late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at, watch_move, MOVE_CHARGE},
    steps_since_decision_v1, PreviewMeterV1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
const BOUND_HALT: UnsupportedMechanic = UnsupportedMechanic::StepBoundExceeded;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    // Keep every tested source distinct from the no-source sentinel.
    put(&mut state, P1, "Island", Zone::Library);
    state
}

fn bound_halt(source: ObjectId) -> Decision {
    Decision::Halted {
        mechanic: BOUND_HALT,
        source,
    }
}

fn link(state: &GameState, object: ObjectId) -> ObjectLinkV4 {
    ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

/// Runs `run` at an exact fit (its last charge is step 65,536), then with the
/// selected receipt as step 65,537. The crossing receipt is the last event
/// (`around_receipt`), nothing is charged or written after it, and the next
/// driver call returns the bound halt naming `source` without appending.
fn at_bound<T>(
    state: &GameState,
    source: ObjectId,
    run: impl Fn(&mut GameState) -> T,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> ((GameState, T), (GameState, T)) {
    assert_ne!(source, ObjectId(0));
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    let _ = run(&mut pilot);
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=128).contains(&cost), "fixture cost: {cost}");
    assert_eq!(pilot.engine.halted, None);

    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    let completed = run(&mut fit);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert!(crossed_v1(&fit).is_ok());
    assert_eq!(fit.engine.halted, None);

    let (_, (mut crossed, (stopped, late_charges, late_writes))) = around_receipt(
        state,
        |branch| {
            late_charges_v1::take();
            late_writes_v1::take();
            let result = run(branch);
            (result, late_charges_v1::take(), late_writes_v1::take())
        },
        receipt,
    );
    assert!(
        late_charges.is_empty(),
        "charges after the crossing: {late_charges:?}"
    );
    assert!(
        late_writes.is_empty(),
        "writes after the crossing: {late_writes:?}"
    );
    assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
    let events = crossed.engine.event_history.len();
    assert_eq!(advance_until_decision(&mut crossed), bound_halt(source));
    assert_eq!(crossed.engine.event_history.len(), events);
    assert_eq!(crossed.engine.halted, Some((BOUND_HALT, source)));
    ((fit, completed), (crossed, stopped))
}

// ---------------------------------------------------------------------------
// 4e189dfae: the effect mana payment stops at its first crossing.
// ---------------------------------------------------------------------------

fn two_treasures(state: &mut GameState) -> [ObjectId; 2] {
    [
        put(state, P0, "Treasure Token", Zone::Battlefield),
        put(state, P0, "Treasure Token", Zone::Battlefield),
    ]
}

/// The Treasure a complete payment activates first, and the other one.
fn treasure_order(
    state: &GameState,
    run: impl Fn(&mut GameState),
    treasures: [ObjectId; 2],
) -> (ObjectId, ObjectId) {
    let mut pilot = state.clone();
    let start = pilot.engine.event_history.len();
    run(&mut pilot);
    let first = pilot
        .engine
        .event_history
        .iter()
        .skip(start)
        .find_map(|event| match event {
            CommittedEvent::Tap { object } if treasures.contains(object) => Some(*object),
            _ => None,
        })
        .expect("the payment activates a Treasure");
    let second = if first == treasures[0] {
        treasures[1]
    } else {
        treasures[0]
    };
    (first, second)
}

/// The first Treasure's activation receipts: its tap (0), its sacrifice (1)
/// and its zone change (2).
fn treasure_receipt(first: ObjectId, at: usize) -> impl Fn(&CommittedEvent) -> bool {
    move |event| match (at, event) {
        (0, CommittedEvent::Tap { object }) => *object == first,
        (1, CommittedEvent::Sacrificed { object, .. }) => *object == first,
        (
            2,
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Battlefield,
                to: Zone::Graveyard,
                ..
            },
        ) => *object == first,
        _ => false,
    }
}

#[test]
fn effect_mana_payment_stops_at_the_first_treasure_crossing() {
    for at in 0..3 {
        let mut state = world();
        let treasures = two_treasures(&mut state);
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
        let pool = state.players[0].mana_pool;
        // {G} and two generic: the pool's one mana and both Treasures.
        assert!(can_pay_effect_mana(P0, &[ManaColor::G], 2, &state));
        let pay = |s: &mut GameState| pay_effect_mana(P0, &[ManaColor::G], 2, s);
        let (first, second) = treasure_order(
            &state,
            |s| {
                let _ = pay(s);
            },
            treasures,
        );
        // A mana ability's crossing names the permanent whose ability ran.
        let ((fit, paid), (crossed, stopped)) =
            at_bound(&state, first, pay, treasure_receipt(first, at));
        assert_eq!(paid, Ok(true));
        assert!(fit.players[0].mana_pool.iter().all(|&mana| mana == 0));
        for treasure in treasures {
            assert_ne!(fit.objects.get(treasure).zone, Zone::Battlefield);
        }
        assert!(stopped.is_err(), "receipt {at}: {stopped:?}");
        assert_eq!(crossed.objects.get(second).zone, Zone::Battlefield);
        assert!(!crossed.objects.get(second).tapped);
        assert_eq!(crossed.players[0].mana_pool, pool, "receipt {at}");
    }
}

/// A Badgermole Cub and `count` Treasures that are 3/3 creatures, as
/// Tezzeret, Cruel Captain's emblem makes them.
fn cub_and_creature_treasures(
    state: &mut GameState,
    player: PlayerId,
    count: usize,
) -> Vec<ObjectId> {
    put(state, player, "Badgermole Cub", Zone::Battlefield);
    (0..count)
        .map(|_| {
            let treasure = put(state, player, "Treasure Token", Zone::Battlefield);
            state.objects.get_mut(treasure).counters.plus1_plus1 = 3;
            let robot = link(state, treasure);
            let eternal = state.eternal_v1.get_or_insert_with(Default::default);
            eternal.vintage.robots.push(robot);
            treasure
        })
        .collect()
}

/// The first Treasure adds one mana and then the Cub's {G} (#1619). A crossing
/// at its tap, sacrifice, move or own mana adds no {G}. After a crossing at
/// the {G} itself nothing is spent, and the other Treasure stays.
#[test]
fn issue1619_a_crossing_before_the_cubs_green_adds_none() {
    let green = ManaColor::G.pool_index();
    for player in [P0, P1] {
        for (at, total) in [(0, 0), (1, 0), (2, 0), (3, 1), (4, 2)] {
            let mut state = world();
            let treasures = cub_and_creature_treasures(&mut state, player, 2);
            let pay =
                |s: &mut GameState| pay_effect_mana(player, &[ManaColor::W, ManaColor::U], 0, s);
            let (first, second) = treasure_order(
                &state,
                |s| {
                    let _ = pay(s);
                },
                [treasures[0], treasures[1]],
            );
            let receipt = |event: &CommittedEvent| match (at, event) {
                (3, CommittedEvent::ManaAdded { colors, .. }) => *colors != [ManaColor::G],
                (4, CommittedEvent::ManaAdded { colors, .. }) => *colors == [ManaColor::G],
                _ => treasure_receipt(first, at)(event),
            };
            let ((fit, paid), (crossed, stopped)) = at_bound(&state, first, pay, receipt);
            assert_eq!(paid, Ok(true));
            let mut left = [0; 6];
            left[green] = 2;
            assert_eq!(fit.players[player.index()].mana_pool, left);
            assert!(stopped.is_err(), "receipt {at}: {stopped:?}");
            assert_eq!(crossed.objects.get(second).zone, Zone::Battlefield);
            assert!(!crossed.objects.get(second).tapped);
            let pool = crossed.players[player.index()].mana_pool;
            assert_eq!(pool.iter().sum::<u8>(), total, "receipt {at}");
            assert_eq!(pool[green], u8::from(at == 4), "receipt {at}");
        }
    }
}

/// Two Treasures pay {W} and {U}, and floating green pays the generic mana.
/// Each creature Treasure leaves the Cub's {G}, if there is surely room for
/// one from each Treasure. Without that room the same payment is made and no
/// {G} is added. An offer always counted the {G} of a creature Treasure, so
/// what can be paid doesn't change.
#[test]
fn issue1619_a_payment_adds_the_cubs_green_only_if_it_surely_fits() {
    let colors = [ManaColor::W, ManaColor::U];
    let green = ManaColor::G.pool_index();
    for player in [P0, P1] {
        for floating in (0..3).chain(250..=255_u8) {
            for generic in 0..=floating.min(2) {
                for plain in 0..=2_usize {
                    let mut state = world();
                    let creatures = cub_and_creature_treasures(&mut state, player, 2);
                    let plains: Vec<ObjectId> = (0..plain)
                        .map(|_| put(&mut state, player, "Treasure Token", Zone::Battlefield))
                        .collect();
                    state.players[player.index()].mana_pool[green] = floating;
                    let label =
                        format!("{player:?}, {floating} green, {generic} generic, {plain} plain");
                    // The creature Treasures whose {G} has room.
                    let room = 255 + usize::from(generic) - usize::from(floating);
                    let payable = room.min(2) + plain >= 2;
                    assert_eq!(
                        can_pay_effect_mana(player, &colors, generic, &state),
                        payable,
                        "{label}"
                    );
                    let before = state.diagnostic_state_hash();
                    assert_eq!(
                        pay_effect_mana(player, &colors, generic, &mut state),
                        Ok(payable),
                        "{label}"
                    );
                    assert_eq!(state.engine.halted, None, "{label}");
                    if !payable {
                        assert_eq!(state.diagnostic_state_hash(), before, "{label}");
                        continue;
                    }
                    let gone = |treasures: &[ObjectId]| {
                        treasures
                            .iter()
                            .filter(|&&id| state.objects.get(id).zone != Zone::Battlefield)
                            .count()
                    };
                    let used = gone(&creatures);
                    assert_eq!(used + gone(&plains), 2, "{label}");
                    // The generic mana is paid after both Treasures.
                    let added = if floating <= 253 { used } else { 0 };
                    let mut left = [0; 6];
                    left[green] =
                        u8::try_from(usize::from(floating - generic) + added).expect("it fits");
                    assert_eq!(state.players[player.index()].mana_pool, left, "{label}");
                }
            }
        }
    }
}

/// `source` keeps the player's Cub without abilities until it leaves, as The
/// Wondrous Wasp does. A Wasp that became a copy of `source` still does.
fn sting_cub(state: &mut GameState, player: PlayerId, source: ObjectId) {
    let cub = state.players[player.index()].battlefield[0];
    let sting = crate::eternal_cube_c7c_v1::WaspStingV1 {
        wasp: link(state, source),
        target: link(state, cub),
        timestamp: 1,
    };
    let eternal = state.eternal_v1.get_or_insert_with(Default::default);
    eternal.c7c.wasp_stings.push(sting);
    assert_eq!(
        crate::eternal_cube_c9a_v1::badgermole_sacrifice_mana(state, player, source),
        0
    );
}

/// The first of two creature Treasures brings the Cub back as it leaves, so
/// the Cub adds {G} for it and for the other one. If both have stung the Cub,
/// it comes back only with the second. Near a full pool the same Treasures
/// pay in the same order, and no {G} is added.
#[test]
fn issue1619_a_treasure_that_restores_a_cub_adds_green_only_if_it_surely_fits() {
    let colors = [ManaColor::W, ManaColor::U];
    let green = ManaColor::G.pool_index();
    for player in [P0, P1] {
        // Floating green, generic mana, noncreature Treasures, Treasures that
        // have stung the Cub, and the green left.
        for (floating, generic, plain, stings, green_left) in [
            (100, 0, 0, 1, 102),
            (253, 0, 0, 1, 255),
            (254, 0, 0, 1, 254),
            (255, 0, 0, 1, 255),
            (255, 0, 1, 1, 255),
            (255, 2, 0, 1, 253),
            (100, 0, 0, 2, 101),
            (253, 0, 0, 2, 254),
            (254, 0, 0, 2, 254),
            (255, 0, 0, 2, 255),
        ] {
            let mut state = world();
            let treasures = cub_and_creature_treasures(&mut state, player, 2);
            for &treasure in &treasures[..stings] {
                sting_cub(&mut state, player, treasure);
            }
            for _ in 0..plain {
                put(&mut state, player, "Treasure Token", Zone::Battlefield);
            }
            state.players[player.index()].mana_pool[green] = floating;
            let label = format!(
                "{player:?}, {floating} green, {generic} generic, {plain} plain, {stings} stings"
            );
            assert!(
                can_pay_effect_mana(player, &colors, generic, &state),
                "{label}"
            );
            let before = state.clone();
            let pay = |s: &mut GameState| pay_effect_mana(player, &colors, generic, s);
            assert_eq!(pay(&mut state), Ok(true), "{label}");
            assert_eq!(state.engine.halted, None, "{label}");
            let mut left = [0; 6];
            left[green] = green_left;
            assert_eq!(state.players[player.index()].mana_pool, left, "{label}");
            for &treasure in &treasures {
                let zone = state.objects.get(treasure).zone;
                assert_ne!(zone, Zone::Battlefield, "{label}");
            }
            let order = treasure_order(
                &before,
                |s| {
                    let _ = pay(s);
                },
                [treasures[0], treasures[1]],
            );
            assert_eq!(order, (treasures[0], treasures[1]), "{label}");
        }
    }
}

/// Birds of Paradise stay on the battlefield, so they always added the {G}
/// of a Cub that the Treasure before them brought back. They still do when
/// there is no sure room for the Treasure's own {G}.
#[test]
fn issue1619_a_creature_that_stays_adds_a_restored_cubs_green_as_before() {
    for player in [P0, P1] {
        for (floating, green_left) in [(100, 102), (253, 255), (254, 255)] {
            let mut state = world();
            let treasures = cub_and_creature_treasures(&mut state, player, 1);
            sting_cub(&mut state, player, treasures[0]);
            put(&mut state, player, "Birds of Paradise", Zone::Battlefield);
            let mut left = [0; 6];
            left[ManaColor::G.pool_index()] = floating;
            state.players[player.index()].mana_pool = left;
            let label = format!("{player:?}, {floating} green");
            let paid = pay_effect_mana(player, &[ManaColor::W, ManaColor::U], 0, &mut state);
            assert_eq!(paid, Ok(true), "{label}");
            assert_eq!(state.engine.halted, None, "{label}");
            left[ManaColor::G.pool_index()] = green_left;
            assert_eq!(state.players[player.index()].mana_pool, left, "{label}");
        }
    }
}

/// A creature Treasure pays {W} and Tropical Island pays {U}. Every other
/// {G} of the payment needs room too: an Aura's or Nissa's for the land, and
/// the Cub's if the land were a creature. A red Utopia Sprawl takes none.
#[test]
fn issue1619_the_cubs_green_needs_room_beside_a_lands_extra_mana() {
    let (green, red) = (ManaColor::G.pool_index(), ManaColor::R.pool_index());
    let nissa = "Nissa, Who Shakes the World";
    for player in [P0, P1] {
        for (extra, color, floating, green_left) in [
            ("Wild Growth", None, 252, Some(254)),
            ("Wild Growth", None, 253, Some(254)),
            ("Wild Growth", None, 254, None),
            ("Utopia Sprawl", Some(ManaColor::G), 252, Some(254)),
            ("Utopia Sprawl", Some(ManaColor::G), 253, Some(254)),
            ("Utopia Sprawl", Some(ManaColor::R), 253, Some(254)),
            ("Utopia Sprawl", Some(ManaColor::R), 254, Some(254)),
            (nissa, None, 252, Some(254)),
            (nissa, None, 253, Some(254)),
            (nissa, None, 254, None),
        ] {
            let mut state = world();
            cub_and_creature_treasures(&mut state, player, 1);
            let land = put(&mut state, player, "Tropical Island", Zone::Battlefield);
            let host = link(&state, land);
            let extra_id = put(&mut state, player, extra, Zone::Battlefield);
            let object = state.objects.get_mut(extra_id);
            object.v4.chosen_color = color;
            if extra != nissa {
                object.v4.attached_to = Some(host);
            }
            let mut left = [0; 6];
            left[green] = floating;
            state.players[player.index()].mana_pool = left;
            let label = format!("{player:?}, {extra} {color:?}, {floating} green");
            let colors = [ManaColor::W, ManaColor::U];
            assert_eq!(
                can_pay_effect_mana(player, &colors, 0, &state),
                green_left.is_some(),
                "{label}"
            );
            let paid = pay_effect_mana(player, &colors, 0, &mut state);
            assert_eq!(paid, Ok(green_left.is_some()), "{label}");
            assert_eq!(state.engine.halted, None, "{label}");
            left[green] = green_left.unwrap_or(floating);
            left[red] = u8::from(color == Some(ManaColor::R));
            assert_eq!(state.players[player.index()].mana_pool, left, "{label}");
        }
    }
}

/// A Treasure that was a copy of Temporary Lockdown brings back a card from
/// exile as it leaves. That card could be a Cub, and here it is one.
#[test]
fn issue1619_a_cub_that_returns_from_exile_needs_room_for_its_green() {
    let green = ManaColor::G.pool_index();
    for player in [P0, P1] {
        for (floating, green_left) in [(100, 102), (253, 255), (254, 254), (255, 255)] {
            let mut state = world();
            let treasures = cub_and_creature_treasures(&mut state, player, 2);
            let cub = state.players[player.index()].battlefield.remove(0);
            state.objects.get_mut(cub).zone = Zone::Exile;
            state.exile.push(cub);
            state.objects.get_mut(cub).v4.exiled_by = Some(link(&state, treasures[0]));
            let mut source = AbilitySourceContractV4::capture(&state, treasures[0]);
            source.card_def = card_def::card_id_by_name("Temporary Lockdown").unwrap();
            let live = state.objects.get(cub);
            let record = crate::state::LinkedExileRecordV4 {
                source,
                exiled: cub,
                exiled_card_def: live.card_def,
                exiled_owner: player,
                exiled_zone_change_count: live.zone_change_count,
            };
            state.engine.linked_exile_records.push(record);
            state.players[player.index()].mana_pool[green] = floating;
            let label = format!("{player:?}, {floating} green");
            let paid = pay_effect_mana(player, &[ManaColor::W, ManaColor::U], 0, &mut state);
            assert_eq!(paid, Ok(true), "{label}");
            assert_eq!(state.engine.halted, None, "{label}");
            assert_eq!(state.objects.get(cub).zone, Zone::Battlefield, "{label}");
            let mut left = [0; 6];
            left[green] = green_left;
            assert_eq!(state.players[player.index()].mana_pool, left, "{label}");
        }
    }
}

/// A card that is face down in exile can be an Island or another Cub. The
/// player can't tell, so the offer, the payment, its events and the colors of
/// a Treasure are the same.
#[test]
fn issue1619_a_face_down_card_in_exile_changes_no_payment() {
    let colors = [ManaColor::W, ManaColor::U];
    let green = ManaColor::G.pool_index();
    for player in [P0, P1] {
        for floating in 250..=255 {
            let label = format!("{player:?}, {floating} green");
            let [island, cub] = ["Island", "Badgermole Cub"].map(|hidden| {
                let mut state = world();
                let treasures = cub_and_creature_treasures(&mut state, player, 2);
                let hidden = put(&mut state, player, hidden, Zone::Exile);
                state.objects.get_mut(hidden).v4.face_down_v1 = Some(crate::state::FaceDownV1 {
                    disguised: false,
                    lookers: 1 << player.index(),
                    hidden_by: None,
                    hidden_by_source: None,
                });
                state.players[player.index()].mana_pool[green] = floating;
                let taps = available_mana_ability_choices(player, treasures[0], &state);
                let offered = can_pay_effect_mana(player, &colors, 0, &state);
                let start = state.engine.event_history.len();
                let paid = pay_effect_mana(player, &colors, 0, &mut state);
                assert_eq!(paid, Ok(offered), "{label}");
                assert_eq!(state.engine.halted, None, "{label}");
                let events: Vec<CommittedEvent> = {
                    let events = state.engine.event_history.iter().skip(start);
                    events.cloned().collect()
                };
                let pool = state.players[player.index()].mana_pool;
                (taps, offered, pool, events)
            });
            assert_eq!(island, cub, "{label}");
            assert_eq!(island.1, floating <= 253, "{label}");
            let added = if island.1 { 2 } else { 0 };
            assert_eq!(island.2[green], floating + added, "{label}");
        }
    }
}

/// Geothermal Crevice, here a creature, brings the Cub back as it leaves. The
/// Cub's {G} needs room beside the land's own mana, also when Contamination
/// changes that.
#[test]
fn issue1619_a_land_that_restores_a_cub_needs_room_for_its_green() {
    let (black, green) = (ManaColor::B, ManaColor::G);
    for player in [P0, P1] {
        for (contaminated, own_green) in [(false, 1), (true, 0)] {
            for (over, action_fits) in [(0, true), (1, false)] {
                let mut state = world();
                state.active_player = player;
                state.priority_player = player;
                cub_and_creature_treasures(&mut state, player, 0);
                let land = put(&mut state, player, "Geothermal Crevice", Zone::Battlefield);
                state.objects.get_mut(land).counters.plus1_plus1 = 3;
                let robot = link(&state, land);
                let eternal = state.eternal_v1.get_or_insert_with(Default::default);
                eternal.vintage.robots.push(robot);
                sting_cub(&mut state, player, land);
                let action = if contaminated {
                    let opponent = player.opponent();
                    put(&mut state, opponent, "Contamination", Zone::Battlefield);
                    let ability = ReplacedManaAbilityV1::Printed(black);
                    Action::ActivateReplacedManaAbilityV1(land, ability, None)
                } else {
                    Action::ActivateManaAbilityChoice(land, black)
                };
                let floating = 254 - own_green + over;
                state.players[player.index()].mana_pool[green.pool_index()] = floating;
                let label = format!("{player:?}, Contamination {contaminated}, {floating} green");
                let stepped = issue_and_step_for_test(&mut state, action);
                assert_eq!(stepped.is_ok(), action_fits, "{label}: {stepped:?}");
                assert_eq!(state.engine.halted, None, "{label}");
                let mut left = [0; 6];
                left[green.pool_index()] = floating;
                if action_fits {
                    left[green.pool_index()] = 255;
                    left[black.pool_index()] = 1;
                }
                assert_eq!(state.players[player.index()].mana_pool, left, "{label}");
                let stays = state.objects.get(land).zone == Zone::Battlefield;
                assert_eq!(stays, !action_fits, "{label}");
            }
        }
    }
}

/// {W}{U} and three generic mana, paid by two creature Treasures, a restricted
/// colorless mana and floating green.
fn mixed_payment(player: PlayerId, floating: u8) -> (GameState, [ObjectId; 2]) {
    let mut state = world();
    let treasures = cub_and_creature_treasures(&mut state, player, 2);
    // Its source is long gone from play.
    let source = put(&mut state, player, "Island", Zone::Graveyard);
    let unit = mana::RestrictedManaUnitV1 {
        color: ManaColor::C,
        restriction: card_def::ManaSpendRestrictionDef::PowerstoneV1,
        source: link(&state, source),
        source_card_def: state.objects.get(source).card_def,
    };
    let seat = &mut state.players[player.index()];
    seat.restricted_mana_pool.0.push(unit);
    seat.mana_pool[ManaColor::G.pool_index()] = floating;
    (state, [treasures[0], treasures[1]])
}

fn pay_mixed(
    player: PlayerId,
    state: &mut GameState,
) -> Result<bool, crate::step_bound_v1::BoundCrossedV1> {
    pay_effect_mana(player, &[ManaColor::W, ManaColor::U], 3, state)
}

/// The restricted mana pays one of the three generic mana and green the other
/// two. All of it is spent after the last Treasure, with 100 green and with
/// 255, where the Cub adds no {G}. So a payment that stops in the middle has
/// spent nothing early and nothing twice.
#[test]
fn issue1619_a_stopped_payment_has_spent_no_floating_mana() {
    let green = ManaColor::G.pool_index();
    for player in [P0, P1] {
        for (floating, cubs) in [(100, 1), (255, 0)] {
            let (state, treasures) = mixed_payment(player, floating);
            let pay = |s: &mut GameState| pay_mixed(player, s);
            let (first, second) = treasure_order(
                &state,
                |s| {
                    let _ = pay(s);
                },
                treasures,
            );
            // Each Treasure's tap, sacrifice, move, own mana and {G}.
            for (treasure, at) in [
                (first, 0),
                (first, 1),
                (first, 2),
                (first, 3),
                (first, 4),
                (second, 0),
                (second, 1),
                (second, 2),
                (second, 3),
                (second, 4),
            ] {
                if at == 4 && cubs == 0 {
                    continue;
                }
                let label = format!("{player:?}, {floating} green, {treasure:?}, receipt {at}");
                // The colors are paid in order, one Treasure each.
                let own = own_mana(&state, pay, usize::from(treasure == second));
                // The {G} after this Treasure's own mana is its own.
                let own_seen = std::cell::Cell::new(false);
                let receipt = |event: &CommittedEvent| match (at, event) {
                    (3, CommittedEvent::ManaAdded { colors, .. }) => *colors == [own],
                    (4, CommittedEvent::Tap { .. }) => {
                        own_seen.set(false);
                        false
                    }
                    (4, CommittedEvent::ManaAdded { colors, .. }) => {
                        own_seen.set(own_seen.get() || *colors == [own]);
                        own_seen.get() && *colors == [ManaColor::G]
                    }
                    _ => treasure_receipt(treasure, at)(event),
                };
                let ((fit, paid), (crossed, stopped)) = at_bound(&state, treasure, pay, receipt);
                assert_eq!(paid, Ok(true), "{label}");
                let seat = &fit.players[player.index()];
                let mut left = [0; 6];
                left[green] = floating - 2 + 2 * cubs;
                assert_eq!(seat.mana_pool, left, "{label}");
                assert!(seat.restricted_mana_pool.is_empty(), "{label}");

                assert!(stopped.is_err(), "{label}: {stopped:?}");
                let seat = &crossed.players[player.index()];
                assert_eq!(seat.restricted_mana_pool.0.len(), 1, "{label}");
                let mut left = [0; 6];
                left[green] = floating + cubs * (u8::from(treasure == second) + u8::from(at == 4));
                if at >= 3 {
                    left[own.pool_index()] = 1;
                }
                assert_eq!(seat.mana_pool, left, "{label}");
                if treasure == first {
                    let untouched = crossed.objects.get(second);
                    assert_eq!(untouched.zone, Zone::Battlefield, "{label}");
                    assert!(!untouched.tapped, "{label}");
                }
            }
        }
    }
}

/// The color of the `nth` Treasure's own mana in a complete payment.
fn own_mana<T>(state: &GameState, pay: impl Fn(&mut GameState) -> T, nth: usize) -> ManaColor {
    payment_events(state, pay)
        .into_iter()
        .filter_map(|event| match event {
            CommittedEvent::ManaAdded { colors, .. } if colors != [ManaColor::G] => Some(colors[0]),
            _ => None,
        })
        .nth(nth)
        .expect("each Treasure adds its own mana")
}

/// What a complete payment writes to the event history.
fn payment_events<T>(state: &GameState, pay: impl Fn(&mut GameState) -> T) -> Vec<CommittedEvent> {
    let mut pilot = state.clone();
    let start = pilot.engine.event_history.len();
    pay(&mut pilot);
    let events = pilot.engine.event_history.iter().skip(start);
    events.cloned().collect()
}

/// Without sure room only the Cub's {G} is missing. The payment makes the
/// same choices, and its other events are the same and in the same order.
#[test]
fn issue1619_without_room_only_the_cubs_green_is_missing() {
    for player in [P0, P1] {
        let [mut with_room, without] = [100, 255].map(|floating| {
            let (state, _) = mixed_payment(player, floating);
            payment_events(&state, |s| assert_eq!(pay_mixed(player, s), Ok(true)))
        });
        let taps = |event: &&CommittedEvent| matches!(event, CommittedEvent::Tap { .. });
        assert_eq!(without.iter().filter(taps).count(), 2);
        let all = with_room.len();
        with_room.retain(|event| {
            !matches!(event, CommittedEvent::ManaAdded { colors, .. } if *colors == [ManaColor::G])
        });
        assert_eq!(all - with_room.len(), 2, "one {{G}} for each Treasure");
        assert_eq!(with_room, without, "{player:?}");
    }
}

/// A known limit, as before #1619. Two creature Treasures could pay Karmic
/// Guide's {3}{W}{W} if one of the three generic mana were green. The planner
/// spends only the floating colorless mana, and then the {G} it counts for
/// the second Treasure has no room. So the payment is refused and changes
/// nothing. With one green less it is paid.
#[test]
fn issue1619_floating_colorless_mana_still_blocks_an_echo() {
    let (green, colorless) = (ManaColor::G.pool_index(), ManaColor::C.pool_index());
    for player in [P0, P1] {
        for (floating, payable) in [(253, true), (254, false)] {
            let mut state = world();
            cub_and_creature_treasures(&mut state, player, 2);
            let mut left = [0; 6];
            left[green] = floating;
            left[colorless] = 5;
            state.players[player.index()].mana_pool = left;
            let label = format!("{player:?}, {floating} green");
            let white = [ManaColor::W; 2];
            assert_eq!(
                can_pay_effect_mana(player, &white, 3, &state),
                payable,
                "{label}"
            );
            let before = state.diagnostic_state_hash();
            assert_eq!(
                pay_effect_mana(player, &white, 3, &mut state),
                Ok(payable),
                "{label}"
            );
            if payable {
                left[green] = 255;
                left[colorless] = 2;
            } else {
                assert_eq!(state.diagnostic_state_hash(), before, "{label}");
            }
            assert_eq!(state.players[player.index()].mana_pool, left, "{label}");
        }
    }
}

/// With ample room for every color, the number of colors decides the form of a
/// mana action, as it always did, and they are counted once (#1619, #1683).
#[test]
fn issue1619_a_source_is_counted_again_only_near_a_full_pool() {
    let mut state = world();
    cub_and_creature_treasures(&mut state, P0, 1);
    for name in ["Mountain", "Mox Pearl", "Black Lotus", "Geothermal Crevice"] {
        put(&mut state, P0, name, Zone::Battlefield);
    }
    let battlefield = state.players[0].battlefield.clone();
    let most = battlefield.len();
    let room = 255 - u8::try_from(most + most.max(6)).unwrap();
    for (color, floating) in ManaColor::ALL
        .into_iter()
        .flat_map(|color| [0, 100, room, room + 1].map(|floating| (color, floating)))
    {
        state.players[0].mana_pool = [0; 6];
        state.players[0].mana_pool[color.pool_index()] = floating;
        MANA_CHOICE_RECOUNTS.set(0);
        let mut singles = 0;
        for &source in &battlefield {
            let offered = available_mana_ability_choices(P0, source, &state).len();
            assert_eq!(
                single_mana_choice_v1(P0, source, &state, offered),
                offered == 1,
                "{floating} {color:?}, {source:?}"
            );
            singles += usize::from(offered == 1);
        }
        assert_eq!(singles, 2, "the Mountain and the Mox");
        let recounts = if floating > room { singles } else { 0 };
        assert_eq!(MANA_CHOICE_RECOUNTS.get(), recounts, "{floating} {color:?}");
    }
}

/// Restricted mana usually pays an ability's {1} first, but spending it makes
/// no room in the pool. With 255 green, one of those pays for one more green,
/// and the restricted mana stays (#1661).
#[test]
fn issue1661_restricted_mana_stays_if_it_makes_no_room() {
    let green = ManaColor::G.pool_index();
    for name in ["Chromatic Star", "Heap Gate"] {
        for (floating, color, green_left, units_left) in [
            (100, ManaColor::G, 101, 0),
            (255, ManaColor::W, 255, 0),
            (255, ManaColor::G, 255, 1),
        ] {
            let (mut state, _) = mixed_payment(P0, floating);
            let source = put(&mut state, P0, name, Zone::Battlefield);
            put(&mut state, P0, "Island", Zone::Library);
            let label = format!("{name}, {floating} green, makes {color:?}");
            let action = Action::ActivateManaAbilityChoice(source, color);
            issue_and_step_for_test(&mut state, action)
                .unwrap_or_else(|error| panic!("{label}: {error}"));
            let mut left = [0; 6];
            left[color.pool_index()] = 1;
            left[green] = green_left;
            let seat = &state.players[0];
            assert_eq!(seat.mana_pool, left, "{label}");
            assert_eq!(seat.restricted_mana_pool.0.len(), units_left, "{label}");
        }
    }
}

fn springheart_held(state: &GameState, source: ObjectId) -> EffectContinuation {
    let contract = AbilitySourceContractV4::capture(state, source);
    let mut ctx = ExecCtx::no_targets(source, P0);
    ctx.ability_source_contract = Some(contract);
    let mut item = StackItem {
        source,
        controller: P0,
        kind: StackItemKind::TriggeredAbility,
        targets: Vec::new(),
        is_copy: false,
        inline_effect: None,
        discarded: Vec::new(),
        is_flashback: false,
        mode_chosen: 0,
        madness_offer: false,
        kicked: false,
        v4: Default::default(),
    };
    item.v4.ability_source_contract = Some(contract);
    EffectContinuation {
        resolving_item: item,
        ctx,
        frames: Vec::new(),
        choice: None,
        answered_choice_guard: None,
    }
}

#[test]
fn springheart_payment_stops_at_the_first_treasure_before_any_token() {
    let treasure_def = crate::card_def::card_id_by_name("Treasure Token").unwrap();
    for at in 0..3 {
        let mut state = world();
        let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Battlefield);
        // A host with no mana ability: the payment needs both Treasures.
        let host = put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
        state.objects.get_mut(nantuko).v4.attached_to = Some(link(&state, host));
        state.objects.get_mut(host).attachments.push(nantuko);
        let treasures = two_treasures(&mut state);
        assert!(can_pay_effect_mana(P0, &[ManaColor::G], 1, &state));
        let initial = springheart_held(&state, nantuko);
        let op = EternalOpV1::C8bV1(C8bOpV1::SpringheartPayAndCopyV1 {
            host: link(&state, host),
        });
        let run = |s: &mut GameState| {
            let mut held = initial.clone();
            crate::eternal_cards_v1::e3::drive(s, &mut held, &op, Vec::new())
        };
        let (first, second) = treasure_order(
            &state,
            |s| {
                let _ = run(s);
            },
            treasures,
        );
        assert_ne!(first, nantuko);
        let ((fit, done), (crossed, stopped)) =
            at_bound(&state, first, run, treasure_receipt(first, at));
        let tokens = |scene: &GameState| {
            scene.players[0]
                .battlefield
                .iter()
                .filter(|&&id| {
                    let live = scene.objects.get(id);
                    live.v4.is_token && live.card_def != treasure_def
                })
                .count()
        };
        assert_eq!(done, Ok(false));
        assert_eq!(tokens(&fit), 1, "the token copy of the host");
        assert!(stopped.is_err(), "receipt {at}: {stopped:?}");
        // Neither the token copy nor the fallback Insect.
        assert_eq!(tokens(&crossed), 0, "receipt {at}");
        assert_eq!(crossed.objects.get(second).zone, Zone::Battlefield);
        assert!(!crossed.objects.get(second).tapped);
        assert!(crossed.players[0].mana_pool.iter().all(|&mana| mana == 0));
    }
}

// ---------------------------------------------------------------------------
// 96b7c8b05: Payment::commit stops after the group whose moves crossed.
// ---------------------------------------------------------------------------

/// Grab the Prize retraced from the graveyard (Wrenn and Six's emblem): the
/// retrace land discard and the printed discard, in the chosen order, all
/// picks made. The cast waits for its payment in the next driver pass.
fn grab_the_prize_picked(route_first: bool) -> (GameState, ObjectId, ObjectId, ObjectId) {
    let mut state = world();
    crate::eternal_vintage_e7b_v1::e7b_state(&mut state).wrenn_emblems[0] = 1;
    // Hollow One in the game makes each discard observable as its count.
    put(&mut state, P1, "Hollow One", Zone::Library);
    let land = put(&mut state, P0, "Mountain", Zone::Hand);
    let card = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let spell = put(&mut state, P0, "Grab the Prize", Zone::Graveyard);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
    let order = if route_first {
        [land, card]
    } else {
        [card, land]
    };
    let mut picked = 0;
    for _ in 0..8 {
        let action = match advance_until_decision(&mut state) {
            Decision::ChooseEffectOption {
                source,
                option_count: 2,
                ..
            } if source == spell => Action::ChooseEffectOption(u16::from(route_first)),
            Decision::ChooseCostTargets {
                source, candidates, ..
            } if source == spell => {
                let pick = order[picked];
                assert!(candidates.contains(&pick), "{candidates:?}");
                picked += 1;
                Action::ChooseCostTarget(pick)
            }
            other => panic!("unexpected decision retracing Grab the Prize: {other:?}"),
        };
        step(&mut state, action).unwrap();
        if picked == order.len() {
            break;
        }
    }
    let pending = state
        .engine
        .pending_cast
        .as_ref()
        .expect("the cast waits for its payment");
    assert_eq!(pending.graveyard_cost_first_v1, Some(route_first));
    assert_eq!(pending.sacrifice_chosen, order);
    (state, spell, land, card)
}

#[test]
fn compound_payment_stops_after_the_group_whose_move_crossed() {
    use crate::eternal_vintage_e7b_v1::statics::cards_cycled_or_discarded_this_turn;
    // Route first: the land discard crosses and the printed group is next
    // (its discard observers ran before this commit). Printed first: the
    // printed discard crosses and the retrace land is next.
    for route_first in [true, false] {
        let (state, spell, land, card) = grab_the_prize_picked(route_first);
        let (crossing, later) = if route_first {
            (land, card)
        } else {
            (card, land)
        };
        let ((fit, _), (crossed, _)) =
            at_bound(&state, spell, drain_pending_cast_or_decide, |event| {
                matches!(event, CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Hand,
                    to: Zone::Graveyard,
                    ..
                } if *object == crossing)
            });
        assert_eq!(fit.engine.pending_cast, None);
        assert_eq!(fit.objects.get(later).zone, Zone::Graveyard);
        assert_eq!(cards_cycled_or_discarded_this_turn(&fit, P0), 2);
        assert_eq!(fit.stack.last().unwrap().source, spell);
        assert!(!fit.stack.last().unwrap().v4.paid_cost_refs.is_empty());

        assert_eq!(crossed.objects.get(crossing).zone, Zone::Graveyard);
        assert_eq!(
            crossed.objects.get(later).zone,
            Zone::Hand,
            "route first: {route_first}"
        );
        assert_eq!(
            cards_cycled_or_discarded_this_turn(&crossed, P0),
            1,
            "route first: {route_first}"
        );
        assert_eq!(crossed.stack.last().unwrap().source, spell);
        assert!(crossed.stack.last().unwrap().v4.paid_cost_refs.is_empty());
    }
}

// ---------------------------------------------------------------------------
// a0f6c0ea4: compound cost previews carry their charges and stop at a crossing.
// ---------------------------------------------------------------------------

#[test]
fn preview_meter_carries_its_charges_and_a_detached_meter_starts_at_zero() {
    let mut live = world();
    start_at(&mut live, STEP_BOUND_V1 - 2);
    let carried = PreviewMeterV1::carried(&live);

    // Each scratch copy starts at the live interval's steps plus the
    // preview's so far, whatever its own budget held.
    let mut first = live.clone();
    start_at(&mut first, 0);
    let charge = carried.run(&mut first, |scratch| {
        assert_eq!(steps_since_decision_v1(scratch), STEP_BOUND_V1 - 2);
        scratch.engine.event_history.note_step_v1()
    });
    assert!(charge.is_ok());
    assert!(!carried.crossed());
    let mut second = live.clone();
    let charges = carried.run(&mut second, |scratch| {
        assert_eq!(steps_since_decision_v1(scratch), STEP_BOUND_V1 - 1);
        let fits = scratch.engine.event_history.note_step_v1();
        let crosses = scratch.engine.event_history.note_step_v1();
        (fits.is_ok(), crosses.is_err())
    });
    assert_eq!(charges, (true, true));
    assert!(carried.crossed());

    // The live world keeps the preview's charges once they are carried.
    assert_eq!(steps_since_decision_v1(&live), STEP_BOUND_V1 - 2);
    assert!(carried.carry_to(&mut live));
    assert_eq!(steps_since_decision_v1(&live), STEP_BOUND_V1 + 1);
    assert!(crossed_v1(&live).is_err());
    // Carrying never lowers a live count that is already higher.
    let mut ahead = world();
    start_at(&mut ahead, STEP_BOUND_V1 + 5);
    assert!(carried.carry_to(&mut ahead));
    assert_eq!(steps_since_decision_v1(&ahead), STEP_BOUND_V1 + 5);

    // A detached meter starts every scratch copy at zero, even from a live
    // world past its bound: the read-only checks never cross.
    let detached = PreviewMeterV1::detached();
    let mut scratch = live.clone();
    let charge = detached.run(&mut scratch, |scratch| {
        assert_eq!(steps_since_decision_v1(scratch), 0);
        scratch.engine.event_history.note_step_v1()
    });
    assert!(charge.is_ok());
    assert!(!detached.crossed());
    assert_eq!(steps_since_decision_v1(&scratch), 1);
    late_charges_v1::take();
}

/// Fireblast in the graveyard with Wrenn and Six's retrace emblem: two
/// Mountains for its alternative cost and a land in hand for retrace.
fn fireblast_retrace() -> (GameState, ObjectId) {
    let mut state = world();
    crate::eternal_vintage_e7b_v1::e7b_state(&mut state).wrenn_emblems[0] = 1;
    put(&mut state, P0, "Mountain", Zone::Battlefield);
    put(&mut state, P0, "Mountain", Zone::Battlefield);
    put(&mut state, P0, "Forest", Zone::Hand);
    let fireblast = put(&mut state, P0, "Fireblast", Zone::Graveyard);
    assert_ne!(fireblast, ObjectId(0));
    issue_and_step_for_test(&mut state, Action::CastSpell(fireblast)).unwrap();
    (state, fireblast)
}

/// Answers the cast up to its next compound payment decision (the order or
/// a cost target), left issued on `state`.
fn to_compound_decision(state: &mut GameState, spell: ObjectId) -> Decision {
    for _ in 0..8 {
        let decision = advance_until_decision(state);
        let action = match &decision {
            Decision::ChooseTargets { spell: id, .. } if *id == spell => {
                Action::ChooseTarget(Target::Player(P1))
            }
            Decision::ChooseCastMode {
                spell: id, options, ..
            } if *id == spell => {
                assert!(options.contains(&CastMode::Alternative));
                Action::ChooseCastMode(CastMode::Alternative)
            }
            Decision::ChooseEffectOption { source, .. }
            | Decision::ChooseCostTargets { source, .. }
                if *source == spell =>
            {
                return decision;
            }
            other => panic!("unexpected decision retracing Fireblast: {other:?}"),
        };
        step(state, action).unwrap();
    }
    panic!("the cast reached no compound payment decision");
}

/// The steps `work` charges on a carried meter from zero: a direct call of
/// one preview on a copy of `state`, which pins a call's exact count.
fn preview_steps(state: &GameState, work: impl FnOnce(&GameState, &PreviewMeterV1)) -> u64 {
    let mut copy = state.clone();
    start_at(&mut copy, 0);
    let meter = PreviewMeterV1::carried(&copy);
    work(&copy, &meter);
    assert!(!meter.crossed());
    meter.carry_to(&mut copy);
    steps_since_decision_v1(&copy)
}

/// Sweeps every crossing inside a call whose charges are the previews' (the
/// pilot appends nothing to the live history). The call charges exactly
/// `previews` steps. At an exact fit it returns what the pilot returned; at
/// each crossing it stops at the spell with step 65,537, the pending cast
/// unchanged and nothing charged or written after the crossing.
fn preview_window<T: PartialEq + std::fmt::Debug>(
    state: &GameState,
    spell: ObjectId,
    previews: u64,
    run: impl Fn(&mut GameState) -> T,
    stopped: impl Fn(&T) -> bool,
) {
    let history = state.engine.event_history.len();
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    let expected = run(&mut pilot);
    let cost = steps_since_decision_v1(&pilot);
    // Before a0f6c0ea4 the previews' charges were discarded here.
    assert!(cost >= 1, "the previews carry their charges");
    assert_eq!(cost, previews, "the call charges exactly its previews");
    assert_eq!(pilot.engine.event_history.len(), history);
    assert_eq!(pilot.engine.halted, None);

    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    assert_eq!(run(&mut fit), expected);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);

    for spare in 0..cost {
        let mut crossed = state.clone();
        start_at(&mut crossed, STEP_BOUND_V1 - spare);
        late_charges_v1::take();
        late_writes_v1::take();
        let result = run(&mut crossed);
        let late_charges = late_charges_v1::take();
        let late_writes = late_writes_v1::take();
        assert!(late_charges.is_empty(), "spare {spare}: {late_charges:?}");
        assert!(late_writes.is_empty(), "spare {spare}: {late_writes:?}");
        assert!(stopped(&result), "spare {spare}: {result:?}");
        assert_eq!(
            steps_since_decision_v1(&crossed),
            STEP_BOUND_V1 + 1,
            "spare {spare}"
        );
        assert_eq!(
            crossed.engine.halted,
            Some((BOUND_HALT, spell)),
            "spare {spare}"
        );
        assert_eq!(crossed.engine.event_history.len(), history);
        assert_eq!(crossed.engine.pending_cast, state.engine.pending_cast);
    }
}

#[test]
fn compound_cost_previews_carry_their_steps_and_stop_at_the_spell() {
    let (mut state, fireblast) = fireblast_retrace();
    let def = &card_def::CARD_DEFS[state.objects.get(fireblast).card_def as usize];
    let halted = Some(bound_halt(fireblast));
    let mut order_offered = false;
    if let Decision::ChooseEffectOption { option_count, .. } =
        to_compound_decision(&mut state, fireblast)
    {
        assert_eq!(option_count, 2);
        let pending = state.engine.pending_cast.clone().unwrap();
        assert_eq!(pending.cast_mode, Some(CastMode::Alternative));
        assert_eq!(pending.graveyard_cost_first_v1, None);
        // Each order's quote: both pay, so both are offered.
        let costs = compound_cast_cost_v1::Costs::pending(&state, &pending, def).unwrap();
        let orders = preview_steps(&state, |state, meter| {
            for first in [false, true] {
                assert!(costs.can_finish(state, &pending, first, &[], meter));
            }
        });
        // With no order yet the validation previews nothing; the decision
        // and the answer each quote both orders.
        preview_window(
            &state,
            fireblast,
            orders,
            drain_pending_cast_or_decide,
            |result| *result == halted,
        );
        preview_window(
            &state,
            fireblast,
            orders,
            |s| step(s, Action::ChooseEffectOption(0)),
            Result::is_ok,
        );
        step(&mut state, Action::ChooseEffectOption(0)).unwrap();
        order_offered = true;
    }
    let Decision::ChooseCostTargets { candidates, .. } =
        to_compound_decision(&mut state, fireblast)
    else {
        panic!("expected Fireblast's first cost target");
    };
    let pending = state.engine.pending_cast.clone().unwrap();
    let first = pending.graveyard_cost_first_v1.expect("the order is set");
    let costs = compound_cast_cost_v1::Costs::pending(&state, &pending, def).unwrap();
    // The exact quote: the decision offers what the payment preview offers.
    let validation = preview_steps(&state, |state, meter| {
        assert_eq!(
            validate_pending_cast_metered(state, &pending, meter),
            Ok(())
        );
    });
    let next = preview_steps(&state, |state, meter| {
        let Decision::ChooseCostTargets {
            candidates: quoted, ..
        } = costs.next(state, &pending, first, meter)
        else {
            panic!("the preview's cost-target decision");
        };
        assert_eq!(quoted, candidates);
    });
    let pick = candidates[0];
    let answer = preview_steps(&state, |state, meter| {
        assert!(costs.can_finish(state, &pending, first, &[pick], meter));
    });
    assert!(validation >= 1 && next >= 1 && answer >= 1);
    // The driver's cost-target decision (the validation, then the next
    // group's preview), then the answer (the stage gate's validation, its own
    // validation and the pick's check).
    preview_window(
        &state,
        fireblast,
        validation + next,
        drain_pending_cast_or_decide,
        |result| *result == halted,
    );
    preview_window(
        &state,
        fireblast,
        validation + validation + answer,
        |s| step(s, Action::ChooseCostTarget(pick)),
        Result::is_ok,
    );
    assert!(
        order_offered,
        "both payment orders of the retraced Fireblast"
    );
}

// ---------------------------------------------------------------------------
// 08a40dac6: a crossing in a copy's entry payment is no invalid continuation.
// ---------------------------------------------------------------------------

struct MoxCopy {
    state: GameState,
    reanimate: ObjectId,
    entrant: ObjectId,
    land: ObjectId,
    option: u16,
}

/// Reanimate returns Phyrexian Metamorph, which copies Mox Diamond: the
/// world at Mox Diamond's entry choice, with the option that discards
/// `land`.
fn reanimated_metamorph_at_the_mox_choice() -> MoxCopy {
    let island = crate::card_def::card_id_by_name("Island").unwrap();
    let mut state = GameState::new_from_libraries_environment_v2(
        &[island; 3],
        &[island; 3],
        crate::rl::card_name,
        17,
    );
    state.step = Step::Main1;
    let reanimate = put(&mut state, P0, "Reanimate", Zone::Hand);
    let entrant = put(&mut state, P0, "Phyrexian Metamorph", Zone::Graveyard);
    let donor = put(&mut state, P1, "Mox Diamond", Zone::Battlefield);
    let land = put(&mut state, P0, "Forest", Zone::Hand);
    assert_ne!(reanimate, ObjectId(0));
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(reanimate)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(entrant))).unwrap();
    for _ in 0..24 {
        let action = match advance_until_decision(&mut state) {
            Decision::ChooseEffectTargets { source, .. } if source == entrant => {
                Action::ChooseEffectTarget(Target::Object(donor))
            }
            Decision::ChooseEffectOption {
                source,
                option_count,
                ..
            } if source == entrant => {
                // Options: keep no land, then each land card in hand.
                let lands = crate::eternal_legacy_e7a_v1::hand_land_cards(&state, P0);
                assert_eq!(usize::from(option_count), 1 + lands.len());
                let option = 1 + lands.iter().position(|&card| card == land).unwrap();
                return MoxCopy {
                    state,
                    reanimate,
                    entrant,
                    land,
                    option: u16::try_from(option).unwrap(),
                };
            }
            Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => Action::Pass,
            other => panic!("expected Mox Diamond's entry choice for the copy: {other:?}"),
        };
        step(&mut state, action).unwrap();
    }
    panic!("Mox Diamond's entry choice was not issued");
}

/// One answer run: the world, the land discard's charge, the crossing
/// charge's call site, and the charges and writes after the crossing.
type MoxAnswer = (
    GameState,
    Option<(u64, bool)>,
    Option<String>,
    Vec<String>,
    Vec<&'static str>,
);

impl MoxCopy {
    fn answer(&self, start: u64) -> MoxAnswer {
        let mut state = self.state.clone();
        start_at(&mut state, start);
        watch_move(self.land, Zone::Hand, Zone::Graveyard);
        late_charges_v1::take();
        late_writes_v1::take();
        step(&mut state, Action::ChooseEffectOption(self.option)).unwrap();
        let site = late_charges_v1::crossing_site();
        (
            state,
            MOVE_CHARGE.take(),
            site,
            late_charges_v1::take(),
            late_writes_v1::take(),
        )
    }
}

#[test]
fn metamorph_mox_discard_or_payment_crossing_is_the_bound_halt() {
    let mox = reanimated_metamorph_at_the_mox_choice();
    let mox_def = crate::card_def::card_id_by_name("Mox Diamond").unwrap();
    let (control, receipt, _, _, _) = mox.answer(0);
    let (land_step, pilot_crossed) = receipt.expect("the copy pays Mox Diamond's land discard");
    assert!(!pilot_crossed);
    assert_eq!(control.engine.halted, None);
    let total = steps_since_decision_v1(&control);
    assert!((1..total).contains(&land_step), "{land_step} of {total}");
    assert_eq!(control.objects.get(mox.entrant).zone, Zone::Battlefield);
    assert_eq!(control.objects.get(mox.entrant).card_def, mox_def);
    assert_eq!(control.objects.get(mox.land).zone, Zone::Graveyard);

    let (fit, receipt, _, _, _) = mox.answer(STEP_BOUND_V1 - total);
    assert_eq!(receipt, Some((STEP_BOUND_V1 - total + land_step, false)));
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit.objects.get(mox.entrant).zone, Zone::Battlefield);

    // The land discard is step 65,537 first; then each later charge up to
    // the payment receipt (a copy provenance receipt) is.
    let mut payment_receipt = false;
    for later in 0..8 {
        let (mut stopped, receipt, site, late_charges, late_writes) =
            mox.answer(STEP_BOUND_V1 + 1 - land_step - later);
        assert_eq!(
            receipt,
            Some((STEP_BOUND_V1 + 1 - later, later == 0)),
            "crossing {later} charges after the discard"
        );
        assert!(late_charges.is_empty(), "{site:?}: {late_charges:?}");
        assert!(late_writes.is_empty(), "{site:?}: {late_writes:?}");
        assert_eq!(steps_since_decision_v1(&stopped), STEP_BOUND_V1 + 1);
        // Before 08a40dac6 this was an InvalidEffectContinuation halt.
        assert_eq!(
            stopped.engine.halted,
            Some((BOUND_HALT, mox.reanimate)),
            "crossing at {site:?}"
        );
        assert_ne!(stopped.objects.get(mox.entrant).zone, Zone::Battlefield);
        let events = stopped.engine.event_history.len();
        assert_eq!(
            advance_until_decision(&mut stopped),
            bound_halt(mox.reanimate)
        );
        assert_eq!(stopped.engine.event_history.len(), events);
        if site
            .as_deref()
            .is_some_and(|site| site.contains("copy_entry_v1.rs"))
        {
            payment_receipt = true;
            break;
        }
    }
    assert!(
        payment_receipt,
        "the copy's payment receipt was not reached"
    );
}

// ---------------------------------------------------------------------------
// #1709: payments beside an almost full pool. A pool holds 255 of each color.
// That is how the engine stores mana. The rules have no such limit.
// ---------------------------------------------------------------------------

/// The state as played, and saved and loaded.
fn live_and_reloaded(state: GameState) -> [GameState; 2] {
    let saved = serde_json::to_vec(&state).unwrap();
    [state, serde_json::from_slice(&saved).unwrap()]
}

/// Avalanche Riders' echo {3}{R}, paid by a Mountain under Wild Growth and
/// green mana from a full pool. The green goes first, which makes room for the
/// Aura's {G}. So a payment that stops at a tap has already spent it.
#[test]
fn issue1709_a_lands_payment_spends_its_green_before_the_tap() {
    let (red, green) = (ManaColor::R, ManaColor::G);
    for player in [P0, P1] {
        let mut state = world();
        let mountain = put(&mut state, player, "Mountain", Zone::Battlefield);
        let host = link(&state, mountain);
        let growth = put(&mut state, player, "Wild Growth", Zone::Battlefield);
        state.objects.get_mut(growth).v4.attached_to = Some(host);
        state.objects.get_mut(mountain).attachments.push(growth);
        state.players[player.index()].mana_pool[green.pool_index()] = 255;
        for state in live_and_reloaded(state) {
            assert!(can_pay_effect_mana(player, &[red], 3, &state));
            let pay = |s: &mut GameState| pay_effect_mana(player, &[red], 3, s);
            let mana = |made: ManaColor| CommittedEvent::ManaAdded {
                player,
                colors: vec![made],
            };
            for (receipt, red_left, green_left) in [
                (CommittedEvent::Tap { object: mountain }, 0, 252),
                (mana(red), 1, 252),
                (mana(green), 0, 253),
            ] {
                let (_, (crossed, stopped)) =
                    around_receipt(&state, pay, |event| *event == receipt);
                assert!(stopped.is_err(), "{player:?}, {receipt:?}: {stopped:?}");
                let mut left = [0; 6];
                left[red.pool_index()] = red_left;
                left[green.pool_index()] = green_left;
                let pool = crossed.players[player.index()].mana_pool;
                assert_eq!(pool, left, "{player:?}, {receipt:?}");
            }
            let mut paid = state.clone();
            assert_eq!(pay(&mut paid), Ok(true), "{player:?}");
            assert_eq!(paid.engine.halted, None, "{player:?}");
            let mut left = [0; 6];
            left[green.pool_index()] = 253;
            assert_eq!(paid.players[player.index()].mana_pool, left, "{player:?}");
        }
    }
}

/// Karmic Guide's echo, {3}{W}{W}.
fn pay_guide(
    player: PlayerId,
    state: &mut GameState,
) -> Result<bool, crate::step_bound_v1::BoundCrossedV1> {
    pay_effect_mana(player, &[ManaColor::W; 2], 3, state)
}

/// `green` green and `colorless` colorless mana.
fn green_and_colorless(green: u8, colorless: u8) -> [u8; 6] {
    let mut pool = [0; 6];
    pool[ManaColor::G.pool_index()] = green;
    pool[ManaColor::C.pool_index()] = colorless;
    pool
}

/// A known limit. Two creature Treasures make {W}{W}, and each adds {G} for
/// each Cub before the {3} is paid, for which there is colorless mana. The
/// payment is refused if that {G} doesn't fit, so each further Cub lowers the
/// most green it is made with by two. By the rules it could be paid. A refused
/// payment changes nothing. #1619 tests one Cub with 253 and 254 green.
#[test]
fn issue1709_each_cub_lowers_the_green_an_echo_is_paid_with() {
    for player in [P0, P1] {
        for (cubs, floating, payable) in [
            (1, 255, false),
            (2, 251, true),
            (2, 252, false),
            (2, 254, false),
            (2, 255, false),
            (3, 249, true),
            (3, 250, false),
            (3, 255, false),
        ] {
            let mut state = world();
            let treasures = cub_and_creature_treasures(&mut state, player, 2);
            for _ in 1..cubs {
                put(&mut state, player, "Badgermole Cub", Zone::Battlefield);
            }
            state.players[player.index()].mana_pool = green_and_colorless(floating, 5);
            for mut state in live_and_reloaded(state) {
                let label = format!("{player:?}, {cubs} Cubs, {floating} green");
                let white = [ManaColor::W; 2];
                let offered = can_pay_effect_mana(player, &white, 3, &state);
                assert_eq!(offered, payable, "{label}");
                let before = state.diagnostic_state_hash();
                let events = state.engine.event_history.len();
                assert_eq!(pay_guide(player, &mut state), Ok(payable), "{label}");
                assert_eq!(state.engine.halted, None, "{label}");
                let left = if payable {
                    green_and_colorless(255, 2)
                } else {
                    assert_eq!(state.diagnostic_state_hash(), before, "{label}");
                    assert_eq!(state.engine.event_history.len(), events, "{label}");
                    green_and_colorless(floating, 5)
                };
                assert_eq!(state.players[player.index()].mana_pool, left, "{label}");
                for &treasure in &treasures {
                    let stays = state.objects.get(treasure).zone == Zone::Battlefield;
                    assert_eq!(stays, !payable, "{label}");
                }
            }
        }
    }
}

/// The same echo with 253 green, the most one Cub leaves room for. The {3} is
/// spent after the last Treasure. Wherever the payment stops before that, all
/// the floating mana is still there.
#[test]
fn issue1709_a_stopped_echo_has_spent_no_floating_mana() {
    let white = ManaColor::W;
    for player in [P0, P1] {
        let mut state = world();
        let treasures = cub_and_creature_treasures(&mut state, player, 2);
        state.players[player.index()].mana_pool = green_and_colorless(253, 5);
        for state in live_and_reloaded(state) {
            let pay = |s: &mut GameState| pay_guide(player, s);
            let (first, second) = treasure_order(
                &state,
                |s| {
                    let _ = pay(s);
                },
                [treasures[0], treasures[1]],
            );
            for (treasure, earlier) in [(first, 0), (second, 1)] {
                // Its tap, sacrifice, move, own mana and {G}.
                for at in 0..5 {
                    let label = format!("{player:?}, {treasure:?}, receipt {at}");
                    // Both make {W}: the last tap tells which one this is.
                    let tapped = std::cell::Cell::new(None);
                    let receipt = |event: &CommittedEvent| {
                        if let CommittedEvent::Tap { object } = event {
                            tapped.set(Some(*object));
                        }
                        let made = if at == 3 { white } else { ManaColor::G };
                        match event {
                            CommittedEvent::ManaAdded { colors, .. } => {
                                at >= 3 && tapped.get() == Some(treasure) && *colors == [made]
                            }
                            _ => treasure_receipt(treasure, at)(event),
                        }
                    };
                    let ((fit, paid), (crossed, stopped)) =
                        at_bound(&state, treasure, pay, receipt);
                    assert_eq!(paid, Ok(true), "{label}");
                    let pool = fit.players[player.index()].mana_pool;
                    assert_eq!(pool, green_and_colorless(255, 2), "{label}");

                    assert!(stopped.is_err(), "{label}: {stopped:?}");
                    let mut left = green_and_colorless(253 + earlier + u8::from(at == 4), 5);
                    left[white.pool_index()] = u8::from(at >= 3);
                    let pool = crossed.players[player.index()].mana_pool;
                    assert_eq!(pool, left, "{label}");
                    if treasure == first {
                        let other = crossed.objects.get(second);
                        assert_eq!(other.zone, Zone::Battlefield, "{label}");
                        assert!(!other.tapped, "{label}");
                    }
                }
            }
        }
    }
}

/// Without a {G} for the Treasures the same echo is paid from a full pool: the
/// Cub has no abilities, it is the opponent's, or the Treasures are no
/// creatures.
#[test]
fn issue1709_treasures_that_add_no_green_pay_an_echo_from_a_full_pool() {
    for player in [P0, P1] {
        for case in ["a stung Cub", "an opponent's Cub", "noncreature Treasures"] {
            for floating in [254, 255] {
                let mut state = world();
                let treasures = if case == "noncreature Treasures" {
                    cub_and_creature_treasures(&mut state, player, 0);
                    [0; 2]
                        .map(|_| put(&mut state, player, "Treasure Token", Zone::Battlefield))
                        .to_vec()
                } else {
                    cub_and_creature_treasures(&mut state, player, 2)
                };
                if case == "a stung Cub" {
                    let wasp = put(&mut state, player, "The Wondrous Wasp", Zone::Battlefield);
                    sting_cub(&mut state, player, wasp);
                }
                if case == "an opponent's Cub" {
                    let opponent = player.opponent();
                    let cub = state.players[player.index()].battlefield.remove(0);
                    state.players[opponent.index()].battlefield.push(cub);
                    state.objects.get_mut(cub).controller = opponent;
                }
                state.players[player.index()].mana_pool = green_and_colorless(floating, 5);
                for mut state in live_and_reloaded(state) {
                    let label = format!("{player:?}, {case}, {floating} green");
                    let white = [ManaColor::W; 2];
                    assert!(can_pay_effect_mana(player, &white, 3, &state), "{label}");
                    assert_eq!(pay_guide(player, &mut state), Ok(true), "{label}");
                    assert_eq!(state.engine.halted, None, "{label}");
                    let pool = state.players[player.index()].mana_pool;
                    assert_eq!(pool, green_and_colorless(floating, 2), "{label}");
                    for &treasure in &treasures {
                        let zone = state.objects.get(treasure).zone;
                        assert_ne!(zone, Zone::Battlefield, "{label}");
                    }
                }
            }
        }
    }
}
