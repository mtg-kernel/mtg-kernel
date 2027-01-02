use super::*;
use crate::engine::t17_r12_open_sites_tests::at_bound;
use crate::eternal_cards_v1::e3::dungeons::{self, occurrences::RoomJournalV1};
use crate::eternal_cards_v1::owned_draws_v1::{denial, knowledge, portent, standstill, JournalV1};
use crate::policy_observation_v6::tests::put;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state =
        GameState::new_from_libraries(&[island; 16], &[island; 16], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state
}

fn pass_until(state: &mut GameState, ready: impl Fn(&GameState, &Decision) -> bool) -> Decision {
    for _ in 0..64 {
        let decision = advance_until_decision(state);
        if ready(state, &decision) {
            return decision;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.len() == 1 => {
                Action::ChooseTarget(legal_targets[0])
            }
            other => panic!("unexpected fixture decision: {other:?}"),
        };
        step(state, action).unwrap();
    }
    panic!("the fixture did not reach its decision");
}

fn attack(state: &mut GameState, attackers: &[ObjectId]) {
    assert!(matches!(
        pass_until(state, |_, decision| matches!(decision, Decision::DeclareAttackers { .. })),
        Decision::DeclareAttackers { eligible, .. }
            if attackers.iter().all(|attacker| eligible.contains(attacker))
    ));
    step(state, Action::DeclareAttackers(attackers.to_vec())).unwrap();
}

fn pay_from_pool(state: &mut GameState, player: PlayerId, color: ManaColor, generic: u8) {
    let pool = &mut state.players[player.index()].mana_pool;
    pool[color.pool_index()] = 1;
    pool[ManaColor::C.pool_index()] = generic;
}

fn answer_and_advance(state: &mut GameState, action: Action) -> Decision {
    step(state, action).unwrap();
    advance_until_decision_in_driver_v1(state)
}

fn bound_halt(source: ObjectId) -> Decision {
    Decision::Halted {
        mechanic: UnsupportedMechanic::StepBoundExceeded,
        source,
    }
}

fn move_receipt(event: &CommittedEvent, card: ObjectId, from: Zone, to: Zone) -> bool {
    matches!(event, CommittedEvent::ZoneChange { object, from: start, to: end, .. }
        if (*object, *start, *end) == (card, from, to))
}

fn journal(event: &CommittedEvent) -> Option<&JournalV1> {
    match event {
        CommittedEvent::EternalOwnedDrawV1 { journal } => Some(journal),
        _ => None,
    }
}

fn final_pass(state: &mut GameState, source: ObjectId, eligible: impl Fn(&GameState) -> bool) {
    pass_until(state, |state, decision| {
        matches!(decision, Decision::CastSpellOrPass { .. })
            && state.engine.priority_passes.contains(&true)
            && state.stack.last().is_some_and(|item| item.source == source)
            && eligible(state)
    });
}

#[test]
fn wheel_discard_crossing_skips_next_player_setup() {
    let mut state = world();
    let wheel = put(&mut state, P0, "Wheel of Fortune", Zone::Hand);
    let first = put(&mut state, P0, "Island", Zone::Hand);
    let second = put(&mut state, P1, "Island", Zone::Hand);
    pay_from_pool(&mut state, P0, ManaColor::R, 2);
    issue_and_step_for_test(&mut state, Action::CastSpell(wheel)).unwrap();
    final_pass(&mut state, wheel, |_| true);

    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        wheel,
        |state| answer_and_advance(state, Action::Pass),
        |event| move_receipt(event, first, Zone::Hand, Zone::Graveyard),
    );
    assert_eq!(fit.objects.get(second).zone, Zone::Graveyard);
    assert_eq!(fit.players[P1.index()].hand.len(), 7);
    assert_eq!(stopped, bound_halt(wheel));
    assert_eq!(crossed.objects.get(first).zone, Zone::Graveyard);
    assert_eq!(crossed.players[P1.index()].hand, [second]);
    assert_eq!(
        crossed.players[P1.index()].library,
        state.players[P1.index()].library
    );
}

fn expect_effect_target(state: &mut GameState, source: ObjectId, card: ObjectId, min_targets: u16) {
    let decision = pass_until(state, |_, decision| {
        matches!(decision, Decision::ChooseEffectTargets { .. })
    });
    assert!(matches!(
        decision,
        Decision::ChooseEffectTargets {
            source: resolving,
            min_targets: minimum,
            max_targets: 1,
            legal_targets,
            ..
        } if resolving == source && minimum == min_targets
            && legal_targets.contains(&Target::Object(card))
    ));
}

#[test]
fn inti_discard_crossing_stops_before_the_reflexive_trigger() {
    let mut state = world();
    let inti = put(
        &mut state,
        P0,
        "Inti, Seneschal of the Sun",
        Zone::Battlefield,
    );
    let attacker = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let discard = put(&mut state, P0, "Island", Zone::Hand);
    attack(&mut state, &[inti, attacker]);
    expect_effect_target(&mut state, inti, discard, 0);

    let ((_, completed), (crossed, stopped)) = at_bound(
        &state,
        inti,
        |state| answer_and_advance(state, Action::ChooseEffectTarget(Target::Object(discard))),
        |event| move_receipt(event, discard, Zone::Hand, Zone::Graveyard),
    );
    assert_eq!(stopped, bound_halt(inti));
    assert_eq!(crossed.objects.get(discard).zone, Zone::Graveyard);
    let Decision::OrderTriggers { pending, .. } = completed else {
        panic!("Inti's discard must offer an order for its two triggers");
    };
    assert!(pending
        .iter()
        .any(|trigger| trigger.source == inti
            && trigger.target_spec == TargetSpec::AttackingCreature));
    assert!(crossed
        .engine
        .pending_triggers
        .iter()
        .all(|trigger| trigger.source != inti
            || trigger.target_spec != TargetSpec::AttackingCreature));
}

#[test]
fn malcolm_discard_crossing_stops_before_the_cast_probe() {
    let mut state = world();
    let malcolm = put(
        &mut state,
        P0,
        "Malcolm, Alluring Scoundrel",
        Zone::Battlefield,
    );
    let discard = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    let link = crate::state::ObjectLinkV4 {
        object: malcolm,
        zone_change_count: state.objects.get(malcolm).zone_change_count,
    };
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .c7a
        .chorus_counters
        .push((link, 3));
    attack(&mut state, &[malcolm]);
    expect_effect_target(&mut state, malcolm, discard, 1);
    assert_eq!(
        crate::eternal_cube_c7a_v1::chorus_counters(&state, malcolm),
        4
    );

    let ((fit, completed), (crossed, stopped)) = at_bound(
        &state,
        malcolm,
        |state| answer_and_advance(state, Action::ChooseEffectTarget(Target::Object(discard))),
        |event| move_receipt(event, discard, Zone::Hand, Zone::Graveyard),
    );
    assert!(matches!(
        completed,
        Decision::ChooseEffectTargets { min_targets: 0, legal_targets, .. }
            if legal_targets == [Target::Object(discard)]
    ));
    assert_eq!(
        fit.eternal_v1.as_ref().unwrap().c7a.malcolm_free_casts[0].object,
        discard
    );
    assert_eq!(stopped, bound_halt(malcolm));
    assert_eq!(crossed.objects.get(discard).zone, Zone::Graveyard);
    assert!(crossed
        .eternal_v1
        .as_ref()
        .unwrap()
        .c7a
        .malcolm_free_casts
        .is_empty());
}

