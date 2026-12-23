use mtg_kernel::card_def::{
    card_id_by_name, preflight_fully_supported_deck, CardCapability, CardType, Keywords,
    ManaAbilityAmountDef, ManaAbilityCostDef, Subtype, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::event::CommittedEvent;
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::{self, ManaColor};
use mtg_kernel::priority_action_windows_v1::{mana_enables_action_v1, SeatPriorityWindowsV1};
use mtg_kernel::rl::{legal_action_candidates_v1, ActionSemanticV1, LegalActionCandidateV1};
use mtg_kernel::state::{
    AbilityKindV4, AbilityUseV4, Counters, GameObject, GameState, ObjectStateV4, Step, Target, Zone,
};
use mtg_kernel::surface::HarnessSurfaceV1;
use mtg_kernel::surface_v2::{
    HarnessSurfaceV2, PriorityModeV1, SuppressionAuditMode, SuppressionReason, SurfaceAction,
    SurfaceDecision,
};

fn ready_main1() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], |_| String::new(), 53);
    state.step = Step::Main1;
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    state
}

fn put_object_for(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    zone: Zone,
    tapped: bool,
    summoning_sick: bool,
) -> ObjectId {
    let card_def = card_id_by_name(name).unwrap_or_else(|| panic!("{name} in CARD_DEFS"));
    let id = state.objects.push(GameObject {
        card_def,
        name: name.to_string(),
        owner: player,
        controller: player,
        zone,
        tapped,
        summoning_sick,
        damage: 0,
        counters: Counters::default(),
        attachments: Vec::new(),
        v4: ObjectStateV4::from_card_def(card_def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 0,
    });
    match zone {
        Zone::Hand => state.players[player.index()].hand.push(id),
        Zone::Battlefield => state.players[player.index()].battlefield.push(id),
        Zone::Graveyard => state.players[player.index()].graveyard.push(id),
        Zone::Exile => state.exile.push(id),
        Zone::Library => state.players[player.index()].library.push(id),
        Zone::Command => state.command.push(id),
        Zone::Stack => panic!("test helper does not build stack items"),
    }
    id
}

fn put_object(
    state: &mut GameState,
    name: &str,
    zone: Zone,
    tapped: bool,
    summoning_sick: bool,
) -> ObjectId {
    put_object_for(state, PlayerId::P0, name, zone, tapped, summoning_sick)
}

fn mana_candidates(state: &GameState, source: ObjectId) -> Vec<LegalActionCandidateV1> {
    let mut decision_state = state.clone();
    let decision = engine::advance_until_decision(&mut decision_state);
    assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
    legal_action_candidates_v1(&SurfaceDecision::Decision(decision), state)
        .expect("legal action projection")
        .into_iter()
        .filter(|candidate| {
            matches!(
                &candidate.record.semantic,
                ActionSemanticV1::ActivateManaAbility { source: card, .. }
                    if card.arena_id == source.0
            )
        })
        .collect()
}

fn resolve_permanent(state: &mut GameState, permanent: ObjectId) {
    for _ in 0..8 {
        if state.objects.get(permanent).zone == Zone::Battlefield {
            return;
        }
        match engine::advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } => crate::issue_v1::step(state, Action::Pass).unwrap(),
            other => panic!("unexpected decision while resolving permanent: {other:?}"),
        }
    }
    panic!("permanent did not resolve in bounded priority walk");
}

#[test]
fn registry_appends_exact_spy_mana_cards_and_definitions() {
    let expected = [
        ("Elves of Deep Shadow", 136_u16),
        ("Lotus Petal", 137),
        ("Overgrown Battlement", 138),
        ("Saruli Caretaker", 139),
        ("Tinder Wall", 140),
        ("Wall of Roots", 141),
    ];
    let ids: Vec<_> = expected
        .iter()
        .map(|(name, expected_id)| {
            let id = card_id_by_name(name).unwrap();
            assert_eq!(id, *expected_id, "append-only id for {name}");
            assert_eq!(CARD_DEFS[id as usize].capability, CardCapability::Full);
            id
        })
        .collect();
    preflight_fully_supported_deck(&ids).unwrap();

    let deep = &CARD_DEFS[ids[0] as usize];
    assert_eq!((deep.power, deep.toughness), (Some(1), Some(1)));
    assert_eq!(deep.subtypes, &[Subtype::Elf, Subtype::Druid]);
    assert_eq!(deep.mana_ability_choices, &[ManaColor::B]);
    let deep_mana = deep.mana_ability_def.unwrap();
    assert_eq!(deep_mana.cost, ManaAbilityCostDef::TapSelf);
    assert_eq!(deep_mana.amount, ManaAbilityAmountDef::Fixed(1));
    assert_eq!(deep_mana.controller_damage, 1);

    let lotus = &CARD_DEFS[ids[1] as usize];
    assert!(lotus.has_type(CardType::Artifact));
    assert_eq!(lotus.cost.generic, 0);
    assert_eq!(lotus.mana_ability_choices, &ManaColor::ALL[..5]);
    assert_eq!(
        lotus.mana_ability_def.unwrap().cost,
        ManaAbilityCostDef::SacrificeSelf
    );

    for id in &ids[2..] {
        assert!(CARD_DEFS[*id as usize].keywords.has(Keywords::DEFENDER));
    }
    assert_eq!(CARD_DEFS[ids[2] as usize].subtypes, &[Subtype::Wall]);
    assert_eq!(CARD_DEFS[ids[3] as usize].subtypes, &[Subtype::Dryad]);
    assert_eq!(
        CARD_DEFS[ids[4] as usize].subtypes,
        &[Subtype::Plant, Subtype::Wall]
    );
    assert_eq!(Subtype::Dryad.stable_id(), 56);
    assert_eq!(Subtype::Plant.stable_id(), 57);
    assert_eq!(Subtype::Wall.stable_id(), 58);
}

