use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state =
        GameState::new_from_libraries(&[island; 12], &[island; 12], crate::rl::card_name, 16);
    state.step = Step::Main1;
    state
}

fn pass_until(state: &mut GameState, ready: impl Fn(&GameState, &Decision) -> bool) -> Decision {
    for _ in 0..16 {
        let decision = advance_until_decision(state);
        if ready(state, &decision) {
            return decision;
        }
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{decision:?}"
        );
        step(state, Action::Pass).unwrap();
    }
    panic!("the fixture did not reach its decision");
}

fn halt(source: ObjectId) -> Decision {
    Decision::Halted {
        mechanic: UnsupportedMechanic::StepBoundExceeded,
        source,
    }
}

fn assert_halt(state: &GameState, source: ObjectId) {
    assert_eq!(steps_since_decision_v1(state), STEP_BOUND_V1 + 1);
    assert_eq!(
        state.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, source))
    );
}

fn departure(source: ObjectId) -> impl Fn(&CommittedEvent) -> bool {
    move |event| {
        matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Stack, to: Zone::Graveyard, .. }
            if *object == source)
    }
}

/// The fixture's last receipt is the spell leaving. At the limit, the next
/// charge is its first SBA pass. Giving that pass one step more lets it
/// complete and reopen priority before the next driver pass.
fn assert_checkpoint_after_departure(origin: &GameState, source: ObjectId) {
    let run = |state: &mut GameState| {
        let start = steps_since_decision_v1(state);
        let decision = advance_until_decision_in_driver_v1(state);
        (start, decision)
    };
    let ((crossed, (start, stopped)), _) = around_receipt(origin, run, departure(source));
    assert_eq!(stopped, halt(source));
    assert_halt(&crossed, source);
    assert_eq!(crossed.engine.priority_round, origin.engine.priority_round);
    assert!(departure(source)(
        crossed.engine.event_history.last().unwrap()
    ));

    let mut fit = origin.clone();
    start_at(&mut fit, start - 1);
    run(&mut fit);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1 + 1);
    assert_eq!(fit.engine.event_history, crossed.engine.event_history);
    assert_eq!(fit.engine.priority_round, origin.engine.priority_round + 1);
}

fn assert_answer_checkpoint(origin: &GameState, action: Action, source: ObjectId) {
    let mut pilot = origin.clone();
    start_at(&mut pilot, 0);
    step(&mut pilot, action.clone()).unwrap();
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=32).contains(&cost), "answer cost: {cost}");

    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    step(&mut fit, action.clone()).unwrap();
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit.engine.event_history, pilot.engine.event_history);

    let mut crossed = origin.clone();
    start_at(&mut crossed, STEP_BOUND_V1 + 1 - cost);
    step(&mut crossed, action).unwrap();
    assert_halt(&crossed, source);
    assert_eq!(crossed.engine.event_history, fit.engine.event_history);
    assert_eq!(advance_until_decision(&mut crossed), halt(source));
}

#[test]
fn resolved_bolt_owns_its_trigger_checkpoint() {
    let mut state = world();
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Player(P1))).unwrap();
    pass_until(&mut state, |state, decision| {
        matches!(decision, Decision::CastSpellOrPass { .. })
            && state.engine.priority_passes.contains(&true)
            && state.stack.last().is_some_and(|item| item.source == bolt)
    });
    step(&mut state, Action::Pass).unwrap();
    assert_checkpoint_after_departure(&state, bolt);
}

#[test]
fn resumed_brainstorm_owns_its_trigger_checkpoint() {
    let mut state = world();
    let brainstorm = put(&mut state, P0, "Brainstorm", Zone::Hand);
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(brainstorm)).unwrap();
    let first = pass_until(
        &mut state,
        |_, decision| matches!(decision, Decision::ChooseEffectTargets { source, .. } if *source == brainstorm),
    );
    let second = {
        let Decision::ChooseEffectTargets { legal_targets, .. } = first else {
            unreachable!()
        };
        step(&mut state, Action::ChooseEffectTarget(legal_targets[0])).unwrap();
        advance_until_decision(&mut state)
    };
    let Decision::ChooseEffectTargets {
        source,
        legal_targets,
        ..
    } = second
    else {
        panic!("Brainstorm must offer its second put-back");
    };
    assert_eq!(source, brainstorm);
    step(&mut state, Action::ChooseEffectTarget(legal_targets[0])).unwrap();
    assert!(state.engine.pending_effect.is_some());
    assert_checkpoint_after_departure(&state, brainstorm);
}