#[test]
fn formidable_speaker_discard_crossing_stops_before_the_search_frame() {
    let mut state = world();
    let creature = put(&mut state, P0, "Llanowar Elves", Zone::Library);
    let speaker = put(&mut state, P0, "Formidable Speaker", Zone::Hand);
    let discard = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pay_from_pool(&mut state, P0, ManaColor::G, 2);
    issue_and_step_for_test(&mut state, Action::CastSpell(speaker)).unwrap();
    expect_effect_target(&mut state, speaker, discard, 0);

    let ((_, completed), (crossed, stopped)) = at_bound(
        &state,
        speaker,
        |state| answer_and_advance(state, Action::ChooseEffectTarget(Target::Object(discard))),
        |event| move_receipt(event, discard, Zone::Hand, Zone::Graveyard),
    );
    assert!(matches!(
        completed,
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets == [Target::Object(creature)]
    ));
    assert_eq!(stopped, bound_halt(speaker));
    assert_eq!(crossed.objects.get(discard).zone, Zone::Graveyard);
    assert_eq!(
        crossed.players[P0.index()].library,
        state.players[P0.index()].library
    );
}

#[test]
fn revealing_eye_discard_crossing_stops_before_the_draw_frame() {
    let mut state = world();
    let curtains = put(&mut state, P0, "Concealing Curtains", Zone::Battlefield);
    let discard = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pay_from_pool(&mut state, P0, ManaColor::B, 2);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(curtains, 0)).unwrap();
    expect_effect_target(&mut state, curtains, discard, 0);

    let ((fit, completed), (crossed, stopped)) = at_bound(
        &state,
        curtains,
        |state| answer_and_advance(state, Action::ChooseEffectTarget(Target::Object(discard))),
        |event| move_receipt(event, discard, Zone::Hand, Zone::Graveyard),
    );
    assert!(matches!(completed, Decision::CastSpellOrPass { .. }));
    assert_eq!(
        fit.players[P1.index()].hand,
        [state.players[P1.index()].library[0]]
    );
    assert_eq!(stopped, bound_halt(curtains));
    assert_eq!(crossed.objects.get(discard).zone, Zone::Graveyard);
    assert!(crossed.players[P1.index()].hand.is_empty());
    assert_eq!(
        crossed.players[P1.index()].library,
        state.players[P1.index()].library
    );
}

#[test]
fn iceberg_sacrifice_crossing_stops_before_the_move_or_scry_frame() {
    let mut state = world();
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Battlefield);
    state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 3;
    issue_and_step_for_test(&mut state, Action::ActivateAbility(iceberg, 0)).unwrap();
    final_pass(&mut state, iceberg, |_| true);

    for (move_is_crossing, expected_zone) in [(false, Zone::Battlefield), (true, Zone::Graveyard)] {
        let ((fit, completed), (crossed, stopped)) = at_bound(
            &state,
            iceberg,
            |state| answer_and_advance(state, Action::Pass),
            |event| {
                if move_is_crossing {
                    move_receipt(event, iceberg, Zone::Battlefield, Zone::Graveyard)
                } else {
                    matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == iceberg)
                }
            },
        );
        assert_eq!(fit.objects.get(iceberg).zone, Zone::Graveyard);
        assert!(
            matches!(completed, Decision::ChooseEffectTargets { source, .. } if source == iceberg)
        );
        assert_eq!(stopped, bound_halt(iceberg));
        assert_eq!(crossed.objects.get(iceberg).zone, expected_zone);
        assert_eq!(
            crossed.players[P0.index()].library,
            state.players[P0.index()].library
        );
    }
}

fn cast_acererak(state: &mut GameState) -> ObjectId {
    let acererak = put(state, P0, dungeons::ACERERAK, Zone::Hand);
    if !crate::eternal_cards_v1::e3::aluren_flash(state, acererak) {
        pay_from_pool(state, P0, ManaColor::B, 2);
    }
    issue_and_step_for_test(state, Action::CastSpell(acererak)).unwrap();
    acererak
}

fn venture_choice(state: &mut GameState, source: ObjectId, count: u16) {
    let decision = pass_until(state, |_, decision| {
        matches!(decision, Decision::ChooseEffectOption { .. })
    });
    assert!(matches!(
        decision,
        Decision::ChooseEffectOption { source: offered, option_count, .. }
            if offered == source && option_count == count
    ));
}

fn dungeon_room_at_priority(
    state: &mut GameState,
    dungeon: u16,
    previous: u16,
    next: Option<u16>,
) -> ObjectId {
    let marker = &mut state.players[P0.index()].dungeon;
    marker.dungeon_id = Some(dungeon);
    marker.room_id = Some(previous);
    let acererak = cast_acererak(state);
    if let Some(option) = next {
        venture_choice(state, acererak, 2);
        step(state, Action::ChooseEffectOption(option)).unwrap();
    }
    pass_until(state, |state, decision| {
        matches!(decision, Decision::CastSpellOrPass { player: P0, .. })
            && state
                .stack
                .last()
                .is_some_and(|item| item.source == acererak)
            && state.objects.get(acererak).zone == Zone::Hand
            && state.players[P0.index()].dungeon.room_id != Some(previous)
    });
    acererak
}

fn dungeon_room(state: &mut GameState, dungeon: u16, previous: u16, next: Option<u16>) -> ObjectId {
    let acererak = dungeon_room_at_priority(state, dungeon, previous, next);
    final_pass(state, acererak, |_| true);
    acererak
}

#[test]
fn disruptor_flute_entry_crossing_stops_before_recording_the_name() {
    let mut state = world();
    let flute = put(&mut state, P0, "Disruptor Flute", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(flute)).unwrap();

    let named = card_def::card_id_by_name("Strip Mine").unwrap();
    let named = crate::eternal_lurrus_v1::ChosenCardNameV1::Front(named);
    let groups = crate::eternal_vintage_v1::nameable_cards();
    let group = groups.iter().position(|names| names.contains(&named));
    let group = group.unwrap();
    let index = groups[group].iter().position(|&name| name == named);
    let index = index.unwrap();
    let expect_choice = |state: &mut GameState, count: usize| {
        let prompt = pass_until(state, |_, decision| {
            matches!(decision, Decision::ChooseEffectOption { .. })
        });
        assert!(matches!(prompt,
            Decision::ChooseEffectOption { player: P0, source, option_count }
            if source == flute && usize::from(option_count) == count));
    };
    expect_choice(&mut state, groups.len());
    step(&mut state, Action::ChooseEffectOption(group as u16)).unwrap();
    expect_choice(&mut state, groups[group].len());
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        flute,
        |state| answer_and_advance(state, Action::ChooseEffectOption(index as u16)),
        |event| move_receipt(event, flute, Zone::Stack, Zone::Battlefield),
    );
    assert_eq!(stopped, bound_halt(flute));
    let live = fit.objects.get(flute);
    let link = crate::state::ObjectLinkV4 {
        object: flute,
        zone_change_count: live.zone_change_count,
    };
    assert_eq!(live.zone, Zone::Battlefield);
    assert_eq!(
        fit.eternal_v1.as_ref().unwrap().s1a.flute_names,
        [(link, named)]
    );
    assert!(crossed
        .eternal_v1
        .as_ref()
        .is_none_or(|e| e.s1a.flute_names.is_empty()));
}

