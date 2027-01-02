use super::*;
use crate::human_bo3_v1::{HumanActionRequestV1, HumanDecisionProjectorV1 as Projector};
use crate::ids::PlayerId;
use crate::policy_observation_v6::tests::{put, ready_state};
use crate::rl_session::{FastActorDecisionV1, FastActorResponseV1, FastActorSessionV1 as Session};

mod wording;

fn decision(session: &Session) -> FastActorDecisionV1 {
    let FastActorResponseV1::Decision(d) = session.current_response() else {
        panic!("expected a live menu")
    };
    d
}

fn prompt(session: &Session) -> HumanDecisionV1 {
    let d = decision(session);
    Projector::new_v4(d.acting_player)
        .project_current(session, d)
        .unwrap()
}

#[test]
fn cube_catalog_reserves_choice_suffix() {
    use crate::standard_creature_choices_v1::{
        CounterKindV1, CreatureChoiceOptionV1 as OptionText,
    };
    let check = |text: &str| assert!(!text.contains('['), "{text}");
    for (id, def) in crate::card_def::CARD_DEFS.iter().enumerate() {
        check(def.name);
        check(def.object_name);
        // Meddling Mage also offers split names (substrings), back
        // faces and alternate spell names, including Omens.
        if let Some(back) = &def.transform_face {
            check(back.name);
        }
        if let Some(name) =
            crate::eternal_sideboard_s1b_v1::meddling_mage_entry::alternate_spell_name(def)
        {
            check(name);
        }
        check(
            &OptionText::CopyExiledCreature {
                card_def: id as u16,
            }
            .label(),
        );
    }
    for ty in crate::creature_types_v60::CreatureTypeV60::ALL {
        check(ty.canonical_name());
    }
    for kind in CounterKindV1::ALL {
        check(&OptionText::RemoveCounter(kind).label());
    }
    for option in [
        OptionText::Decline,
        OptionText::PayGreen(1),
        OptionText::PayWhiteBlackAndTwoLife,
    ] {
        check(&option.label());
    }
}

#[test]
fn cube_suffixes_keep_every_private_index() {
    let mut rows = vec![
        ("Select".into(), 0),
        ("Pass".into(), 1),
        ("Select".into(), 2),
    ];
    distinguish(&mut rows);
    assert_eq!(
        rows,
        [
            ("Pass".into(), 1),
            ("Select [choice 1]".into(), 0),
            ("Select [choice 2]".into(), 2)
        ]
    );
}

#[test]
fn cube_v4_only_preserves_retries_and_the_live_permutation() {
    let mut state = ready_state();
    for _ in 0..2 {
        put(&mut state, PlayerId::P0, "Forest", Zone::Hand);
    }
    let frozen = Session::from_v3_fixture_state(state.clone());
    let cube = Session::from_cube_v1_fixture_state(state);
    let d = decision(&cube);
    assert_eq!(decision(&frozen), d);
    let old = prompt(&frozen);
    let mut projector = Projector::new_v4(d.acting_player);
    assert_eq!(projector.project_current(&frozen, d).unwrap(), old);
    let visible = projector.project_current(&cube, d).unwrap();
    assert_ne!(visible.prompt_seq, old.prompt_seq);
    assert_eq!(visible.state, old.state);
    assert!(old
        .actions
        .iter()
        .any(|a| a.label.ends_with("for the turn")));
    assert!(visible
        .actions
        .iter()
        .all(|a| !a.label.ends_with("for the turn")));
    assert_eq!(visible, projector.project_current(&cube, d).unwrap());
    assert_eq!(
        Projector::new_v4(PlayerSeatV1::P1).project_current(&cube, d),
        Err(Error::NotHumanTurn)
    );
    let mut stale = d;
    stale.step += 1;
    assert_eq!(
        projector.project_current(&cube, stale),
        Err(Error::StaleDecision)
    );
    let labels = &visible.actions;
    assert!(labels.windows(2).all(|w| w[0].label < w[1].label));
    assert_eq!(
        labels
            .iter()
            .filter(|a| a.label.starts_with("Play Forest ["))
            .count(),
        2
    );
    for row in labels {
        let mut live = cube.clone();
        let mut direct = cube.clone();
        let mut adapter = Projector::new_v4(d.acting_player);
        let menu = adapter.project_current(&live, d).unwrap();
        let index =
            adapter.pending.as_ref().unwrap().engine_action_indexes[row.action_index as usize];
        direct.step(d.episode_id, d.step, index).unwrap();
        let request = HumanActionRequestV1 {
            prompt_seq: menu.prompt_seq,
            action_index: row.action_index,
        };
        let receipt = adapter.submit(&mut live, request.clone()).unwrap();
        assert_eq!(adapter.submit(&mut live, request).unwrap(), receipt);
        assert_eq!(
            live.privileged_core_environment_hash(),
            direct.privileged_core_environment_hash()
        );
    }
}

