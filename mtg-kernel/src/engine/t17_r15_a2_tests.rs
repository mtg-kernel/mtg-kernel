#![cfg(any(
    feature = "eternal-fixtures",
    all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    )
))]
use super::*;
use crate::event_history_v1::StepBudgetV1;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    crossed_v1, late_charges_v1, late_writes_v1, steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world(active: PlayerId) -> GameState {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &[island; 20],
        &[island; 20],
        crate::rl::card_name,
        15,
        active,
    );
    state.step = Step::Main1;
    state
}

fn cast(state: &mut GameState, spell: ObjectId, mana: &[(ManaColor, u8)]) {
    let player = state.objects.get(spell).owner;
    for &(color, amount) in mana {
        state.players[player.index()].mana_pool[color.pool_index()] = amount;
    }
    issue_and_step_for_test(state, Action::CastSpell(spell)).unwrap();
}

fn drive_to(
    state: &mut GameState,
    ready: impl Fn(&GameState, &Decision) -> bool,
    target: Option<Target>,
) -> Decision {
    for _ in 0..96 {
        let decision = advance_until_decision(state);
        if ready(state, &decision) {
            return decision;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::ChooseTargets { legal_targets, .. } => {
                let target = target.expect("fixture target");
                assert!(legal_targets.contains(&target), "{legal_targets:?}");
                Action::ChooseTarget(target)
            }
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            Decision::ChooseEffectTargets {
                can_finish: true, ..
            } => Action::FinishEffectSelection,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            other => panic!("unexpected fixture decision: {other:?}"),
        };
        step(state, action).unwrap();
    }
    panic!("the fixture did not reach its decision");
}

fn finish(state: &mut GameState, target: Option<Target>) {
    drive_to(
        state,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && state.stack.is_empty()
                && state.engine.pending_cast.is_none()
        },
        target,
    );
}

fn at_stack(state: &mut GameState, source: ObjectId, kind: StackItemKind) {
    drive_to(
        state,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && state
                    .stack
                    .last()
                    .is_some_and(|row| row.source == source && row.kind == kind)
        },
        None,
    );
}

fn answer_and_advance(state: &mut GameState, action: Action) {
    step(state, action).unwrap();
    let _ = advance_until_decision_in_driver_v1(state);
}

fn pass_and_advance(state: &mut GameState) {
    answer_and_advance(state, Action::Pass);
}

fn pass_to_end_of_step(state: &mut GameState, phase: Step, active: PlayerId) {
    drive_to(
        state,
        |state, decision| {
            state.step == phase
                && state.active_player == active
                && matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == active)
        },
        None,
    );
    step(state, Action::Pass).unwrap();
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { player, .. } if player == active.opponent()
    ));
    assert_eq!(state.step, phase);
}

fn before_damage(state: &mut GameState, player: PlayerId, attackers: &[ObjectId]) {
    let decision = drive_to(
        state,
        |_, decision| matches!(decision, Decision::DeclareAttackers { player: active, .. } if *active == player),
        None,
    );
    assert!(
        matches!(decision, Decision::DeclareAttackers { eligible, .. }
        if attackers.iter().all(|id| eligible.contains(id)))
    );
    step(state, Action::DeclareAttackers(attackers.to_vec())).unwrap();
    drive_to(
        state,
        |_, decision| matches!(decision, Decision::DeclareBlockers { .. }),
        None,
    );
    step(state, Action::DeclareBlockers(Vec::new())).unwrap();
    pass_to_end_of_step(state, Step::DeclareBlockers, player);
}

fn moved(event: &CommittedEvent, id: ObjectId, from: Zone, to: Zone) -> bool {
    matches!(
        event,
        CommittedEvent::ZoneChange { object, from: origin, to: destination, .. }
            if (*object, *origin, *destination) == (id, from, to)
    )
}

fn start_at(state: &mut GameState, steps: u64) {
    state.engine.event_history.set_step_budget_v1(StepBudgetV1 {
        steps,
        ..StepBudgetV1::default()
    });
    late_charges_v1::take();
    late_writes_v1::take();
    crate::step_bound_v1::deferred_sites_v1::take();
}