#[test]
fn venture_return_crossing_stops_before_offering_the_dungeon() {
    let mut state = world();
    let acererak = cast_acererak(&mut state);
    final_pass(&mut state, acererak, |s| {
        s.objects.get(acererak).zone == Zone::Battlefield
    });
    let ((fit, offered), (crossed, stopped)) = at_bound(
        &state,
        acererak,
        |s| answer_and_advance(s, Action::Pass),
        |event| move_receipt(event, acererak, Zone::Battlefield, Zone::Hand),
    );
    assert!(
        matches!(offered, Decision::ChooseEffectOption { source, option_count: 3, .. } if source == acererak)
    );
    assert_eq!(fit.objects.get(acererak).zone, Zone::Hand);
    assert_eq!(stopped, bound_halt(acererak));
    assert_eq!(crossed.objects.get(acererak).zone, Zone::Hand);
    assert!(crossed.players[P0.index()].dungeon.dungeon_id.is_none());
}

#[test]
fn attacking_creature_entry_crossing_stops_before_tapping_and_randomizing() {
    let mut state = world();
    let source = put(
        &mut state,
        P0,
        "Raph & Mikey, Troublemakers",
        Zone::Battlefield,
    );
    let creature = put(&mut state, P0, "Street Wraith", Zone::Library);
    let library = &mut state.players[P0.index()].library;
    let last = library.len() - 1;
    library.swap(2, last);
    let original = library.clone();
    attack(&mut state, &[source]);
    final_pass(&mut state, source, |_| true);
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        source,
        |s| answer_and_advance(s, Action::Pass),
        |event| move_receipt(event, creature, Zone::Library, Zone::Battlefield),
    );
    assert!(fit.objects.get(creature).tapped);
    assert!(fit.engine.combat.attackers.contains(&creature));
    assert_eq!(
        &fit.players[P0.index()].library[..original.len() - 3],
        &original[3..]
    );
    assert_ne!(fit.legacy_rng(), state.legacy_rng());
    assert_eq!(stopped, bound_halt(source));
    assert_eq!(crossed.objects.get(creature).zone, Zone::Battlefield);
    assert!(!crossed.objects.get(creature).tapped);
    assert_eq!(crossed.engine.combat.attackers, [source]);
    assert_eq!(&crossed.players[P0.index()].library[..2], &original[..2]);
    assert_eq!(crossed.legacy_rng(), state.legacy_rng());
}

#[test]
fn dungeon_entry_receipt_crossing_keeps_the_prior_room_marker() {
    let mut state = world();
    let acererak = cast_acererak(&mut state);
    venture_choice(&mut state, acererak, 3);

    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        acererak,
        |state| answer_and_advance(state, Action::ChooseEffectOption(2)),
        |event| {
            matches!(
                journal(event),
                Some(JournalV1::DungeonRoomV1(RoomJournalV1::Entered(_)))
            )
        },
    );
    assert_eq!(fit.players[P0.index()].dungeon.room_id, Some(1));
    assert_eq!(stopped, bound_halt(acererak));
    assert_eq!(crossed.players[P0.index()].dungeon.room_id, None);
    assert_eq!(crossed.players[P0.index()].dungeon.dungeon_id, None);
}

#[test]
fn undercity_trigger_receipt_crossing_keeps_the_prior_room_marker() {
    let mut state = world();
    let plume = put(&mut state, P0, "White Plume Adventurer", Zone::Hand);
    pay_from_pool(&mut state, P0, ManaColor::W, 2);
    issue_and_step_for_test(&mut state, Action::CastSpell(plume)).unwrap();
    // Resolving the venture trigger enters the room and commits its trigger receipt.
    final_pass(&mut state, plume, |state| {
        matches!(
            state.stack.last().and_then(|item| item.inline_effect.as_ref()),
            Some(EffectOp::ResolveInitiativeTrigger { binding })
                if binding.kind == InitiativeTriggerKindV1::VentureAfterTaking
        )
    });
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        plume,
        |state| answer_and_advance(state, Action::Pass),
        |event| {
            matches!(
                event,
                CommittedEvent::InitiativeTrigger { binding }
                    if matches!(binding.kind, InitiativeTriggerKindV1::UndercityRoomBoundV1 { .. })
            )
        },
    );
    assert!(fit.players[P0.index()].dungeon.room_id.is_some());
    assert_eq!(stopped, bound_halt(plume));
    assert_eq!(crossed.players[P0.index()].dungeon.room_id, None);
    assert_eq!(crossed.players[P0.index()].dungeon.dungeon_id, None);
}

fn room_removed(event: &CommittedEvent) -> bool {
    matches!(
        journal(event),
        Some(JournalV1::DungeonRoomV1(RoomJournalV1::Removed { .. }))
    )
}

#[test]
fn dungeon_removal_receipt_crossing_stops_before_the_second_player() {
    let mut state = world();
    let acererak = dungeon_room(&mut state, dungeons::LOST_MINE_OF_PHANDELVER, 5, None);
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        acererak,
        |state| answer_and_advance(state, Action::Pass),
        room_removed,
    );
    assert_eq!(fit.players[P0.index()].dungeon.room_id, None);
    assert_eq!(
        fit.players[P0.index()].dungeon.completed_dungeons,
        [dungeons::LOST_MINE_OF_PHANDELVER]
    );
    assert_eq!(stopped, bound_halt(acererak));
    assert_eq!(crossed.players[P0.index()].dungeon.room_id, None);
    assert_eq!(
        crossed.players[P0.index()].dungeon.completed_dungeons,
        [dungeons::LOST_MINE_OF_PHANDELVER]
    );
}

#[test]
fn undercity_venture_stops_when_the_previous_dungeon_is_removed() {
    let mut state = world();
    put(&mut state, P0, "Aluren", Zone::Battlefield);
    let plume = put(&mut state, P0, "White Plume Adventurer", Zone::Hand);
    // Take the initiative with the Mine's last room ability still on the stack.
    let acererak = dungeon_room_at_priority(&mut state, dungeons::LOST_MINE_OF_PHANDELVER, 5, None);
    step(&mut state, Action::CastSpell(plume)).unwrap();
    final_pass(&mut state, plume, |state| {
        matches!(
            state.stack.last().and_then(|item| item.inline_effect.as_ref()),
            Some(EffectOp::ResolveInitiativeTrigger { binding })
                if binding.kind == InitiativeTriggerKindV1::VentureAfterTaking
        )
    });
    assert_eq!(state.stack.first().unwrap().source, acererak);
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        plume,
        |state| answer_and_advance(state, Action::Pass),
        room_removed,
    );
    for branch in [&fit, &crossed] {
        assert_eq!(
            branch.players[P0.index()].dungeon.completed_dungeons,
            [dungeons::LOST_MINE_OF_PHANDELVER]
        );
    }
    let entered = &fit.players[P0.index()].dungeon;
    assert_eq!(
        entered.dungeon_id,
        Some(crate::state::UNDERCITY_DUNGEON_ID_V1)
    );
    assert_eq!(
        entered.room_id,
        Some(crate::state::UndercityRoomV1::SecretEntrance.stable_id())
    );
    assert_eq!(stopped, bound_halt(plume));
    assert_eq!(crossed.players[P0.index()].dungeon.dungeon_id, None);
    assert_eq!(crossed.players[P0.index()].dungeon.room_id, None);
}