#[test]
fn declined_chain_lightning_owns_its_trigger_checkpoint() {
    let mut state = world();
    let chain = put(&mut state, P0, "Chain Lightning", Zone::Hand);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    state.players[1].mana_pool[ManaColor::R.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(chain)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Player(P1))).unwrap();
    let offered = pass_until(
        &mut state,
        |_, decision| matches!(decision, Decision::ChooseSpellCopyPayment { spell, .. } if *spell == chain),
    );
    assert_eq!(
        offered,
        Decision::ChooseSpellCopyPayment {
            player: P1,
            spell: chain
        }
    );
    assert_answer_checkpoint(&state, Action::ChooseSpellCopyPayment(false), chain);
}

#[test]
fn liliana_discard_answer_owns_its_trigger_checkpoint() {
    let mut state = world();
    let liliana = put(&mut state, P0, "Liliana of the Veil", Zone::Hand);
    let card = put(&mut state, P0, "Island", Zone::Hand);
    put(&mut state, P0, "Forest", Zone::Hand);
    let opponents_card = put(&mut state, P1, "Island", Zone::Hand);
    put(&mut state, P1, "Forest", Zone::Hand);
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 2;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(liliana)).unwrap();
    pass_until(&mut state, |_, decision| {
        matches!(decision, Decision::CastSpellOrPass { activatable_abilities, .. }
            if activatable_abilities.contains(&(liliana, 0)))
    });
    step(&mut state, Action::ActivateAbility(liliana, 0)).unwrap();
    assert!(matches!(
        pass_until(&mut state, |_, decision| matches!(
            decision,
            Decision::Discard { .. }
        )),
        Decision::Discard { player: P0, .. }
    ));

    let action = if cfg!(feature = "standard-magezero-fixtures") {
        step(&mut state, Action::Discard(vec![card])).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::Discard { player: P1, .. }
        ));
        Action::Discard(vec![opponents_card])
    } else {
        Action::Discard(vec![card])
    };
    assert_answer_checkpoint(&state, action, liliana);
}

#[test]
fn miracle_answer_owns_its_trigger_checkpoint() {
    let mut state = world();
    state.turn = 2;
    state.step = Step::Upkeep;
    let fanatic = put(&mut state, P0, "Metamorphosis Fanatic", Zone::Library);
    state.players[0].library.rotate_right(1);
    let offered = pass_until(
        &mut state,
        |_, decision| matches!(decision, Decision::ChooseEffectOption { source, .. } if *source == fanatic),
    );
    assert_eq!(
        offered,
        Decision::ChooseEffectOption {
            player: P0,
            source: fanatic,
            option_count: 2
        }
    );
    assert_answer_checkpoint(&state, Action::ChooseEffectOption(0), fanatic);
}