// Like t17_r12_open_sites_tests::at_bound, shared by Eternal and Limited
// fixtures. The pilot supplies the entire interval cost and receipt prefix.
fn at_bound(
    before: &GameState,
    source: ObjectId,
    run: impl Fn(&mut GameState),
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    let start = before.engine.event_history.len();
    let find = |state: &GameState| {
        state
            .engine
            .event_history
            .range_v2(start..)
            .iter()
            .position(&receipt)
            .map(|index| start + index)
    };
    let mut pilot = before.clone();
    start_at(&mut pilot, 0);
    run(&mut pilot);
    assert_eq!(pilot.engine.halted, None);
    let expected = find(&pilot).expect("the pilot committed the selected receipt");
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=4096).contains(&cost), "fixture cost {cost}");

    let mut fit = before.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    run(&mut fit);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert!(crossed_v1(&fit).is_ok());
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit, pilot, "the exact fit completes like the pilot");

    for remaining in 0..cost {
        let mut crossed = before.clone();
        start_at(&mut crossed, STEP_BOUND_V1 - remaining);
        run(&mut crossed);
        if find(&crossed) != Some(expected) {
            continue;
        }
        let late_charges = late_charges_v1::take();
        assert!(late_charges.is_empty(), "late charges {late_charges:?}");
        let late_writes = late_writes_v1::take();
        assert!(late_writes.is_empty(), "late writes {late_writes:?}");
        assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
        assert_eq!(crossed.engine.event_history.len(), expected + 1);
        assert!(
            crossed
                .engine
                .event_history
                .range_v2(start..)
                .iter()
                .eq(pilot
                    .engine
                    .event_history
                    .range_v2(start..expected + 1)
                    .iter(),),
            "the crossing receipt prefix matches the pilot"
        );
        assert_eq!(
            advance_until_decision(&mut crossed),
            Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source,
            }
        );
        assert_eq!(crossed.engine.event_history.len(), expected + 1);
        return (fit, crossed);
    }
    panic!("the selected receipt was never the crossing");
}

fn resolve(state: &mut GameState) {
    let _ = resolve_top_of_stack(state);
}

#[cfg(feature = "eternal-fixtures")]
mod eternal {
    use super::*;

    #[test]
    fn upkeep_initiative_crossing_names_the_granter_before_collecting() {
        let mut state = world(P0);
        let source = put(&mut state, P0, "Seasoned Dungeoneer", Zone::Hand);
        cast(&mut state, source, &[(ManaColor::C, 3), (ManaColor::W, 1)]);
        finish(&mut state, None);
        assert_eq!(state.initiative, Some(P0));
        pass_to_end_of_step(&mut state, Step::End, P1);
        let (fit, crossed) = at_bound(&state, source, pass_and_advance, |event| {
            matches!(event, CommittedEvent::InitiativeTrigger { binding }
                if binding.kind == InitiativeTriggerKindV1::VentureAtUpkeep
                && binding.source.source == source && binding.player == P0)
        });
        assert_eq!(fit.step, Step::Upkeep);
        assert!(fit.stack.iter().any(|item| item.source == source
            && matches!(
                item.inline_effect,
                Some(EffectOp::ResolveInitiativeTrigger { .. })
            )));
        assert_eq!(crossed.step, Step::Upkeep);
        assert!(crossed.stack.is_empty());
        assert!(crossed.engine.pending_triggers.is_empty());
    }

    #[test]
    fn galvanic_relay_exile_crossing_does_not_link_or_authorize_the_card() {
        let mut state = world(P0);
        let spell = put(&mut state, P0, "Galvanic Relay", Zone::Hand);
        cast(&mut state, spell, &[(ManaColor::C, 2), (ManaColor::R, 1)]);
        at_stack(&mut state, spell, StackItemKind::Spell);
        let top = state.players[P0.index()].library[0];
        let (fit, crossed) = at_bound(&state, spell, resolve, |event| {
            moved(event, top, Zone::Library, Zone::Exile)
        });
        let permission = fit
            .engine
            .exile_play_permissions
            .iter()
            .find(|p| p.object == top)
            .unwrap();
        assert!(crate::eternal_legacy_e7a_v1::permission_dormant(
            &fit, permission
        ));
        assert_eq!(fit.objects.get(top).zone, Zone::Exile);
        assert_eq!(crossed.objects.get(top).zone, Zone::Exile);
        assert!(crossed
            .engine
            .exile_play_permissions
            .iter()
            .all(|p| p.object != top));
        assert!(crossed
            .eternal_v1
            .as_ref()
            .is_none_or(|e| e.e7a.relayed.is_empty()));
    }