#[test]
fn deep_shadow_taps_for_black_and_deals_controller_damage() {
    let mut cast_state = ready_main1();
    let deep = put_object(
        &mut cast_state,
        "Elves of Deep Shadow",
        Zone::Hand,
        false,
        false,
    );
    cast_state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
    crate::issue_v1::step(&mut cast_state, Action::CastSpell(deep)).unwrap();
    resolve_permanent(&mut cast_state, deep);
    assert!(cast_state.objects.get(deep).summoning_sick);
    assert!(mana_candidates(&cast_state, deep).is_empty());

    cast_state.objects.get_mut(deep).summoning_sick = false;
    cast_state.priority_player = PlayerId::P0;
    cast_state.engine.priority_passes = [false, false];
    let before_life = cast_state.players[0].life;
    crate::issue_v1::step(&mut cast_state, Action::ActivateManaAbility(deep)).unwrap();
    assert!(cast_state.objects.get(deep).tapped);
    assert_eq!(
        cast_state.players[0].mana_pool[ManaColor::B.pool_index()],
        1
    );
    assert_eq!(cast_state.players[0].life, before_life - 1);
    assert_eq!(
        cast_state.objects.get(deep).v4.ability_uses_this_turn,
        [AbilityUseV4 {
            ability_kind: AbilityKindV4::Mana,
            ability_index: 0,
            uses: 1,
        }]
    );
    assert!(engine::step(&mut cast_state, Action::ActivateManaAbility(deep)).is_err());

    let mut lethal = ready_main1();
    let deep = put_object(
        &mut lethal,
        "Elves of Deep Shadow",
        Zone::Battlefield,
        false,
        false,
    );
    lethal.players[0].life = 1;
    crate::issue_v1::step(&mut lethal, Action::ActivateManaAbility(deep)).unwrap();
    assert!(lethal.players[0].has_lost);
    assert_eq!(lethal.players[0].mana_pool[ManaColor::B.pool_index()], 1);
}

/// The cost is "{T}, Sacrifice Lotus Petal", so only an untapped Petal makes
/// mana (#1618). Summoning sickness doesn't stop it: it isn't a creature.
#[test]
fn lotus_petal_sacrifices_only_untapped_for_any_color_except_colorless() {
    // A fresh untapped Petal: its rows in order with their exact ids, and
    // the mana that each of them makes.
    let mut fresh = ready_main1();
    let petal = put_object(&mut fresh, "Lotus Petal", Zone::Battlefield, false, false);
    let rows: Vec<_> = mana_candidates(&fresh, petal)
        .into_iter()
        .map(|row| match row.record.semantic {
            ActionSemanticV1::ActivateManaAbility {
                mana_choice: Some(choice),
                cost_target: None,
                ..
            } => (choice, row.record.stable_id),
            other => panic!("unexpected Lotus Petal action: {other:?}"),
        })
        .collect();
    assert_eq!(
        rows,
        [
            (ManaColor::W, "legal-action-v4:654dd8318b7f8c95".to_string()),
            (ManaColor::U, "legal-action-v4:75ba2631948bf157".to_string()),
            (ManaColor::B, "legal-action-v4:d501ed31ca8305ca".to_string()),
            (ManaColor::R, "legal-action-v4:4a6a5d317c03517a".to_string()),
            (ManaColor::G, "legal-action-v4:ef0c6831d9475025".to_string()),
        ]
    );
    for (choice, _) in rows {
        let mut paid = fresh.clone();
        crate::issue_v1::step(&mut paid, Action::ActivateManaAbilityChoice(petal, choice)).unwrap();
        let mut pool = [0; 6];
        pool[choice.pool_index()] = 1;
        assert_eq!(paid.players[0].mana_pool, pool);
        assert_eq!(paid.objects.get(petal).zone, Zone::Graveyard);
    }

    let mut state = ready_main1();
    let petal = put_object(&mut state, "Lotus Petal", Zone::Battlefield, true, true);
    assert!(mana_candidates(&state, petal).is_empty());
    assert!(crate::issue_v1::step(
        &mut state.clone(),
        Action::ActivateManaAbilityChoice(petal, ManaColor::R)
    )
    .is_err());
    state.objects.get_mut(petal).tapped = false;
    assert!(mana::gather_sources(PlayerId::P0, &state)
        .iter()
        .all(|source| source.id != petal));
    let candidates = mana_candidates(&state, petal);
    assert_eq!(candidates.len(), 5);
    let choices: Vec<_> = candidates
        .iter()
        .map(|candidate| match candidate.record.semantic {
            ActionSemanticV1::ActivateManaAbility {
                mana_choice: Some(choice),
                cost_target: None,
                ..
            } => choice,
            ref other => panic!("unexpected Lotus Petal action: {other:?}"),
        })
        .collect();
    assert_eq!(choices, ManaColor::ALL[..5]);
    assert_eq!(
        candidates
            .iter()
            .map(|candidate| &candidate.record.stable_id)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        5
    );

    crate::issue_v1::step(
        &mut state,
        Action::ActivateManaAbilityChoice(petal, ManaColor::R),
    )
    .unwrap();
    assert_eq!(state.objects.get(petal).zone, Zone::Graveyard);
    assert_eq!(state.players[0].mana_pool[ManaColor::R.pool_index()], 1);
    assert!(state
        .objects
        .get(petal)
        .v4
        .ability_uses_this_turn
        .is_empty());
    assert!(engine::step(
        &mut state,
        Action::ActivateManaAbilityChoice(petal, ManaColor::C)
    )
    .is_err());
}

#[test]
fn battlement_counts_only_controlled_defender_creatures_and_obeys_tap_rules() {
    let mut state = ready_main1();
    let battlement = put_object(
        &mut state,
        "Overgrown Battlement",
        Zone::Battlefield,
        false,
        true,
    );
    let _roots = put_object(&mut state, "Wall of Roots", Zone::Battlefield, true, true);
    let _tinder = put_object(&mut state, "Tinder Wall", Zone::Battlefield, false, true);
    let _ordinary = put_object(&mut state, "Elvish Mystic", Zone::Battlefield, false, false);
    let _opponent_wall = put_object_for(
        &mut state,
        PlayerId::P1,
        "Wall of Roots",
        Zone::Battlefield,
        false,
        false,
    );
    assert!(mana_candidates(&state, battlement).is_empty());
    state.objects.get_mut(battlement).summoning_sick = false;
    assert_eq!(mana_candidates(&state, battlement).len(), 1);
    assert!(mana::gather_sources(PlayerId::P0, &state)
        .iter()
        .all(|source| source.id != battlement));
    crate::issue_v1::step(&mut state, Action::ActivateManaAbility(battlement)).unwrap();
    assert!(state.objects.get(battlement).tapped);
    assert_eq!(state.players[0].mana_pool[ManaColor::G.pool_index()], 3);
}

