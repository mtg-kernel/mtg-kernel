//! T17 round 12: the special-action tails and the A1 rows. Each crossing in
//! the selected receipt is the last work of its call: no follow-up write, no
//! later charge, and the bound halt names the acting source. The same call
//! with the receipt one step earlier (an exact fit) completes normally.

use super::*;
use crate::eternal_cards_v1::EternalOpV1;
use crate::eternal_legacy_e5b_v1::E5bOpV1;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    crossed_terminal_v1, late_charges_v1, late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    put(&mut state, P1, "Island", Zone::Library);
    state
}

fn moved(object: ObjectId, from: Zone, to: Zone) -> impl Fn(&CommittedEvent) -> bool {
    move |event| {
        matches!(event, CommittedEvent::ZoneChange { object: id, from: origin, to: destination, .. }
            if *id == object && *origin == from && *destination == to)
    }
}

/// Runs `run` at an exact fit (its last charge is step 65,536), then puts the
/// selected receipt at step 65,536 and 65,537. At the crossing: no charge
/// after it, the bound halt names `source`, and the driver's terminal is that
/// halt with no further receipt. Returns the fit and the crossed runs.
fn bounded<T>(
    state: &GameState,
    source: ObjectId,
    run: impl Fn(&mut GameState) -> T,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> ((GameState, T), (GameState, T)) {
    assert_ne!(source, ObjectId(0));
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    run(&mut pilot);
    let cost = steps_since_decision_v1(&pilot);
    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    let completed = run(&mut fit);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);

    let (_, (mut crossed, (stopped, late))) = around_receipt(
        state,
        |state| {
            late_charges_v1::take();
            let result = run(state);
            (result, late_charges_v1::take())
        },
        receipt,
    );
    assert!(late.is_empty(), "charges after the crossing: {late:?}");
    assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, source))
    );
    let len = crossed.engine.event_history.len();
    assert_eq!(
        crossed_terminal_v1(&mut crossed),
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source,
        })
    );
    assert_eq!(crossed.engine.event_history.len(), len);
    ((fit, completed), (crossed, stopped))
}

/// Plays on until `stop` holds for the issued decision: passes priority
/// while the stack holds something, orders triggers as given and answers
/// a two-option "may" choice with yes.
fn play_until(state: &mut GameState, stop: impl Fn(&GameState, &Decision) -> bool) -> Decision {
    for _ in 0..64 {
        let decision = advance_until_decision(state);
        if stop(state, &decision) {
            return decision;
        }
        let action = match &decision {
            Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => Action::Pass,
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            Decision::ChooseEffectOption {
                option_count: 2, ..
            } => Action::ChooseEffectOption(1),
            Decision::ChooseEffectBoolean { .. } => Action::ChooseEffectBoolean(true),
            other => panic!("unexpected fixture decision: {other:?}"),
        };
        issue_and_step_for_test(state, action).unwrap();
    }
    panic!("the fixture did not reach its decision");
}

/// Casts `half` of a split card with one target, answering its mode and
/// target prompts, and stops with the spell on the stack.
fn cast_half(state: &mut GameState, card: ObjectId, half: u8, target: Target) {
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { .. }
    ));
    issue_and_step_for_test(state, Action::CastSpell(card)).unwrap();
    loop {
        let action = match advance_until_decision(state) {
            Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(half),
            Decision::ChooseCastMode { options, .. } => {
                Action::ChooseCastMode(options[usize::from(half).min(options.len() - 1)])
            }
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&target), "{target:?}");
                Action::ChooseTarget(target)
            }
            _ => return,
        };
        issue_and_step_for_test(state, action).unwrap();
    }
}

// ---- 1. Arena of Glory (6a72399ce) --------------------------------------------------

fn arena_fixture() -> (GameState, ObjectId, ObjectId) {
    let mut state = world();
    let mountain = put(&mut state, P0, "Mountain", Zone::Battlefield);
    let arena = put(&mut state, P0, "Arena of Glory", Zone::Battlefield);
    assert_ne!(arena, mountain);
    assert!(crate::eternal_legacy_e7a_v1::is_special_activation(
        &state, arena, 0
    ));
    assert!(available_activatable_abilities(P0, &state).contains(&(arena, 0)));
    state.engine.priority_passes = [true, false];
    (state, arena, mountain)
}

