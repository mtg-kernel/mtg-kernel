use super::*;
use crate::engine::t17_r12_open_sites_tests::at_bound;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::deferred_sites_v1;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state =
        GameState::new_from_libraries(&[island; 8], &[island; 8], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state
}

fn pass_until(state: &mut GameState, ready: impl Fn(&GameState, &Decision) -> bool) -> Decision {
    for _ in 0..32 {
        let decision = advance_until_decision(state);
        if ready(state, &decision) {
            return decision;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            other => panic!("unexpected fixture decision: {other:?}"),
        };
        step(state, action).unwrap();
    }
    panic!("the fixture did not reach its decision");
}

fn trigger_at_priority(state: &mut GameState, source: ObjectId, phase: Step) {
    pass_until(state, |state, decision| {
        state.step == phase
            && matches!(decision, Decision::CastSpellOrPass { .. })
            && state.stack.last().is_some_and(|item| {
                item.source == source && item.kind == StackItemKind::TriggeredAbility
            })
    });
}

fn attack(state: &mut GameState, attacker: ObjectId) {
    let decision = pass_until(state, |_, decision| {
        matches!(decision, Decision::DeclareAttackers { .. })
    });
    assert!(
        matches!(decision, Decision::DeclareAttackers { player: P0, eligible }
        if eligible.contains(&attacker))
    );
    step(state, Action::DeclareAttackers(vec![attacker])).unwrap();
}

fn move_receipt(event: &CommittedEvent, expected: ObjectId, from: Zone, to: Zone) -> bool {
    matches!(event, CommittedEvent::ZoneChange { object, from: start, to: end, .. }
        if (*object, *start, *end) == (expected, from, to))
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

fn dragon_trigger() -> (GameState, ObjectId, ObjectId) {
    let mut state = world();
    let dragon = put(&mut state, P0, "Phyrexian Dragon Engine", Zone::Graveyard);
    let discard = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let mana = &mut state.players[P0.index()].mana_pool;
    mana[ManaColor::R.pool_index()] = 2;
    mana[ManaColor::C.pool_index()] = 3;
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, activatable_abilities, .. }
            if activatable_abilities.contains(&(dragon, 0))
    ));
    step(&mut state, Action::ActivateAbility(dragon, 0)).unwrap();
    trigger_at_priority(&mut state, dragon, Step::Main1);
    assert_eq!(state.objects.get(dragon).zone, Zone::Battlefield);
    assert_eq!(state.players[P0.index()].hand, [discard]);
    (state, dragon, discard)
}