#[test]
fn cube_tied_pairs_follow_batch_arrival_after_renumbering() {
    use crate::engine::{EffectDuration, Layers, UntilEndOfTurnEffect};
    use crate::event::{propose_and_commit_batch, ProposedEvent};
    let mut baseline = None;
    for reversed in [false, true] {
        let mut state = ready_state();
        put(&mut state, PlayerId::P0, "Forest", Zone::Hand);
        let events = [
            "Human Soldier Token",
            "Human Soldier Token",
            "Treasure Token",
            "Treasure Token",
        ]
        .map(|name| {
            ProposedEvent::create_token(
                crate::card_def::card_id_by_name(name).unwrap(),
                PlayerId::P1,
            )
        });
        propose_and_commit_batch(&mut state, Vec::from(events));
        let ids = &mut state.players[1].battlefield;
        assert_eq!(ids.len(), 4);
        // Relabel both pairs before assigning the asymmetric roles. The first
        // arrival in each pair always belongs to the additional public set.
        if reversed {
            ids.swap(0, 1);
            ids.swap(2, 3);
        }
        for (i, object_ids) in [ids.clone(), vec![ids[0], ids[2]]].into_iter().enumerate() {
            state
                .engine
                .until_end_of_turn
                .push(UntilEndOfTurnEffect::ResolvedSetEffect {
                    object_ids,
                    layer: Layers::ABILITY_ADDING,
                    timestamp: i as u64 + 1,
                    duration: EffectDuration::EndOfTurn,
                    power: 0,
                    toughness: 0,
                    grant_haste: true,
                });
        }
        let session = Session::from_cube_v1_fixture_state(state);
        let visible = prompt(&session);
        let (obs, _, _) = Projector::new_v4(PlayerSeatV1::P0)
            .decision_input(&session, decision(&session))
            .unwrap();
        assert!(!crate::flat_policy_v6::in_v9_scope_v1());
        let mut handles = Handles::new(&obs).unwrap();
        let initial = project_state(&obs, &mut handles).unwrap();
        handles
            .order_handles(&initial, BTreeMap::new(), &(), true)
            .unwrap();
        for pair in obs.projection.surface.battlefield[1].chunks_exact(2) {
            let number = |i: usize| {
                handles.get(&pair[i].stable).unwrap().handle[1..]
                    .parse::<usize>()
                    .unwrap()
            };
            assert!(number(0) < number(1));
        }
        assert_eq!(baseline.get_or_insert_with(|| visible.clone()), &visible);
    }
}

#[test]
fn cube_trigger_returned_to_opponents_hand_stays_anonymous() {
    let mut baseline = None;
    for hidden in ["Island", "Mountain"] {
        let (mut state, source) = crate::rl_session::hidden_order_triggers_shared_source_state_v1();
        state.players[0].library.retain(|&id| id != source);
        let object = state.objects.get_mut(source);
        object.zone = Zone::Hand;
        object.owner = PlayerId::P1;
        object.controller = PlayerId::P1;
        object.card_def = crate::card_def::card_id_by_name(hidden).unwrap();
        object.name = hidden.into();
        for trigger in &mut state.engine.pending_triggers {
            trigger.source_contract.as_mut().unwrap().owner = PlayerId::P1;
        }
        state.players[1].hand.push(source);
        let visible = prompt(&Session::from_cube_v1_fixture_state(state));
        assert_eq!(visible.actions.len(), 2);
        assert_eq!(
            visible.actions[0].label,
            "Bottom to top: trigger 1, then trigger 2"
        );
        assert_eq!(
            visible.actions[1].label,
            "Bottom to top: trigger 2, then trigger 1"
        );
        assert_eq!(baseline.get_or_insert_with(|| visible.clone()), &visible);
    }
}

fn choose(session: &Session, suffix: &str) -> Session {
    let d = decision(session);
    let mut adapter = Projector::new_v4(d.acting_player);
    let menu = adapter.project_current(session, d).unwrap();
    let row = menu
        .actions
        .iter()
        .find(|a| a.label.ends_with(suffix))
        .unwrap_or_else(|| panic!("missing {suffix} in {:?}", menu.actions));
    let mut selected = session.clone();
    adapter
        .submit(
            &mut selected,
            HumanActionRequestV1 {
                prompt_seq: menu.prompt_seq,
                action_index: row.action_index,
            },
        )
        .unwrap();
    selected
}

#[test]
fn cube_cast_x_preserves_gaps_and_nonzero_kicker_minimum() {
    use crate::engine::{issue_and_step_for_test as act, Action};
    for kicked in [false, true] {
        let mut state = ready_state();
        let player = PlayerId::P0;
        let (name, values) = if kicked {
            state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
            state.players[0].mana_pool[ManaColor::C.pool_index()] = 3;
            ("Thieving Skydiver", vec![1, 2])
        } else {
            for _ in 0..3 {
                put(
                    &mut state,
                    player,
                    "It That Heralds the End",
                    Zone::Battlefield,
                );
            }
            state.players[0].mana_pool[ManaColor::C.pool_index()] = 5;
            ("Walking Ballista", vec![0, 1, 2, 4])
        };
        let source = put(&mut state, player, name, Zone::Hand);
        act(&mut state, Action::CastSpell(source)).unwrap();
        if kicked {
            act(&mut state, Action::ChooseKicker(true)).unwrap();
        }
        let session = Session::from_cube_v1_engine_windows_fixture_state(state);
        assert_eq!(prompt(&session).actions.len(), values.len());
        for x in values {
            let kind = if kicked { "Kicker X" } else { "X" };
            let selected = choose(&session, &format!("{kind} = {x}"));
            let item = selected.game_state().stack.last().unwrap();
            assert_eq!((item.source, item.v4.x_value), (source, x));
        }
    }
}