    #[test]
    fn highway_robbery_discard_keeps_the_spell_as_source_through_draws_and_departure() {
        let mut state = world(P0);
        let spell = put(&mut state, P0, "Highway Robbery", Zone::Hand);
        let card = put(&mut state, P0, "Forest", Zone::Hand);
        put(&mut state, P0, "Mountain", Zone::Hand);
        cast(&mut state, spell, &[(ManaColor::C, 1), (ManaColor::R, 1)]);
        drive_to(
            &mut state,
            |_, d| {
                matches!(
                    d,
                    Decision::ChooseOptionalCost {
                        discard_payable: true,
                        ..
                    }
                )
            },
            None,
        );
        step(
            &mut state,
            Action::ChooseOptionalCost(OptionalCostChoice::Discard),
        )
        .unwrap();
        assert!(matches!(advance_until_decision(&mut state),
            Decision::Discard { player: P0, count: 1, choices } if choices.contains(&card)));
        let top = &state.players[P0.index()].library[..2];
        for point in 0..3 {
            let (fit, crossed) = at_bound(
                &state,
                spell,
                |branch| answer_and_advance(branch, Action::Discard(vec![card])),
                |event| {
                    if point == 2 {
                        moved(event, spell, Zone::Stack, Zone::Graveyard)
                    } else {
                        matches!(event, CommittedEvent::Draw { player: P0, object: Some(id) } if *id == top[point])
                    }
                },
            );
            assert_eq!(fit.players[P0.index()].graveyard, [card, spell]);
            assert!(top
                .iter()
                .all(|id| fit.players[P0.index()].hand.contains(id)));
            assert_eq!(crossed.objects.get(card).zone, Zone::Graveyard);
            assert_eq!(
                crossed.objects.get(spell).zone,
                if point == 2 {
                    Zone::Graveyard
                } else {
                    Zone::Stack
                }
            );
            assert_eq!(
                crossed.players[P0.index()].draws_this_turn,
                state.players[P0.index()].draws_this_turn + if point == 0 { 1 } else { 2 }
            );
        }
    }

    #[test]
    fn wheel_stops_before_observing_the_second_players_discards() {
        let mut state = world(P0);
        let wheel = put(&mut state, P0, "Wheel of Fortune", Zone::Hand);
        let first = put(&mut state, P0, "Mountain", Zone::Hand);
        let second = put(&mut state, P1, "Forest", Zone::Hand);
        let inti = put(
            &mut state,
            P1,
            "Inti, Seneschal of the Sun",
            Zone::Battlefield,
        );
        cast(&mut state, wheel, &[(ManaColor::C, 2), (ManaColor::R, 1)]);
        at_stack(&mut state, wheel, StackItemKind::Spell);

        let (fit, crossed) = at_bound(&state, wheel, resolve, |event| {
            moved(event, first, Zone::Hand, Zone::Graveyard)
        });
        let inti_waiting = |scene: &GameState| {
            scene
                .engine
                .pending_triggers
                .iter()
                .any(|row| row.source == inti)
        };
        assert!(inti_waiting(&fit));
        assert_eq!(fit.objects.get(second).zone, Zone::Graveyard);
        for player in [P0, P1] {
            let seat = player.index();
            assert_eq!(
                fit.players[seat].draws_this_turn,
                state.players[seat].draws_this_turn + 7
            );
            assert_eq!(crossed.players[seat].library, state.players[seat].library);
        }
        assert_eq!(crossed.objects.get(first).zone, Zone::Graveyard);
        assert_eq!(crossed.players[P1.index()].hand, [second]);
        assert!(
            !inti_waiting(&crossed),
            "Inti observed a discard after the crossing"
        );
    }

    #[test]
    fn jailer_return_stops_before_combat_damage_observers() {
        let mut state = world(P1);
        let jailer = put(&mut state, P1, "Palace Jailer", Zone::Hand);
        let captive = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let frog = put(&mut state, P0, "Psychic Frog", Zone::Battlefield);
        cast(&mut state, jailer, &[(ManaColor::C, 2), (ManaColor::W, 2)]);
        finish(&mut state, Some(Target::Object(captive)));
        assert_eq!(state.monarch, Some(P1));
        assert_eq!(state.objects.get(captive).zone, Zone::Exile);

        before_damage(&mut state, P0, &[frog]);
        let (fit, crossed) = at_bound(&state, frog, pass_and_advance, |event| {
            moved(event, captive, Zone::Exile, Zone::Battlefield)
        });
        assert_eq!(fit.monarch, Some(P0));
        assert_eq!(fit.objects.get(captive).zone, Zone::Battlefield);
        assert!(fit.stack.last().is_some_and(|row| row.source == frog));
        assert_eq!(crossed.monarch, Some(P0));
        assert_eq!(crossed.objects.get(captive).zone, Zone::Battlefield);
        assert_eq!(
            crossed.players[P1.index()].life,
            fit.players[P1.index()].life
        );
        let queued = &crossed.eternal_v1.as_ref().unwrap().lurrus.queued_triggers;
        assert!(
            queued.is_empty(),
            "combat damage observers ran after the return crossed"
        );
    }