#[test]
fn turn_draw_miracle_receipts_name_the_drawn_fanatic() {
    use crate::eternal_cards_v1::owned_draws_v1::JournalV1;
    let mut state = world();
    state.turn = 2;
    state.step = Step::Upkeep;
    put(&mut state, P0, "Quantum Riddler", Zone::Battlefield);
    let fanatic = put(&mut state, P0, "Metamorphosis Fanatic", Zone::Library);
    state.players[0].library.rotate_right(1);
    pass_until(&mut state, |state, _| {
        state.engine.priority_passes.contains(&true)
    });
    step(&mut state, Action::Pass).unwrap();

    let ((fit, _), (crossed, stop)) =
        around_receipt(&state, advance_until_decision_in_driver_v1, |event| {
            matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
                if matches!(journal.as_ref(), JournalV1::DrawStepMiracleV1 { remaining: 1, .. }))
        });
    let reveal = Decision::ChooseEffectOption {
        player: P0,
        source: fanatic,
        option_count: 2,
    };
    assert_eq!(stop, halt(fanatic));
    assert_halt(&crossed, fanatic);
    assert!(!crate::eternal_vintage_e7b_v1::dredge::draw_step_pending(
        &crossed
    ));
    assert!(crate::eternal_vintage_e7b_v1::dredge::draw_step_pending(
        &fit
    ));

    assert_eq!(advance_until_decision(&mut state), reveal);
    let ((draw_fits, _), (crossed, _)) = around_receipt(
        &state,
        |state| step(state, Action::ChooseEffectOption(0)).unwrap(),
        |event| {
            matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
                if matches!(journal.as_ref(), JournalV1::DrawStepMiracleResumedV1 { .. }))
        },
    );
    assert_halt(&crossed, fanatic);
    assert_eq!(crossed.players[0].hand, [fanatic]);
    assert_eq!(draw_fits.players[0].hand.len(), 2);
}

#[test]
fn trigger_placement_pass_names_the_waiting_titania() {
    let mut state = world();
    let titania = put(
        &mut state,
        P0,
        "Titania, Protector of Argoth",
        Zone::Battlefield,
    );
    let lumberjack = put(&mut state, P0, "Orcish Lumberjack", Zone::Battlefield);
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Player(P1))).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    step(
        &mut state,
        Action::ActivateManaAbilityWithCostTarget(lumberjack, ManaColor::G, forest),
    )
    .unwrap();
    assert_eq!(state.stack.last().unwrap().source, bolt);
    assert_eq!(state.engine.pending_triggers.len(), 1);
    assert_eq!(state.engine.pending_triggers[0].source, titania);

    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - 2);
    // Placement fits. The next pass has no trigger left to process.
    assert_eq!(
        advance_until_decision_in_driver_v1(&mut fit),
        halt(ObjectId(0))
    );
    assert_halt(&fit, ObjectId(0));
    assert_eq!(fit.stack.last().unwrap().source, titania);
    assert!(fit.engine.pending_triggers.is_empty());

    start_at(&mut state, STEP_BOUND_V1 - 1);
    assert_eq!(
        advance_until_decision_in_driver_v1(&mut state),
        halt(titania)
    );
    assert_halt(&state, titania);
    assert_eq!(state.stack.last().unwrap().source, bolt);
    assert_eq!(state.engine.pending_triggers[0].source, titania);
}

#[test]
fn legend_answer_owns_its_departure_and_trigger_checkpoint() {
    let mut state = world();
    let keep = put(
        &mut state,
        P0,
        "Ragavan, Nimble Pilferer",
        Zone::Battlefield,
    );
    let lose = put(&mut state, P0, "Ragavan, Nimble Pilferer", Zone::Hand);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(lose)).unwrap();
    let offered = pass_until(&mut state, |_, decision| {
        matches!(decision, Decision::ChooseLegendPermanent { .. })
    });
    assert!(
        matches!(offered, Decision::ChooseLegendPermanent { player: P0, candidates }
        if candidates == [keep, lose])
    );
    step(&mut state, Action::ChooseLegendPermanent(keep)).unwrap();

    let ((departure_fits, next_stop), (crossed, stop)) = around_receipt(
        &state,
        advance_until_decision_in_driver_v1,
        |event| {
            matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Battlefield, to: Zone::Graveyard, .. }
                if *object == lose)
        },
    );
    assert_eq!(stop, halt(keep));
    assert_halt(&crossed, keep);
    assert!(crossed.pending_legend_rule_v1.is_some());
    assert_eq!(next_stop, halt(keep));
    assert_halt(&departure_fits, keep);
    assert!(departure_fits.pending_legend_rule_v1.is_none());
}