#[test]
fn caretaker_exposes_every_color_and_exact_other_creature_cost_choice() {
    let mut state = ready_main1();
    let caretaker = put_object(
        &mut state,
        "Saruli Caretaker",
        Zone::Battlefield,
        false,
        false,
    );
    let sick_creature = put_object(&mut state, "Elvish Mystic", Zone::Battlefield, false, true);
    let other_creature = put_object(&mut state, "Tinder Wall", Zone::Battlefield, false, true);
    let tapped_creature = put_object(&mut state, "Wall of Roots", Zone::Battlefield, true, true);
    let artifact = put_object(&mut state, "Lotus Petal", Zone::Battlefield, false, true);

    let candidates = mana_candidates(&state, caretaker);
    assert_eq!(candidates.len(), 10, "5 colors times 2 legal creatures");
    let mut seen = std::collections::HashSet::new();
    for candidate in &candidates {
        let ActionSemanticV1::ActivateManaAbility {
            mana_choice: Some(color),
            cost_target: Some(cost_target),
            ..
        } = &candidate.record.semantic
        else {
            panic!("Caretaker candidate must bind color and cost creature");
        };
        assert!([sick_creature.0, other_creature.0].contains(&cost_target.arena_id));
        assert!(seen.insert((*color, cost_target.arena_id)));
        let encoded = serde_json::to_value(&candidate.record.semantic).unwrap();
        assert!(encoded.get("cost_target").is_some());
    }
    assert_eq!(seen.len(), 10);

    assert!(engine::step(
        &mut state.clone(),
        Action::ActivateManaAbilityChoice(caretaker, ManaColor::G)
    )
    .is_err());
    assert!(engine::step(
        &mut state.clone(),
        Action::ActivateManaAbilityWithCostTarget(caretaker, ManaColor::G, caretaker)
    )
    .is_err());
    assert!(engine::step(
        &mut state.clone(),
        Action::ActivateManaAbilityWithCostTarget(caretaker, ManaColor::G, tapped_creature)
    )
    .is_err());
    assert!(engine::step(
        &mut state.clone(),
        Action::ActivateManaAbilityWithCostTarget(caretaker, ManaColor::G, artifact)
    )
    .is_err());

    crate::issue_v1::step(
        &mut state,
        Action::ActivateManaAbilityWithCostTarget(caretaker, ManaColor::U, sick_creature),
    )
    .unwrap();
    assert!(state.objects.get(caretaker).tapped);
    assert!(state.objects.get(sick_creature).tapped);
    assert!(!state.objects.get(other_creature).tapped);
    assert_eq!(state.players[0].mana_pool[ManaColor::U.pool_index()], 1);
}

#[test]
fn wall_of_roots_ignores_tap_and_sickness_but_is_limited_once_each_turn() {
    let mut state = ready_main1();
    let wall = put_object(&mut state, "Wall of Roots", Zone::Battlefield, true, true);
    let before = state.diagnostic_state_hash();
    assert_eq!(mana_candidates(&state, wall).len(), 1);
    crate::issue_v1::step(&mut state, Action::ActivateManaAbility(wall)).unwrap();
    assert!(
        state.objects.get(wall).tapped,
        "ability does not untap its source"
    );
    assert_eq!(state.objects.get(wall).counters.minus0_minus1, 1);
    assert_eq!(engine::effective_toughness(&state, wall), 4);
    assert_eq!(state.players[0].mana_pool[ManaColor::G.pool_index()], 1);
    assert_ne!(state.diagnostic_state_hash(), before);
    assert!(serde_json::to_string(&state)
        .unwrap()
        .contains("\"minus0_minus1\":1"));
    assert!(mana_candidates(&state, wall).is_empty());
    assert!(engine::step(&mut state, Action::ActivateManaAbility(wall)).is_err());

    state.step = Step::Cleanup;
    state.active_player = PlayerId::P1;
    state.priority_player = PlayerId::P1;
    let _ = engine::advance_until_decision(&mut state);
    assert!(state.objects.get(wall).v4.ability_uses_this_turn.is_empty());
    state.step = Step::Main1;
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    assert_eq!(mana_candidates(&state, wall).len(), 1);

    state.objects.get_mut(wall).counters.minus0_minus1 = 4;
    crate::issue_v1::step(&mut state, Action::ActivateManaAbility(wall)).unwrap();
    assert_eq!(state.players[0].mana_pool[ManaColor::G.pool_index()], 1);
    assert_eq!(state.objects.get(wall).zone, Zone::Graveyard);
}

#[test]
fn wall_counter_and_once_per_turn_use_are_independently_hash_sensitive() {
    let mut base = ready_main1();
    let wall = put_object(&mut base, "Wall of Roots", Zone::Battlefield, false, false);
    let base_hash = base.diagnostic_state_hash();

    let mut counter_state = base.clone();
    counter_state.objects.get_mut(wall).counters.minus0_minus1 = 1;
    assert_ne!(counter_state.diagnostic_state_hash(), base_hash);

    let mut use_state = base.clone();
    use_state
        .objects
        .get_mut(wall)
        .v4
        .note_ability_use(AbilityKindV4::Mana, 0);
    assert_ne!(use_state.diagnostic_state_hash(), base_hash);
    assert_ne!(
        use_state.diagnostic_state_hash(),
        counter_state.diagnostic_state_hash()
    );
    let round_trip: GameState = serde_json::from_str(&serde_json::to_string(&use_state).unwrap())
        .expect("ability-use state round trips");
    assert_eq!(round_trip, use_state);
}

#[test]
fn defender_creatures_are_not_eligible_attackers() {
    let mut state = ready_main1();
    state.step = Step::DeclareAttackers;
    for name in [
        "Overgrown Battlement",
        "Saruli Caretaker",
        "Tinder Wall",
        "Wall of Roots",
    ] {
        put_object(&mut state, name, Zone::Battlefield, false, false);
    }
    let attacker = put_object(&mut state, "Elvish Mystic", Zone::Battlefield, false, false);
    let Decision::DeclareAttackers { eligible, .. } = engine::advance_until_decision(&mut state)
    else {
        panic!("expected attacker declaration");
    };
    assert_eq!(eligible, vec![attacker]);
}

