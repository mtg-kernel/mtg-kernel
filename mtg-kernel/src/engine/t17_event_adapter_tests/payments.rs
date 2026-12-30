use super::*;

#[test]
fn gloom_mana_tap_stops_at_its_payer_and_never_pays_for_free_during_resolution() {
    for actor in [P0, P1] {
        let mut state = world();
        state.active_player = actor;
        state.priority_player = actor;
        let painter = put(&mut state, actor, "Painter's Servant", Zone::Battlefield);
        state.objects.get_mut(painter).v4.chosen_color = Some(ManaColor::W);
        state.objects.get_mut(painter).v4.layer_timestamp = Some(1);
        put(&mut state, actor.opponent(), "Gloom", Zone::Battlefield);
        let lair = put(&mut state, actor, "Valgavoth's Lair", Zone::Battlefield);
        state.objects.get_mut(lair).v4.chosen_color = Some(ManaColor::B);
        state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 2;
        let before = state.state_hash();
        assert!(!can_pay_effect_mana(actor, &[], 3, &state));
        assert!(!pay_effect_mana(actor, &[], 3, &mut state).unwrap());
        assert_eq!(state.state_hash(), before);

        let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
        let mut effect = state.clone();
        assert!(can_pay_effect_mana(actor, &[], 3, &effect));
        assert!(pay_effect_mana(actor, &[], 3, &mut effect).unwrap());
        assert!(!effect.objects.get(lair).tapped);
        assert!(effect.objects.get(mountain).tapped);
        assert_eq!(effect.players[actor.index()].mana_pool, [0; 6]);

        let (fits, crossed) = boundary(
            &state,
            lair,
            |s| step_without_linked_aura_v1(s, Action::ActivateManaAbility(lair)),
            |e| matches!(e, CommittedEvent::Tap { object } if *object == mountain),
        );
        assert!(fits.objects.get(mountain).tapped);
        assert!(fits.objects.get(lair).tapped);
        assert_eq!(fits.players[actor.index()].mana_pool, [0, 0, 1, 0, 0, 0]);
        assert!(crossed.objects.get(mountain).tapped);
        assert!(!crossed.objects.get(lair).tapped);
        assert_eq!(
            crossed.players[actor.index()].mana_pool,
            state.players[actor.index()].mana_pool
        );
        assert_eq!(crossed.engine.mana_ability_activations, 0);
    }
}

#[test]
fn gloom_rain_stops_at_payment_before_sacrificing_or_adding_mana() {
    use crate::eternal_legacy_e8a_v1::statics::rain_ability_index;

    for actor in [P0, P1] {
        let mut state = world();
        state.active_player = actor;
        state.priority_player = actor;
        let land = put(&mut state, actor, "Valgavoth's Lair", Zone::Battlefield);
        state.objects.get_mut(land).v4.chosen_color = Some(ManaColor::B);
        let rain = put(&mut state, actor, "Rain of Filth", Zone::Hand);
        state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 1;
        for action in [Action::CastSpell(rain), Action::Pass, Action::Pass] {
            issue_and_step_for_test(&mut state, action).unwrap();
        }
        let _ = advance_until_decision(&mut state);
        assert_eq!(state.objects.get(rain).zone, Zone::Graveyard);
        let slot = rain_ability_index(&state, land).unwrap();
        let painter = put(&mut state, actor, "Painter's Servant", Zone::Battlefield);
        state.objects.get_mut(painter).v4.chosen_color = Some(ManaColor::W);
        state.objects.get_mut(painter).v4.layer_timestamp = Some(1);
        put(&mut state, actor.opponent(), "Gloom", Zone::Battlefield);
        state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 2;
        assert_eq!(rain_ability_index(&state, land), None);
        let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
        assert_eq!(rain_ability_index(&state, land), Some(slot));
        let activate =
            |s: &mut GameState| step_without_linked_aura_v1(s, Action::ActivateAbility(land, slot));

        let (paid, payer) = boundary(
            &state,
            land,
            activate,
            |e| matches!(e, CommittedEvent::Tap { object } if *object == mountain),
        );
        assert!(payer.objects.get(mountain).tapped);
        assert_eq!(payer.players[actor.index()].mana_pool, [0, 0, 0, 0, 0, 2]);
        assert_eq!(payer.objects.get(land).zone, Zone::Battlefield);
        assert!(!payer.objects.get(land).tapped);
        assert!(!payer
            .engine
            .event_history
            .iter()
            .any(|e| matches!(e, CommittedEvent::Sacrificed { object, .. } if *object == land)));

        let (_, marker) = boundary(
            &state,
            land,
            activate,
            |e| matches!(e, CommittedEvent::Sacrificed { object, .. } if *object == land),
        );
        assert!(marker.objects.get(mountain).tapped);
        assert_eq!(marker.players[actor.index()].mana_pool, [0; 6]);
        assert_eq!(marker.objects.get(land).zone, Zone::Battlefield);
        let (_, moved_land) = boundary(
            &state,
            land,
            activate,
            moved(land, Zone::Battlefield, Zone::Graveyard),
        );
        assert_eq!(moved_land.objects.get(land).zone, Zone::Graveyard);
        assert_eq!(moved_land.players[actor.index()].mana_pool, [0; 6]);
        assert_eq!(paid.objects.get(land).zone, Zone::Graveyard);
        assert_eq!(paid.players[actor.index()].mana_pool, [0, 0, 1, 0, 0, 0]);
        assert!(paid.stack.is_empty());
    }
}