/// The engine's special-action arm with the crossing at the tap of `tapped`.
fn assert_arena_stops_at_tap(state: GameState, arena: ObjectId, tapped: ObjectId) {
    let ((fit, completed), (crossed, stopped)) = bounded(
        &state,
        arena,
        |state| step_without_linked_aura_v1(state, Action::ActivateAbility(arena, 0)),
        move |event| matches!(event, CommittedEvent::Tap { object } if *object == tapped),
    );
    completed.unwrap();
    assert!(fit.objects.get(arena).v4.skip_next_untap);
    assert_eq!(fit.players[0].restricted_mana_pool.0.len(), 2);
    assert_eq!(fit.engine.priority_passes, [false, false]);

    stopped.unwrap();
    assert!(!crossed.objects.get(arena).v4.skip_next_untap);
    assert!(crossed.players[0].restricted_mana_pool.0.is_empty());
    assert_eq!(
        crossed.engine.pending_triggers,
        state.engine.pending_triggers
    );
    assert_eq!(crossed.engine.priority_passes, [true, false]);
    assert_eq!(crossed.priority_player, P0);
}

#[test]
fn arena_of_glory_payment_crossing_leaves_no_exert_mark_or_mana() {
    let (state, arena, mountain) = arena_fixture();
    assert_arena_stops_at_tap(state, arena, mountain);
}

#[test]
fn arena_of_glory_tap_crossing_leaves_no_exert_mark_or_mana() {
    let (state, arena, _) = arena_fixture();
    assert_arena_stops_at_tap(state, arena, arena);
}

#[test]
fn arena_of_glory_growth_crossing_keeps_the_exerted_unit_and_stops_before_priority() {
    for actor in [P0, P1] {
        let mut state = world();
        state.active_player = actor;
        state.priority_player = actor;
        state.engine.priority_passes[actor.opponent().index()] = true;
        state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        put(
            &mut state,
            actor.opponent(),
            "Damping Sphere",
            Zone::Battlefield,
        );
        let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        let growth = put(&mut state, actor, "Wild Growth", Zone::Battlefield);
        let link = ObjectLinkV4 {
            object: arena,
            zone_change_count: state.objects.get(arena).zone_change_count,
        };
        state.objects.get_mut(arena).attachments.push(growth);
        state.objects.get_mut(growth).v4.attached_to = Some(link);

        let ((fit, completed), (crossed, stopped)) = bounded(
            &state,
            arena,
            |state| step_without_linked_aura_v1(state, Action::ActivateAbility(arena, 0)),
            |event| {
                matches!(event, CommittedEvent::ManaAdded { player, colors }
                if *player == actor && colors.as_slice() == [ManaColor::G])
            },
        );
        completed.unwrap();
        stopped.unwrap();
        for game in [&fit, &crossed] {
            let seat = &game.players[actor.index()];
            assert!(game.objects.get(arena).v4.skip_next_untap);
            assert_eq!(seat.mana_pool[ManaColor::G.pool_index()], 1);
            assert_eq!(seat.restricted_mana_pool.0.len(), 1);
            assert_eq!(seat.restricted_mana_pool.0[0].color, ManaColor::C);
            assert_eq!(seat.restricted_mana_pool.0[0].source, link);
        }
        assert_eq!(fit.engine.priority_passes, [false, false]);
        assert_eq!(crossed.engine.priority_passes, state.engine.priority_passes);
    }
}

// ---- 2. Turning a permanent face up (6a72399ce) -------------------------------------

#[test]
fn turned_face_up_receipt_stops_before_hooks_triggers_and_priority_writes() {
    let mut state = world();
    let angel = put(&mut state, P0, "Exalted Angel", Zone::Battlefield);
    state.objects.get_mut(angel).v4.face_down_v1 = Some(crate::state::FaceDownV1 {
        disguised: true,
        lookers: 1,
        hidden_by: None,
        hidden_by_source: None,
    });
    let pool = &mut state.players[0].mana_pool;
    pool[ManaColor::W.pool_index()] = 2;
    pool[ManaColor::C.pool_index()] = 2;
    assert!(available_activatable_abilities(P0, &state).contains(&(angel, 255)));
    state.engine.priority_passes = [true, false];

    let ((fit, (completed, _)), (crossed, (stopped, work))) = bounded(
        &state,
        angel,
        |state| {
            late_writes_v1::take();
            let result = step_without_linked_aura_v1(state, Action::ActivateAbility(angel, 255));
            (result, late_writes_v1::take())
        },
        |event| matches!(event, CommittedEvent::TurnedFaceUp { object, .. } if *object == angel),
    );
    completed.unwrap();
    assert!(fit.objects.get(angel).v4.face_down_v1.is_none());
    assert_eq!(fit.engine.priority_passes, [false, false]);

    stopped.unwrap();
    assert!(!work.contains(&"turned face up hooks"), "{work:?}");
    assert!(crossed.objects.get(angel).v4.face_down_v1.is_none());
    assert_eq!(
        crossed.engine.pending_triggers,
        state.engine.pending_triggers
    );
    assert_eq!(crossed.engine.priority_passes, [true, false]);
}