#[test]
fn tinder_wall_damage_ability_only_targets_a_creature_it_is_blocking() {
    let mut state = ready_main1();
    state.step = Step::DeclareBlockers;
    let tinder = put_object(&mut state, "Tinder Wall", Zone::Battlefield, false, false);
    let attacker = put_object_for(
        &mut state,
        PlayerId::P1,
        "Elvish Mystic",
        Zone::Battlefield,
        true,
        false,
    );
    let bystander = put_object_for(
        &mut state,
        PlayerId::P1,
        "Elves of Deep Shadow",
        Zone::Battlefield,
        false,
        false,
    );
    state.engine.combat.attackers = vec![attacker];
    state.engine.combat.attackers_declared = true;
    state.engine.combat.blocked_by = vec![(attacker, vec![tinder])];
    state.engine.combat.blockers_declared = true;
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;

    let Decision::CastSpellOrPass {
        activatable_abilities,
        ..
    } = engine::advance_until_decision(&mut state)
    else {
        panic!("expected combat priority");
    };
    assert!(activatable_abilities.contains(&(tinder, 0)));
    crate::issue_v1::step(&mut state, Action::ActivateAbility(tinder, 0)).unwrap();
    let Decision::ChooseTargets { legal_targets, .. } = engine::advance_until_decision(&mut state)
    else {
        panic!("expected Tinder Wall target choice");
    };
    assert_eq!(
        legal_targets,
        vec![mtg_kernel::state::Target::Object(attacker)]
    );
    assert!(engine::step(
        &mut state,
        Action::ChooseTarget(mtg_kernel::state::Target::Object(bystander))
    )
    .is_err());
    crate::issue_v1::step(
        &mut state,
        Action::ChooseTarget(mtg_kernel::state::Target::Object(attacker)),
    )
    .unwrap();
    let _ = engine::advance_until_decision(&mut state);
    assert_eq!(state.objects.get(tinder).zone, Zone::Graveyard);
    assert_eq!(state.players[0].mana_pool[ManaColor::R.pool_index()], 0);
    assert_eq!(state.stack.len(), 1);
    for _ in 0..4 {
        if state.stack.is_empty() {
            break;
        }
        match engine::advance_until_decision(&mut state) {
            Decision::CastSpellOrPass { .. } => {
                crate::issue_v1::step(&mut state, Action::Pass).unwrap()
            }
            other => panic!("unexpected decision resolving Tinder Wall: {other:?}"),
        }
    }
    assert!(state.stack.is_empty());
    assert_eq!(state.objects.get(attacker).zone, Zone::Graveyard);
    assert_eq!(state.objects.get(attacker).damage, 0);
    assert!(state.engine.event_history.iter().any(|event| matches!(
        event,
        CommittedEvent::Damage {
            source,
            target: mtg_kernel::state::Target::Object(object),
            amount: 2,
        } if *source == tinder && *object == attacker
    )));
    assert_eq!(state.objects.get(bystander).damage, 0);

    let mut not_blocking = ready_main1();
    let tinder = put_object(
        &mut not_blocking,
        "Tinder Wall",
        Zone::Battlefield,
        false,
        false,
    );
    not_blocking.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    let Decision::CastSpellOrPass {
        activatable_abilities,
        ..
    } = engine::advance_until_decision(&mut not_blocking)
    else {
        panic!("expected priority decision");
    };
    assert!(!activatable_abilities.contains(&(tinder, 0)));
}

#[test]
fn tinder_wall_rechecks_its_combat_target_restriction_on_resolution() {
    let mut state = ready_main1();
    state.step = Step::DeclareBlockers;
    let tinder = put_object(&mut state, "Tinder Wall", Zone::Battlefield, false, false);
    let attacker = put_object_for(
        &mut state,
        PlayerId::P1,
        "Balustrade Spy",
        Zone::Battlefield,
        true,
        false,
    );
    state.engine.combat.attackers = vec![attacker];
    state.engine.combat.attackers_declared = true;
    state.engine.combat.blocked_by = vec![(attacker, vec![tinder])];
    state.engine.combat.blockers_declared = true;
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;

    let _ = engine::advance_until_decision(&mut state);
    crate::issue_v1::step(&mut state, Action::ActivateAbility(tinder, 0)).unwrap();
    let _ = engine::advance_until_decision(&mut state);
    crate::issue_v1::step(
        &mut state,
        Action::ChooseTarget(mtg_kernel::state::Target::Object(attacker)),
    )
    .unwrap();
    let _ = engine::advance_until_decision(&mut state);
    assert_eq!(state.stack.len(), 1);

    // Model an effect removing the attacker from combat while the ability is
    // on the stack. Tinder Wall sacrificed itself as the activation cost, so
    // the resolution-time recheck uses the source's last known information
    // (CR 608.2b, 113.7a): the target validated at activation still satisfies
    // "target creature it's blocking", and the damage is dealt.
    state.engine.combat.blocked_by.clear();
    for _ in 0..4 {
        if state.stack.is_empty() {
            break;
        }
        match engine::advance_until_decision(&mut state) {
            Decision::CastSpellOrPass { .. } => {
                crate::issue_v1::step(&mut state, Action::Pass).unwrap()
            }
            other => panic!("unexpected decision resolving Tinder Wall: {other:?}"),
        }
    }
    assert!(state.stack.is_empty());
    assert_eq!(state.objects.get(attacker).damage, 2);
    assert!(state.engine.event_history.iter().any(|event| matches!(
        event,
        CommittedEvent::Damage {
            source,
            target: mtg_kernel::state::Target::Object(object),
            amount: 2,
        } if *source == tinder && *object == attacker
    )));
}

#[test]
fn tinder_wall_mana_ability_sacrifices_for_exactly_two_red() {
    let mut state = ready_main1();
    let tinder = put_object(&mut state, "Tinder Wall", Zone::Battlefield, true, true);
    assert_eq!(mana_candidates(&state, tinder).len(), 1);
    crate::issue_v1::step(&mut state, Action::ActivateManaAbility(tinder)).unwrap();
    assert_eq!(state.objects.get(tinder).zone, Zone::Graveyard);
    assert_eq!(state.players[0].mana_pool[ManaColor::R.pool_index()], 2);
}