#[test]
fn cube_loyalty_x_matches_the_submitted_counter_cost() {
    use crate::engine::{issue_and_step_for_test, Action};
    let mut state = ready_state();
    let source = put(
        &mut state,
        PlayerId::P0,
        "Chandra, Chill of Compliance",
        Zone::Battlefield,
    );
    crate::planeswalker_v1::after_zone_change(&mut state, source, None);
    put(&mut state, PlayerId::P1, "Gurmag Angler", Zone::Battlefield);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(source, 2)).unwrap();
    let session = Session::from_cube_v1_engine_windows_fixture_state(state);
    assert_eq!(prompt(&session).actions.len(), 4);
    for x in 0..=3 {
        let selected = choose(&session, &format!("Remove {x} loyalty counters (X = {x})"));
        assert_eq!(
            selected
                .game_state()
                .engine
                .pending_activation
                .as_ref()
                .unwrap()
                .loyalty_x,
            Some(x)
        );
    }
}

#[test]
fn cube_resolving_draw_payment_uses_the_offered_amounts() {
    use crate::engine::{advance_until_decision, step, Action, Decision};
    use crate::event::{propose_and_commit, ProposedEvent};
    let mut state = ready_state();
    state.step = crate::state::Step::Main2;
    put(
        &mut state,
        PlayerId::P0,
        "Shanna, Purifying Blade",
        Zone::Battlefield,
    );
    for _ in 0..2 {
        put(&mut state, PlayerId::P0, "Forest", Zone::Battlefield);
        put(&mut state, PlayerId::P0, "Island", Zone::Library);
    }
    propose_and_commit(&mut state, ProposedEvent::life_gain(PlayerId::P0, 3));
    for _ in 0..30 {
        match advance_until_decision(&mut state) {
            Decision::CastSpellOrPass { .. } => step(&mut state, Action::Pass).unwrap(),
            Decision::ChooseEffectOption {
                option_count: 3, ..
            } => break,
            other => panic!("missing draw offer: {other:?}"),
        }
    }
    let session = Session::from_cube_v1_engine_windows_fixture_state(state);
    for n in 0..=2 {
        let selected = choose(&session, &format!("Pay {{{n}}} and draw {n} cards"));
        assert_eq!(selected.game_state().players[0].hand.len(), n);
    }
}

#[test]
fn cube_replaced_mana_names_the_original_ability_and_only_visible_cards() {
    use crate::engine::ReplacedManaAbilityV1::{Printed, Restricted};
    let mut state = ready_state();
    let land = put(
        &mut state,
        PlayerId::P0,
        "Plaza of Heroes",
        Zone::Battlefield,
    );
    let payment = put(
        &mut state,
        PlayerId::P0,
        "Llanowar Elves",
        Zone::Battlefield,
    );
    let hidden = put(&mut state, PlayerId::P1, "Mountain", Zone::Hand);
    let session = Session::from_cube_v1_engine_windows_fixture_state(state);
    let d = decision(&session);
    let (observation, _, _) = Projector::new_v4(d.acting_player)
        .decision_input(&session, d)
        .unwrap();
    let handles = Handles::new(&observation).unwrap();
    // Cube refuses replaced taps at the binding boundary. Exercise the
    // renderer directly with visible handles from an ordinary position.
    let renderer = Renderer {
        facts: facts::Facts::default(),
        numbers: None,
        observation: &observation,
        handles: &handles,
    };
    let reference = |id| crate::rl::card_ref(session.game_state(), id).unwrap();
    let label = |source, ability, target: Option<crate::ids::ObjectId>| {
        renderer.label(
            &A::ActivateReplacedManaAbilityV1 {
                actor: d.acting_player,
                source: reference(source),
                ability,
                cost_target: target.map(reference),
            },
            0,
        )
    };
    for (ability, kind) in [
        (Printed(ManaColor::W), "printed"),
        (Restricted(ManaColor::W), "restricted"),
    ] {
        let tap = format!("Tap Plaza of Heroes [c1] using its {kind} {{W}} ability");
        assert_eq!(label(land, ability, None), format!("{tap} (mana replaced)"));
        assert_eq!(
            label(land, ability, Some(payment)),
            format!("{tap}, paying with Llanowar Elves [c2] (mana replaced)")
        );
        assert_eq!(
            label(land, ability, Some(hidden)),
            format!("{tap}, paying with the card (mana replaced)")
        );
    }
    assert_eq!(
        label(hidden, Printed(ManaColor::R), None),
        "Tap the card using its printed {R} ability (mana replaced)"
    );
}