#[test]
fn tower_stops_at_the_real_sacrifice_or_return_before_adding_the_quoted_mana() {
    for actor in [P0, P1] {
        let mut state = world();
        state.active_player = actor;
        state.priority_player = actor;
        let sphere = put(
            &mut state,
            actor.opponent(),
            "Damping Sphere",
            Zone::Battlefield,
        );
        let lockdown = put(&mut state, actor, "Temporary Lockdown", Zone::Hand);
        state.players[actor.index()].mana_pool = [2, 0, 0, 0, 0, 1];
        issue_and_step_for_test(&mut state, Action::CastSpell(lockdown)).unwrap();
        for _ in 0..4 {
            let _ = advance_until_decision(&mut state);
            if state.objects.get(sphere).zone == Zone::Exile {
                break;
            }
            issue_and_step_for_test(&mut state, Action::Pass).unwrap();
        }
        let _ = advance_until_decision(&mut state);
        assert_eq!(state.objects.get(sphere).zone, Zone::Exile);
        // Opalescence needs its entry timestamp to animate Lockdown.
        let opalescence = put(&mut state, actor, "Opalescence", Zone::Hand);
        state.players[actor.index()].mana_pool = [2, 0, 0, 0, 0, 2];
        for action in [Action::CastSpell(opalescence), Action::Pass, Action::Pass] {
            issue_and_step_for_test(&mut state, action).unwrap();
        }
        let _ = advance_until_decision(&mut state);
        assert_eq!(state.objects.get(opalescence).zone, Zone::Battlefield);
        assert!(object_has_type(&state, lockdown, CardType::Creature));
        assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
        let tower = put(&mut state, actor, "Phyrexian Tower", Zone::Battlefield);
        state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 255;
        let activate = |s: &mut GameState| {
            step_without_linked_aura_v1(
                s,
                Action::ActivateManaAbilityWithCostTarget(tower, ManaColor::B, lockdown),
            )
        };
        let (paid, tapped) = boundary(
            &state,
            tower,
            activate,
            |e| matches!(e, CommittedEvent::Tap { object } if *object == tower),
        );
        assert!(tapped.objects.get(tower).tapped);
        assert_eq!(tapped.objects.get(lockdown).zone, Zone::Battlefield);
        let (_, left) = boundary(
            &state,
            tower,
            activate,
            moved(lockdown, Zone::Battlefield, Zone::Graveyard),
        );
        assert_eq!(left.objects.get(lockdown).zone, Zone::Graveyard);
        assert_eq!(left.objects.get(sphere).zone, Zone::Exile);
        let (_, returned) = boundary(
            &state,
            tower,
            activate,
            moved(sphere, Zone::Exile, Zone::Battlefield),
        );
        assert_eq!(returned.objects.get(sphere).zone, Zone::Battlefield);
        for interrupted in [&tapped, &left, &returned] {
            assert_eq!(
                interrupted.players[actor.index()].mana_pool,
                [0, 0, 255, 0, 0, 0]
            );
            assert_eq!(interrupted.engine.mana_ability_activations, 0);
        }
        assert_eq!(paid.players[actor.index()].mana_pool, [0, 0, 255, 0, 0, 1]);
        assert_eq!(paid.engine.mana_ability_activations, 1);
    }
}