/// The rules for a player's priority windows, in the order of the columns in
/// the tests below.
const WINDOW_RULES: [SeatPriorityWindowsV1; 4] = [
    SeatPriorityWindowsV1::HarnessV2,
    SeatPriorityWindowsV1::ActionWindowsEndStepV1,
    SeatPriorityWindowsV1::ActionWindowsV1,
    SeatPriorityWindowsV1::EngineWindowsV1,
];

/// One position, in the engine or on a surface where both seats play by the same
/// rule. With `reload`, the game is saved and loaded before each decision.
struct PriorityTable {
    state: GameState,
    surface: Option<HarnessSurfaceV2>,
    player: PlayerId,
    reload: bool,
    label: String,
}

impl PriorityTable {
    /// Every seat's first main phase, live and reloaded, in the engine. Each
    /// library has twenty Islands.
    fn all() -> impl Iterator<Item = PriorityTable> {
        [PlayerId::P0, PlayerId::P1]
            .into_iter()
            .flat_map(|player| [false, true].map(|reload| (player, reload)))
            .map(|(player, reload)| {
                let ids = vec![card_id_by_name("Island").unwrap(); 20];
                let name = |id: u16| CARD_DEFS[usize::from(id)].name.to_string();
                let mut state = GameState::new_from_libraries(&ids, &ids, name, 0x1618);
                state.step = Step::Main1;
                state.active_player = player;
                state.priority_player = player;
                PriorityTable {
                    state,
                    surface: None,
                    player,
                    reload,
                    label: format!("engine, {player:?}, reload {reload}"),
                }
            })
    }

    /// The same position under `rule`.
    fn under(&self, rule: SeatPriorityWindowsV1) -> PriorityTable {
        let surface = if rule == SeatPriorityWindowsV1::EngineWindowsV1 {
            HarnessSurfaceV2::new_with_priority_mode_v1(
                PriorityModeV1::EngineWindowsV1,
                SuppressionAuditMode::Full,
            )
        } else {
            let mut surface = HarnessSurfaceV2::new();
            surface.set_action_window_seats_v1([rule; 2]).unwrap();
            surface
        };
        PriorityTable {
            surface: Some(surface),
            label: format!("{rule:?}, {:?}, reload {}", self.player, self.reload),
            ..self.copy()
        }
    }

    /// The same position in the engine.
    fn copy(&self) -> PriorityTable {
        PriorityTable {
            state: self.state.clone(),
            surface: None,
            player: self.player,
            reload: self.reload,
            label: format!("engine, {:?}, reload {}", self.player, self.reload),
        }
    }

    fn put(&mut self, name: &str, zone: Zone) -> ObjectId {
        put_object_for(&mut self.state, self.player, name, zone, false, false)
    }

    fn set_mana(&mut self, color: ManaColor, amount: u8) {
        let mut pool = [0; 6];
        pool[color.pool_index()] = amount;
        self.state.players[self.player.index()].mana_pool = pool;
    }

    fn mana(&self) -> [u8; 6] {
        self.state.players[self.player.index()].mana_pool
    }

    fn next(&mut self) -> Decision {
        if self.reload {
            let saved = serde_json::to_vec(&self.state).unwrap();
            self.state = serde_json::from_slice(&saved).unwrap();
        }
        let decision = match &mut self.surface {
            None => engine::advance_until_decision(&mut self.state),
            Some(surface) => match surface.next_decision(&mut self.state) {
                SurfaceDecision::Decision(decision) => decision,
                other => panic!("{}: {other:?}", self.label),
            },
        };
        assert!(
            !matches!(decision, Decision::Halted { .. }),
            "{}: {decision:?}",
            self.label
        );
        decision
    }

    /// Answers the open decision and returns the next one.
    fn act(&mut self, action: Action) -> Decision {
        let result = match &mut self.surface {
            None => crate::issue_v1::step(&mut self.state, action.clone()),
            Some(surface) => surface.apply(&mut self.state, SurfaceAction::Action(action.clone())),
        };
        result.unwrap_or_else(|error| panic!("{}: {action:?}: {error}", self.label));
        self.next()
    }

    /// Whose turn it is, the step, and how many objects are on the stack.
    fn window(&self) -> (PlayerId, Step, usize) {
        let state = &self.state;
        (state.active_player, state.step, state.stack.len())
    }