#[test]
fn combat_declaration_checkpoints_name_the_declared_creatures() {
    let mut state = world();
    state.step = Step::DeclareAttackers;
    let attacker = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let blocker = put(&mut state, P1, "Birds of Paradise", Zone::Battlefield);
    pass_until(&mut state, |_, decision| {
        matches!(decision, Decision::DeclareAttackers { .. })
    });
    let attack = Action::DeclareAttackers(vec![attacker]);
    assert_answer_checkpoint(&state, attack.clone(), attacker);
    step(&mut state, attack).unwrap();

    pass_until(&mut state, |_, decision| {
        matches!(decision, Decision::DeclareBlockers { .. })
    });
    assert_answer_checkpoint(
        &state,
        Action::DeclareBlockers(vec![(blocker, attacker)]),
        blocker,
    );
}

#[test]
fn combat_batch_damage_and_lifelink_use_their_own_sources() {
    let mut state = world();
    state.step = Step::DeclareAttackers;
    let elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let bat = put(&mut state, P0, "Deep-Cavern Bat", Zone::Battlefield);
    pass_until(&mut state, |_, decision| {
        matches!(decision, Decision::DeclareAttackers { .. })
    });
    step(&mut state, Action::DeclareAttackers(vec![elf, bat])).unwrap();
    pass_until(&mut state, |_, decision| {
        matches!(decision, Decision::DeclareBlockers { .. })
    });
    step(&mut state, Action::DeclareBlockers(Vec::new())).unwrap();
    pass_until(&mut state, |state, decision| {
        matches!(decision, Decision::CastSpellOrPass { .. })
            && state.step == Step::DeclareBlockers
            && state.engine.priority_passes.contains(&true)
    });
    step(&mut state, Action::Pass).unwrap();

    let ((damage_fits, _), (crossed, stop)) =
        around_receipt(&state, advance_until_decision_in_driver_v1, |event| {
            matches!(event, CommittedEvent::Damage { source, target: Target::Player(P1), amount: 1 }
                if *source == bat)
        });
    assert_eq!(stop, halt(bat));
    assert_halt(&crossed, bat);
    assert_eq!(crossed.players[0].life, state.players[0].life);
    assert_eq!(damage_fits.players[0].life, state.players[0].life + 1);

    let ((gain_fits, _), (crossed, stop)) = around_receipt(
        &state,
        |state| {
            late_charges_v1::take();
            advance_until_decision_in_driver_v1(state)
        },
        |event| {
            matches!(
                event,
                CommittedEvent::LifeGain {
                    player: P0,
                    amount: 1
                }
            )
        },
    );
    assert_eq!(stop, halt(bat));
    assert_halt(&crossed, bat);
    assert_eq!(crossed.players[0].life, state.players[0].life + 1);
    assert!(late_charges_v1::take().is_empty());
    assert_eq!(gain_fits.players[0].life, crossed.players[0].life);
}

#[test]
fn promoting_an_extra_turn_names_the_queued_time_walk() {
    let mut state = world();
    let walk = put(&mut state, P0, "Time Walk", Zone::Hand);
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(walk)).unwrap();
    pass_until(&mut state, |state, decision| {
        matches!(decision, Decision::CastSpellOrPass { .. })
            && state.stack.last().is_some_and(|item| item.source == walk)
    });
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );
    state.step = Step::End;
    pass_until(&mut state, |state, _| {
        state.engine.priority_passes.contains(&true)
    });
    step(&mut state, Action::Pass).unwrap();

    let ((fit, _), (crossed, stop)) =
        around_receipt(&state, advance_until_decision_in_driver_v1, |event| {
            matches!(event, CommittedEvent::ExtraTurnBeganV1 { .. })
        });
    assert_eq!(stop, halt(walk));
    assert_halt(&crossed, walk);
    assert_eq!(crossed.extra_turn_v1, state.extra_turn_v1);
    assert_eq!(crossed.turn_key_v1(), state.turn_key_v1());
    assert_eq!(fit.turn_key_v1(), state.turn_key_v1() + 1);
    assert!(fit.extra_turn_v1.unwrap().queued.is_empty());
}