// ---- 3. Goblin Engineer's search (6a72399ce) ----------------------------------------

#[test]
fn goblin_engineer_search_move_crossing_does_not_shuffle() {
    let mut state = world();
    for _ in 0..3 {
        put(&mut state, P0, "Island", Zone::Library);
    }
    let ring = put(&mut state, P0, "Sol Ring", Zone::Library);
    put(&mut state, P0, "Island", Zone::Library);
    let engineer = put(&mut state, P0, "Goblin Engineer", Zone::Hand);
    event::try_propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(engineer, Zone::Battlefield),
    )
    .unwrap();
    play_until(&mut state, |_, decision| {
        matches!(decision, Decision::ChooseEffectTargets { source, legal_targets, .. }
            if *source == engineer && legal_targets.contains(&Target::Object(ring)))
    });
    assert_eq!(state.stack.last().unwrap().source, engineer);
    let library = state.players[0].library.clone();
    let rng = state.legacy_rng().copied();
    assert!(rng.is_some());

    let ((fit, _), (crossed, _)) = bounded(
        &state,
        engineer,
        // The answer resumes the effect in the driver's advance after it.
        |state| {
            let answered = step(state, Action::ChooseEffectTarget(Target::Object(ring)));
            (answered, advance_until_decision_in_driver_v1(state))
        },
        moved(ring, Zone::Library, Zone::Graveyard),
    );
    assert_eq!(fit.objects.get(ring).zone, Zone::Graveyard);
    assert_ne!(fit.legacy_rng().copied(), rng, "the fit run shuffles");

    assert_eq!(crossed.objects.get(ring).zone, Zone::Graveyard);
    assert_eq!(crossed.legacy_rng().copied(), rng);
    let rest = library
        .iter()
        .copied()
        .filter(|&card| card != ring)
        .collect::<Vec<_>>();
    assert_eq!(crossed.players[0].library, rest);
}

// ---- 4. Abhorrent Oculus' manifest dread (6a72399ce) --------------------------------

#[test]
fn manifest_dread_entry_crossing_leaves_no_record_or_graveyard_batch() {
    let mut state = world();
    state.step = Step::Upkeep;
    state.active_player = P1;
    state.priority_player = P1;
    let oculus = put(&mut state, P0, "Abhorrent Oculus", Zone::Battlefield);
    let chosen = put(&mut state, P0, "Island", Zone::Library);
    let other = put(&mut state, P0, "Island", Zone::Library);
    let upkeep = CommittedEvent::UpkeepBegan { player: P1 };
    state.engine.event_history.push(upkeep.clone()).unwrap();
    state.engine.event_log.push(upkeep);
    collect_and_queue_triggers(&mut state);
    assert_eq!(state.engine.pending_triggers.len(), 1);
    play_until(&mut state, |_, decision| {
        matches!(decision, Decision::ChooseEffectTargets { source, legal_targets, .. }
            if *source == oculus
                && legal_targets.contains(&Target::Object(chosen))
                && legal_targets.contains(&Target::Object(other)))
    });

    let ((fit, _), (crossed, _)) = bounded(
        &state,
        oculus,
        // The answer resumes the effect in the driver's advance after it.
        |state| {
            let answered = step(state, Action::ChooseEffectTarget(Target::Object(chosen)));
            (answered, advance_until_decision_in_driver_v1(state))
        },
        moved(chosen, Zone::Library, Zone::Battlefield),
    );
    assert!(crate::eternal_legacy_e7a_v1::manifested(&fit, chosen));
    assert_eq!(fit.objects.get(other).zone, Zone::Graveyard);

    assert_eq!(crossed.objects.get(chosen).zone, Zone::Battlefield);
    assert!(!crate::eternal_legacy_e7a_v1::manifested(&crossed, chosen));
    assert_eq!(crossed.objects.get(other).zone, Zone::Library);
    assert!(crossed.players[0].library.contains(&other));
}

// ---- 5. Life // Death, the Death half (6a72399ce) -----------------------------------