    /// Whether `decision` gives the player priority in `window`.
    fn asks_in(&self, decision: &Decision, window: (PlayerId, Step, usize)) -> bool {
        matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == self.player)
            && self.window() == window
    }

    /// Whether `decision` gives the player priority in their main phase.
    fn asks(&self, decision: &Decision) -> bool {
        matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == self.player)
            && self.state.active_player == self.player
            && self.state.step == Step::Main1
    }

    /// Casts Harrier Strix for {U}. When it enters, it taps `target`, or
    /// itself without one.
    fn cast_strix(&mut self, target: Option<ObjectId>) {
        let strix = self.put("Harrier Strix", Zone::Hand);
        let target = target.unwrap_or(strix);
        self.set_mana(ManaColor::U, 1);
        let mut decision = self.act(Action::CastSpell(strix));
        for _ in 0..10 {
            let action = match &decision {
                Decision::CastSpellOrPass { .. } if self.state.stack.is_empty() => {
                    assert!(self.asks(&decision), "{}: {decision:?}", self.label);
                    assert_eq!(self.state.objects.get(strix).zone, Zone::Battlefield);
                    assert!(self.state.objects.get(target).tapped, "{}", self.label);
                    assert_eq!(self.mana(), [0; 6], "{}", self.label);
                    return;
                }
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::ChooseTargets { player, .. } => {
                    assert_eq!(*player, self.player, "{}", self.label);
                    Action::ChooseTarget(Target::Object(target))
                }
                other => panic!("{}: {other:?}", self.label),
            };
            decision = self.act(action);
        }
        panic!("{}: Harrier Strix never resolved", self.label);
    }

    /// The player can't cast a spell or use another ability here. The mana test
    /// takes exactly `tries` activations and doesn't reach its limit of 64.
    #[track_caller]
    fn check_mana_test(&self, enables: bool, tries: u32) {
        let mut table = self.copy();
        let Decision::CastSpellOrPass {
            player,
            castable_spells,
            mana_abilities,
            activatable_abilities,
            ..
        } = table.next()
        else {
            panic!("nobody has priority");
        };
        assert_eq!(player, self.player, "{}", self.label);
        assert!(castable_spells.is_empty(), "{}", self.label);
        assert!(activatable_abilities.is_empty(), "{}", self.label);
        let test = mana_enables_action_v1(&table.state, self.player, &mana_abilities, false);
        assert_eq!(
            (test.enables, test.activations, test.cap_reached),
            (enables, tries, false),
            "{}",
            self.label
        );
    }

    /// Opens this window in the engine, which always asks, and under each of
    /// `WINDOW_RULES`. `kept` says which of them ask. Returns the games where
    /// the player is asked now, and the others.
    #[track_caller]
    fn windows(&self, kept: [bool; 4]) -> (Vec<PriorityTable>, Vec<PriorityTable>) {
        let mut asked = Vec::new();
        let mut passed = Vec::new();
        let rules = WINDOW_RULES.map(|rule| self.under(rule));
        let expected = [true].into_iter().chain(kept);
        for (mut table, kept) in [self.copy()].into_iter().chain(rules).zip(expected) {
            let decision = table.next();
            let asks = table.asks_in(&decision, self.window());
            assert_eq!(asks, kept, "{}: {decision:?}", table.label);
            if kept {
                asked.push(table);
            } else {
                passed.push(table);
            }
        }
        (asked, passed)
    }

    /// The plot of `paladin` is all that `decision` offers. It is taken with
    /// the last four mana.
    fn check_plot(&mut self, decision: &Decision, paladin: ObjectId) {
        let only_the_plot = Decision::CastSpellOrPass {
            player: self.player,
            castable_spells: Vec::new(),
            mana_abilities: Vec::new(),
            land_drops: Vec::new(),
            activatable_abilities: Vec::new(),
            plot_actions: vec![paladin],
        };
        assert_eq!(*decision, only_the_plot, "{}", self.label);
        self.act(Action::PlotSpell(paladin));
        let card = self.state.objects.get(paladin);
        assert_eq!(card.zone, Zone::Exile, "{}", self.label);
        assert!(card.plotted_turn.is_some(), "{}", self.label);
        assert_eq!(self.mana(), [0; 6], "{}", self.label);
    }

    /// The turn is over, with `paladin` still in hand.
    fn check_plot_is_lost(&self, paladin: ObjectId) {
        let label = &self.label;
        assert_eq!(self.state.active_player, self.player.opponent(), "{label}");
        let zone = self.state.objects.get(paladin).zone;
        assert_eq!(zone, Zone::Hand, "{label}");
        assert_eq!(self.mana(), [0; 6], "{label}");
    }
}

/// What Harrier Strix does as it enters in the tests below.
#[derive(Clone, Copy, PartialEq)]
enum StrixTaps {
    /// The player's Lotus Petal.
    Petal,
    /// Itself. There is no Petal.
    ItselfAlone,
    /// Itself. The Petal stays untapped and can really make mana.
    ItselfBesideThePetal,
}

impl StrixTaps {
    /// `table.player` casts the Strix. If there is a Petal, it is `owner`'s.
    fn play(self, table: &mut PriorityTable, owner: PlayerId) -> Option<ObjectId> {
        let petal = (self != StrixTaps::ItselfAlone).then(|| {
            let state = &mut table.state;
            put_object_for(state, owner, "Lotus Petal", Zone::Battlefield, false, false)
        });
        table.cast_strix(petal.filter(|_| self == StrixTaps::Petal));
        petal
    }
}

/// {G}{G}{G}{G} is floating and Spinewoods Paladin is in hand (plot {3}{G}).
/// Harrier Strix has tapped the player's own Lotus Petal, so the plot is all that
/// is left. It can be taken in the engine and under the two rules that ask. With
/// blue mana the Strix' own {2}{U} ability would keep each window open.
///
/// `HarnessV2`, `ActionWindowsEndStepV1` and the older surface
/// `HarnessSurfaceV1` pass over a window with only a plot (#1708), and the plot
/// is lost for this turn. Before #1618 they asked here, only because the tapped
/// Petal was offered. Without a Petal they always passed. What happened before
/// #1618 comes from reading that code, not from a run.
#[test]
fn issue1618_a_petal_tapped_by_harrier_strix_keeps_no_window_open_for_a_plot() {
    for strix in [
        StrixTaps::Petal,
        StrixTaps::ItselfAlone,
        StrixTaps::ItselfBesideThePetal,
    ] {
        for mut table in PriorityTable::all() {
            let player = table.player;
            strix.play(&mut table, player);
            let paladin = table.put("Spinewoods Paladin", Zone::Hand);
            table.set_mana(ManaColor::G, 4);
            let real_source = strix == StrixTaps::ItselfBesideThePetal;
            // The untapped Petal's first color pays for the Paladin. Without it
            // there is nothing to try.
            table.check_mana_test(real_source, u32::from(real_source));

            let mut state = table.state.clone();
            if table.reload {
                let saved = serde_json::to_vec(&state).unwrap();
                state = serde_json::from_slice(&saved).unwrap();
            }
            let mut older = PriorityTable {
                state,
                ..table.copy()
            };
            let mut surface = HarnessSurfaceV1::new();
            let decision = surface.next_decision(&mut older.state);
            if real_source {
                assert!(
                    matches!(&decision, SurfaceDecision::Decision(decision) if older.asks(decision)),
                    "{decision:?}"
                );
                table.windows([true; 4]);
                continue;
            }
            let reason = surface.suppressions()[0].reason;
            assert_eq!(reason, SuppressionReason::NoRealOption);
            older.check_plot_is_lost(paladin);

            let (asked, passed) = table.windows([false, false, true, true]);
            for mut table in asked {
                let decision = table.next();
                table.check_plot(&decision, paladin);
            }
            for table in passed {
                let surface = table.surface.as_ref().unwrap();
                let reason = surface.suppressions()[0].reason;
                assert_eq!(reason, SuppressionReason::NoRealOption, "{}", table.label);
                table.check_plot_is_lost(paladin);
            }
        }
    }
}

