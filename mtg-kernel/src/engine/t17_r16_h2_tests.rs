use super::*;
use crate::effect::{EffectContinuation, EffectFrame};
use crate::engine::t17_r12_open_sites_tests::at_bound;
use crate::eternal_cards_v1::e3;
use crate::policy_observation_v6::tests::put;
use crate::standard_cards_v1::StandardOpV1;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state =
        GameState::new_from_libraries(&[island; 16], &[island; 16], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    state
}

fn moved(event: &CommittedEvent, id: ObjectId, from: Zone, to: Zone) -> bool {
    matches!(event, CommittedEvent::ZoneChange { object, from: origin, to: destination, .. }
        if (*object, *origin, *destination) == (id, from, to))
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn split_spell_departure_crossing_names_the_departing_spell() {
    let mut state = world();
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let split = put(&mut state, P0, "Dead // Gone", Zone::Hand);
    let creature = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 2;
    state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
    for action in [
        Action::CastSpell(bolt),
        Action::ChooseTarget(Target::Player(P1)),
        Action::CastSpell(split),
        Action::ChooseSpellMode(1),
        Action::ChooseTarget(Target::Object(creature)),
    ] {
        issue_and_step_for_test(&mut state, action).unwrap();
    }
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    assert_eq!(state.stack.len(), 2);
    assert_eq!(state.stack[0].source, bolt);
    assert_eq!(state.stack[1].source, split);
    assert_eq!(state.stack[1].v4.cast_method, Some(CastMethodV4::Omen));

    let ((fit, completed), _) = at_bound(&state, split, resolve_top_of_stack, |event| {
        moved(event, split, Zone::Stack, Zone::Graveyard)
    });
    assert_eq!(completed, ResolutionProgress::Complete);
    assert_eq!(fit.objects.get(creature).zone, Zone::Hand);
    assert_eq!(fit.objects.get(split).zone, Zone::Graveyard);
    assert_eq!(fit.stack.len(), 1);
    assert_eq!(fit.stack[0].source, bolt);
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn combat_damage_marker_crossing_names_the_attacker() {
    let mut state = world();
    let attacker = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    state.step = Step::DeclareAttackers;
    for action in [
        Action::DeclareAttackers(vec![attacker]),
        Action::Pass,
        Action::Pass,
        Action::DeclareBlockers(Vec::new()),
        Action::Pass,
    ] {
        issue_and_step_for_test(&mut state, action).unwrap();
    }
    assert_eq!(state.step, Step::DeclareBlockers);
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P1, .. }
    ));
    let initial_life = state.players[P1.index()].life;

    let ((fit, completed), _) = at_bound(
        &state,
        attacker,
        |state| {
            step(state, Action::Pass).unwrap();
            advance_until_decision_in_driver_v1(state)
        },
        |event| {
            matches!(event, CommittedEvent::CombatDamageToPlayer { source, player: P1, amount: 1, .. }
                if *source == attacker)
        },
    );
    assert!(matches!(completed, Decision::CastSpellOrPass { .. }));
    assert_eq!(fit.step, Step::CombatDamage);
    assert_eq!(fit.players[P1.index()].life, initial_life - 1);
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn improvised_act_discard_crossing_stops_before_the_draw_frame() {
    let mut state = world();
    let battlemage = put(&mut state, P0, "Pompous Battlemage", Zone::Hand);
    let discard = put(&mut state, P0, "Island", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(battlemage)).unwrap();
    for _ in 0..2 {
        issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    }
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    assert_eq!(state.objects.get(battlemage).zone, Zone::Battlefield);
    let improvised_act = state
        .exile
        .iter()
        .copied()
        .find(|&id| state.objects.get(id).name == "Improvised Act")
        .unwrap();
    issue_and_step_for_test(&mut state, Action::CastSpell(improvised_act)).unwrap();
    for _ in 0..4 {
        issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    }
    issue_and_step_for_test(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(discard)),
    )
    .unwrap();

    // Hold the engine's answered continuation so we can inspect the frame
    // stack that the interpreter normally drops on a crossing.
    let mut continuation = state.engine.pending_effect.take().unwrap();
    assert_eq!(continuation.ctx.source, improvised_act);
    let Some(EffectFrame::EternalSelectionV1 { choice, selected }) = continuation.frames.pop()
    else {
        panic!("Improvised Act must stage the answered discard");
    };
    assert!(continuation.frames.is_empty());
    let ((_, (completed, fit_frames)), (_, (stopped, crossed_frames))) = at_bound(
        &state,
        improvised_act,
        |state| {
            let mut continuation = continuation.clone();
            let result = e3::finish_selection(state, &mut continuation, &choice, &selected);
            (result, continuation.frames)
        },
        |event| moved(event, discard, Zone::Hand, Zone::Graveyard),
    );
    assert!(!completed.unwrap());
    assert!(matches!(
        fit_frames.as_slice(),
        [EffectFrame::Program {
            op: EffectOp::DrawCards { count: 1, .. },
            ..
        }]
    ));
    assert!(stopped.is_err());
    assert!(
        crossed_frames.is_empty(),
        "the discard crossed before drawing"
    );
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn erode_destroy_crossing_stops_before_the_search_frame() {
    let mut state = world();
    let erode = put(&mut state, P0, "Erode", Zone::Hand);
    let creature = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(erode)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(creature))).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));

    let item = state.stack.pop().unwrap();
    assert_eq!(item.source, erode);
    let ctx = resolution_exec_ctx_v1(&state, &item, None, Vec::new());
    let continuation = EffectContinuation {
        resolving_item: item,
        ctx,
        frames: Vec::new(),
        choice: None,
        answered_choice_guard: None,
    };
    let definition = &card_def::CARD_DEFS[state.objects.get(erode).card_def as usize];
    let Some(EffectOp::StandardV1(StandardOpV1::EternalV1(op))) = (definition.spell_effect)()
    else {
        panic!("Erode must use the Eternal destroy and search leaf");
    };
    let ((_, (completed, fit_frames)), (_, (stopped, crossed_frames))) = at_bound(
        &state,
        erode,
        |state| {
            let mut continuation = continuation.clone();
            let result = e3::drive(state, &mut continuation, &op, Vec::new());
            (result, continuation.frames)
        },
        |event| moved(event, creature, Zone::Battlefield, Zone::Graveyard),
    );
    assert!(!completed.unwrap());
    assert!(matches!(
        fit_frames.as_slice(),
        [EffectFrame::Program { .. }]
    ));
    assert!(stopped.is_err());
    assert!(
        crossed_frames.is_empty(),
        "the destroy crossed before scheduling a search"
    );
}