#[test]
fn death_reanimation_crossing_skips_the_life_loss() {
    let mut state = world();
    let angel = put(&mut state, P0, "Exalted Angel", Zone::Graveyard);
    let card = put(&mut state, P0, "Life // Death", Zone::Hand);
    let pool = &mut state.players[0].mana_pool;
    pool[ManaColor::B.pool_index()] = 1;
    pool[ManaColor::C.pool_index()] = 1;
    cast_half(&mut state, card, 1, Target::Object(angel));
    assert_eq!(state.stack.last().unwrap().source, card);
    assert_ne!(card, angel);
    let life = state.players[0].life;

    let ((fit, completed), (crossed, stopped)) = bounded(
        &state,
        card,
        resolve_top_of_stack,
        moved(angel, Zone::Graveyard, Zone::Battlefield),
    );
    assert_eq!(completed, ResolutionProgress::Complete);
    assert_eq!(fit.objects.get(angel).zone, Zone::Battlefield);
    assert_eq!(fit.players[0].life, life - 6, "Exalted Angel's mana value");

    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert_eq!(crossed.objects.get(angel).zone, Zone::Battlefield);
    assert_eq!(crossed.players[0].life, life);
}

// ---- 6. Show and Tell (6a72399ce) ---------------------------------------------------

#[test]
fn show_and_tell_entry_batch_crossing_keeps_its_entries_record() {
    let mut state = world();
    let show = put(&mut state, P0, "Show and Tell", Zone::Hand);
    let wraith = put(&mut state, P0, "Street Wraith", Zone::Hand);
    let pool = &mut state.players[0].mana_pool;
    pool[ManaColor::U.pool_index()] = 1;
    pool[ManaColor::C.pool_index()] = 2;
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    issue_and_step_for_test(&mut state, Action::CastSpell(show)).unwrap();
    play_until(&mut state, |_, decision| {
        matches!(decision, Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(wraith)))
    });

    let ((fit, _), (crossed, _)) = bounded(
        &state,
        show,
        |state| step(state, Action::ChooseEffectTarget(Target::Object(wraith))),
        moved(wraith, Zone::Hand, Zone::Battlefield),
    );
    assert_eq!(fit.objects.get(wraith).zone, Zone::Battlefield);
    assert_eq!(fit.objects.get(show).zone, Zone::Graveyard);

    assert_eq!(crossed.objects.get(wraith).zone, Zone::Battlefield);
    assert_ne!(crossed.objects.get(show).zone, Zone::Graveyard);
    // The runner is private to its module: read it through its Debug text.
    // A runner still held by the crossed world keeps the batch's entries.
    let record = format!("{:?}", crossed.engine.linked_aura_operation_v1);
    assert!(
        !record.contains("show_and_tell_entries: []"),
        "entries cleared after a crossed batch: {record}"
    );
}

// ---- 7. Ocelot Pride (96b7c8b05) ----------------------------------------------------

/// Ocelot Pride with `lands` other permanents, after its controller gained
/// life this turn, and its end-step ability's context.
fn ocelot_world(lands: usize) -> (GameState, ObjectId, ExecCtx) {
    let mut state = world();
    let pride = put(&mut state, P0, "Ocelot Pride", Zone::Battlefield);
    for _ in 0..lands {
        put(&mut state, P0, "Island", Zone::Battlefield);
    }
    state
        .engine
        .event_history
        .push(CommittedEvent::LifeGain {
            player: P0,
            amount: 1,
        })
        .unwrap();
    let mut ctx = ExecCtx::no_targets(pride, P0);
    ctx.ability_source_contract = Some(AbilitySourceContractV4::capture(&state, pride));
    (state, pride, ctx)
}

fn created_tokens(state: &GameState, from: usize) -> Vec<ObjectId> {
    state
        .engine
        .event_history
        .range_v2(from..state.engine.event_history.len())
        .iter()
        .filter_map(|event| match event {
            CommittedEvent::CreateToken { object, .. } => Some(*object),
            _ => None,
        })
        .collect()
}

fn blessed(state: &GameState) -> bool {
    state
        .eternal_v1
        .as_ref()
        .is_some_and(|eternal| eternal.e5b.city_blessing[0])
}

#[test]
fn ocelot_pride_cat_crossing_stops_before_the_city_blessing() {
    let (state, pride, ctx) = ocelot_world(8);
    let op = EternalOpV1::E5bV1(E5bOpV1::OcelotPrideV1);
    assert!(!blessed(&state));
    let start = state.engine.event_history.len();

    let ((fit, _), (crossed, _)) = bounded(
        &state,
        pride,
        |state| crate::eternal_cards_v1::execute(&op, &ctx, state),
        |event| matches!(event, CommittedEvent::CreateToken { controller, .. } if *controller == P0),
    );
    assert!(blessed(&fit), "the Cat is the tenth permanent");
    assert_eq!(created_tokens(&fit, start).len(), 2, "the Cat and its copy");

    assert!(!blessed(&crossed));
    let cat = created_tokens(&crossed, start);
    assert_eq!(cat.len(), 1);
    assert_ne!(cat[0], pride);
}