/// The same with {G}{G} floating and Tinder Wall, whose {R}{R} opens the plot.
/// The mana test tries that, but it doesn't look at a plot (#1708).
///
/// So `ActionWindowsV1` passes, and the plot is lost for this turn. Before #1618
/// it asked here, only because the mana test counted the tapped Petal as the
/// fifth mana and found the Paladin's {4}{G}. Without a Petal it always passed.
/// The other three rules and the engine ask, now as before.
///
/// Once the Wall is sacrificed, only the plot is left. `HarnessV2` and
/// `ActionWindowsEndStepV1` pass it then, as they always did without a Petal.
/// Before #1618 the tapped Petal kept that window open too. What happened before
/// #1618 comes from reading that code, not from a run.
#[test]
fn issue1618_a_petal_tapped_by_harrier_strix_opens_no_window_to_plot_with_tinder_wall() {
    for strix in [
        StrixTaps::Petal,
        StrixTaps::ItselfAlone,
        StrixTaps::ItselfBesideThePetal,
    ] {
        for mut table in PriorityTable::all() {
            let player = table.player;
            strix.play(&mut table, player);
            let wall = table.put("Tinder Wall", Zone::Battlefield);
            let paladin = table.put("Spinewoods Paladin", Zone::Hand);
            table.set_mana(ManaColor::G, 2);
            if strix == StrixTaps::ItselfBesideThePetal {
                // The Petal's {W} and then the Wall make five mana.
                table.check_mana_test(true, 2);
                table.windows([true; 4]);
                continue;
            }
            // Only the Wall is tried.
            table.check_mana_test(false, 1);
            let (asked, passed) = table.windows([true, true, false, true]);
            // The engine, `HarnessV2`, `ActionWindowsEndStepV1` and
            // `EngineWindowsV1`.
            for (mut table, offers_a_plot) in asked.into_iter().zip([true, false, false, true]) {
                let decision = table.act(Action::ActivateManaAbility(wall));
                let asks = table.asks(&decision);
                assert_eq!(asks, offers_a_plot, "{}: {decision:?}", table.label);
                if asks {
                    table.check_plot(&decision, paladin);
                } else {
                    table.check_plot_is_lost(paladin);
                }
            }
            for table in passed {
                table.check_plot_is_lost(paladin);
                let zone = table.state.objects.get(wall).zone;
                assert_eq!(zone, Zone::Battlefield, "{}", table.label);
            }
        }
    }
}

/// A mana pool in the engine's order.
fn pool(mana: &[(ManaColor, u8)]) -> [u8; 6] {
    let mut pool = [0; 6];
    for &(color, amount) in mana {
        pool[color.pool_index()] = amount;
    }
    pool
}

/// The cards in the two tests below.
struct Defense {
    lands: [ObjectId; 3],
    counterspell: ObjectId,
    /// The opponent's Lightning Bolt.
    bolt: ObjectId,
}

impl PriorityTable {
    /// `self.player`'s turn. They cast Harrier Strix, which does what `strix`
    /// says. The other player may have the Petal. They have 3 life, `lands` and
    /// Counterspell. In the end step `self.player` casts Lightning Bolt at them
    /// and passes. From then on `self.player` is the one with the Counterspell.
    fn await_bolt(&mut self, strix: StrixTaps, lands: [&str; 3]) -> Defense {
        let opponent = self.player;
        let player = opponent.opponent();
        let petal = strix.play(self, player);
        self.put("Mountain", Zone::Battlefield);
        let bolt = self.put("Lightning Bolt", Zone::Hand);
        let state = &mut self.state;
        let lands =
            lands.map(|name| put_object_for(state, player, name, Zone::Battlefield, false, false));
        let counterspell = put_object_for(state, player, "Counterspell", Zone::Hand, false, false);
        state.players[player.index()].life = 3;

        let mut decision = self.next();
        while !self.asks_in(&decision, (opponent, Step::End, 0)) {
            let action = match decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                other => panic!("{}: {other:?}", self.label),
            };
            decision = self.act(action);
        }
        self.act(Action::CastSpell(bolt));
        self.act(Action::ChooseTarget(Target::Player(player)));
        let decision = self.act(Action::Pass);
        self.player = player;
        *self = self.copy();
        let asks = self.asks_in(&decision, (opponent, Step::End, 1));
        assert!(asks, "{}: {decision:?}", self.label);

        // The mana test goes by the object numbers, and the Petal has the
        // lowest. Automatic payment goes by the order on the battlefield.
        assert!(petal.is_none_or(|petal| lands.iter().all(|&land| petal < land)));
        let battlefield = &self.state.players[player.index()].battlefield;
        assert!(battlefield.ends_with(&lands), "{}", self.label);
        Defense {
            lands,
            counterspell,
            bolt,
        }
    }

    /// Counterspell is all that can be cast at `decision`. It takes the last of
    /// the player's mana and counters the Bolt.
    fn check_bolt_is_countered(&mut self, decision: &Decision, cards: &Defense) {
        let Decision::CastSpellOrPass {
            castable_spells, ..
        } = decision
        else {
            panic!("{}: {decision:?}", self.label);
        };
        assert_eq!(*castable_spells, [cards.counterspell], "{}", self.label);
        self.act(Action::CastSpell(cards.counterspell));
        self.act(Action::ChooseTarget(Target::Object(cards.bolt)));
        assert_eq!(self.mana(), [0; 6], "{}", self.label);
        while !self.state.stack.is_empty() {
            self.act(Action::Pass);
        }
        for spell in [cards.counterspell, cards.bolt] {
            let zone = self.state.objects.get(spell).zone;
            assert_eq!(zone, Zone::Graveyard, "{}", self.label);
        }
        let life = self.state.players[self.player.index()].life;
        assert_eq!(life, 3, "{}", self.label);
    }

    /// The Bolt has killed the player, with Counterspell still in hand.
    fn check_bolt_has_won(&self, cards: &Defense) {
        let life = self.state.players[self.player.index()].life;
        assert_eq!(life, 0, "{}", self.label);
        let zone = self.state.objects.get(cards.counterspell).zone;
        assert_eq!(zone, Zone::Hand, "{}", self.label);
    }
}