#[test]
fn activation_stops_on_the_first_of_two_tap_payments() {
    for (name, index) in [("Aang, Swift Savior", 2), ("Esika's Chariot", 0)] {
        let mut state = world();
        let source = put(&mut state, P0, name, Zone::Battlefield);
        let first = put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
        let second = put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 6;
        begin_activation(&mut state, P0, source, index);
        if name == "Esika's Chariot" {
            choose_crew_member(&mut state, Target::Object(first)).unwrap();
            choose_crew_member(&mut state, Target::Object(second)).unwrap();
            finish_crew(&mut state).unwrap();
        } else {
            apply_choose_cost_target(&mut state, first).unwrap();
            apply_choose_cost_target(&mut state, second).unwrap();
        }
        let (fits, crossed) = boundary(
            &state,
            source,
            finalize_activation,
            |e| matches!(e, CommittedEvent::Tap { object } if *object == first),
        );
        assert!(fits.objects.get(second).tapped);
        assert_eq!(fits.stack.last().unwrap().source, source);
        assert!(crossed.objects.get(first).tapped);
        assert!(!crossed.objects.get(second).tapped);
        assert!(crossed.stack.is_empty());
    }
}

#[test]
fn cycling_discard_stops_before_ability_publication() {
    let mut state = world();
    let lorien = put(&mut state, P0, "Lorien Revealed", Zone::Hand);
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    begin_activation(&mut state, P0, lorien, 0);
    let (fits, crossed) = boundary(
        &state,
        lorien,
        finalize_activation,
        moved(lorien, Zone::Hand, Zone::Graveyard),
    );
    assert_eq!(fits.stack.last().unwrap().source, lorien);
    assert_eq!(crossed.objects.get(lorien).zone, Zone::Graveyard);
    assert!(crossed.stack.is_empty());
}

#[test]
fn printed_alternative_costs_stop_at_the_chosen_move() {
    for name in ["Daze", "Force of Will", "Gush"] {
        let mut state = world();
        let spell = put(&mut state, P0, name, Zone::Hand);
        let (zone, destination, card) = if name == "Force of Will" {
            (Zone::Hand, Zone::Exile, "Brainstorm")
        } else {
            (Zone::Battlefield, Zone::Hand, "Island")
        };
        let first = put(&mut state, P0, card, zone);
        let mut picks = vec![first];
        if name == "Gush" {
            picks.push(put(&mut state, P0, card, zone));
        }
        let components = card_def::CARD_DEFS[state.objects.get(spell).card_def as usize]
            .alt_cost
            .unwrap()
            .components;
        let (fits, crossed) = boundary(
            &state,
            spell,
            |s| commit_cost_components_from_plan_v1(s, P0, spell, components, &picks, None),
            moved(first, zone, destination),
        );
        assert!(picks
            .iter()
            .all(|&id| fits.objects.get(id).zone == destination));
        assert_eq!(crossed.objects.get(first).zone, destination);
        if let Some(&later) = picks.get(1) {
            assert_eq!(crossed.objects.get(later).zone, zone);
        }
    }
}