#[test]
fn cube_activations_keep_printed_slots_and_current_mana() {
    let mut state = ready_state();
    let p = PlayerId::P0;
    state.players[0].mana_pool = [5; 6];
    let jace = put(&mut state, p, "Jace, the Mind Sculptor", Zone::Battlefield);
    crate::planeswalker_v1::after_zone_change(&mut state, jace, None);
    let rock = put(&mut state, p, "Grim Monolith", Zone::Battlefield);
    state.objects.get_mut(rock).tapped = true;
    put(&mut state, p, "Forensic Gadgeteer", Zone::Battlefield);
    put(&mut state, p, "Zirda, the Dawnwaker", Zone::Battlefield);
    let session = Session::from_cube_v1_engine_windows_fixture_state(state);
    let menu = prompt(&session);
    for expected in [
        "ability 1 of 4, loyalty +2",
        "ability 2 of 4, loyalty 0",
        "ability 3 of 4, loyalty -1",
    ] {
        assert!(
            menu.actions
                .iter()
                .any(|a| a.label.contains("Jace, the Mind Sculptor") && a.label.contains(expected)),
            "{expected}"
        );
    }
    let selected = choose(&session, "ability 1 of 1, pay {1}");
    assert_eq!(
        selected.game_state().players[0]
            .mana_pool
            .iter()
            .copied()
            .sum::<u8>(),
        29
    );
    assert_eq!(selected.game_state().stack.last().unwrap().source, rock);
}

#[test]
fn cube_stage_distinguishes_both_saga_chapters_from_the_printed_tomb_tap() {
    use crate::engine::{self, Action, Decision};
    use crate::mana::ManaColor;
    use crate::policy_observation_v6::tests::ready_state_for;
    use crate::rl_session::{
        FlatActionCoreV1, FlatActionDecisionSliceBuffersV2, FlatActionKindV1, FlatActionObjectV2,
        FlatActionRefV2,
    };
    use crate::state::{Step, Target};

    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state_for(actor);
        for _ in 0..5 {
            for owner in [actor, actor.opponent()] {
                put(&mut state, owner, "Island", Zone::Library);
            }
        }
        let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
        let saga = put(
            &mut state,
            actor.opponent(),
            "Urza's Saga",
            Zone::Battlefield,
        );
        let tomb = put(
            &mut state,
            actor.opponent(),
            "Ancient Tomb",
            Zone::Battlefield,
        );
        let c = ManaColor::C.pool_index();
        // Copy Saga, earn both grants on consecutive turns, copy Tomb,
        // then stop with all four abilities payable at once.
        for (target, slot) in [(saga, 0), (tomb, 1)] {
            state.players[actor.index()].mana_pool[c] = 2;
            for action in [
                Action::ActivateAbility(stage, slot),
                Action::ChooseTarget(Target::Object(target)),
                Action::Pass,
                Action::Pass,
            ] {
                engine::issue_and_step_for_test(&mut state, action).unwrap();
            }
            // Passing twice yields priority. The next advance resolves
            // the copy effect before we inspect the land or move its target.
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. }
            ));
            assert_eq!(
                state.objects.get(stage).card_def,
                state.objects.get(target).card_def
            );
            if target == saga {
                crate::event::propose_and_commit(
                    &mut state,
                    crate::event::ProposedEvent::zone_change(saga, Zone::Graveyard),
                );
            }
            for _ in 0..200 {
                let d = engine::advance_until_decision(&mut state);
                if state.active_player == actor
                    && state.step == Step::Main1
                    && state.stack.is_empty()
                    && !state.objects.get(stage).tapped
                    && state.objects.get(stage).counters.lore == 2
                {
                    break;
                }
                let pass = match d {
                    Decision::CastSpellOrPass { .. } => Action::Pass,
                    Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                    Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
                    other => panic!("unexpected decision {other:?}"),
                };
                engine::step(&mut state, pass).unwrap();
            }
            assert!(!state.objects.get(stage).tapped);
        }
        state.players[actor.index()].mana_pool[c] = 2;
        // Keep a priority window even after paying for the Construct,
        // so both session routes stop with the activation on the stack.
        state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        let session = Session::from_cube_v1_engine_windows_fixture_state(state);
        let mut actions = vec![FlatActionCoreV1::default(); 32];
        let mut refs = vec![FlatActionRefV2::default(); 64];
        let mut objects = vec![FlatActionObjectV2::default(); 64];
        let slice = session
            .encode_current_flat_action_slice_v3(
                decision(&session),
                &mut FlatActionDecisionSliceBuffersV2 {
                    actions: &mut actions,
                    refs: &mut refs,
                    objects: &mut objects,
                },
            )
            .unwrap();
        actions.truncate(slice.active_action_count as usize);
        let row = |kind, index| {
            let matches: Vec<_> = actions
                .iter()
                .enumerate()
                .filter_map(|(i, a)| (a.kind == kind && a.ability_index == index).then_some(i))
                .collect();
            assert_eq!(matches.len(), 1);
            u32::try_from(matches[0]).unwrap()
        };
        let printed = row(FlatActionKindV1::ActivateManaAbility, 0);
        let retained = row(FlatActionKindV1::ActivateAbility, 0);
        assert_ne!(printed, retained);
        for (slot, text) in [
            (251, "tap to add {C} (Urza's Saga chapter I)"),
            (
                252,
                "create Karn Construct Token (Urza's Saga chapter II), pay {2}, tap",
            ),
        ] {
            let index = row(FlatActionKindV1::ActivateAbility, slot);
            let mut encoded = session.clone();
            encoded
                .consume_current_flat_action_slice_v3(slice.binding, index)
                .unwrap();
            let labeled = choose(&session, text);
            let after = labeled.game_state();
            assert_eq!(after.state_hash(), encoded.game_state().state_hash());
            assert!(after.objects.get(stage).tapped);
            assert_eq!(after.players[actor.index()].life, 20);
            assert_eq!(
                after.players[actor.index()].mana_pool[c],
                if slot == 251 { 3 } else { 0 }
            );
            assert_eq!(after.stack.len(), usize::from(slot == 252));
        }
        let mut paid = session.clone();
        paid.consume_current_flat_action_slice_v3(slice.binding, printed)
            .unwrap();
        let payer = &paid.game_state().players[actor.index()];
        assert_eq!((payer.mana_pool[c], payer.life), (4, 18));
    }
}