    #[test]
    fn curie_receipt_stops_before_the_next_combat_hit_marker() {
        let mut state = world(P0);
        let curie = put(
            &mut state,
            P0,
            "Curie, Emergent Intelligence",
            Zone::Battlefield,
        );
        let elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        before_damage(&mut state, P0, &[curie, elf]);
        let (fit, crossed) = at_bound(&state, curie, pass_and_advance, |event| {
            matches!(
                event,
                CommittedEvent::EternalOwnedDrawV1 { journal }
                    if matches!(journal.as_ref(),
                        crate::eternal_cards_v1::owned_draws_v1::JournalV1::CurieCombat { source, .. }
                            if source.source == curie)
            )
        });
        let marked = |scene: &GameState| {
            scene.engine.event_history.iter().any(|event| {
                matches!(event, CommittedEvent::CombatDamageToPlayer { source, .. } if *source == elf)
            })
        };
        assert!(marked(&fit));
        assert!(!marked(&crossed));
        assert_eq!(
            crossed.players[P1.index()].life,
            fit.players[P1.index()].life
        );
        assert!(crossed.stack.is_empty());
    }

    #[test]
    fn initiative_marker_stops_before_the_combat_damage_observers() {
        let mut state = world(P1);
        let dungeoneer = put(&mut state, P1, "Seasoned Dungeoneer", Zone::Hand);
        let frog = put(&mut state, P0, "Psychic Frog", Zone::Battlefield);
        cast(
            &mut state,
            dungeoneer,
            &[(ManaColor::C, 3), (ManaColor::W, 1)],
        );
        finish(&mut state, None);
        assert_eq!(state.initiative, Some(P1));
        before_damage(&mut state, P0, &[frog]);
        let (fit, crossed) = at_bound(&state, dungeoneer, pass_and_advance, |event| {
            matches!(event, CommittedEvent::InitiativeTrigger { binding }
                if binding.kind == InitiativeTriggerKindV1::CombatTransfer && binding.player == P0)
        });
        assert!(
            fit.engine
                .pending_triggers
                .iter()
                .any(|row| row.source == frog)
                || fit.stack.iter().any(|row| row.source == frog)
        );
        assert_eq!(
            crossed.players[P1.index()].life,
            fit.players[P1.index()].life
        );
        assert!(crossed.stack.is_empty());
        assert!(crossed
            .eternal_v1
            .as_ref()
            .unwrap()
            .lurrus
            .queued_triggers
            .is_empty());
    }

    #[test]
    fn paradise_return_stops_before_the_next_permanent_untaps() {
        let mut state = world(P0);
        let paradise = put(&mut state, P0, "Undiscovered Paradise", Zone::Battlefield);
        let island = put(&mut state, P0, "Island", Zone::Battlefield);
        state.objects.get_mut(island).tapped = true;
        issue_and_step_for_test(
            &mut state,
            Action::ActivateManaAbilityChoice(paradise, ManaColor::R),
        )
        .unwrap();
        pass_to_end_of_step(&mut state, Step::End, P1);
        assert!(state.objects.get(island).tapped);

        let (fit, crossed) = at_bound(&state, paradise, pass_and_advance, |event| {
            moved(event, paradise, Zone::Battlefield, Zone::Hand)
        });
        assert_eq!(fit.objects.get(paradise).zone, Zone::Hand);
        assert!(!fit.objects.get(island).tapped);
        assert_eq!(crossed.objects.get(paradise).zone, Zone::Hand);
        assert!(crossed.objects.get(island).tapped);
        assert_ne!(state.players[P1.index()].draws_this_turn, 0);
        assert_eq!(
            crossed.players[P1.index()].draws_this_turn,
            state.players[P1.index()].draws_this_turn
        );
    }

    /// The same for a land the opponent controls by then. It returns before the
    /// active player's own permanents untap.
    #[test]
    fn paradise_return_from_the_opponent_stops_before_the_next_permanent_untaps() {
        let mut state = world(P0);
        let island = put(&mut state, P0, "Island", Zone::Battlefield);
        state.objects.get_mut(island).tapped = true;
        let paradise = put(&mut state, P0, "Undiscovered Paradise", Zone::Battlefield);
        issue_and_step_for_test(
            &mut state,
            Action::ActivateManaAbilityChoice(paradise, ManaColor::R),
        )
        .unwrap();
        state.players[P0.index()]
            .battlefield
            .retain(|&object| object != paradise);
        state.players[P1.index()].battlefield.push(paradise);
        state.objects.get_mut(paradise).controller = P1;
        pass_to_end_of_step(&mut state, Step::End, P1);
        assert_eq!(state.objects.get(paradise).zone, Zone::Battlefield);

        let (fit, crossed) = at_bound(&state, paradise, pass_and_advance, |event| {
            moved(event, paradise, Zone::Battlefield, Zone::Hand)
        });
        assert!(fit.players[P0.index()].hand.contains(&paradise));
        assert!(!fit.objects.get(island).tapped);
        assert_eq!(crossed.objects.get(paradise).zone, Zone::Hand);
        assert!(crossed.objects.get(island).tapped);
    }