#[test]
fn ninjutsu_stops_at_the_returned_attacker_and_at_entry() {
    let mut state = world();
    let attacker = put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
    state.step = Step::DeclareAttackers;
    apply_declare_attackers(&mut state, vec![attacker]).unwrap();
    state.step = Step::DeclareBlockers;
    apply_declare_blockers(&mut state, Vec::new()).unwrap();
    let shinobi = put(&mut state, P0, "Fallen Shinobi", Zone::Hand);
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
    begin_activation(&mut state, P0, shinobi, 0);
    apply_choose_cost_target(&mut state, attacker).unwrap();
    let (paid, crossed) = boundary(
        &state,
        shinobi,
        finalize_activation,
        moved(attacker, Zone::Battlefield, Zone::Hand),
    );
    assert!(crossed.stack.is_empty());
    assert_eq!(paid.stack.last().unwrap().source, shinobi);
    let (fits, crossed) = boundary(
        &paid,
        shinobi,
        resolve_top_of_stack,
        moved(shinobi, Zone::Hand, Zone::Battlefield),
    );
    assert!(fits.engine.combat.attackers.contains(&shinobi));
    assert!(fits.objects.get(shinobi).tapped);
    assert!(!crossed.engine.combat.attackers.contains(&shinobi));
    assert!(!crossed.objects.get(shinobi).tapped);
}

#[test]
fn deluge_life_loss_stops_before_the_life_x_receipt() {
    let mut state = world();
    let spell = put(&mut state, P0, "Toxic Deluge", Zone::Hand);
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
    begin_cast(&mut state, P0, spell);
    apply_pending_cast_effect_option(&mut state, 2).unwrap();
    let (fits, crossed) = boundary(
        &state,
        spell,
        |s| finalize_cast(s, Vec::new()),
        |event| {
            matches!(
                event,
                CommittedEvent::LifeLoss {
                    player: P0,
                    amount: 2
                }
            )
        },
    );
    assert!(fits.objects.get(spell).v4.finalized_cast_binding.is_some());
    assert!(crossed
        .objects
        .get(spell)
        .v4
        .finalized_cast_binding
        .is_none());
    assert!(!crossed.engine.event_history.iter().any(
        |event| matches!(event, CommittedEvent::CastLifeXPaidV1 { spell: id, .. } if *id == spell)
    ));
}

#[test]
fn land_entries_stop_before_spending_the_land_play() {
    for back in [false, true] {
        let mut state = world();
        let land = if back {
            put(&mut state, P0, "Sink into Stupor", Zone::Hand)
        } else {
            let shinobi = put(&mut state, P0, "Fallen Shinobi", Zone::Battlefield);
            let land = put(&mut state, P1, "Island", Zone::Library);
            let context = ctx(&state, shinobi, &[]);
            standard_cards_v1::execute(
                &standard(EternalOpV1::C6aV1(
                    crate::eternal_cube_c6a_v1::C6aOpV1::FallenShinobiHitV1,
                )),
                &context,
                &mut state,
            );
            assert_eq!(state.objects.get(land).zone, Zone::Exile);
            land
        };
        let from = state.objects.get(land).zone;
        let (fits, crossed) = boundary(
            &state,
            land,
            |s| step_without_linked_aura_v1(s, Action::PlayLand(land)),
            moved(land, from, Zone::Battlefield),
        );
        assert_eq!(fits.players[0].lands_played_this_turn, 1);
        assert_eq!(crossed.players[0].lands_played_this_turn, 0);
        if back {
            assert!(crossed
                .eternal_v1
                .as_ref()
                .and_then(|e| e.e3.as_ref())
                .is_none_or(|e3| e3.springs_entering.is_empty()));
            assert_eq!(fits.objects.get(land).v4.face_index, 1);
        } else {
            assert_eq!(fits.objects.get(land).controller, P0);
        }
    }
}

fn borrowed_elf_tap(name: &str) -> (GameState, ObjectId, u8) {
    let mut state = world();
    let cauldron = put(&mut state, P0, "Agatha's Soul Cauldron", Zone::Battlefield);
    let host = put(&mut state, P0, name, Zone::Battlefield);
    let elf = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(cauldron, 0)).unwrap();
    let context = stack_context(
        &mut state,
        cauldron,
        StackItemKind::ActivatedAbility,
        Some(Target::Object(elf)),
        &[],
    );
    standard_cards_v1::execute(
        &StandardOpV1::ExileTargetCardWithSource,
        &context,
        &mut state,
    );
    state.objects.get_mut(host).counters.plus1_plus1 = 1;
    let index = standard_cards_v1::cauldron_granted_abilities(&state, host)
        .into_iter()
        .find(|(_, card, _, _)| *card == elf)
        .unwrap()
        .0;
    (state, host, index)
}