#[test]
fn new_venture_removal_crossing_stops_before_scanning_next_rooms() {
    let mut state = world();
    put(&mut state, P0, "Aluren", Zone::Battlefield);
    let acererak = dungeon_room_at_priority(&mut state, dungeons::LOST_MINE_OF_PHANDELVER, 5, None);
    step(&mut state, Action::CastSpell(acererak)).unwrap();
    final_pass(&mut state, acererak, |state| {
        state.objects.get(acererak).zone == Zone::Battlefield && state.stack.len() == 2
    });
    let ((fit, completed), (crossed, stopped)) = at_bound(
        &state,
        acererak,
        |state| answer_and_advance(state, Action::Pass),
        room_removed,
    );
    assert!(matches!(
        completed,
        Decision::ChooseEffectOption {
            option_count: 3,
            ..
        }
    ));
    assert_eq!(fit.players[P0.index()].dungeon.room_id, None);
    assert_eq!(stopped, bound_halt(acererak));
    assert_eq!(crossed.players[P0.index()].dungeon.room_id, None);
}

#[test]
fn trapped_entry_crossing_stops_before_the_second_player() {
    let mut state = world();
    let acererak = cast_acererak(&mut state);
    venture_choice(&mut state, acererak, 3);
    step(&mut state, Action::ChooseEffectOption(2)).unwrap();
    final_pass(&mut state, acererak, |state| {
        state.objects.get(acererak).zone == Zone::Hand
    });
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        acererak,
        |state| answer_and_advance(state, Action::Pass),
        |event| {
            matches!(
                event,
                CommittedEvent::LifeLoss {
                    player: P0,
                    amount: 1
                }
            )
        },
    );
    assert_eq!(
        fit.players[P0.index()].life,
        state.players[P0.index()].life - 1
    );
    assert_eq!(
        fit.players[P1.index()].life,
        state.players[P1.index()].life - 1
    );
    assert_eq!(stopped, bound_halt(acererak));
    assert_eq!(
        crossed.players[P0.index()].life,
        fit.players[P0.index()].life
    );
    assert_eq!(
        crossed.players[P1.index()].life,
        state.players[P1.index()].life
    );
}

#[test]
fn runestone_caverns_crossing_stops_before_the_play_permission() {
    let mut state = world();
    let acererak = dungeon_room(&mut state, dungeons::DUNGEON_OF_THE_MAD_MAGE, 5, Some(0));
    let top = state.players[P0.index()].library[0];
    let second = state.players[P0.index()].library[1];
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        acererak,
        |state| answer_and_advance(state, Action::Pass),
        |event| move_receipt(event, top, Zone::Library, Zone::Exile),
    );
    assert_eq!(fit.objects.get(second).zone, Zone::Exile);
    assert!(fit
        .engine
        .exile_play_permissions
        .iter()
        .any(|p| p.object == top));
    assert_eq!(stopped, bound_halt(acererak));
    assert_eq!(crossed.objects.get(top).zone, Zone::Exile);
    assert_eq!(crossed.objects.get(second).zone, Zone::Library);
    assert_eq!(
        crossed.engine.exile_play_permissions,
        state.engine.exile_play_permissions
    );
}

#[test]
fn muirals_graveyard_crossing_stops_before_the_second_token() {
    let mut state = world();
    let acererak = dungeon_room(&mut state, dungeons::DUNGEON_OF_THE_MAD_MAGE, 5, Some(1));
    let skeleton = card_def::card_id_by_name("Black Skeleton Token").unwrap();
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        acererak,
        |state| answer_and_advance(state, Action::Pass),
        |event| matches!(event, CommittedEvent::CreateToken { token_def, .. } if *token_def == skeleton),
    );
    assert_eq!(fit.players[P0.index()].battlefield.len(), 2);
    assert_eq!(stopped, bound_halt(acererak));
    assert_eq!(crossed.players[P0.index()].battlefield.len(), 1);
    assert_eq!(
        crossed
            .objects
            .get(crossed.players[P0.index()].battlefield[0])
            .card_def,
        skeleton
    );
}

#[test]
fn veils_of_fear_crossing_stops_before_the_second_discard() {
    let mut state = world();
    let first = put(&mut state, P0, "Island", Zone::Hand);
    let second = put(&mut state, P1, "Island", Zone::Hand);
    let acererak = dungeon_room(&mut state, dungeons::TOMB_OF_ANNIHILATION, 1, Some(0));
    expect_effect_target(&mut state, acererak, first, 0);
    step(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(first)),
    )
    .unwrap();
    expect_effect_target(&mut state, acererak, second, 0);

    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        acererak,
        |state| answer_and_advance(state, Action::ChooseEffectTarget(Target::Object(second))),
        |event| move_receipt(event, first, Zone::Hand, Zone::Graveyard),
    );
    assert_eq!(fit.objects.get(second).zone, Zone::Graveyard);
    assert_eq!(stopped, bound_halt(acererak));
    assert_eq!(crossed.objects.get(first).zone, Zone::Graveyard);
    assert_eq!(crossed.objects.get(second).zone, Zone::Hand);
}

#[test]
fn sandfall_cell_crossing_stops_before_the_sacrifice_move() {
    let mut state = world();
    let first = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let second = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let acererak = dungeon_room(&mut state, dungeons::TOMB_OF_ANNIHILATION, 2, None);
    expect_effect_target(&mut state, acererak, first, 0);
    step(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(first)),
    )
    .unwrap();
    expect_effect_target(&mut state, acererak, second, 0);

    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        acererak,
        |state| answer_and_advance(state, Action::ChooseEffectTarget(Target::Object(second))),
        |event| matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == first),
    );
    assert_eq!(fit.objects.get(first).zone, Zone::Graveyard);
    assert_eq!(fit.objects.get(second).zone, Zone::Graveyard);
    assert_eq!(stopped, bound_halt(acererak));
    assert_eq!(crossed.objects.get(first).zone, Zone::Battlefield);
    assert_eq!(crossed.objects.get(second).zone, Zone::Battlefield);
}

#[test]
fn oubliette_discard_crossing_stops_before_the_sacrifice_setup() {
    let mut state = world();
    let discard = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let creature = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let artifact = put(&mut state, P0, "Mind Stone", Zone::Battlefield);
    let land = put(&mut state, P0, "Forest", Zone::Battlefield);
    let acererak = dungeon_room(&mut state, dungeons::TOMB_OF_ANNIHILATION, 1, Some(1));
    for card in [discard, creature, artifact] {
        expect_effect_target(&mut state, acererak, card, 1);
        step(&mut state, Action::ChooseEffectTarget(Target::Object(card))).unwrap();
    }
    expect_effect_target(&mut state, acererak, land, 1);
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        acererak,
        |state| answer_and_advance(state, Action::ChooseEffectTarget(Target::Object(land))),
        |event| move_receipt(event, discard, Zone::Hand, Zone::Graveyard),
    );
    assert_eq!(stopped, bound_halt(acererak));
    for permanent in [creature, artifact, land] {
        assert_eq!(fit.objects.get(permanent).zone, Zone::Graveyard);
        assert_eq!(crossed.objects.get(permanent).zone, Zone::Battlefield);
    }
}