    #[test]
    fn discard_activation_sba_stops_before_publishing_the_ability() {
        let mut state = world(P0);
        let meower = put(&mut state, P0, "Masked Meower", Zone::Battlefield);
        let aura = put(&mut state, P0, "Rancor", Zone::Hand);
        let discard = put(&mut state, P0, "Mountain", Zone::Hand);
        put(&mut state, P0, "Forest", Zone::Hand);
        cast(&mut state, aura, &[(ManaColor::G, 1)]);
        finish(&mut state, Some(Target::Object(meower)));
        assert_eq!(
            state.objects.get(aura).v4.attached_to.unwrap().object,
            meower
        );
        step(&mut state, Action::ActivateAbility(meower, 0)).unwrap();
        let decision = drive_to(
            &mut state,
            |_, decision| matches!(decision, Decision::Discard { .. }),
            None,
        );
        assert!(
            matches!(decision, Decision::Discard { choices, .. } if choices.contains(&discard))
        );
        let (fit, crossed) = at_bound(
            &state,
            meower,
            |state| answer_and_advance(state, Action::Discard(vec![discard])),
            |event| moved(event, aura, Zone::Battlefield, Zone::Graveyard),
        );
        assert!(fit.stack.iter().any(|row| row.source == meower));
        assert_eq!(crossed.objects.get(meower).zone, Zone::Graveyard);
        assert!(crossed.engine.pending_activation.is_some());
        assert!(crossed.stack.is_empty());
    }
}

#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
mod limited {
    use super::*;
    use crate::effect::kaito_cunning_v75::JournalV75;
    use crate::engine::tinybones_v72::JournalV72;

    #[test]
    fn lathril_receipt_stops_before_the_next_combat_hit_marker() {
        let mut state = world(P1);
        let lathril = put(
            &mut state,
            P0,
            "Lathril, Blade of the Elves",
            Zone::Battlefield,
        );
        let elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        before_damage(&mut state, P0, &[lathril, elf]);
        let (fit, crossed) = at_bound(&state, lathril, pass_and_advance, |event| {
            matches!(event, CommittedEvent::LathrilCombatObservedV1 { .. })
        });
        let marked = |scene: &GameState| {
            scene.engine.event_history.iter().any(|event| {
                matches!(event, CommittedEvent::CombatDamageToPlayer { source, .. } if *source == elf)
            })
        };
        assert!(marked(&fit));
        assert!(!marked(&crossed));
        assert!(fit.stack.iter().any(|row| row.source == lathril));
        assert!(crossed.stack.is_empty());
    }

    #[test]
    fn fishing_pole_untap_capture_stops_before_the_next_permanent() {
        use crate::fishing_pole_v39::lifecycle::JournalV39;

        let mut state = world(P0);
        let host = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let island = put(&mut state, P0, "Island", Zone::Battlefield);
        let pole = put(&mut state, P0, "Fishing Pole", Zone::Hand);
        cast(&mut state, pole, &[(ManaColor::C, 4)]);
        finish(&mut state, None);
        step(&mut state, Action::ActivateAbility(pole, 0)).unwrap();
        finish(&mut state, Some(Target::Object(host)));
        assert_eq!(state.objects.get(pole).v4.attached_to.unwrap().object, host);
        issue_and_step_for_test(&mut state, Action::ActivateManaAbility(host)).unwrap();
        issue_and_step_for_test(&mut state, Action::ActivateManaAbility(island)).unwrap();
        pass_to_end_of_step(&mut state, Step::End, P1);
        assert!(state.objects.get(host).tapped && state.objects.get(island).tapped);

        let (fit, crossed) = at_bound(&state, host, pass_and_advance, |event| {
            matches!(event, CommittedEvent::FishingPoleJournalV39 { journal }
                if matches!(journal.as_ref(), JournalV39::Captured { pole: source, .. }
                    if source.source == pole))
        });
        assert!(!fit.objects.get(island).tapped);
        assert!(!crossed.objects.get(host).tapped);
        assert!(crossed.objects.get(island).tapped);
        assert_ne!(state.players[P1.index()].draws_this_turn, 0);
        assert_eq!(
            crossed.players[P1.index()].draws_this_turn,
            state.players[P1.index()].draws_this_turn
        );
    }