fn cast_to_choice(mut state: crate::state::GameState, name: &str) -> Session {
    use crate::engine::{advance_until_decision, issue_and_step_for_test, step, Action, Decision};
    let source = put(&mut state, PlayerId::P0, name, Zone::Hand);
    issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
    for _ in 0..16 {
        match advance_until_decision(&mut state) {
            Decision::CastSpellOrPass { .. } => step(&mut state, Action::Pass).unwrap(),
            _ => return Session::from_cube_v1_engine_windows_fixture_state(state),
        }
    }
    panic!("no choice after casting {name}")
}

fn check_thoughtseize_hand(include_land: bool) {
    use crate::engine::{issue_and_step_for_test as act, Action};
    use crate::rl_session::human_opening_v1::cube_client_state_for;
    use crate::state::Target;
    for actor in [PlayerId::P0, PlayerId::P1] {
        let other = actor.opponent();
        let mut baseline = None;
        for reverse in [false, true] {
            let mut state = cube_client_state_for(actor);
            state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 1;
            let spell = put(&mut state, actor, "Thoughtseize", Zone::Hand);
            let choices = ["Lightning Bolt", "Ponder"]
                .map(|name| (name, put(&mut state, other, name, Zone::Hand)));
            let land = include_land.then(|| put(&mut state, other, "Island", Zone::Hand));
            if reverse {
                state.players[other.index()].hand.reverse();
            }
            for action in [
                Action::CastSpell(spell),
                Action::ChooseTarget(Target::Player(other)),
                Action::Pass,
                Action::Pass,
            ] {
                act(&mut state, action).unwrap();
            }
            let session = Session::from_cube_v1_engine_windows_fixture_state(state);
            let menu = prompt(&session);
            let bytes = serde_json::to_vec(&menu).unwrap();
            assert_eq!(baseline.get_or_insert_with(|| bytes.clone()), &bytes);
            let known = &menu.state.known_hand_cards[other.index()];
            assert_eq!(known.len(), choices.len() + usize::from(include_land));
            assert_eq!(menu.actions.len(), choices.len());
            assert!(menu.actions.iter().all(|a| !a.label.contains(" [choice ")));
            if include_land {
                assert!(known.iter().any(|c| c.stable.name == "Island"));
                assert!(menu.actions.iter().all(|a| !a.label.contains("Island")));
            }
            for (name, id) in choices {
                let card = known.iter().find(|c| c.stable.name == name).unwrap();
                let prefix = format!("Select {name} [{}] for Thoughtseize [", card.stable.handle);
                let row = menu
                    .actions
                    .iter()
                    .find(|a| a.label.starts_with(&prefix))
                    .unwrap_or_else(|| panic!("missing {prefix} in {:?}", menu.actions));
                let selected = choose(&session, &row.label);
                let objects = &selected.game_state().objects;
                assert_eq!(objects.get(id).zone, Zone::Graveyard);
                if let Some(land) = land {
                    assert_eq!(objects.get(land).zone, Zone::Hand);
                }
            }
        }
    }
}

#[test]
fn cube_thoughtseize_names_both_choices_independent_of_hand_order() {
    check_thoughtseize_hand(false);
}

#[test]
fn cube_thoughtseize_shows_the_revealed_land_without_offering_it() {
    check_thoughtseize_hand(true);
}