fn assert_dragon_draws(
    before: &GameState,
    fit: &GameState,
    crossed: &GameState,
    discard: ObjectId,
) {
    let prior = &before.players[P0.index()];
    let completed = &fit.players[P0.index()];
    let stopped = &crossed.players[P0.index()];
    let start = before.engine.event_history.len();
    let draw_receipts = |state: &GameState| {
        state
            .engine
            .event_history
            .iter()
            .skip(start)
            .filter_map(|event| match event {
                CommittedEvent::Draw { player: P0, object } => Some(*object),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(fit.objects.get(discard).zone, Zone::Graveyard);
    assert_eq!(completed.library, prior.library[3..]);
    assert_eq!(completed.hand, prior.library[..3]);
    assert_eq!(completed.draws_this_turn, prior.draws_this_turn + 3);
    assert_eq!(
        draw_receipts(fit),
        prior.library[..3]
            .iter()
            .copied()
            .map(Some)
            .collect::<Vec<_>>()
    );

    assert_eq!(crossed.objects.get(discard).zone, Zone::Graveyard);
    assert_eq!(stopped.library, prior.library);
    assert!(stopped.hand.is_empty());
    assert_eq!(stopped.draws_this_turn, prior.draws_this_turn);
    assert!(prior.library[..3]
        .iter()
        .all(|&card| crossed.objects.get(card).zone == Zone::Library));
    assert!(draw_receipts(crossed).is_empty());
}

#[test]
fn dragon_engine_discard_crossing_stops_before_dredge_and_draw() {
    let (mut state, dragon, discard) = dragon_trigger();
    assert_eq!(
        pass_until(&mut state, |_, decision| {
            matches!(decision, Decision::ChooseEffectOption { .. })
        }),
        Decision::ChooseEffectOption {
            player: P0,
            source: dragon,
            option_count: 2,
        }
    );
    let ((fit, completed), (crossed, stopped)) = at_bound(
        &state,
        dragon,
        |state| answer_and_advance(state, Action::ChooseEffectOption(0)),
        |event| move_receipt(event, discard, Zone::Hand, Zone::Graveyard),
    );
    assert!(matches!(completed, Decision::CastSpellOrPass { .. }));
    assert_eq!(stopped, bound_halt(dragon));
    assert_dragon_draws(&state, &fit, &crossed, discard);
}

#[test]
fn dragon_engine_native_discard_crossing_stops_before_draw() {
    let (state, dragon, discard) = dragon_trigger();
    let item = state.stack.last().unwrap();
    let ctx = resolution_exec_ctx_v1(&state, item, None, Vec::new());
    let Some(EffectOp::Choice { options, .. }) = &item.inline_effect else {
        panic!("the unearth trigger must carry its printed choice");
    };
    let ((fit, completed), (crossed, stopped)) = at_bound(
        &state,
        dragon,
        |state| effect::try_execute_v1(&options[0], &ctx, state),
        |event| move_receipt(event, discard, Zone::Hand, Zone::Graveyard),
    );
    assert!(completed.is_ok());
    assert!(stopped.is_err());
    assert_dragon_draws(&state, &fit, &crossed, discard);
}

fn sacrifice_at_bound(
    state: &mut GameState,
    source: ObjectId,
    victims: &[ObjectId],
    helper_file: &str,
) -> (GameState, GameState) {
    // The trigger is already on the stack. Include the second pass and its
    // ensuing resolution in the metered interval.
    assert_eq!(state.engine.priority_passes, [false, false]);
    step(state, Action::Pass).unwrap();
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { .. }
    ));
    assert_eq!(state.stack.last().unwrap().source, source);
    let is_marker = |event: &CommittedEvent| matches!(event, CommittedEvent::Sacrificed { object, .. } if victims.contains(object));
    let ((fit, (completed, _)), (crossed, (stopped, deferred))) = at_bound(
        state,
        source,
        |state| {
            deferred_sites_v1::take();
            let decision = answer_and_advance(state, Action::Pass);
            (decision, deferred_sites_v1::take())
        },
        is_marker,
    );
    assert!(matches!(completed, Decision::CastSpellOrPass { .. }));
    assert_eq!(stopped, bound_halt(source));
    // The base's deferring batch wrapper records its caller after the late
    // proposal. This assertion also detects the base without the new probes.
    assert!(
        !deferred.iter().any(|site| {
            site.rsplit_once(':')
                .is_some_and(|(file, _)| file.ends_with(helper_file))
        }),
        "the sacrifice built its batch after crossing: {deferred:?}"
    );
    let start = state.engine.event_history.len();
    assert_eq!(
        fit.engine
            .event_history
            .iter()
            .skip(start)
            .filter(|event| is_marker(event))
            .count(),
        victims.len()
    );
    assert_eq!(
        crossed
            .engine
            .event_history
            .iter()
            .skip(start)
            .filter(|event| is_marker(event))
            .count(),
        1
    );
    for &victim in victims {
        assert!(fit
            .engine
            .event_history
            .iter()
            .skip(start)
            .any(|event| { move_receipt(event, victim, Zone::Battlefield, Zone::Graveyard) }));
        assert_eq!(crossed.objects.get(victim).zone, Zone::Battlefield);
    }
    (fit, crossed)
}

#[test]
fn portal_to_phyrexia_first_marker_crossing_stops_the_sacrifice_loop() {
    let mut state = world();
    let victims = [
        put(&mut state, P1, "Llanowar Elves", Zone::Battlefield),
        put(&mut state, P1, "Llanowar Elves", Zone::Battlefield),
    ];
    let portal = put(&mut state, P0, "Portal to Phyrexia", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 9;
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, castable_spells, .. }
            if castable_spells.contains(&portal)
    ));
    step(&mut state, Action::CastSpell(portal)).unwrap();
    trigger_at_priority(&mut state, portal, Step::Main1);
    sacrifice_at_bound(&mut state, portal, &victims, "eternal_sideboard_s1e_v1.rs");
}

#[test]
fn emrakul_first_annihilator_marker_crossing_stops_the_sacrifice_loop() {
    let mut state = world();
    let emrakul = put(&mut state, P0, "Emrakul, the Aeons Torn", Zone::Battlefield);
    let victims = [
        put(&mut state, P1, "Island", Zone::Battlefield),
        put(&mut state, P1, "Forest", Zone::Battlefield),
    ];
    attack(&mut state, emrakul);
    trigger_at_priority(&mut state, emrakul, Step::DeclareAttackers);
    sacrifice_at_bound(&mut state, emrakul, &victims, "e3.rs");
}

#[test]
fn voice_of_victory_first_end_step_marker_crossing_stops_the_sacrifice_loop() {
    let mut state = world();
    let voice = put(&mut state, P0, "Voice of Victory", Zone::Battlefield);
    attack(&mut state, voice);
    trigger_at_priority(&mut state, voice, Step::End);
    let warrior = card_def::card_id_by_name("Warrior Token").unwrap();
    let victims = state.players[P0.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&object| state.objects.get(object).card_def == warrior)
        .collect::<Vec<_>>();
    assert_eq!(victims.len(), 2);
    sacrifice_at_bound(&mut state, voice, &victims, "eternal_legacy_e5b_v1.rs");
}

#[test]
fn dark_depths_marker_crossing_stops_before_the_sacrifice_proposal() {
    let mut state = world();
    // Playing a land gives the driver a checkpoint for the zero-ice trigger.
    let depths = put(&mut state, P0, "Dark Depths", Zone::Battlefield);
    let land = put(&mut state, P0, "Island", Zone::Hand);
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, land_drops, .. }
            if land_drops.contains(&land)
    ));
    step(&mut state, Action::PlayLand(land)).unwrap();
    trigger_at_priority(&mut state, depths, Step::Main1);
    let (fit, crossed) =
        sacrifice_at_bound(&mut state, depths, &[depths], "eternal_legacy_e7a_v1.rs");
    let marit_lage = card_def::card_id_by_name("Marit Lage Token").unwrap();
    let created = |state: &GameState| {
        state.engine.event_history.iter().any(|event| {
            matches!(event, CommittedEvent::CreateToken { token_def, controller: P0, .. }
                if *token_def == marit_lage)
        })
    };
    assert!(created(&fit));
    assert!(!created(&crossed));
}