#[test]
fn mad_wizard_receipt_crossings_stop_before_the_next_reveal_or_cast_menu() {
    let mut state = world();
    let creature = put(&mut state, P0, "Llanowar Elves", Zone::Library);
    state.players[P0.index()].library.rotate_right(1);
    let next = state.players[P0.index()].library[1];
    let acererak = dungeon_room(&mut state, dungeons::DUNGEON_OF_THE_MAD_MAGE, 8, None);

    for finished in [false, true] {
        let ((fit, completed), (crossed, stopped)) = at_bound(
            &state,
            acererak,
            |state| answer_and_advance(state, Action::Pass),
            |event| {
                if finished {
                    matches!(journal(event), Some(JournalV1::RoomDrawFinishedV1 { .. }))
                } else {
                    matches!(journal(event), Some(JournalV1::RoomDrawRevealedV1 { card, .. })
                        if card.object == creature)
                }
            },
        );
        assert!(matches!(
            completed,
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets == [Target::Object(creature)]
        ));
        let knows_next = |state: &GameState| {
            state
                .known_hand_cards(P1, P0)
                .iter()
                .any(|known| known.object == next)
        };
        assert!(knows_next(&fit));
        assert_eq!(stopped, bound_halt(acererak));
        assert_eq!(knows_next(&crossed), finished);
    }
}

#[test]
fn mad_wizard_answer_receipt_crossing_stops_before_staging_the_cast() {
    let mut state = world();
    let creature = put(&mut state, P0, "Llanowar Elves", Zone::Library);
    state.players[P0.index()].library.rotate_right(1);
    let acererak = dungeon_room(&mut state, dungeons::DUNGEON_OF_THE_MAD_MAGE, 8, None);
    expect_effect_target(&mut state, acererak, creature, 0);
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        acererak,
        |state| answer_and_advance(state, Action::ChooseEffectTarget(Target::Object(creature))),
        |event| matches!(journal(event), Some(JournalV1::RoomDrawAnsweredV1 { .. })),
    );
    assert!(fit.stack.iter().any(|item| item.source == creature));
    assert_eq!(stopped, bound_halt(acererak));
    assert_eq!(crossed.objects.get(creature).zone, Zone::Hand);
    assert!(crossed
        .standard_v1
        .as_ref()
        .is_none_or(|standard| standard.resolution_play.is_none()));
}

fn offer_spell_target(state: &mut GameState, player: PlayerId, spell: ObjectId, target: Target) {
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { player: actor, .. } if actor == player
    ));
    step(state, Action::CastSpell(spell)).unwrap();
    let mut decision = advance_until_decision(state);
    if matches!(decision, Decision::ChooseCastMode { .. }) {
        step(state, Action::ChooseCastMode(CastMode::Normal)).unwrap();
        decision = advance_until_decision(state);
    }
    assert!(matches!(
        decision,
        Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&target)
    ));
}

fn cast_targeted(state: &mut GameState, player: PlayerId, spell: ObjectId, target: Target) {
    offer_spell_target(state, player, spell, target);
    step(state, Action::ChooseTarget(target)).unwrap();
}

#[test]
fn portent_paid_receipt_crossing_stops_the_cast_dispatch() {
    let mut state = world();
    let portent = put(&mut state, P0, "Portent", Zone::Hand);
    pay_from_pool(&mut state, P0, ManaColor::U, 0);
    offer_spell_target(&mut state, P0, portent, Target::Player(P1));
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        portent,
        |state| answer_and_advance(state, Action::ChooseTarget(Target::Player(P1))),
        |event| {
            matches!(
                journal(event),
                Some(JournalV1::PortentV1(portent::JournalV1::Paid { .. }))
            )
        },
    );
    assert_eq!(fit.objects.get(portent).zone, Zone::Stack);
    assert_eq!(stopped, bound_halt(portent));
    assert_eq!(crossed.objects.get(portent).zone, Zone::Stack);
}

#[test]
fn portent_retarget_crime_stops_before_refreshing_the_paid_digest() {
    use crate::step_bound_v1::late_reads_v1;

    let mut state = world();
    let spell = put(&mut state, P0, "Portent", Zone::Hand);
    let redirect = put(&mut state, P0, "Misdirection", Zone::Hand);
    let pitch = put(&mut state, P0, "Brainstorm", Zone::Hand);
    pay_from_pool(&mut state, P0, ManaColor::U, 0);
    cast_targeted(&mut state, P0, spell, Target::Player(P0));
    assert!(matches!(advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, castable_spells, .. }
            if castable_spells.contains(&redirect)));
    let row = state.stack.last().unwrap().v4.stack_item_id;
    let paid = portent::retarget_binding(&state, row).unwrap();
    step(&mut state, Action::CastSpell(redirect)).unwrap();
    for _ in 0..8 {
        let action = match advance_until_decision(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(spell)));
                Action::ChooseTarget(Target::Object(spell))
            }
            Decision::ChooseCostTargets { candidates, .. } => {
                assert!(candidates.contains(&pitch));
                Action::ChooseCostTarget(pitch)
            }
            Decision::CastSpellOrPass { .. } => break,
            other => panic!("Misdirection cast: {other:?}"),
        };
        step(&mut state, action).unwrap();
    }
    assert_eq!(state.objects.get(pitch).zone, Zone::Exile);
    assert!(matches!(
        pass_until(&mut state, |_, d| matches!(d, Decision::ChooseEffectTargets { .. })),
        Decision::ChooseEffectTargets { legal_targets, .. } if legal_targets == [Target::Player(P1)]
    ));
    let ((fit, _), (crossed, halted)) = at_bound(
        &state,
        redirect,
        |branch| {
            late_reads_v1::take();
            answer_and_advance(branch, Action::ChooseEffectTarget(Target::Player(P1)))
        },
        |event| {
            matches!(event, CommittedEvent::CrimeCommitted {
            player: P0, targeting_stack_item
        } if *targeting_stack_item == row)
        },
    );
    assert!(late_reads_v1::take().is_empty());
    assert_eq!(halted, bound_halt(redirect));
    assert_eq!(portent::retarget_binding(&fit, row), Some(paid));
    let recorded = |world: &GameState| {
        world.engine.event_history.iter().any(|event| {
            matches!(journal(event), Some(JournalV1::PortentV1(
            portent::JournalV1::Retargeted { paid_at, .. }
        )) if *paid_at == paid)
        })
    };
    assert!(recorded(&fit));
    assert!(!recorded(&crossed));
}