#[test]
fn issue1764_tinker_keeps_the_mox_menu_while_the_card_is_still_in_the_library() {
    use crate::engine::{advance_until_decision, issue_and_step_for_test, step, Action, Decision};
    use crate::policy_observation_v6::tests::ready_state_for;
    use crate::state::Target;
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut game = ready_state_for(actor);
        let tinker = put(&mut game, actor, "Tinker", Zone::Hand);
        let ring = put(&mut game, actor, "Sol Ring", Zone::Battlefield);
        let land = put(&mut game, actor, "Forest", Zone::Hand);
        let mox = put(&mut game, actor, "Mox Diamond", Zone::Library);
        put(&mut game, actor, "Island", Zone::Library);
        let pool = &mut game.players[actor.index()].mana_pool;
        pool[ManaColor::U.pool_index()] = 1;
        pool[ManaColor::C.pool_index()] = 2;
        issue_and_step_for_test(&mut game, Action::CastSpell(tinker)).unwrap();
        for _ in 0..16 {
            let action = match advance_until_decision(&mut game) {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::ChooseCostTargets { .. } => Action::ChooseCostTarget(ring),
                Decision::ChooseEffectTargets { legal_targets, .. }
                    if legal_targets.contains(&Target::Object(mox)) =>
                {
                    step(&mut game, Action::ChooseEffectTarget(Target::Object(mox))).unwrap();
                    break;
                }
                other => panic!("unexpected Tinker choice: {other:?}"),
            };
            step(&mut game, action).unwrap();
        }
        // The pick has finished, but the search has not moved the card yet.
        let pending = game.engine.pending_effect.as_ref().unwrap();
        assert!(pending.choice.is_none());
        assert!(matches!(
            pending.frames.last(),
            Some(crate::effect::EffectFrame::SearchLibraryCardsToDestination { selected, .. })
                if selected.len() == 1 && selected[0].object == mox
        ));
        let mut resumed = serde_json::from_slice(&serde_json::to_vec(&game).unwrap()).unwrap();
        let question = advance_until_decision(&mut game);
        assert_eq!(advance_until_decision(&mut resumed), question);
        assert_eq!(resumed.state_hash(), game.state_hash());
        assert!(matches!(
            question,
            Decision::ChooseEffectOption { player, source, option_count: 2 }
                if player == actor && source == mox
        ));
        assert_eq!(game.objects.get(mox).zone, Zone::Library);
        let loaded = serde_json::from_slice(&serde_json::to_vec(&game).unwrap()).unwrap();
        for state in [game, resumed, loaded] {
            let chooser = crate::rl::policy_observation_extensions_cube_v1(&state, actor)
                .unwrap()
                .decision_local_library
                .unwrap();
            assert_eq!(chooser.chooser, actor.into());
            assert_eq!(chooser.library_owner, actor.into());
            assert_eq!(chooser.cards.len(), 1);
            assert_eq!(
                chooser.cards[0].stable,
                crate::rl::card_ref(&state, mox).unwrap()
            );
            assert!(
                crate::rl::policy_observation_extensions_cube_v1(&state, actor.opponent())
                    .unwrap()
                    .decision_local_library
                    .is_none()
            );
            check_mox_actions(state, mox, land);
        }
    }
}

fn check_mox_actions(
    state: crate::state::GameState,
    mox: crate::ids::ObjectId,
    land: crate::ids::ObjectId,
) {
    let session = Session::from_cube_v1_engine_windows_fixture_state(state);
    let menu = prompt(&session);
    assert_eq!(menu.actions.len(), 2);
    for row in &menu.actions {
        assert!(row.label.starts_with("Mox Diamond ["), "{}", row.label);
        let paid = row.label.contains("Discard Forest [");
        assert!(paid || row.label.ends_with("Put Mox Diamond into the graveyard"));
        let chosen = choose(&session, &row.label);
        let result = chosen.game_state();
        assert_eq!(
            result.objects.get(mox).zone,
            if paid {
                Zone::Battlefield
            } else {
                Zone::Graveyard
            }
        );
        assert_eq!(
            result.objects.get(land).zone,
            if paid { Zone::Graveyard } else { Zone::Hand }
        );
    }
}

#[test]
fn issue1764_cube_cast_and_show_and_tell_offer_the_mox_before_entry() {
    use crate::engine::{advance_until_decision, issue_and_step_for_test, step, Action, Decision};
    use crate::policy_observation_v6::tests::ready_state_for;
    use crate::state::Target;
    for actor in [PlayerId::P0, PlayerId::P1] {
        for show in [false, true] {
            let mut game = ready_state_for(actor);
            let land = put(&mut game, actor, "Forest", Zone::Hand);
            let mox = put(&mut game, actor, "Mox Diamond", Zone::Hand);
            let other = put(&mut game, actor.opponent(), "Island", Zone::Hand);
            let spell = if show {
                let pool = &mut game.players[actor.index()].mana_pool;
                pool[ManaColor::U.pool_index()] = 1;
                pool[ManaColor::C.pool_index()] = 2;
                put(&mut game, actor, "Show and Tell", Zone::Hand)
            } else {
                mox
            };
            issue_and_step_for_test(&mut game, Action::CastSpell(spell)).unwrap();
            for _ in 0..16 {
                let action = match advance_until_decision(&mut game) {
                    Decision::CastSpellOrPass { .. } => Action::Pass,
                    Decision::ChooseEffectTargets { player, .. } if show => {
                        Action::ChooseEffectTarget(Target::Object(if player == actor {
                            mox
                        } else {
                            other
                        }))
                    }
                    Decision::ChooseEffectOption {
                        source,
                        option_count: 2,
                        ..
                    } if source == mox => break,
                    other => panic!("unexpected Mox choice: {other:?}"),
                };
                step(&mut game, action).unwrap();
            }
            assert_eq!(
                game.objects.get(mox).zone,
                if show { Zone::Hand } else { Zone::Stack }
            );
            let loaded = serde_json::from_slice(&serde_json::to_vec(&game).unwrap()).unwrap();
            for state in [game, loaded] {
                check_mox_actions(state, mox, land);
            }
        }
    }
}