#[test]
fn cauldron_mana_stops_during_gloom_payment_before_tapping_the_host() {
    let (mut state, host, index) = borrowed_elf_tap("Enduring Innocence");
    put(&mut state, P1, "Gloom", Zone::Battlefield);
    let land = put(&mut state, P0, "Mountain", Zone::Battlefield);
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
    let (fits, crossed) = boundary(
        &state,
        host,
        |s| step_without_linked_aura_v1(s, Action::ActivateAbility(host, index)),
        |e| matches!(e, CommittedEvent::Tap { object } if *object == land),
    );
    assert!(fits.objects.get(land).tapped);
    assert!(fits.objects.get(host).tapped);
    assert_eq!(fits.players[0].mana_pool[ManaColor::G.pool_index()], 1);
    assert_eq!(fits.players[0].mana_pool[ManaColor::C.pool_index()], 0);
    assert!(crossed.objects.get(land).tapped);
    assert!(!crossed.objects.get(host).tapped);
    assert_eq!(crossed.players[0].mana_pool, state.players[0].mana_pool);
    assert_eq!(crossed.engine.mana_ability_activations, 0);
}

#[test]
fn cauldron_mana_stops_on_tap_or_mana_before_recording_the_activation() {
    let (state, host, index) = borrowed_elf_tap("Tolarian Terror");
    let green = ManaColor::G.pool_index();
    for on_mana in [false, true] {
        let (fits, crossed) = boundary(
            &state,
            host,
            |s| step_without_linked_aura_v1(s, Action::ActivateAbility(host, index)),
            |e| {
                if on_mana {
                    matches!(e, CommittedEvent::ManaAdded { player: P0, .. })
                } else {
                    matches!(e, CommittedEvent::Tap { object } if *object == host)
                }
            },
        );
        assert_eq!(fits.players[0].mana_pool[green], 1);
        assert_eq!(fits.engine.mana_ability_activations, 1);
        assert_ne!(fits.standard_v1, state.standard_v1);
        assert_eq!(crossed.standard_v1, state.standard_v1);
        assert!(crossed.objects.get(host).tapped);
        assert_eq!(crossed.players[0].mana_pool[green], u8::from(on_mana));
        assert_eq!(crossed.engine.mana_ability_activations, 0);
        assert_eq!(crossed.engine.last_mana_ability_activator, None);
    }
}

#[test]
fn gwenna_mana_stops_at_the_tap_or_the_complete_restricted_pair() {
    let mut state = world();
    let host = put(&mut state, P0, "Gwenna, Eyes of Gaea", Zone::Battlefield);
    let green = ManaColor::G.pool_index();
    state.players[0].mana_pool[green] = u8::MAX;
    for on_mana in [false, true] {
        let (fits, crossed) = boundary(
            &state,
            host,
            |s| step_without_linked_aura_v1(s, Action::ActivateAbility(host, 14)),
            |e| {
                if on_mana {
                    matches!(e, CommittedEvent::ManaAdded { player: P0, colors }
                        if colors.as_slice() == [ManaColor::G, ManaColor::G])
                } else {
                    matches!(e, CommittedEvent::Tap { object } if *object == host)
                }
            },
        );
        let units = &fits.players[0].restricted_mana_pool.0;
        assert_eq!(units.len(), 2);
        assert_eq!(fits.players[0].mana_pool[green], u8::MAX);
        assert_eq!(fits.engine.mana_ability_activations, 1);
        assert!(crossed.objects.get(host).tapped);
        assert_eq!(crossed.players[0].mana_pool[green], u8::MAX);
        if on_mana {
            assert_eq!(&crossed.players[0].restricted_mana_pool.0, units);
        } else {
            assert!(crossed.players[0].restricted_mana_pool.0.is_empty());
        }
        assert_eq!(crossed.engine.mana_ability_activations, 0);
        assert_eq!(crossed.engine.last_mana_ability_activator, None);
    }
}