#[test]
fn portent_look_receipt_crossing_stops_before_revealing_the_top_card() {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state =
        GameState::new_from_libraries(&[island; 16], &[island], crate::rl::card_name, 17);
    state.step = Step::Main1;
    let top = state.players[P1.index()].library[0];
    let portent = put(&mut state, P0, "Portent", Zone::Hand);
    pay_from_pool(&mut state, P0, ManaColor::U, 0);
    cast_targeted(&mut state, P0, portent, Target::Player(P1));
    final_pass(&mut state, portent, |_| true);
    let ((fit, completed), (crossed, stopped)) = at_bound(
        &state,
        portent,
        |state| answer_and_advance(state, Action::Pass),
        |event| {
            matches!(
                journal(event),
                Some(JournalV1::PortentV1(portent::JournalV1::Look { .. }))
            )
        },
    );
    assert!(matches!(
        completed,
        Decision::ChooseEffectOption {
            option_count: 2,
            ..
        }
    ));
    assert!(fit
        .known_library_cards(P0, P1)
        .iter()
        .any(|known| known.object == top));
    assert_eq!(stopped, bound_halt(portent));
    assert!(crossed.known_library_cards(P0, P1).is_empty());
}

fn arcane_denial_offer(state: &mut GameState) -> (ObjectId, Target) {
    let bolt = put(state, P0, "Lightning Bolt", Zone::Hand);
    let denial = put(state, P1, "Arcane Denial", Zone::Hand);
    pay_from_pool(state, P0, ManaColor::R, 0);
    pay_from_pool(state, P1, ManaColor::U, 1);
    cast_targeted(state, P0, bolt, Target::Player(P1));
    pass_until(state, |_, decision| {
        matches!(decision, Decision::CastSpellOrPass { player: P1, .. })
    });
    let target = Target::Object(bolt);
    offer_spell_target(state, P1, denial, target);
    (denial, target)
}

#[test]
fn arcane_denial_borrowed_row_preserves_all_three_membership_checks_after_pop() {
    let mut state = world();
    let (source, target) = arcane_denial_offer(&mut state);
    step(&mut state, Action::ChooseTarget(target)).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P1, .. }
    ));
    assert!(state.engine.pending_cast.is_none());
    let row = state.stack.pop().unwrap();
    assert_eq!(row.source, source);
    assert!(state.engine.event_history.iter().any(|event| matches!(
        journal(event),
        Some(JournalV1::DenialV1(denial::JournalV1::Paid { item, .. }))
            if *item == row.v4.stack_item_id
    )));
    assert_eq!(state.stack.len(), 1);
    assert_eq!(target, Target::Object(state.stack[0].source));

    // Exercise the published source check after removal, beyond the driver's
    // preflight. The resolving row is the only evidence of membership.
    let with_loan =
        |state: &GameState| validate_spell_stack_source_inner(state, &row, true, Some(&row));
    with_loan(&state).unwrap();
    assert_eq!(
        validate_spell_stack_source_inner(&state, &row, true, None).unwrap_err(),
        "spell source has no live stack membership"
    );

    // Give the remaining Bolt exactly one of Denial's three identities.
    let mut same_id = state.clone();
    same_id.stack[0].v4.stack_item_id = row.v4.stack_item_id;
    assert_eq!(
        with_loan(&same_id).unwrap_err(),
        "spell source has duplicate stack-incarnation membership"
    );

    let mut same_source = state.clone();
    let mut other_incarnation = row.v4.source_contract.unwrap();
    other_incarnation.zone_change_count += 1;
    same_source.stack[0].source = source;
    same_source.stack[0].v4.source_contract = Some(other_incarnation);
    assert_eq!(
        with_loan(&same_source).unwrap_err(),
        "spell source has duplicate physical-source membership"
    );

    let mut same_contract = state;
    same_contract.stack[0].v4.source_contract = row.v4.source_contract;
    assert_eq!(
        with_loan(&same_contract).unwrap_err(),
        "spell source contract has duplicate live spell membership"
    );
}

#[test]
fn arcane_denial_paid_receipt_crossing_stops_the_cast_dispatch() {
    let mut state = world();
    let (denial, target) = arcane_denial_offer(&mut state);
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        denial,
        |state| answer_and_advance(state, Action::ChooseTarget(target)),
        |event| {
            matches!(
                journal(event),
                Some(JournalV1::DenialV1(denial::JournalV1::Paid { .. }))
            )
        },
    );
    assert_eq!(fit.objects.get(denial).zone, Zone::Stack);
    assert_eq!(stopped, bound_halt(denial));
    assert_eq!(crossed.objects.get(denial).zone, Zone::Stack);
}

#[test]
fn knowledge_paid_crossing_stops_before_the_next_cast_observer() {
    let mut state = world();
    let spell = put(&mut state, P0, "Accumulated Knowledge", Zone::Hand);
    pay_from_pool(&mut state, P0, ManaColor::U, 1);
    assert!(matches!(advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, castable_spells, .. }
            if castable_spells.contains(&spell)));
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        spell,
        |state| answer_and_advance(state, Action::CastSpell(spell)),
        |event| {
            matches!(
                journal(event),
                Some(JournalV1::KnowledgeV1(knowledge::JournalV1::Paid { .. }))
            )
        },
    );
    assert_eq!(stopped, bound_halt(spell));
    for branch in [&fit, &crossed] {
        assert_eq!(branch.objects.get(spell).zone, Zone::Stack);
        assert_eq!(branch.stack.last().unwrap().source, spell);
    }
}

#[test]
fn commandeer_rebind_crossing_stops_before_retarget_or_departure() {
    for is_denial in [true, false] {
        let mut state = world();
        let thief = if is_denial { P0 } else { P1 };
        let commandeer = put(&mut state, thief, "Commandeer", Zone::Hand);
        let spell = if is_denial {
            let (spell, target) = arcane_denial_offer(&mut state);
            step(&mut state, Action::ChooseTarget(target)).unwrap();
            spell
        } else {
            let spell = put(&mut state, P0, "Accumulated Knowledge", Zone::Hand);
            pay_from_pool(&mut state, P0, ManaColor::U, 1);
            issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
            spell
        };
        pay_from_pool(&mut state, thief, ManaColor::U, 5);
        state.players[thief.index()].mana_pool[ManaColor::U.pool_index()] = 2;
        pass_until(&mut state, |_, d| {
            matches!(d,
            Decision::CastSpellOrPass { player, .. } if *player == thief)
        });
        let original = state.stack.last().unwrap().clone();
        assert_eq!(original.source, spell);
        assert_eq!(original.controller, thief.opponent());
        cast_targeted(&mut state, thief, commandeer, Target::Object(spell));
        final_pass(&mut state, commandeer, |_| true);
        let ((fit, completed), (crossed, stopped)) = at_bound(
            &state,
            commandeer,
            |state| answer_and_advance(state, Action::Pass),
            |event| match journal(event) {
                Some(JournalV1::DenialV1(denial::JournalV1::Rebound { item, .. })) => {
                    is_denial && *item == original.v4.stack_item_id
                }
                Some(JournalV1::KnowledgeV1(knowledge::JournalV1::Rebound { item, .. })) => {
                    !is_denial && *item == original.v4.stack_item_id
                }
                _ => false,
            },
        );
        assert_eq!(stopped, bound_halt(commandeer));
        assert_eq!(crossed.objects.get(commandeer).zone, Zone::Stack);
        for branch in [&fit, &crossed] {
            let row = branch
                .stack
                .iter()
                .find(|row| row.v4.stack_item_id == original.v4.stack_item_id)
                .unwrap();
            assert_eq!(row.controller, thief);
            assert_eq!(row.v4.source_contract.unwrap().controller, thief);
            assert_eq!(row.targets, original.targets);
            assert_eq!(row.v4.target_contracts, original.v4.target_contracts);
        }
        if is_denial {
            assert!(matches!(completed,
                Decision::ChooseEffectTargets { player, legal_targets, .. }
                    if player == thief && legal_targets.contains(&original.targets[0])));
        } else {
            assert_eq!(fit.objects.get(commandeer).zone, Zone::Graveyard);
        }
    }
}