#[test]
fn ocelot_pride_first_copy_crossing_makes_no_second_copy() {
    let (mut state, pride, ctx) = ocelot_world(0);
    let op = EternalOpV1::E5bV1(E5bOpV1::OcelotPrideV1);
    let run = |state: &mut GameState| crate::eternal_cards_v1::execute(&op, &ctx, state);
    // A first Cat this turn, without the city's blessing: no copies.
    let before = state.engine.event_history.len();
    assert!(run(&mut state).is_ok());
    assert_eq!(created_tokens(&state, before).len(), 1);
    assert!(!blessed(&state));
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .e5b
        .city_blessing[0] = true;

    let start = state.engine.event_history.len();
    let mut pilot = state.clone();
    assert!(run(&mut pilot).is_ok());
    let created = created_tokens(&pilot, start);
    assert_eq!(created.len(), 3, "a second Cat, then a copy of each Cat");
    assert!(!created.contains(&pride));
    let first_copy = created[1];

    let ((fit, _), (crossed, _)) = bounded(
        &state,
        pride,
        run,
        move |event| matches!(event, CommittedEvent::CreateToken { object, .. } if *object == first_copy),
    );
    assert_eq!(created_tokens(&fit, start), created);
    assert_eq!(created_tokens(&crossed, start), created[..2].to_vec());
    assert!(crossed
        .objects
        .try_get(created[2])
        .is_none_or(|object| object.zone != Zone::Battlefield));
}

// ---- 8. Companion and foretell special actions (6a72399ce) --------------------------

#[test]
fn companion_action_crossing_stops_before_trigger_collection_and_priority_writes() {
    let mut state = world();
    let lurrus = card_def::card_id_by_name("Lurrus of the Dream-Den").unwrap();
    crate::eternal_lurrus_v1::add_companions(&mut state, [Some(lurrus), None]);
    let companion = *state.exile.last().unwrap();
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 3;
    assert!(crate::eternal_lurrus_v1::is_companion_source(
        &state, companion
    ));
    assert!(available_activatable_abilities(P0, &state).contains(&(companion, 0)));
    state.engine.priority_passes = [true, false];

    let ((fit, completed), (crossed, stopped)) = bounded(
        &state,
        companion,
        |state| step_without_linked_aura_v1(state, Action::ActivateAbility(companion, 0)),
        moved(companion, Zone::Exile, Zone::Hand),
    );
    completed.unwrap();
    assert!(fit.players[0].hand.contains(&companion));
    assert_eq!(fit.engine.priority_passes, [false, false]);

    assert_eq!(
        stopped.unwrap_err(),
        crate::step_bound_v1::RECONSTRUCTION_CROSSED_V1
    );
    assert_eq!(
        crossed.engine.pending_triggers,
        state.engine.pending_triggers
    );
    assert_eq!(crossed.engine.priority_passes, [true, false]);
}

#[test]
fn foretell_action_crossing_stops_before_trigger_collection_and_priority_writes() {
    let mut state = world();
    let card = put(&mut state, P0, "Behold the Multiverse", Zone::Hand);
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
    assert!(crate::eternal_pauper_e6a_v1::is_foretell_action(
        &state, card, 0
    ));
    assert!(available_activatable_abilities(P0, &state).contains(&(card, 0)));
    state.engine.priority_passes = [true, false];
    let permitted = |state: &GameState| {
        state
            .engine
            .exile_play_permissions
            .iter()
            .any(|permission| permission.object == card)
    };

    let ((fit, completed), (crossed, stopped)) = bounded(
        &state,
        card,
        |state| step_without_linked_aura_v1(state, Action::ActivateAbility(card, 0)),
        moved(card, Zone::Hand, Zone::Exile),
    );
    completed.unwrap();
    assert!(fit.objects.get(card).v4.face_down_v1.is_some());
    assert!(permitted(&fit));
    assert_eq!(fit.engine.priority_passes, [false, false]);

    assert_eq!(
        stopped.unwrap_err(),
        crate::step_bound_v1::RECONSTRUCTION_CROSSED_V1
    );
    assert_eq!(crossed.objects.get(card).zone, Zone::Exile);
    assert!(crossed.objects.get(card).v4.face_down_v1.is_none());
    assert!(!permitted(&crossed));
    assert_eq!(
        crossed.engine.pending_triggers,
        state.engine.pending_triggers
    );
    assert_eq!(crossed.engine.priority_passes, [true, false]);
}