#[test]
fn issue1764_cube_welder_offers_the_mox_in_its_owners_graveyard() {
    use crate::engine::{advance_until_decision, issue_and_step_for_test, step, Action, Decision};
    use crate::policy_observation_v6::tests::ready_state_for;
    use crate::state::Target;
    for actor in [PlayerId::P0, PlayerId::P1] {
        for owner in [actor, actor.opponent()] {
            let mut game = ready_state_for(actor);
            let welder = put(&mut game, actor, "Goblin Welder", Zone::Battlefield);
            let stone = put(&mut game, owner, "Mind Stone", Zone::Battlefield);
            let mox = put(&mut game, owner, "Mox Diamond", Zone::Graveyard);
            let land = put(&mut game, owner, "Forest", Zone::Hand);
            issue_and_step_for_test(&mut game, Action::ActivateAbility(welder, 0)).unwrap();
            for target in [stone, mox].map(Target::Object) {
                let action = match advance_until_decision(&mut game) {
                    Decision::ChooseTargets { .. } => Action::ChooseTarget(target),
                    Decision::ChooseEffectTargets { .. } => Action::ChooseEffectTarget(target),
                    other => panic!("unexpected Welder target prompt: {other:?}"),
                };
                step(&mut game, action).unwrap();
            }
            for _ in 0..16 {
                match advance_until_decision(&mut game) {
                    Decision::CastSpellOrPass { .. } => step(&mut game, Action::Pass).unwrap(),
                    Decision::ChooseEffectOption {
                        player,
                        source,
                        option_count: 2,
                    } if player == owner && source == mox => break,
                    other => panic!("unexpected Welder choice: {other:?}"),
                }
            }
            assert_eq!(game.objects.get(mox).zone, Zone::Graveyard);
            let loaded = serde_json::from_slice(&serde_json::to_vec(&game).unwrap()).unwrap();
            for state in [game, loaded] {
                check_mox_actions(state, mox, land);
            }
        }
    }
}

#[test]
fn issue1764_cube_reloads_the_legacy_battlefield_mox_question() {
    use crate::policy_observation_v6::tests::ready_state_for;
    for owner in [PlayerId::P0, PlayerId::P1] {
        let mut game = ready_state_for(owner);
        let land = put(&mut game, owner, "Forest", Zone::Hand);
        let mox = put(&mut game, owner, "Mox Diamond", Zone::Battlefield);
        // Recreate the old mox_entering record without a linked checkpoint.
        crate::eternal_legacy_e7a_v1::apply_entry_counters(&mut game, mox);
        let saved = serde_json::to_vec(&game).unwrap();
        let loaded = serde_json::from_slice(&saved).unwrap();
        assert!(crate::copy_entry_v1::printed_mox_menu(&loaded).is_none());
        assert_eq!(
            crate::eternal_legacy_e7a_v1::live_mox_entry(&loaded)
                .unwrap()
                .object,
            mox
        );
        for state in [game, loaded] {
            check_mox_actions(state, mox, land);
        }
    }
}

#[test]
fn cube_payments_follow_the_actual_card_after_hand_reordering() {
    for (name, cards, verb, kind) in [
        (
            "Mox Diamond",
            ["Island", "Forest"],
            "Discard",
            Zone::Graveyard,
        ),
        (
            "Subtlety",
            ["Brainstorm", "Counterspell"],
            "Exile",
            Zone::Exile,
        ),
    ] {
        let mut baseline = None;
        for reverse in [false, true] {
            let mut state = ready_state();
            let ids = cards.map(|card| put(&mut state, PlayerId::P0, card, Zone::Hand));
            if reverse {
                state.players[0].hand.reverse();
            }
            let session = cast_to_choice(state, name);
            let menu = prompt(&session);
            assert_eq!(baseline.get_or_insert_with(|| menu.clone()), &menu);
            for (card, id) in cards.into_iter().zip(ids) {
                let row = menu
                    .actions
                    .iter()
                    .find(|a| a.label.contains(&format!("{verb} {card} [")))
                    .unwrap();
                let chosen = choose(&session, &row.label);
                assert_eq!(chosen.game_state().objects.get(id).zone, kind);
            }
        }
    }
}