fn arcane_denial_copy_before_resolution() -> (GameState, ObjectId, ObjectId) {
    let mut state = world();
    let chandra = put(&mut state, P1, "Chandra, Hope's Beacon", Zone::Hand);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(chandra, Zone::Battlefield),
    );
    let (_, target) = arcane_denial_offer(&mut state);
    let Target::Object(bolt) = target else {
        unreachable!()
    };
    step(&mut state, Action::ChooseTarget(target)).unwrap();
    expect_effect_target(&mut state, chandra, bolt, 0);
    step(&mut state, Action::ChooseEffectTarget(target)).unwrap();
    pass_until(&mut state, |state, decision| {
        matches!(decision, Decision::CastSpellOrPass { .. })
            && state.engine.priority_passes.contains(&true)
            && state
                .stack
                .last()
                .is_some_and(|row| row.is_copy && row.targets == [target])
    });
    let copy = state.stack.last().unwrap().source;
    (state, copy, bolt)
}

#[test]
fn arcane_denial_copy_crossing_stops_before_delayed_draws() {
    let (state, copy, bolt) = arcane_denial_copy_before_resolution();
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        copy,
        |state| answer_and_advance(state, Action::Pass),
        |event| move_receipt(event, bolt, Zone::Stack, Zone::Graveyard),
    );
    let draws = &fit.eternal_v1.as_ref().unwrap().e9b.denial_draws;
    assert_eq!(draws.len(), 1);
    assert_eq!(
        (draws[0].card, draws[0].controller, draws[0].player),
        (copy, P1, P0)
    );
    assert_eq!(stopped, bound_halt(copy));
    assert_eq!(crossed.objects.get(bolt).zone, Zone::Graveyard);
    assert!(crossed
        .eternal_v1
        .as_ref()
        .unwrap()
        .e9b
        .denial_draws
        .is_empty());
}

#[test]
fn standstill_crossings_stop_before_the_sacrifice_tail() {
    let mut state = world();
    let standstill = put(&mut state, P1, "Standstill", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pay_from_pool(&mut state, P0, ManaColor::R, 0);
    cast_targeted(&mut state, P0, bolt, Target::Player(P1));
    final_pass(&mut state, standstill, |_| true);

    for (point, expected_zone) in [
        (0, Zone::Battlefield),
        (1, Zone::Graveyard),
        (2, Zone::Graveyard),
    ] {
        let ((fit, _), (crossed, stopped)) = at_bound(
            &state,
            standstill,
            |state| answer_and_advance(state, Action::Pass),
            |event| match point {
                0 => {
                    matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == standstill)
                }
                1 => move_receipt(event, standstill, Zone::Battlefield, Zone::Graveyard),
                _ => matches!(
                    journal(event),
                    Some(JournalV1::StandstillV1(
                        standstill::JournalV1::SacrificeCompleted { .. }
                    ))
                ),
            },
        );
        assert_eq!(fit.objects.get(standstill).zone, Zone::Graveyard);
        assert_eq!(
            fit.players[P1.index()].hand,
            state.players[P1.index()].library[..3]
        );
        assert_eq!(stopped, bound_halt(standstill));
        assert_eq!(crossed.objects.get(standstill).zone, expected_zone);
        assert_eq!(
            crossed.players[P1.index()].library,
            state.players[P1.index()].library
        );
    }
}

#[test]
fn standstill_capture_receipt_crossing_stops_the_remaining_observers() {
    let mut state = world();
    let first = put(&mut state, P1, "Standstill", Zone::Battlefield);
    let second = put(&mut state, P1, "Standstill", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pay_from_pool(&mut state, P0, ManaColor::R, 0);
    offer_spell_target(&mut state, P0, bolt, Target::Player(P1));
    let ((_, completed), (crossed, stopped)) = at_bound(
        &state,
        first,
        |state| answer_and_advance(state, Action::ChooseTarget(Target::Player(P1))),
        |event| {
            matches!(journal(event),
                Some(JournalV1::StandstillV1(standstill::JournalV1::Triggered { source, .. }))
                    if source.source == first
            )
        },
    );
    assert!(matches!(
        completed,
        Decision::OrderTriggers { pending, .. }
            if pending.len() == 2
                && [first, second].iter().all(|source| pending.iter().any(|trigger| trigger.source == *source))
    ));
    assert_eq!(stopped, bound_halt(first));
    assert!(crossed.engine.pending_triggers.is_empty());
}

fn pass_before_next_upkeep(state: &mut GameState) {
    pass_until(state, |state, decision| {
        matches!(decision, Decision::CastSpellOrPass { player: P1, .. })
            && state.active_player == P0
            && state.step == Step::End
            && state.stack.is_empty()
            && state.engine.priority_passes[P0.index()]
    });
}

#[test]
fn arcane_denial_upkeep_receipt_crossing_stops_the_delayed_dispatch() {
    let mut state = world();
    let (denial, target) = arcane_denial_offer(&mut state);
    step(&mut state, Action::ChooseTarget(target)).unwrap();
    pass_before_next_upkeep(&mut state);
    let ((_, completed), (crossed, stopped)) = at_bound(
        &state,
        denial,
        |state| answer_and_advance(state, Action::Pass),
        |event| {
            matches!(
                journal(event),
                Some(JournalV1::DenialV1(denial::JournalV1::Queued {
                    optional: true,
                    ..
                }))
            )
        },
    );
    assert!(matches!(completed, Decision::OrderTriggers { pending, .. } if pending.len() == 2));
    assert_eq!(stopped, bound_halt(denial));
    assert!(crossed.engine.pending_triggers.is_empty());
}

#[test]
fn arcane_denial_publication_crossing_stops_later_observers() {
    let mut state = world();
    let (denial, target) = arcane_denial_offer(&mut state);
    step(&mut state, Action::ChooseTarget(target)).unwrap();
    pass_before_next_upkeep(&mut state);
    step(&mut state, Action::Pass).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::OrderTriggers { pending, .. } if pending.len() == 2
    ));
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        denial,
        |state| answer_and_advance(state, Action::OrderTriggers(vec![0, 1])),
        |event| {
            matches!(
                journal(event),
                Some(JournalV1::DenialV1(denial::JournalV1::Published { .. }))
            )
        },
    );
    assert_eq!(
        fit.stack
            .iter()
            .filter(|item| item.source == denial)
            .count(),
        2
    );
    assert_eq!(stopped, bound_halt(denial));
    assert_eq!(
        crossed
            .stack
            .iter()
            .filter(|item| item.source == denial)
            .count(),
        1
    );
}