    #[test]
    fn fiend_sacrifice_receipts_stop_the_payment_loop() {
        use crate::fiend_artisan_receipts_v1::JournalV1;
        use crate::step_bound_v1::deferred_sites_v1;

        let mut state = fiend_artisan_v1_tests::ready(P0, "Forest");
        state.fiend_artisan_receipts_v1 = true;
        let fiend = fiend_artisan_v1_tests::paid(&mut state, P0);
        let elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        // A sole eligible permanent is sacrificed automatically. Keep a
        // second choice to expose the actual payment decision.
        let other = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        fiend_artisan_v1_tests::mature(&mut state, P0, fiend);
        step(&mut state, Action::ActivateAbility(fiend, 0)).unwrap();
        let offer = advance_until_decision(&mut state);
        assert!(matches!(offer, Decision::ChooseEffectOption { source, .. } if source == fiend));
        step(&mut state, Action::ChooseEffectOption(0)).unwrap();
        let offer = advance_until_decision(&mut state);
        assert!(
            matches!(offer, Decision::ChooseCostTargets { candidates, .. } if candidates.contains(&elf) && candidates.contains(&other))
        );
        for face in [true, false] {
            let (fit, crossed) = at_bound(
                &state,
                fiend,
                |state| answer_and_advance(state, Action::ChooseCostTarget(elf)),
                |event| {
                    matches!(event, CommittedEvent::FiendArtisanConsumerReceiptV1 { journal }
                    if matches!(journal.as_ref(), JournalV1::SacrificeFace { .. }) && face
                        || matches!(journal.as_ref(), JournalV1::Sacrificed { source, .. }
                            if source.source == elf) && !face)
                },
            );
            assert!(fit.stack.iter().any(|row| row.source == fiend));
            assert_eq!(fit.objects.get(elf).zone, Zone::Graveyard);
            assert_eq!(fit.objects.get(other).zone, Zone::Battlefield);
            assert_eq!(crossed.objects.get(elf).zone, Zone::Battlefield);
            assert!(crossed.stack.is_empty());
            let deferred = deferred_sites_v1::take();
            assert!(
                deferred.iter().all(|site| {
                    !site
                        .rsplit_once(':')
                        .is_some_and(|(file, _)| file.ends_with("engine.rs"))
                }),
                "the sacrifice attempted its zone change after crossing: {deferred:?}"
            );
        }
    }