/// The opponent's end step, with their Lightning Bolt at the player, who has 3
/// life, Counterspell and untapped Island, Mountain and Conduit Pylons. The
/// Pylons make {U} for {1}. The player taps the Mountain first and pays that {1}
/// with its {R}. The Island makes the other {U}, and the Bolt is countered.
///
/// The mana test skips the Mountain, because automatic payment can use it. So
/// it only tries the Pylons, once for each color. Automatic payment then takes
/// the first land on the battlefield for the {1}. That is the Island, and only
/// one {U} is left (#1708). With the Mountain in front of the Island, the test
/// finds the Counterspell at the Pylons' {U}.
///
/// Before #1618 `ActionWindowsV1` and `ActionWindowsEndStepV1` asked here if
/// Harrier Strix had tapped the player's Lotus Petal, only because the test
/// counted the Petal's {W} and paid the {1} with it. That took three tries. Now
/// they pass, and the Bolt kills the player. Without a Petal they always passed.
/// `HarnessV2` never asks in an end step. The engine and `EngineWindowsV1` ask,
/// now as before. What happened before #1618 comes from reading that code, not
/// from a run.
#[test]
#[cfg_attr(
    feature = "eternal-fixtures",
    ignore = "with the Eternal cards the mana test tries every land"
)]
fn issue1618_a_petal_tapped_by_harrier_strix_opens_no_window_to_filter_a_mountains_red() {
    let island_first = ["Island", "Mountain", "Conduit Pylons"];
    let mountain_first = ["Mountain", "Island", "Conduit Pylons"];
    for (strix, lands, enables, tries) in [
        (StrixTaps::Petal, island_first, false, 5),
        (StrixTaps::ItselfAlone, island_first, false, 5),
        // The Petal's {W}, and then the Pylons' {W} and {U}.
        (StrixTaps::ItselfBesideThePetal, island_first, true, 3),
        // The Pylons' {W} and {U}.
        (StrixTaps::Petal, mountain_first, true, 2),
        (StrixTaps::ItselfAlone, mountain_first, true, 2),
    ] {
        for mut table in PriorityTable::all() {
            let cards = table.await_bolt(strix, lands);
            table.check_mana_test(enables, tries);
            let (asked, passed) = table.windows([false, enables, enables, true]);
            for table in passed {
                table.check_bolt_has_won(&cards);
            }
            if enables {
                continue;
            }
            let [island, mountain, pylons] = cards.lands;
            for mut table in asked {
                table.act(Action::ActivateManaAbility(mountain));
                assert_eq!(table.mana(), pool(&[(ManaColor::R, 1)]), "{}", table.label);
                let blue = Action::ActivateManaAbilityChoice(pylons, ManaColor::U);
                let decision = table.act(blue);
                assert_eq!(table.mana(), pool(&[(ManaColor::U, 1)]), "{}", table.label);
                assert!(!table.state.objects.get(island).tapped, "{}", table.label);
                table.check_bolt_is_countered(&decision, &cards);
            }
        }
    }
}

/// The same with a Swamp in the Mountain's place, first on the battlefield. At
/// first automatic payment takes the Swamp for the Pylons' {1}, so the two
/// `ActionWindows` rules ask. Then the player taps the Island, and its {U} is
/// floating. Now they tap the Swamp for {B}. Generic costs take {B} before {U},
/// so the Pylons' {U} costs the {B}, and {U}{U} pays for Counterspell.
///
/// The mana test skips the Swamp. It tries each color of the Pylons, and each
/// time the floating {U} pays (#1708). Before #1618 the two rules asked here if
/// Harrier Strix had tapped the player's Petal, only because the test counted
/// the Petal's own {U}, at its seventh try. Now they pass, and the Bolt kills the
/// player. Without a Petal they always passed. `HarnessV2` never asks in an end
/// step. The engine and `EngineWindowsV1` ask, now as before. What happened
/// before #1618 comes from reading that code, not from a run.
#[test]
#[cfg_attr(
    feature = "eternal-fixtures",
    ignore = "with the Eternal cards the mana test tries every land"
)]
fn issue1618_a_petal_tapped_by_harrier_strix_opens_no_window_to_filter_a_swamps_black() {
    for (strix, enables, first_tries, tries) in [
        (StrixTaps::Petal, false, 2, 5),
        (StrixTaps::ItselfAlone, false, 2, 5),
        // At first the Petal's {W}, and then the Pylons' {W} and {U}. With {U}
        // floating the Petal's {W}, the Pylons' five colors after it, and then
        // the Petal's {U}.
        (StrixTaps::ItselfBesideThePetal, true, 3, 7),
    ] {
        for mut table in PriorityTable::all() {
            let cards = table.await_bolt(strix, ["Swamp", "Island", "Conduit Pylons"]);
            let [swamp, island, pylons] = cards.lands;
            let window = table.window();
            table.check_mana_test(true, first_tries);
            let (asked, _) = table.windows([false, true, true, true]);
            // The engine, the two `ActionWindows` rules and `EngineWindowsV1`.
            for (mut table, still_asks) in asked.into_iter().zip([true, enables, enables, true]) {
                let decision = table.act(Action::ActivateManaAbility(island));
                let asks = table.asks_in(&decision, window);
                assert_eq!(asks, still_asks, "{}: {decision:?}", table.label);
                if !asks {
                    table.check_bolt_has_won(&cards);
                    continue;
                }
                table.act(Action::ActivateManaAbility(swamp));
                let both = pool(&[(ManaColor::U, 1), (ManaColor::B, 1)]);
                assert_eq!(table.mana(), both, "{}", table.label);
                let blue = Action::ActivateManaAbilityChoice(pylons, ManaColor::U);
                let decision = table.act(blue);
                // The {B} paid, not the {U}.
                assert_eq!(table.mana(), pool(&[(ManaColor::U, 2)]), "{}", table.label);
                table.check_bolt_is_countered(&decision, &cards);
            }

            table.act(Action::ActivateManaAbility(island));
            table.check_mana_test(enables, tries);
            let (_, passed) = table.windows([false, enables, enables, true]);
            for table in passed {
                table.check_bolt_has_won(&cards);
            }
        }
    }
}