fn check_denial_draw_frame(
    mut state: GameState,
    denial: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) {
    pass_before_next_upkeep(&mut state);
    step(&mut state, Action::Pass).unwrap();
    let Decision::OrderTriggers { pending, .. } = advance_until_decision(&mut state) else {
        panic!("Denial must queue both draws");
    };
    assert_eq!(pending.len(), 2);
    let optional = pending
        .iter()
        .position(|row| {
            matches!(
                row.effect,
                EffectOp::Choice { .. }
                    | EffectOp::StandardV1(crate::standard_cards_v1::StandardOpV1::EternalV1(
                        crate::eternal_cards_v1::EternalOpV1::E9bV1(
                            crate::eternal_e9b_v1::E9bOpV1::DenialMayDrawV1 { .. }
                        )
                    ))
            )
        })
        .unwrap();
    step(
        &mut state,
        Action::OrderTriggers(vec![1 - optional, optional]),
    )
    .unwrap();
    pass_until(&mut state, |_, decision| {
        matches!(
            decision,
            Decision::ChooseEffectOption {
                player: P0,
                option_count: 3,
                source
            } if *source == denial
        )
    });
    let ((fit, ()), (crossed, ())) = at_bound(
        &state,
        denial,
        |state| step(state, Action::ChooseEffectOption(2)).unwrap(),
        receipt,
    );
    assert_eq!(fit.engine.pending_effect.as_ref().unwrap().frames.len(), 1);
    let interrupted = crossed.engine.pending_effect.as_ref().unwrap();
    assert!(interrupted.choice.is_none());
    assert!(interrupted.frames.is_empty());
}

#[test]
fn arcane_denial_answer_crossing_stops_before_the_draw_frame() {
    let mut state = world();
    let (denial, target) = arcane_denial_offer(&mut state);
    step(&mut state, Action::ChooseTarget(target)).unwrap();
    check_denial_draw_frame(state, denial, |event| {
        matches!(
            journal(event),
            Some(JournalV1::DenialV1(denial::JournalV1::Answered {
                count: 2,
                ..
            }))
        )
    });
}

#[test]
fn arcane_denial_copy_crossing_stops_at_the_generated_draw_receipt() {
    let (mut state, copy, _) = arcane_denial_copy_before_resolution();
    step(&mut state, Action::Pass).unwrap();
    put(&mut state, P0, "Golgari Thug", Zone::Graveyard);
    check_denial_draw_frame(state, copy, |event| {
        matches!(journal(event), Some(JournalV1::GeneratedDrawV1 { .. }))
    });
}

#[test]
fn portent_upkeep_receipt_crossing_stops_the_delayed_dispatch() {
    let mut state = world();
    let portent = put(&mut state, P0, "Portent", Zone::Hand);
    pay_from_pool(&mut state, P0, ManaColor::U, 0);
    cast_targeted(&mut state, P0, portent, Target::Player(P1));
    for _ in 0..24 {
        let decision = advance_until_decision(&mut state);
        if state.objects.get(portent).zone == Zone::Graveyard && state.stack.is_empty() {
            break;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                Action::ChooseEffectTarget(legal_targets[0])
            }
            Decision::ChooseEffectOption {
                option_count: 2, ..
            } => Action::ChooseEffectOption(1),
            other => panic!("unexpected Portent decision: {other:?}"),
        };
        step(&mut state, action).unwrap();
    }
    assert_eq!(state.objects.get(portent).zone, Zone::Graveyard);
    pass_before_next_upkeep(&mut state);
    for published in [false, true] {
        let ((fit, _), (crossed, stopped)) = at_bound(
            &state,
            portent,
            |state| answer_and_advance(state, Action::Pass),
            |event| {
                if published {
                    matches!(
                        journal(event),
                        Some(JournalV1::PortentV1(portent::JournalV1::Published { .. }))
                    )
                } else {
                    matches!(
                        journal(event),
                        Some(JournalV1::PortentV1(portent::JournalV1::Queued { .. }))
                    )
                }
            },
        );
        assert!(fit.stack.iter().any(|item| item.source == portent));
        assert_eq!(stopped, bound_halt(portent));
        assert!(crossed.engine.pending_triggers.is_empty());
        assert_eq!(
            crossed.stack.iter().any(|item| item.source == portent),
            published
        );
    }
}

fn token_standstill_at_final_pass(dredge: bool) -> (GameState, ObjectId, Option<ObjectId>) {
    let mut state = world();
    let imp = dredge.then(|| put(&mut state, P1, "Stinkweed Imp", Zone::Graveyard));
    // Native token entry selects the ordinary Standstill recipe, separate
    // from the physical source's bound sacrifice and draw receipts.
    let def = card_def::card_id_by_name("Standstill").unwrap();
    event::propose_and_commit(&mut state, ProposedEvent::create_token(def, P1));
    let token = *state.players[P1.index()].battlefield.last().unwrap();
    assert!(state.objects.get(token).v4.is_token);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pay_from_pool(&mut state, P0, ManaColor::R, 0);
    cast_targeted(&mut state, P0, bolt, Target::Player(P1));
    final_pass(&mut state, token, |_| true);
    (state, token, imp)
}

#[test]
fn token_standstill_crossings_stop_before_the_move_or_generated_draw() {
    use crate::step_bound_v1::late_reads_v1;

    let (state, token, _) = token_standstill_at_final_pass(false);
    for (move_is_crossing, expected_zone) in [(false, Zone::Battlefield), (true, Zone::Graveyard)] {
        let ((fit, completed), (crossed, stopped)) = at_bound(
            &state,
            token,
            |state| {
                late_reads_v1::take();
                let decision = answer_and_advance(state, Action::Pass);
                let reads = late_reads_v1::take();
                assert!(reads.is_empty(), "{reads:?}");
                decision
            },
            |event| {
                if move_is_crossing {
                    move_receipt(event, token, Zone::Battlefield, Zone::Graveyard)
                } else {
                    matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == token)
                }
            },
        );
        assert!(matches!(completed, Decision::CastSpellOrPass { .. }));
        assert!(!fit
            .engine
            .event_history
            .iter()
            .any(|event| matches!(journal(event), Some(JournalV1::StandstillV1(_)))));
        assert_eq!(
            fit.players[P1.index()].hand,
            state.players[P1.index()].library[..3]
        );
        assert_eq!(stopped, bound_halt(token));
        assert_eq!(crossed.objects.get(token).zone, expected_zone);
        assert!(crossed.players[P1.index()].hand.is_empty());
        assert_eq!(
            crossed.players[P1.index()].library,
            state.players[P1.index()].library
        );
    }
}

#[test]
fn token_standstill_crossings_preserve_the_dredge_offer_only_on_fit() {
    let (state, token, imp) = token_standstill_at_final_pass(true);
    let ((fit, decision), (crossed, stopped)) = at_bound(
        &state,
        token,
        |state| answer_and_advance(state, Action::Pass),
        |event| matches!(journal(event), Some(JournalV1::GeneratedDrawV1 { .. })),
    );
    assert!(matches!(
        decision,
        Decision::ChooseEffectTargets { player: P1, source, legal_targets, .. }
            if source == token && legal_targets == [Target::Object(imp.unwrap())]
    ));
    assert_eq!(stopped, bound_halt(token));
    for branch in [&fit, &crossed] {
        assert_eq!(branch.objects.get(token).zone, Zone::Graveyard);
        assert!(branch.players[P1.index()].hand.is_empty());
        assert_eq!(
            branch.players[P1.index()].library,
            state.players[P1.index()].library
        );
    }
}