    #[test]
    fn niv_mizzet_draw_crossing_stops_before_completion_receipt() {
        let mut state = world(P0);
        let niv = put(&mut state, P0, "Niv-Mizzet, Visionary", Zone::Hand);
        cast(
            &mut state,
            niv,
            &[(ManaColor::C, 4), (ManaColor::U, 1), (ManaColor::R, 1)],
        );
        finish(&mut state, None);
        let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
        cast(&mut state, bolt, &[(ManaColor::R, 1)]);
        drive_to(
            &mut state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { .. })
                    && state.stack.last().is_some_and(|row| row.source == niv)
            },
            Some(Target::Player(P1)),
        );
        let third = state.players[P0.index()].library[2];
        let (fit, crossed) = at_bound(
            &state,
            niv,
            resolve,
            |event| matches!(event, CommittedEvent::Draw { player: P0, object: Some(id) } if *id == third),
        );
        assert!(matches!(
            fit.engine.event_history.last(),
            Some(CommittedEvent::NivMizzetVisionaryDrawEndedV1 { .. })
        ));
        assert_eq!(
            fit.players[P0.index()].hand,
            crossed.players[P0.index()].hand
        );
        assert!(crossed.stack.is_empty());
    }

    fn tinybones_discard(name: &str) -> (GameState, ObjectId, ObjectId) {
        let mut state = world(P0);
        let tinybones = put(&mut state, P0, "Tinybones, Bauble Burglar", Zone::Hand);
        cast(
            &mut state,
            tinybones,
            &[(ManaColor::C, 1), (ManaColor::B, 1)],
        );
        finish(&mut state, None);
        // The activation costs a tap. Give the paid creature a full turn.
        let cast_turn = state.turn_key_v1();
        drive_to(
            &mut state,
            |state, decision| {
                state.turn_key_v1() != cast_turn
                    && state.active_player == P0
                    && state.step == Step::Main1
                    && state.stack.is_empty()
                    && matches!(decision, Decision::CastSpellOrPass { player: P0, .. })
            },
            None,
        );
        let victim = put(&mut state, P1, name, Zone::Hand);
        put(&mut state, P1, "Mountain", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 3;
        state.players[P0.index()].mana_pool[ManaColor::B.pool_index()] = 1;
        assert!(available_activatable_abilities(P0, &state).contains(&(tinybones, 0)));
        issue_and_step_for_test(&mut state, Action::ActivateAbility(tinybones, 0)).unwrap();
        let offered = drive_to(
            &mut state,
            |_, decision| matches!(decision, Decision::Discard { .. }),
            None,
        );
        assert!(
            matches!(offered, Decision::Discard { player: P1, choices, .. } if choices.contains(&victim))
        );
        (state, tinybones, victim)
    }

    fn stashed_for_play(name: &str) -> (GameState, ObjectId) {
        let (mut state, _, victim) = tinybones_discard(name);
        step(&mut state, Action::Discard(vec![victim])).unwrap();
        state.players[P0.index()].mana_pool[ManaColor::G.pool_index()] = 1;
        finish(&mut state, None);
        assert_eq!(state.objects.get(victim).zone, Zone::Exile);
        assert_eq!(state.objects.get(victim).counters.stash, 1);
        assert!(tinybones_v72::play_allowed(&state, victim, P0));
        (state, victim)
    }

    #[test]
    fn tinybones_land_receipts_stop_before_entry_or_using_the_land_drop() {
        let (state, card) = stashed_for_play("Forest");
        for entered in [false, true] {
            let (fit, crossed) = at_bound(
                &state,
                card,
                |state| answer_and_advance(state, Action::PlayLand(card)),
                |event| {
                    matches!(event, CommittedEvent::TinybonesV72 { journal }
                    if matches!((entered, journal.as_ref()), (false, JournalV72::Play(_))
                        | (true, JournalV72::Land { .. })))
                },
            );
            assert_eq!(fit.objects.get(card).zone, Zone::Battlefield);
            assert_eq!(fit.objects.get(card).controller, P0);
            assert_eq!(fit.objects.get(card).owner, P1);
            assert_eq!(fit.players[P0.index()].lands_played_this_turn, 1);
            assert_eq!(crossed.players[P0.index()].lands_played_this_turn, 0);
            assert_eq!(
                crossed.objects.get(card).zone,
                if entered {
                    Zone::Battlefield
                } else {
                    Zone::Exile
                }
            );
        }
    }

    #[test]
    fn stashed_creature_stops_at_each_cast_receipt_including_harvester() {
        let (state, card) = stashed_for_play("Llanowar Elves");
        for stage in 0..4 {
            let (fit, crossed) = at_bound(
                &state,
                card,
                |state| answer_and_advance(state, Action::CastSpell(card)),
                |event| match event {
                    CommittedEvent::HarvesterCastAnnouncedV1 { cast } => {
                        stage == 1 && cast.source == card
                    }
                    CommittedEvent::TinybonesV72 { journal } => matches!(
                        (stage, journal.as_ref()),
                        (0, JournalV72::Play(_))
                            | (2, JournalV72::Announced { .. })
                            | (3, JournalV72::Paid { .. })
                    ),
                    _ => false,
                },
            );
            let published = |branch: &GameState| {
                branch.engine.event_history.iter()
                .any(|event| matches!(event, CommittedEvent::SpellCast { spell, .. } if *spell == card))
            };
            assert!(published(&fit));
            assert_eq!(fit.objects.get(card).controller, P0);
            assert_eq!(fit.objects.get(card).owner, P1);
            assert_eq!(
                fit.players[P0.index()].mana_pool[ManaColor::G.pool_index()],
                0
            );
            assert!(!published(&crossed));
            assert!(crossed.engine.pending_cast.is_none());
            assert_eq!(
                crossed.objects.get(card).zone,
                if stage == 0 { Zone::Exile } else { Zone::Stack }
            );
            assert_eq!(
                crossed.players[P0.index()].mana_pool[ManaColor::G.pool_index()],
                u8::from(stage != 3)
            );
        }
    }

    #[test]
    fn tinybones_discard_receipt_stops_before_waiting_triggers() {
        let (state, tinybones, victim) = tinybones_discard("Forest");
        let (fit, crossed) = at_bound(
            &state,
            tinybones,
            |state| answer_and_advance(state, Action::Discard(vec![victim])),
            |event| {
                matches!(event, CommittedEvent::TinybonesV72 { journal }
                if matches!(journal.as_ref(), JournalV72::Discarded(row) if row.card.source == victim))
            },
        );
        assert!(matches!(
            fit.stack.last().and_then(|row| row.inline_effect.as_ref()),
            Some(EffectOp::TinybonesStashV72 { .. })
        ));
        assert_eq!(crossed.objects.get(victim).zone, Zone::Graveyard);
        assert!(crossed.engine.pending_triggers.is_empty());
    }

    #[test]
    fn tinybones_exile_and_stash_receipt_stop_the_resolution_tail() {
        let (mut state, tinybones, victim) = tinybones_discard("Forest");
        step(&mut state, Action::Discard(vec![victim])).unwrap();
        at_stack(&mut state, tinybones, StackItemKind::TriggeredAbility);
        assert!(matches!(
            state
                .stack
                .last()
                .and_then(|row| row.inline_effect.as_ref()),
            Some(EffectOp::TinybonesStashV72 { .. })
        ));
        for after_exile in [false, true] {
            let (fit, crossed) = at_bound(&state, tinybones, resolve, |event| {
                if after_exile {
                    matches!(event, CommittedEvent::TinybonesV72 { journal }
                        if matches!(journal.as_ref(), JournalV72::Stashed { exiled, .. } if exiled.object == victim))
                } else {
                    moved(event, victim, Zone::Graveyard, Zone::Exile)
                }
            });
            assert!(matches!(
                fit.engine.event_history.last(),
                Some(CommittedEvent::TinybonesV72 { journal })
                    if matches!(journal.as_ref(), JournalV72::Finished { countered: false, .. })
            ));
            assert_eq!(fit.objects.get(victim).counters.stash, 1);
            assert_eq!(crossed.objects.get(victim).zone, Zone::Exile);
            assert_eq!(
                crossed.objects.get(victim).counters.stash,
                i32::from(after_exile)
            );
            assert!(crossed.stack.is_empty());
        }
    }

    fn kaito_discard(state: &mut GameState) -> (ObjectId, ObjectId, ObjectId) {
        let kaito = put(state, P0, "Kaito, Cunning Infiltrator", Zone::Hand);
        let discard = put(state, P0, "Forest", Zone::Hand);
        let elf = put(state, P0, "Llanowar Elves", Zone::Battlefield);
        cast(state, kaito, &[(ManaColor::C, 1), (ManaColor::U, 2)]);
        finish(state, None);
        step(state, Action::ActivateAbility(kaito, 0)).unwrap();
        let selection = drive_to(
            state,
            |_, decision| matches!(decision, Decision::ChooseEffectTargets { .. }),
            None,
        );
        assert!(
            matches!(selection, Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(elf)))
        );
        step(state, Action::ChooseEffectTarget(Target::Object(elf))).unwrap();
        let offered = drive_to(
            state,
            |_, decision| matches!(decision, Decision::Discard { .. }),
            None,
        );
        assert!(matches!(offered, Decision::Discard { choices, .. } if choices.contains(&discard)));
        (kaito, discard, elf)
    }

    fn kaito_finished(state: &GameState, kaito: ObjectId) -> bool {
        state.engine.event_history.iter().any(|event| {
            matches!(event,
            CommittedEvent::KaitoCunningV75 { journal }
            if matches!(journal.as_ref(), JournalV75::Finished { item } if item.source == kaito))
        })
    }

    #[test]
    fn kaito_discard_receipts_stop_before_changing_the_continuation() {
        let mut state = world(P0);
        let (kaito, discard, elf) = kaito_discard(&mut state);
        let pending = state.engine.pending_effect.as_ref().unwrap();

        for finished in [false, true] {
            let (fit, crossed) = at_bound(
                &state,
                kaito,
                |state| answer_and_advance(state, Action::Discard(vec![discard])),
                |event| {
                    matches!(event, CommittedEvent::KaitoCunningV75 { journal }
                    if matches!(journal.as_ref(), JournalV75::DiscardFinished { .. }) && finished
                        || matches!(journal.as_ref(), JournalV75::DiscardInput { .. }) && !finished)
                },
            );
            assert!(fit.engine.pending_effect.is_none());
            assert_eq!(fit.objects.get(discard).zone, Zone::Graveyard);
            assert!(crate::vampire_gourmand_v1::cant_be_blocked(&fit, elf));
            assert!(kaito_finished(&fit, kaito));
            assert_eq!(crossed.engine.pending_effect.as_ref(), Some(pending));
            assert!(crate::vampire_gourmand_v1::cant_be_blocked(&crossed, elf));
            assert!(!kaito_finished(&crossed, kaito));
            assert_eq!(crossed.engine.pending_discard.is_none(), finished);
            assert_eq!(
                crossed.objects.get(discard).zone,
                if finished {
                    Zone::Graveyard
                } else {
                    Zone::Hand
                }
            );
        }
    }

    #[test]
    fn kaito_partial_trigger_collection_stops_at_the_tutelage_receipt() {
        let mut state = world(P0);
        let tutelage = put(&mut state, P0, "Sphinx's Tutelage", Zone::Hand);
        cast(
            &mut state,
            tutelage,
            &[(ManaColor::C, 2), (ManaColor::U, 1)],
        );
        finish(&mut state, None);
        let (kaito, discard, elf) = kaito_discard(&mut state);
        assert!(state.engine.pending_triggers.is_empty());
        let (fit, crossed) = at_bound(
            &state,
            kaito,
            |state| answer_and_advance(state, Action::Discard(vec![discard])),
            |event| matches!(event, CommittedEvent::SphinxsTutelageCollectedV1 { .. }),
        );
        assert!(fit.engine.pending_effect.is_none());
        assert!(crate::vampire_gourmand_v1::cant_be_blocked(&fit, elf));
        assert!(kaito_finished(&fit, kaito));
        assert_eq!(crossed.objects.get(discard).zone, Zone::Hand);
        assert!(crate::vampire_gourmand_v1::cant_be_blocked(&crossed, elf));
        assert!(!kaito_finished(&crossed, kaito));
        assert!(crossed.engine.pending_discard.is_some());
        assert!(crossed.engine.pending_triggers.is_empty());
    }
}