#[test]
fn cube_spell_modes_match_every_registered_combination() {
    use crate::card_def::{card_id_by_name, CARD_DEFS};
    for (name, n) in [
        ("Mystic Confluence", 10),
        ("Fiery Confluence", 10),
        ("Collective Brutality", 7),
        ("Kolaghan's Command", 6),
        ("Flame of Anor", 6),
        ("Sheoldred's Edict", 3),
        ("Suplex", 2),
        ("Vraska's Final Mercy", 2),
        ("Damn", 2),
        ("Winds of Abandon", 2),
        ("Brazen Borrower", 2),
        ("Life // Death", 2),
        ("Bonecrusher Giant", 2),
        ("Dead // Gone", 2),
        ("Detective's Phoenix", 2),
        ("Embereth Shieldbreaker", 2),
        ("Gandalf, Goblins' Bane", 2),
        ("Springheart Nantuko", 2),
    ] {
        let def = &CARD_DEFS[usize::from(card_id_by_name(name).unwrap())];
        let texts: BTreeSet<_> = (0..n)
            .map(|index| {
                modes::spell(def, index, n).unwrap_or_else(|| panic!("{name}, form {index}"))
            })
            .collect();
        assert_eq!(texts.len(), usize::from(n), "{name}");
        assert!(modes::spell(def, n, n).is_none());
        if name == "Collective Brutality" {
            assert!(modes::spell(def, 6, n)
                .unwrap()
                .ends_with("discard 2 to escalate"));
        }
    }
}

#[test]
fn cube_trigger_modes_and_same_source_orders_describe_the_effect() {
    let mut state = ready_state();
    state.players[0].mana_pool = [5; 6];
    put(&mut state, PlayerId::P1, "Gurmag Angler", Zone::Battlefield);
    let modes = prompt(&cast_to_choice(
        state.clone(),
        "The Mightstone and Weakstone",
    ));
    assert!(modes
        .actions
        .iter()
        .any(|a| a.label.contains("Draw two cards")));
    assert!(modes.actions.iter().any(|a| a.label.contains("-5/-5")));
    let orders = prompt(&cast_to_choice(state, "Uro, Titan of Nature's Wrath"));
    assert_eq!(orders.actions.len(), 2);
    let mut first = BTreeSet::new();
    for a in orders.actions {
        let gain = a.label.find("gain 3 life").unwrap();
        let sacrifice = a.label.find("sacrifice unless escaped").unwrap();
        first.insert(gain < sacrifice);
    }
    assert_eq!(first.len(), 2);
}

#[test]
fn cube_london_mulligan_and_bottom_cover_both_seats() {
    use crate::rl_session::pauper_london_v1::PauperMulliganModeV1::Learned;
    let island = crate::card_def::card_id_by_name("Island").unwrap();
    let mut session = Session::reset_cube_pauper_london_windows_deck_format_v1(
        7,
        41,
        65536,
        32768,
        ["left".into(), "right".into()],
        [vec![island; 40], vec![island; 40]],
        PlayerId::P0,
        [Learned; 2],
        [crate::priority_action_windows_v1::SeatPriorityWindowsV1::HarnessV2; 2],
        Some(crate::sideboard::DeckFormatV1::Limited40V1),
        false,
    )
    .unwrap();
    let mut bottomed = [false; 2];
    for _ in 0..6 {
        let d = decision(&session);
        let mut projector = Projector::new_v4(d.acting_player);
        let menu = projector.project_current(&session, d).unwrap();
        let actions = session.diagnostic_current_action_semantics().unwrap();
        let row = match actions[0] {
            A::ChooseLondonMulligan { mulligan_count, .. } => {
                let verb = if mulligan_count == 0 {
                    "Mulligan"
                } else {
                    "Keep"
                };
                menu.actions
                    .iter()
                    .find(|a| a.label.starts_with(verb))
                    .unwrap()
            }
            A::ChooseLondonBottom { remaining: 1, .. } => {
                let seat = usize::from(d.acting_player == PlayerSeatV1::P1);
                assert!(!bottomed[seat]);
                bottomed[seat] = true;
                assert_eq!(menu.actions.len(), 7);
                assert!(menu
                    .actions
                    .iter()
                    .all(|a| a.label.starts_with("Put Island") && a.label.contains("bottom")));
                assert!(menu.actions.windows(2).all(|w| w[0].label < w[1].label));
                &menu.actions[6]
            }
            _ => panic!("expected London opening"),
        };
        projector
            .submit(
                &mut session,
                HumanActionRequestV1 {
                    prompt_seq: menu.prompt_seq,
                    action_index: row.action_index,
                },
            )
            .unwrap();
    }
    assert_eq!(bottomed, [true, true]);
}

#[test]
fn cube_large_hidden_trigger_group_tracks_the_live_prefix() {
    let (state, _) = crate::rl_session::hidden_order_triggers_state_v1(8);
    let mut session = Session::from_cube_v1_limited40_fixture_state(state);
    for placed in 0..3 {
        let d = decision(&session);
        let menu = prompt(&session);
        assert_eq!(menu.actions.len(), 8 - placed);
        for row in &menu.actions {
            assert!(row.label.starts_with("Place trigger "));
            assert!(row.label.ends_with(&format!("({} of 8)", placed + 1)));
            assert!(!row.label.contains("Myr Enforcer"));
        }
        session.step(d.episode_id, d.step, 1).unwrap();
    }
}
