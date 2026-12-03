//! Registered Banishing definition and accepted typed physical copy boundaries.
#![cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
use super::*;
use crate::card_def::card_id_by_name;
use crate::engine::{self, Action, Decision};
use crate::event::{self, ProposedEvent};
use crate::ids::PlayerId;
use crate::state::{GameObject, ObjectStateV4, Step, Target};
#[allow(unused_imports)] // Some deferring sites are feature-gated.
use crate::step_bound_v1::DeferCrossingV1 as _;

fn put(state: &mut GameState, owner: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = card_id_by_name(name).expect("genuine future registration required");
    let object = state.objects.push(GameObject {
        card_def,
        name: name.into(),
        owner,
        controller: owner,
        zone,
        tapped: false,
        summoning_sick: false,
        damage: 0,
        counters: Default::default(),
        attachments: Vec::new(),
        v4: ObjectStateV4::from_card_def(card_def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 0,
    });
    match zone {
        Zone::Hand => state.players[owner.index()].hand.push(object),
        Zone::Battlefield => state.players[owner.index()].battlefield.push(object),
        _ => panic!("physical fixture supports hand/battlefield"),
    }
    object
}

fn ready(actor: PlayerId) -> GameState {
    let forest = card_id_by_name("Forest").unwrap();
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &[forest; 12],
        &[forest; 12],
        |id| CARD_DEFS[id as usize].name.into(),
        11026,
        actor,
    );
    state.step = Step::Main1;
    state
}

fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(!matches!(decision, Decision::Halted { .. }), "{decision:?}");
    decision
}

fn finish_stack(state: &mut GameState) {
    for _ in 0..40 {
        match next(state) {
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                return
            }
            Decision::CastSpellOrPass { .. } => engine::step(state, Action::Pass).unwrap(),
            other => panic!("unexpected boundary {other:?}"),
        }
    }
    panic!("stack did not complete");
}

fn replay(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

#[test]
fn genuine_copied_token_source_self_exile_never_returns_before_sba_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready(actor);
        // Physical entry covers the original printed ETB without inventing
        // a copy spell. Actual printed cast/payment is in the integration suite.
        let original = put(&mut state, actor, "Banishing Light", Zone::Hand);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(original, Zone::Battlefield),
        );
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        assert!(
            state.engine.pending_triggers.is_empty(),
            "no opponent nonland target"
        );
        // Genuine accepted allocator: CreateToken and the exact copiable
        // Banishing definition, with the allocator's physical token flag.
        let token =
            crate::standard_cards_v1::create_token_copy(&mut state, original, actor).unwrap();
        state.players[actor.index()]
            .battlefield
            .retain(|object| *object != token);
        state.players[actor.opponent().index()]
            .battlefield
            .push(token);
        state.objects.get_mut(token).controller = actor.opponent();
        assert!(
            matches!(next(&mut state), Decision::ChooseTargets { player, legal_targets, .. }
            if player == actor && legal_targets.contains(&Target::Object(token)))
        );
        engine::step(&mut state, Action::ChooseTarget(Target::Object(token))).unwrap();
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        let mut restored = replay(&state);
        for branch in [&mut state, &mut restored] {
            finish_stack(branch);
            assert!(!branch
                .players
                .iter()
                .any(|player| player.battlefield.contains(&token)));
            assert!(
                !branch.exile.contains(&token),
                "real SBA ceases the exiled token"
            );
            assert!(!branch.engine.event_history.iter().any(|event| matches!(event,
                CommittedEvent::ZoneChange { object, from: Zone::Exile, to: Zone::Battlefield, .. } if *object == token)));
            assert!(branch.engine.event_history.iter().any(|event| matches!(event,
                CommittedEvent::BanishingLinkExpiredV1 { record, no_return_reason: Some(NoReturnV1::TokenCannotReturn), .. }
                    if record.exiled == token)));
            validate_state(branch).unwrap();
        }
        assert_eq!(
            serde_json::to_vec(&state).unwrap(),
            serde_json::to_vec(&restored).unwrap()
        );
    }
}

#[test]
fn exiled_aura_without_host_stays_exiled_and_its_capture_cannot_be_erased_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready(actor);
        let creature = put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        let aura = put(
            &mut state,
            actor.opponent(),
            "Twinblade Blessing",
            Zone::Battlefield,
        );
        state.attach_object_exact(aura, 0, creature, 0).unwrap();
        let source = put(&mut state, actor, "Banishing Light", Zone::Hand);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(source, Zone::Battlefield),
        );
        assert!(
            matches!(next(&mut state), Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(aura)))
        );
        engine::step(&mut state, Action::ChooseTarget(Target::Object(aura))).unwrap();
        finish_stack(&mut state);
        assert_eq!(state.objects.get(aura).zone, Zone::Exile);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(creature, Zone::Graveyard),
        );
        let mut restored = replay(&state);
        for branch in [&mut state, &mut restored] {
            event::propose_and_commit(branch, ProposedEvent::zone_change(source, Zone::Hand));
            assert_eq!(branch.objects.get(aura).zone, Zone::Exile);
            assert!(branch.exile.contains(&aura));
            assert!(branch.engine.linked_exile_records.is_empty());
            assert!(!branch.engine.event_history.iter().any(|event| matches!(event,
                CommittedEvent::ZoneChange { object, from: Zone::Exile, to: Zone::Battlefield, .. } if *object == aura)));
            validate_state(branch).unwrap();
            let mut forged = replay(branch);
            forged.engine.event_history.retain(|event| {
                !matches!(event, CommittedEvent::BanishingAuraHostsCapturedV1 { .. })
            });
            let before = serde_json::to_vec(&forged).unwrap();
            assert!(engine::step(&mut forged, Action::Pass).is_err());
            assert_eq!(before, serde_json::to_vec(&forged).unwrap());
        }
        assert_eq!(
            serde_json::to_vec(&state).unwrap(),
            serde_json::to_vec(&restored).unwrap()
        );
    }
}

pub(crate) fn linked_aura(actor: PlayerId) -> (GameState, ObjectId, ObjectId, ObjectId) {
    let mut state = ready(actor);
    for player in [actor, actor.opponent()] {
        put(&mut state, player, "Lightning Bolt", Zone::Hand);
        put(&mut state, player, "Mountain", Zone::Battlefield);
    }
    let host = put(
        &mut state,
        actor.opponent(),
        "Llanowar Elves",
        Zone::Battlefield,
    );
    let aura = put(
        &mut state,
        actor.opponent(),
        "Twinblade Blessing",
        Zone::Battlefield,
    );
    state.attach_object_exact(aura, 0, host, 0).unwrap();
    let source = put(&mut state, actor, "Banishing Light", Zone::Hand);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(source, Zone::Battlefield),
    );
    assert!(
        matches!(next(&mut state), Decision::ChooseTargets { legal_targets, .. }
        if legal_targets.contains(&Target::Object(aura)))
    );
    engine::step(&mut state, Action::ChooseTarget(Target::Object(aura))).unwrap();
    finish_stack(&mut state);
    assert_eq!(state.objects.get(aura).zone, Zone::Exile);
    (state, source, aura, host)
}

fn assert_owner_choice(state: &mut GameState, owner: PlayerId, aura: ObjectId, host: ObjectId) {
    assert!(matches!(next(state), Decision::ChooseEffectTargets {
        player, source, selected_count: 0, min_targets: 1, max_targets: 1,
        legal_targets, can_finish: false,
    } if player==owner && source==aura && legal_targets.contains(&Target::Object(host))));
    validate_state(state).unwrap();
}

#[test]
fn actual_source_departure_returns_aura_by_untargeted_owner_choice_with_shroud_and_hexproof() {
    use crate::card_def::Keywords;
    for actor in [PlayerId::P0, PlayerId::P1] {
        for keyword in [Keywords::SHROUD, Keywords::HEXPROOF] {
            let (mut state, source, aura, host) = linked_aura(actor);
            let host_generation = state.objects.get(host).zone_change_count;
            crate::effect::install_temporary_boost(
                &mut state,
                crate::effect::EffectObjectBinding {
                    object: host,
                    expected_zone: Zone::Battlefield,
                    expected_zone_change_count: host_generation,
                },
                0,
                0,
                keyword,
            );
            assert!(engine::has_effective_keyword(&state, host, keyword));
            for chooser in [actor, actor.opponent()] {
                let legal = engine::legal_targets_for_controller(
                    crate::card_def::TargetSpec::Creature,
                    &[],
                    chooser,
                    &state,
                );
                assert_eq!(
                    legal.contains(&Target::Object(host)),
                    keyword == Keywords::HEXPROOF && chooser == actor.opponent()
                );
            }
            if keyword == Keywords::SHROUD {
                let before = serde_json::to_vec(&state).unwrap();
                assert!(crate::rl::observe_v1(&state, actor, 0).is_err());
                assert_eq!(serde_json::to_vec(&state).unwrap(), before);
            }
            let targeted = state
                .engine
                .event_history
                .iter()
                .filter(|event| matches!(event, CommittedEvent::Targeted { .. }))
                .count();
            event::propose_and_commit(&mut state, ProposedEvent::zone_change(source, Zone::Hand));
            assert_owner_choice(&mut state, actor.opponent(), aura, host);
            assert_eq!(state.objects.get(source).zone, Zone::Hand);
            assert_eq!(state.objects.get(aura).zone, Zone::Exile);
            let mut restored = replay(&state);
            for branch in [&mut state, &mut restored] {
                let before = serde_json::to_vec(branch).unwrap();
                assert!(engine::step(branch, Action::Pass).is_err());
                assert_eq!(serde_json::to_vec(branch).unwrap(), before);
                engine::step(branch, Action::ChooseEffectTarget(Target::Object(host))).unwrap();
                assert_eq!(branch.objects.get(aura).zone, Zone::Battlefield);
                assert_eq!(branch.objects.get(aura).controller, actor.opponent());
                assert_eq!(
                    branch.objects.get(aura).v4.attached_to.unwrap().object,
                    host
                );
                assert_eq!(
                    branch
                        .engine
                        .event_history
                        .iter()
                        .filter(|event| matches!(event, CommittedEvent::Targeted { .. }))
                        .count(),
                    targeted
                );
                validate_state(branch).unwrap();
            }
            assert_eq!(
                serde_json::to_vec(&state).unwrap(),
                serde_json::to_vec(&restored).unwrap()
            );
        }
    }
}

#[test]
fn step_bound_linked_host_answer_uses_the_live_budget_after_restore() {
    use crate::step_bound_v1::{steps_since_decision_v1, with_bound_v1};

    let actor = PlayerId::P0;
    let (mut original, source, aura, host) = linked_aura(actor);
    for _ in 0..12 {
        original
            .engine
            .event_history
            .note_step_v1()
            .defer_crossing_v1();
    }
    event::propose_and_commit(
        &mut original,
        ProposedEvent::zone_change(source, Zone::Hand),
    );
    assert_owner_choice(&mut original, actor.opponent(), aura, host);
    assert_eq!(steps_since_decision_v1(&original), 0);

    let action = Action::ChooseEffectTarget(Target::Object(host));
    let mut validated = replay(&original);
    assert!(
        matches!(crate::linked_aura_operation_v1::advance(&mut validated),
        Decision::ChooseEffectTargets { source, .. } if source == aura)
    );
    let validation_steps = steps_since_decision_v1(&validated);
    // In process the issued answer pays its own validation and
    // application. Restored, it is a legacy checkpoint and first pays the
    // driver's reissue of its decision (charged once, before admission).
    let mut measured = original.clone();
    engine::step(&mut measured, action.clone()).unwrap();
    let answer_steps = steps_since_decision_v1(&measured);
    assert!((1..answer_steps).contains(&validation_steps));
    let application_steps = answer_steps - validation_steps;
    let mut reissue = replay(&original);
    engine::advance_until_decision_in_driver_v1(&mut reissue);
    let reissue_steps = steps_since_decision_v1(&reissue);
    assert!(reissue_steps >= 1);
    for restored in [false, true] {
        let at_boundary = if restored {
            replay(&original)
        } else {
            original.clone()
        };
        let steps = answer_steps + if restored { reissue_steps } else { 0 };
        let mut allowed = at_boundary.clone();
        with_bound_v1(steps, || {
            engine::step(&mut allowed, action.clone()).unwrap()
        });
        assert_eq!(allowed, measured);
        assert_eq!(steps_since_decision_v1(&allowed), steps);
        assert_eq!(
            allowed.objects.get(aura).v4.attached_to.unwrap().object,
            host
        );

        // Each phase fits on its own. Together they must halt, whether
        // application crosses or the caller's earlier work fills the budget
        // before validation can finish.
        let bound = validation_steps.max(application_steps);
        for prior_steps in [0, bound - validation_steps + 1] {
            let mut exceeded = at_boundary.clone();
            for _ in 0..prior_steps {
                exceeded
                    .engine
                    .event_history
                    .note_step_v1()
                    .defer_crossing_v1();
            }
            with_bound_v1(bound, || {
                engine::step(&mut exceeded, action.clone()).unwrap();
                if prior_steps != 0 {
                    assert_eq!(exceeded.objects.get(aura).zone, Zone::Exile);
                }
                assert!(matches!(
                    engine::advance_until_decision(&mut exceeded),
                    Decision::Halted {
                        mechanic: engine::UnsupportedMechanic::StepBoundExceeded,
                        ..
                    }
                ));
            });
        }
    }
}

#[test]
fn step_bound_linked_host_rejects_invalid_answers_without_spending_the_interval() {
    use crate::step_bound_v1::{steps_since_decision_v1, STEP_BOUND_V1};

    let actor = PlayerId::P0;
    let (mut original, source, aura, host) = linked_aura(actor);
    event::propose_and_commit(
        &mut original,
        ProposedEvent::zone_change(source, Zone::Hand),
    );
    assert_owner_choice(&mut original, actor.opponent(), aura, host);
    assert_eq!(steps_since_decision_v1(&original), 0);
    let legal = Action::ChooseEffectTarget(Target::Object(host));
    let mut control = original.clone();
    engine::step(&mut control, legal.clone()).unwrap();
    let answer_steps = steps_since_decision_v1(&control);
    assert!((1..STEP_BOUND_V1).contains(&answer_steps));

    let mut reissue = replay(&original);
    engine::advance_until_decision_in_driver_v1(&mut reissue);
    let reissue_steps = steps_since_decision_v1(&reissue);
    assert!((1..answer_steps).contains(&reissue_steps));

    // An offered target, but the captured world no longer matches, and the
    // restore lost the in-process evidence: the reissue's validation
    // refuses the checkpoint, so nothing is admitted. That reissue is the
    // driver's work and is charged once; a repeated answer charges nothing.
    let mut changed = replay(&original);
    changed.players[actor.index()].life += 1;
    let altered = changed.clone();
    assert!(engine::step(&mut changed, legal.clone()).is_err());
    let charged = steps_since_decision_v1(&changed);
    assert!(charged >= 1);
    assert!(changed.engine.halted.is_none());
    assert_eq!(changed, altered);
    assert!(engine::step(&mut changed, legal.clone()).is_err());
    assert_eq!(steps_since_decision_v1(&changed), charged);
    assert_eq!(changed, altered);

    let invalid_answers = [
        Action::Pass,
        Action::FinishEffectSelection,
        Action::ChooseEffectOption(0),
        Action::ChooseEffectTarget(Target::Object(source)),
    ];
    // In process: unissued answers never charge or change anything, at any
    // budget; the issued answer fits exactly or crosses.
    for prior_steps in [
        STEP_BOUND_V1 - answer_steps,
        STEP_BOUND_V1 + 1 - answer_steps,
        STEP_BOUND_V1,
    ] {
        let mut branch = original.clone();
        set_prior_steps(&mut branch, prior_steps);
        let budget = branch.engine.event_history.step_budget_v1();
        for _ in 0..=answer_steps {
            for invalid in invalid_answers.clone() {
                assert!(engine::step(&mut branch, invalid).is_err());
                assert_eq!(branch.engine.event_history.step_budget_v1(), budget);
                assert_eq!(branch, original);
            }
        }
        engine::step(&mut branch, legal.clone()).unwrap();
        if prior_steps + answer_steps == STEP_BOUND_V1 {
            assert_eq!(steps_since_decision_v1(&branch), STEP_BOUND_V1);
            assert_eq!(branch, control);
        } else {
            if prior_steps == STEP_BOUND_V1 {
                assert_eq!(branch.objects.get(aura).zone, Zone::Exile);
            } else {
                assert_eq!(steps_since_decision_v1(&branch), STEP_BOUND_V1 + 1);
            }
            assert_bound_halt(&mut branch);
        }
    }
    // Restored: the first answer, offered or not, pays the reissue; after
    // it, unissued answers charge nothing and the issued one runs as in
    // process. At the bound the reissue itself is the crossing.
    for prior_steps in [
        STEP_BOUND_V1 - reissue_steps - answer_steps,
        STEP_BOUND_V1 + 1 - reissue_steps - answer_steps,
        STEP_BOUND_V1,
    ] {
        let restored = replay(&original);
        let mut branch = restored.clone();
        set_prior_steps(&mut branch, prior_steps);
        if prior_steps == STEP_BOUND_V1 {
            engine::step(&mut branch, Action::Pass).unwrap();
            assert_eq!(steps_since_decision_v1(&branch), STEP_BOUND_V1 + 1);
            assert_eq!(branch.objects.get(aura).zone, Zone::Exile);
            assert_bound_halt(&mut branch);
            continue;
        }
        assert!(engine::step(&mut branch, Action::Pass).is_err());
        let budget = branch.engine.event_history.step_budget_v1();
        assert_eq!(budget.steps, prior_steps + reissue_steps);
        assert_eq!(branch, restored);
        for _ in 0..=answer_steps {
            for invalid in invalid_answers.clone() {
                assert!(engine::step(&mut branch, invalid).is_err());
                assert_eq!(branch.engine.event_history.step_budget_v1(), budget);
                assert_eq!(branch, restored);
            }
        }
        engine::step(&mut branch, legal.clone()).unwrap();
        if prior_steps + reissue_steps + answer_steps == STEP_BOUND_V1 {
            assert_eq!(steps_since_decision_v1(&branch), STEP_BOUND_V1);
            assert_eq!(branch, control);
        } else {
            assert_eq!(steps_since_decision_v1(&branch), STEP_BOUND_V1 + 1);
            assert_bound_halt(&mut branch);
        }
    }
}

#[test]
fn step_bound_unsolicited_host_target_is_refused_before_the_operation_start() {
    use crate::step_bound_v1::{steps_since_decision_v1, STEP_BOUND_V1};

    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut state, source, aura, host) = linked_aura(actor);
        // Ordinary priority with a live exile link and no pending host
        // choice: a fresh Step is the linked operation, whose start append
        // is charged before the native step reads the action.
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        assert!(!crate::linked_aura_operation_v1::has_pending(&state));
        assert_eq!(state.objects.get(aura).zone, Zone::Exile);
        let mut control = state.clone();
        engine::step(&mut control, Action::Pass).unwrap();
        // The start append is the pass's first charge.
        let pass_steps = steps_since_decision_v1(&control);
        assert!((1..STEP_BOUND_V1).contains(&pass_steps));
        assert!(control.engine.halted.is_none());

        for prior_steps in [
            STEP_BOUND_V1 - pass_steps,
            STEP_BOUND_V1 + 1 - pass_steps,
            STEP_BOUND_V1,
        ] {
            let mut at_boundary = state.clone();
            let mut budget = at_boundary.engine.event_history.step_budget_v1();
            budget.steps = prior_steps;
            at_boundary.engine.event_history.set_step_budget_v1(budget);
            let budget = at_boundary.engine.event_history.step_budget_v1();
            for unsolicited in [
                Action::ChooseEffectTarget(Target::Object(host)),
                Action::ChooseEffectTarget(Target::Object(aura)),
                Action::ChooseEffectTarget(Target::Object(source)),
                Action::ChooseEffectOption(0),
                Action::FinishEffectSelection,
            ] {
                let mut branch = at_boundary.clone();
                assert!(engine::step(&mut branch, unsolicited).is_err());
                assert_eq!(branch.engine.event_history.step_budget_v1(), budget);
                assert!(branch.engine.halted.is_none());
                assert_eq!(branch, at_boundary);
            }
            // The legal pass consumes its decision: exactly at the bound it
            // completes, and at the bound its start append is the crossing,
            // settled before the step does any work.
            let mut passed = at_boundary.clone();
            engine::step(&mut passed, Action::Pass).unwrap();
            if prior_steps + pass_steps == STEP_BOUND_V1 {
                assert_eq!(steps_since_decision_v1(&passed), STEP_BOUND_V1);
                assert!(passed.engine.halted.is_none());
                assert_eq!(passed, control);
                continue;
            }
            if prior_steps == STEP_BOUND_V1 || pass_steps == 1 {
                assert_eq!(steps_since_decision_v1(&passed), STEP_BOUND_V1 + 1);
            } else {
                assert!(steps_since_decision_v1(&passed) > STEP_BOUND_V1);
            }
            let source = passed
                .engine
                .event_history
                .step_budget_v1()
                .halt_source
                .expect("crossing records its halt");
            assert_eq!(
                passed.engine.halted,
                Some((engine::UnsupportedMechanic::StepBoundExceeded, source))
            );
            assert_eq!(
                engine::advance_until_decision(&mut passed),
                Decision::Halted {
                    mechanic: engine::UnsupportedMechanic::StepBoundExceeded,
                    source,
                }
            );
        }
    }
}

fn set_prior_steps(state: &mut GameState, steps: u64) {
    let mut budget = state.engine.event_history.step_budget_v1();
    budget.steps = steps;
    state.engine.event_history.set_step_budget_v1(budget);
}

fn assert_bound_halt(state: &mut GameState) {
    let source = state
        .engine
        .event_history
        .step_budget_v1()
        .halt_source
        .expect("crossing records its halt");
    assert_eq!(
        state.engine.halted,
        Some((engine::UnsupportedMechanic::StepBoundExceeded, source))
    );
    assert_eq!(
        engine::advance_until_decision(state),
        Decision::Halted {
            mechanic: engine::UnsupportedMechanic::StepBoundExceeded,
            source,
        }
    );
}

/// F1: native `step` accepts a priority pass while the driver's decision is
/// an attacker declaration. With a live exile link, admission at the bound
/// reads the driver's menu, not native permissiveness: the pass is refused
/// unchanged, and the offered declaration halts at exactly 65,537.
#[test]
fn step_bound_declare_attackers_pass_is_not_admitted_at_the_bound_both_seats() {
    use crate::step_bound_v1::{steps_since_decision_v1, STEP_BOUND_V1};

    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut state, _source, aura, _host) = linked_aura(actor);
        let mut reached = false;
        for _ in 0..24 {
            match next(&mut state) {
                Decision::DeclareAttackers { player, .. } => {
                    assert_eq!(player, actor);
                    reached = true;
                    break;
                }
                Decision::CastSpellOrPass { .. } => engine::step(&mut state, Action::Pass).unwrap(),
                other => panic!("unexpected boundary {other:?}"),
            }
        }
        assert!(reached);
        assert_eq!(state.objects.get(aura).zone, Zone::Exile);
        assert!(!crate::linked_aura_operation_v1::has_pending(&state));
        let declare = Action::DeclareAttackers(Vec::new());
        let mut control = state.clone();
        engine::step(&mut control, declare.clone()).unwrap();
        let declare_steps = steps_since_decision_v1(&control);
        assert!((1..STEP_BOUND_V1).contains(&declare_steps));
        assert!(control.engine.halted.is_none());

        // 65,536 at the end: the declaration completes as below the bound.
        let mut fits = state.clone();
        set_prior_steps(&mut fits, STEP_BOUND_V1 - declare_steps);
        engine::step(&mut fits, declare.clone()).unwrap();
        assert_eq!(steps_since_decision_v1(&fits), STEP_BOUND_V1);
        assert!(fits.engine.halted.is_none());
        assert_eq!(fits, control);

        // 65,536 before the answer: the pass is not on the menu.
        let mut at_bound = state.clone();
        set_prior_steps(&mut at_bound, STEP_BOUND_V1);
        let budget = at_bound.engine.event_history.step_budget_v1();
        let mut passed = at_bound.clone();
        assert!(engine::step(&mut passed, Action::Pass).is_err());
        assert_eq!(passed.engine.event_history.step_budget_v1(), budget);
        assert!(passed.engine.halted.is_none());
        assert_eq!(passed, at_bound);
        // The offered declaration consumes its decision: its first charge
        // is the crossing, exactly 65,537.
        let mut declared = at_bound.clone();
        engine::step(&mut declared, declare.clone()).unwrap();
        assert_eq!(steps_since_decision_v1(&declared), STEP_BOUND_V1 + 1);
        assert_bound_halt(&mut declared);
    }
}

/// R2: a host-capture append that crosses the bound copies no checkpoint
/// world. Every crossing position of a real departure is swept.
#[test]
fn step_bound_host_capture_crossing_copies_no_checkpoint_world_both_seats() {
    use crate::linked_aura_operation_v1::take_bound_work_counts_v1;
    use crate::step_bound_v1::{steps_since_decision_v1, STEP_BOUND_V1};

    for actor in [PlayerId::P0, PlayerId::P1] {
        let (state, source, aura, host) = linked_aura(actor);
        let departure = ProposedEvent::zone_change(source, Zone::Hand);
        let mut control = state.clone();
        take_bound_work_counts_v1();
        event::propose_and_commit(&mut control, departure.clone());
        let counts = take_bound_work_counts_v1();
        assert_eq!((counts.snapshots, counts.crossed_snapshots), (1, 0));
        let departure_steps = steps_since_decision_v1(&control);
        assert!((1..STEP_BOUND_V1).contains(&departure_steps));
        assert_owner_choice(&mut control.clone(), actor.opponent(), aura, host);
        let captured =
            |state: &GameState| {
                state.engine.event_history.iter().any(|event| {
                    matches!(event, CommittedEvent::BanishingAuraHostsCapturedV1 { .. })
                })
            };
        // From the full budget down: the first branch whose history holds
        // the capture is the one whose capture append is the crossing.
        let mut crossed_at_capture = false;
        for prior_steps in (STEP_BOUND_V1 - departure_steps..=STEP_BOUND_V1).rev() {
            let mut branch = state.clone();
            set_prior_steps(&mut branch, prior_steps);
            event::propose_and_commit(&mut branch, departure.clone());
            let counts = take_bound_work_counts_v1();
            if prior_steps + departure_steps == STEP_BOUND_V1 {
                assert_eq!((counts.snapshots, counts.crossed_snapshots), (1, 0));
                assert_eq!(steps_since_decision_v1(&branch), STEP_BOUND_V1);
                assert_eq!(branch, control);
                continue;
            }
            assert_eq!(
                counts.crossed_snapshots, 0,
                "prior {prior_steps}: a crossed world was copied for a checkpoint"
            );
            if !crossed_at_capture && captured(&branch) {
                crossed_at_capture = true;
                assert_eq!(counts.snapshots, 0);
            }
            assert!(!crate::linked_aura_operation_v1::has_pending(&branch));
            assert_bound_halt(&mut branch);
        }
        assert!(crossed_at_capture, "the sweep reaches the capture append");
    }
}

/// R1: a sacrifice logged before its batch can carry the interval past the
/// bound into the linked replay of that batch. The replay's entry guard runs
/// before any validation, hash, copy or stage.
#[test]
fn step_bound_sacrifice_crossing_stages_no_linked_replay_both_seats() {
    use crate::linked_aura_operation_v1::take_bound_work_counts_v1;
    use crate::step_bound_v1::{steps_since_decision_v1, STEP_BOUND_V1};

    for actor in [PlayerId::P0, PlayerId::P1] {
        let (state, source, aura, _host) = linked_aura(actor);
        let mut state = state;
        let victim = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let batch = vec![ProposedEvent::zone_change(victim, Zone::Graveyard)];
        let mut control = state.clone();
        take_bound_work_counts_v1();
        event::propose_and_commit_sacrifice_batch(&mut control, victim, batch.clone());
        let counts = take_bound_work_counts_v1();
        assert_eq!((counts.entry_crossings, counts.crossed_stages), (0, 0));
        assert!(
            counts.stages >= 1,
            "the sacrifice batch reaches the linked replay"
        );
        assert_eq!(control.objects.get(victim).zone, Zone::Graveyard);
        assert_eq!(control.objects.get(aura).zone, Zone::Exile);
        let batch_steps = steps_since_decision_v1(&control);
        assert!((2..STEP_BOUND_V1).contains(&batch_steps));

        let mut fits = state.clone();
        set_prior_steps(&mut fits, STEP_BOUND_V1 - batch_steps);
        event::propose_and_commit_sacrifice_batch(&mut fits, victim, batch.clone());
        take_bound_work_counts_v1();
        assert_eq!(steps_since_decision_v1(&fits), STEP_BOUND_V1);
        assert_eq!(fits, control);

        // The sacrifice append is the crossing (65,537).
        let mut crossed = state.clone();
        set_prior_steps(&mut crossed, STEP_BOUND_V1);
        event::propose_and_commit_sacrifice_batch(&mut crossed, victim, batch.clone());
        let counts = take_bound_work_counts_v1();
        assert_eq!(
            counts.crossed_stages, 0,
            "a crossed interval staged a replay"
        );
        assert_eq!(counts, Default::default());
        assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
        assert!(matches!(
            crossed.engine.event_history.iter().last(),
            Some(CommittedEvent::Sacrificed { .. })
        ));
        assert_eq!(crossed.objects.get(victim).zone, Zone::Battlefield);
        assert_bound_halt(&mut crossed);

        // The first charge inside a linked batch leaves its staged runner in place.
        let mut inside = state.clone();
        let mut ctx = crate::effect::ExecCtx::no_targets(source, actor);
        ctx.stack_item_id = Some(crate::ids::StackItemId(1));
        crate::eternal_premodern_p3d_v1::enter_resolution(&mut inside, &ctx);
        set_prior_steps(&mut inside, STEP_BOUND_V1);
        assert!(event::try_propose_and_commit_batch(&mut inside, batch.clone()).is_err());
        assert!(matches!(
            inside.engine.event_history.iter().last(),
            Some(CommittedEvent::BanishingAuraOperationStartedV1 { .. })
        ));
        assert!(crate::linked_aura_operation_v1::locally_owned(&inside));
        assert_eq!(
            inside.engine.event_history.step_budget_v1().halt_source,
            Some(source)
        );
        assert_bound_halt(&mut inside);
        take_bound_work_counts_v1();

        // A crossing at entry returns to the batch caller before staging.
        let mut enclosed = state.clone();
        set_prior_steps(&mut enclosed, STEP_BOUND_V1 + 1);
        let crossed =
            event::try_propose_and_commit_batch(&mut enclosed, batch.clone()).unwrap_err();
        assert_eq!(take_bound_work_counts_v1(), Default::default());
        assert_eq!(enclosed.objects.get(victim).zone, Zone::Battlefield);
        crossed.settle(&mut enclosed);
        assert_bound_halt(&mut enclosed);
    }
}

#[test]
fn real_broken_wings_resolution_is_owned_until_attachment_and_departure_then_restores_exactly() {
    use crate::mana::ManaColor;
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut state, source, aura, host) = linked_aura(actor);
        let spell = put(&mut state, actor, "Broken Wings", Zone::Hand);
        state.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = 3;
        for _ in 0..4 {
            if matches!(next(&mut state),Decision::CastSpellOrPass {player,..} if player==actor) {
                break;
            }
            engine::step(&mut state, Action::Pass).unwrap();
        }
        engine::step(&mut state, Action::CastSpell(spell)).unwrap();
        assert!(
            matches!(next(&mut state),Decision::ChooseTargets {legal_targets,..}
            if legal_targets.contains(&Target::Object(source)))
        );
        engine::step(&mut state, Action::ChooseTarget(Target::Object(source))).unwrap();
        for _ in 0..8 {
            match next(&mut state) {
                Decision::ChooseEffectTargets {
                    source: visible, ..
                } if visible == aura => break,
                Decision::CastSpellOrPass { .. } => engine::step(&mut state, Action::Pass).unwrap(),
                other => panic!("{other:?}"),
            }
        }
        assert_owner_choice(&mut state, actor.opponent(), aura, host);
        assert_eq!(state.objects.get(source).zone, Zone::Graveyard);
        assert_eq!(state.objects.get(spell).zone, Zone::Stack);
        assert!(
            state.stack.iter().any(|item| item.source == spell),
            "genuine resolving spell remains visible"
        );
        assert!(!state
            .engine
            .event_history
            .iter()
            .any(|event| matches!(event,
            CommittedEvent::ZoneChange {object,from:Zone::Stack,..} if *object==spell)));
        let mut restored = replay(&state);
        for branch in [&mut state, &mut restored] {
            engine::step(branch, Action::ChooseEffectTarget(Target::Object(host))).unwrap();
            assert_eq!(branch.objects.get(aura).zone, Zone::Battlefield);
            assert_eq!(
                branch.objects.get(aura).v4.attached_to.unwrap().object,
                host
            );
            assert_eq!(branch.objects.get(spell).zone, Zone::Graveyard);
            assert_eq!(branch.engine.event_history.iter().filter(|event|matches!(event,
                CommittedEvent::ZoneChange {object,from:Zone::Stack,to:Zone::Graveyard,..} if *object==spell)).count(),1);
            validate_state(branch).unwrap();
        }
        assert_eq!(
            serde_json::to_vec(&state).unwrap(),
            serde_json::to_vec(&restored).unwrap()
        );
    }
}

#[test]
fn restored_owner_checkpoint_erasure_coherent_menu_and_operation_rewrites_refuse_readonly() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut state, source, aura, host) = linked_aura(actor);
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(source, Zone::Hand));
        assert_owner_choice(&mut state, actor.opponent(), aura, host);
        for mode in 0..7 {
            let mut bad = replay(&state);
            match mode {
                0 => bad.engine.linked_aura_operation_v1 = Default::default(),
                1 => {
                    bad.engine.linked_aura_operation_v1 = Default::default();
                    bad.engine.event_history.retain(|event| {
                        !matches!(event, CommittedEvent::BanishingAuraHostsCapturedV1 { .. })
                    });
                }
                2 => {
                    bad.engine
                        .linked_aura_operation_v1
                        .pending
                        .as_mut()
                        .unwrap()
                        .choice
                        .owner = actor
                }
                3 => {
                    bad.engine
                        .linked_aura_operation_v1
                        .pending
                        .as_mut()
                        .unwrap()
                        .operation =
                        crate::linked_aura_operation_v1::OperationV1::Step(Action::Pass)
                }
                4 => bad.objects.get_mut(host).zone_change_count += 1,
                5 => {
                    bad.engine
                        .linked_aura_operation_v1
                        .pending
                        .as_mut()
                        .unwrap()
                        .operation = crate::linked_aura_operation_v1::OperationV1::Commit(
                        ProposedEvent::zone_change(source, Zone::Hand),
                    )
                }
                _ => {
                    bad.engine
                        .linked_aura_operation_v1
                        .pending
                        .as_mut()
                        .unwrap()
                        .original
                        .players[actor.index()]
                    .mana_pool = [3; 6];
                    bad.players[actor.index()].mana_pool = [3; 6];
                }
            }
            let before = serde_json::to_vec(&bad).unwrap();
            assert!(
                engine::step(&mut bad, Action::ChooseEffectTarget(Target::Object(host))).is_err()
            );
            assert_eq!(before, serde_json::to_vec(&bad).unwrap());
        }
    }
}

#[test]
fn accepted_physical_sequence_stops_before_draw_and_shuffle_and_replays_rng_once() {
    use crate::effect::{EffectOp, ExecCtx, ObjectRef, PlayerRef};
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut state, source, aura, host) = linked_aura(actor);
        let hand_before = state.players[actor.index()].hand.len();
        let library_before = state.players[actor.index()].library.clone();
        // Accepted physical opcode boundary, not a fabricated printed spell.
        let op = EffectOp::Sequence(vec![
            EffectOp::MoveObject {
                object: ObjectRef::ThisSource,
                to_zone: Zone::Hand,
            },
            EffectOp::DrawCards {
                player: PlayerRef::Controller,
                count: 1,
            },
            EffectOp::LookTopTakeCreaturesManaValueAtMostThenShuffle {
                count: 0,
                max_taken: 0,
                max_mana_value: 0,
            },
        ]);
        crate::effect::execute(&op, &ExecCtx::no_targets(source, actor), &mut state);
        assert_owner_choice(&mut state, actor.opponent(), aura, host);
        assert_eq!(
            state.players[actor.index()].hand.len(),
            hand_before + 1,
            "only the departed source moved"
        );
        assert_eq!(
            state.players[actor.index()].library,
            library_before,
            "tail has not drawn/shuffled"
        );
        let mut restored = replay(&state);
        for branch in [&mut state, &mut restored] {
            engine::step(branch, Action::ChooseEffectTarget(Target::Object(host))).unwrap();
            assert_eq!(branch.players[actor.index()].hand.len(), hand_before + 2);
            assert_eq!(
                branch.players[actor.index()].library.len(),
                library_before.len() - 1
            );
            assert_eq!(
                branch.objects.get(aura).v4.attached_to.unwrap().object,
                host
            );
            validate_state(branch).unwrap();
        }
        assert_eq!(
            serde_json::to_vec(&state).unwrap(),
            serde_json::to_vec(&restored).unwrap()
        );
    }
}

#[test]
fn simultaneous_departures_complete_before_returns_and_keep_prior_owner_answers_on_restore() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut state, first_source, first_aura, host) = linked_aura(actor);
        let second_aura = put(
            &mut state,
            actor.opponent(),
            "Twinblade Blessing",
            Zone::Battlefield,
        );
        state
            .attach_object_exact(
                second_aura,
                0,
                host,
                state.objects.get(host).zone_change_count,
            )
            .unwrap();
        let second_source = put(&mut state, actor, "Banishing Light", Zone::Hand);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(second_source, Zone::Battlefield),
        );
        assert!(
            matches!(next(&mut state),Decision::ChooseTargets {legal_targets,..}
            if legal_targets.contains(&Target::Object(second_aura)))
        );
        engine::step(
            &mut state,
            Action::ChooseTarget(Target::Object(second_aura)),
        )
        .unwrap();
        finish_stack(&mut state);
        event::propose_and_commit_batch(
            &mut state,
            vec![
                ProposedEvent::zone_change(first_source, Zone::Hand),
                ProposedEvent::zone_change(second_source, Zone::Hand),
            ],
        );
        assert_owner_choice(&mut state, actor.opponent(), first_aura, host);
        assert_eq!(state.objects.get(first_source).zone, Zone::Hand);
        assert_eq!(
            state.objects.get(second_source).zone,
            Zone::Hand,
            "entire simultaneous departure preceded return choice"
        );
        engine::step(&mut state, Action::ChooseEffectTarget(Target::Object(host))).unwrap();
        assert_owner_choice(&mut state, actor.opponent(), second_aura, host);
        assert_eq!(state.objects.get(first_aura).zone, Zone::Exile);
        assert_eq!(
            state
                .engine
                .event_history
                .iter()
                .filter(|event| matches!(
                    event,
                    CommittedEvent::BanishingAuraHostsCapturedV1 { .. }
                ))
                .count(),
            2
        );
        assert!(!state
            .engine
            .event_history
            .iter()
            .any(|event| matches!(event, CommittedEvent::BanishingAuraHostChosenV1 { .. })));
        assert_eq!(state.objects.get(second_aura).zone, Zone::Exile);
        assert_eq!(
            state
                .engine
                .linked_aura_operation_v1
                .pending
                .as_ref()
                .unwrap()
                .answers
                .len(),
            1
        );
        let mut restored = replay(&state);
        for branch in [&mut state, &mut restored] {
            engine::step(branch, Action::ChooseEffectTarget(Target::Object(host))).unwrap();
            for aura in [first_aura, second_aura] {
                assert_eq!(branch.objects.get(aura).zone, Zone::Battlefield);
                assert_eq!(
                    branch.objects.get(aura).v4.attached_to.unwrap().object,
                    host
                );
                assert_eq!(branch.engine.event_history.iter().filter(|event|matches!(event,
                    CommittedEvent::ZoneChange {object,from:Zone::Exile,to:Zone::Battlefield,..} if *object==aura)).count(),1);
            }
            validate_state(branch).unwrap();
        }
        assert_eq!(
            serde_json::to_vec(&state).unwrap(),
            serde_json::to_vec(&restored).unwrap()
        );
    }
}

#[test]
fn real_registered_activation_cost_pauses_before_publication_at_physical_copy_boundary() {
    use crate::mana::ManaColor;
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut state, source, aura, host) = linked_aura(actor);
        let heartfire = card_id_by_name("Heartfire Immolator").expect("actual admitted operand");
        let generation = state.objects.get(source).zone_change_count;
        let original = state.objects.get(source).card_def;
        // Accepted typed Aegis copy substrate with registered physical
        // stand-ins. This does not claim Longbow has a printed copy ability.
        let attachment = put(&mut state, actor, "Viridian Longbow", Zone::Battlefield);
        let donor = put(&mut state, actor, "Heartfire Immolator", Zone::Hand);
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(donor, Zone::Exile));
        let host_link = crate::state::ObjectLinkV4 {
            object: source,
            zone_change_count: generation,
        };
        state
            .attach_object_exact(attachment, 0, source, generation)
            .unwrap();
        let attachment_source = crate::state::AbilitySourceContractV4::capture(&state, attachment);
        state.objects.get_mut(donor).v4.exiled_by = Some(crate::state::ObjectLinkV4 {
            object: attachment,
            zone_change_count: attachment_source.zone_change_count,
        });
        let mut copy_ctx = crate::effect::ExecCtx::no_targets(attachment, actor);
        copy_ctx.ability_source_contract = Some(attachment_source);
        let timestamp = state.objects.get(attachment).v4.layer_timestamp.unwrap();
        let binding = crate::effect::EffectObjectBinding {
            object: donor,
            expected_zone: Zone::Exile,
            expected_zone_change_count: state.objects.get(donor).zone_change_count,
        };
        assert!(crate::standard_cards_v1::aegis_copy_candidates(
            &state, &copy_ctx, host_link, timestamp
        )
        .contains(&binding));
        crate::standard_cards_v1::apply_aegis_copy(
            &mut state, &copy_ctx, host_link, timestamp, binding,
        );
        assert_eq!(state.objects.get(source).card_def, heartfire);
        assert!(crate::standard_cards_v1::had_card_def(
            &state, source, generation, original
        ));
        assert!(crate::standard_cards_v1::had_card_def(
            &state, source, generation, heartfire
        ));
        state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        for _ in 0..4 {
            if matches!(next(&mut state),Decision::CastSpellOrPass {player,..} if player==actor) {
                break;
            }
            engine::step(&mut state, Action::Pass).unwrap();
        }
        engine::step(&mut state, Action::ActivateAbility(source, 0)).unwrap();
        assert!(
            matches!(next(&mut state),Decision::ChooseTargets {legal_targets,..}
            if legal_targets.contains(&Target::Object(host)))
        );
        engine::step(&mut state, Action::ChooseTarget(Target::Object(host))).unwrap();
        assert_owner_choice(&mut state, actor.opponent(), aura, host);
        assert_eq!(state.objects.get(source).zone, Zone::Graveyard);
        assert_eq!(
            state.players[actor.index()].mana_pool[ManaColor::R.pool_index()],
            0
        );
        assert!(
            !state.stack.iter().any(|item| item.source == source),
            "cost owner has not published activation"
        );
        let mut restored = replay(&state);
        for branch in [&mut state, &mut restored] {
            engine::step(branch, Action::ChooseEffectTarget(Target::Object(host))).unwrap();
            assert_eq!(branch.objects.get(aura).zone, Zone::Battlefield);
            assert_eq!(
                branch.players[actor.index()].mana_pool[ManaColor::R.pool_index()],
                0
            );
            let activated = branch
                .stack
                .iter()
                .find(|item| item.source == source)
                .expect("original paid activation publishes after return");
            assert_eq!(activated.targets, [Target::Object(host)]);
            assert_eq!(activated.controller, actor);
            validate_state(branch).unwrap();
        }
        assert_eq!(
            serde_json::to_vec(&state).unwrap(),
            serde_json::to_vec(&restored).unwrap()
        );
    }
}

#[test]
fn simultaneous_creature_and_aura_returns_use_only_pre_entry_hosts_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for alternate_host in [false, true] {
            let (mut state, aura_source, aura, returning_creature) = linked_aura(actor);
            let creature_source = put(&mut state, actor, "Banishing Light", Zone::Hand);
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(creature_source, Zone::Battlefield),
            );
            assert!(
                matches!(next(&mut state), Decision::ChooseTargets {legal_targets,..}
                if legal_targets.contains(&Target::Object(returning_creature)))
            );
            engine::step(
                &mut state,
                Action::ChooseTarget(Target::Object(returning_creature)),
            )
            .unwrap();
            finish_stack(&mut state);
            assert_eq!(state.objects.get(returning_creature).zone, Zone::Exile);
            let host =
                alternate_host.then(|| put(&mut state, actor, "Llanowar Elves", Zone::Battlefield));
            // Creature source first deliberately reproduces the prior leak.
            event::propose_and_commit_batch(
                &mut state,
                vec![
                    ProposedEvent::zone_change(creature_source, Zone::Hand),
                    ProposedEvent::zone_change(aura_source, Zone::Hand),
                ],
            );
            if let Some(host) = host {
                assert_owner_choice(&mut state, actor.opponent(), aura, host);
                assert_eq!(state.objects.get(returning_creature).zone, Zone::Exile);
                let Decision::ChooseEffectTargets { legal_targets, .. } = next(&mut state) else {
                    panic!("owner choice absent")
                };
                assert!(
                    !legal_targets.contains(&Target::Object(returning_creature)),
                    "a creature entering simultaneously cannot be an Aura host"
                );
                let mut restored = replay(&state);
                for branch in [&mut state, &mut restored] {
                    engine::step(branch, Action::ChooseEffectTarget(Target::Object(host))).unwrap();
                    assert_eq!(
                        branch.objects.get(returning_creature).zone,
                        Zone::Battlefield
                    );
                    assert_eq!(branch.objects.get(aura).zone, Zone::Battlefield);
                    assert_eq!(
                        branch.objects.get(aura).v4.attached_to.unwrap().object,
                        host
                    );
                    validate_state(branch).unwrap();
                }
                assert_eq!(
                    serde_json::to_vec(&state).unwrap(),
                    serde_json::to_vec(&restored).unwrap()
                );
            } else {
                assert!(!crate::linked_aura_operation_v1::has_pending(&state));
                assert_eq!(
                    state.objects.get(returning_creature).zone,
                    Zone::Battlefield
                );
                assert_eq!(
                    state.objects.get(aura).zone,
                    Zone::Exile,
                    "the returned creature does not rescue an Aura with no pre-entry host"
                );
                assert!(state
                    .engine
                    .event_history
                    .iter()
                    .any(|event| matches!(event,
                    CommittedEvent::BanishingAuraHostsCapturedV1 {choice}
                        if choice.aura.object == aura && choice.original_candidates.is_empty())));
                validate_state(&replay(&state)).unwrap();
            }
        }
    }
}

#[test]
fn simultaneous_opposite_owner_choices_follow_apnap_before_any_entry_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for reverse in [false, true] {
            let (mut state, opponent_aura_source, opponent_aura, host) = linked_aura(actor);
            let active_aura = put(&mut state, actor, "Twinblade Blessing", Zone::Battlefield);
            state
                .attach_object_exact(
                    active_aura,
                    0,
                    host,
                    state.objects.get(host).zone_change_count,
                )
                .unwrap();
            let active_aura_source =
                put(&mut state, actor.opponent(), "Banishing Light", Zone::Hand);
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(active_aura_source, Zone::Battlefield),
            );
            assert!(
                matches!(next(&mut state), Decision::ChooseTargets {player,legal_targets,..}
                if player == actor.opponent() && legal_targets.contains(&Target::Object(active_aura)))
            );
            engine::step(
                &mut state,
                Action::ChooseTarget(Target::Object(active_aura)),
            )
            .unwrap();
            finish_stack(&mut state);
            assert_eq!(state.active_player, actor);
            let mut events = vec![
                ProposedEvent::zone_change(opponent_aura_source, Zone::Hand),
                ProposedEvent::zone_change(active_aura_source, Zone::Hand),
            ];
            if reverse {
                events.reverse();
            }
            event::propose_and_commit_batch(&mut state, events);
            assert_owner_choice(&mut state, actor, active_aura, host);
            assert_eq!(state.objects.get(active_aura).zone, Zone::Exile);
            assert_eq!(state.objects.get(opponent_aura).zone, Zone::Exile);
            engine::step(&mut state, Action::ChooseEffectTarget(Target::Object(host))).unwrap();
            assert_owner_choice(&mut state, actor.opponent(), opponent_aura, host);
            assert_eq!(state.objects.get(active_aura).zone, Zone::Exile);
            assert_eq!(state.objects.get(opponent_aura).zone, Zone::Exile);
            let mut restored = replay(&state);
            for branch in [&mut state, &mut restored] {
                engine::step(branch, Action::ChooseEffectTarget(Target::Object(host))).unwrap();
                for aura in [active_aura, opponent_aura] {
                    assert_eq!(branch.objects.get(aura).zone, Zone::Battlefield);
                    assert_eq!(
                        branch.objects.get(aura).v4.attached_to.unwrap().object,
                        host
                    );
                }
                validate_state(branch).unwrap();
            }
            assert_eq!(
                serde_json::to_vec(&state).unwrap(),
                serde_json::to_vec(&restored).unwrap()
            );
        }
    }
}

#[test]
fn actual_aura_choice_public_human_owner_restore_retry_and_forgery_both_seats() {
    use crate::human_bo3_v1::*;
    use crate::rl_session::{FastActorResponseV1, FastActorSessionV1};
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut state, source, aura, host) = linked_aura(actor);
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(source, Zone::Hand));
        let owner = actor.opponent();
        let backend = FastActorSessionV1::from_banishing_v26_fixture_state(state);
        let mut session = HumanBanishingSessionV26::from_session(backend).unwrap();
        let FastActorResponseV1::Decision(expected) = session.current_response() else {
            panic!("actual owner choice")
        };
        let mut projector = HumanBanishingProjectorV26::new(owner.into());
        let prompt = projector.project_current(&session, expected).unwrap();
        let choice = prompt.state.extensions.attachment_choice.as_ref().unwrap();
        assert_eq!(choice.owner, owner.into());
        assert!(choice.untargeted && choice.mandatory);
        let public = session.public_observation(expected).unwrap();
        assert_eq!(
            public.attachment_choice.as_ref().unwrap().aura.arena_id,
            aura.0
        );
        assert!(public
            .attachment_choice
            .as_ref()
            .unwrap()
            .legal_hosts
            .iter()
            .any(|row| row.arena_id == host.0));
        let value = serde_json::to_value(&prompt).unwrap();
        let text = serde_json::to_string(&value).unwrap();
        for forbidden in [
            "arena_id",
            "card_db_id",
            "event_history",
            "original_sha256",
            "capture_history_index",
            "engine_indexes",
        ] {
            assert!(!text.contains(forbidden), "private field {forbidden}");
        }
        let snapshot = session.snapshot_v26();
        let input = HumanActionRequestV1 {
            prompt_seq: prompt.prompt_seq,
            action_index: prompt
                .actions
                .iter()
                .find(|row| row.label.starts_with("Attach returning Twinblade Blessing"))
                .unwrap()
                .action_index,
        };
        let receipt = projector.submit(&mut session, input.clone()).unwrap();
        assert_eq!(
            projector.submit(&mut session, input.clone()).unwrap(),
            receipt
        );
        let after = session
            .public_observation(match session.current_response() {
                FastActorResponseV1::Decision(d) => d,
                _ => panic!("post-return priority"),
            })
            .unwrap();
        assert!(after.links.iter().all(|row| row.expired));
        session.restore_v26(&snapshot).unwrap();
        assert_eq!(
            projector.submit(&mut session, input),
            Err(HumanDecisionErrorV1::StaleDecision)
        );
        let FastActorResponseV1::Decision(refreshed) = session.current_response() else {
            panic!("restored owner")
        };
        let fresh = projector.project_current(&session, refreshed).unwrap();
        assert!(fresh.prompt_seq > prompt.prompt_seq);
        assert_eq!(fresh.state, prompt.state);
        assert_eq!(fresh.actions, prompt.actions);
        let mut forged = public.clone();
        forged.attachment_choice.as_mut().unwrap().owner = actor.into();
        assert!(forged.validate_artifact().is_err());
    }
}

#[test]
fn later_apnap_owner_sees_confirmed_answer_before_entry_and_restores_it_both_seats() {
    use crate::human_bo3_v1::*;
    use crate::rl_session::{FastActorResponseV1, FastActorSessionV1};
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut state, opponent_source, opponent_aura, host) = linked_aura(actor);
        let active_aura = put(&mut state, actor, "Twinblade Blessing", Zone::Battlefield);
        state
            .attach_object_exact(
                active_aura,
                0,
                host,
                state.objects.get(host).zone_change_count,
            )
            .unwrap();
        let active_source = put(&mut state, actor.opponent(), "Banishing Light", Zone::Hand);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(active_source, Zone::Battlefield),
        );
        assert!(matches!(next(&mut state), Decision::ChooseTargets { .. }));
        engine::step(
            &mut state,
            Action::ChooseTarget(Target::Object(active_aura)),
        )
        .unwrap();
        finish_stack(&mut state);
        event::propose_and_commit_batch(
            &mut state,
            vec![
                ProposedEvent::zone_change(opponent_source, Zone::Hand),
                ProposedEvent::zone_change(active_source, Zone::Hand),
            ],
        );
        let backend = FastActorSessionV1::from_banishing_v26_fixture_state(state);
        let mut session = HumanBanishingSessionV26::from_session(backend).unwrap();
        let mut active = HumanBanishingProjectorV26::new(actor.into());
        let FastActorResponseV1::Decision(first) = session.current_response() else {
            panic!("first owner")
        };
        let first_prompt = active.project_current(&session, first).unwrap();
        active
            .submit(
                &mut session,
                HumanActionRequestV1 {
                    prompt_seq: first_prompt.prompt_seq,
                    action_index: first_prompt.actions[0].action_index,
                },
            )
            .unwrap();
        let FastActorResponseV1::Decision(second) = session.current_response() else {
            panic!("second owner")
        };
        assert_eq!(second.acting_player, actor.opponent().into());
        let mut opponent = HumanBanishingProjectorV26::new(actor.opponent().into());
        let second_prompt = opponent.project_current(&session, second).unwrap();
        assert_eq!(
            second_prompt.state.extensions.confirmed_attachments.len(),
            1
        );
        let prior = &second_prompt.state.extensions.confirmed_attachments[0];
        assert_eq!(prior.owner, actor.into());
        assert!(prior.current_chosen_host.is_some());
        let public = session.public_observation(second).unwrap();
        assert_eq!(public.confirmed_attachments[0].aura.arena_id, active_aura.0);
        assert_eq!(
            public.attachment_choice.as_ref().unwrap().aura.arena_id,
            opponent_aura.0
        );
        assert_eq!(public.confirmed_attachments[0].aura.zone, Zone::Exile);
        let snapshot = session.snapshot_v26();
        session.restore_v26(&snapshot).unwrap();
        let FastActorResponseV1::Decision(restored) = session.current_response() else {
            panic!("restored second owner")
        };
        let restored_prompt = opponent.project_current(&session, restored).unwrap();
        assert_eq!(restored_prompt.state, second_prompt.state);
        assert_eq!(restored_prompt.actions, second_prompt.actions);
        opponent
            .submit(
                &mut session,
                HumanActionRequestV1 {
                    prompt_seq: restored_prompt.prompt_seq,
                    action_index: restored_prompt.actions[0].action_index,
                },
            )
            .unwrap();
        let FastActorResponseV1::Decision(completed) = session.current_response() else {
            panic!("return priority")
        };
        assert!(session
            .public_observation(completed)
            .unwrap()
            .links
            .iter()
            .all(|row| row.expired));
    }
}

#[test]
fn actual_printed_cast_and_etb_meaning_public_binding_both_seats() {
    use crate::mana::ManaColor;
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready(actor);
        let target = put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        let source = put(&mut state, actor, "Banishing Light", Zone::Hand);
        state.players[actor.index()].mana_pool[ManaColor::W.pool_index()] = 1;
        state.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = 2;
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        for _ in 0..12 {
            match next(&mut state) {
                Decision::ChooseTargets {
                    player,
                    legal_targets,
                    ..
                } => {
                    assert_eq!(player, actor);
                    assert!(legal_targets.contains(&Target::Object(target)));
                    break;
                }
                Decision::CastSpellOrPass { .. } => engine::step(&mut state, Action::Pass).unwrap(),
                other => panic!("actual ETB placement {other:?}"),
            }
        }
        let surface = crate::policy_surface_v5::PolicySurfaceV5::new_for_session();
        let observation =
            crate::banishing_public_v1::observe_v1(&state, &surface, actor, 0, 0, 0, 1).unwrap();
        assert_eq!(observation.roots.len(), 3);
        assert_eq!(observation.triggers.len(), 1);
        assert_eq!(observation.triggers[0].captured_controller, actor.into());
        assert_eq!(observation.triggers[0].source_at_entry.arena_id, source.0);
        assert!(crate::policy_observation_v9::observe_policy_v9(
            &state, &surface, actor, 0, 0, 0, 1
        )
        .is_err());
        engine::step(&mut state, Action::ChooseTarget(Target::Object(target))).unwrap();
        finish_stack(&mut state);
        let observation =
            crate::banishing_public_v1::observe_v1(&state, &surface, actor, 0, 0, 0, 1).unwrap();
        assert_eq!(observation.links.len(), 1);
        assert_eq!(
            observation.links[0].recipient_owner,
            actor.opponent().into()
        );
        assert!(!observation.links[0].expired);
        assert_eq!(state.objects.get(target).zone, Zone::Exile);
    }
}

fn started_digest(state: &GameState) -> String {
    state
        .engine
        .event_history
        .iter()
        .rev()
        .find_map(|event| match event {
            CommittedEvent::BanishingAuraOperationStartedV1 {
                original_sha256, ..
            } => Some(original_sha256.clone()),
            _ => None,
        })
        .expect("linked Aura operation started")
}

/// A checkpoint recorded before origin digest v2 (#375) carries a v1 digest
/// and still validates, restores and completes; a new one records v2.
#[test]
fn origin_digest_v1_checkpoint_still_validates_and_completes() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for v1 in [true, false] {
            let (mut state, source, aura, host) = linked_aura(actor);
            let depart = |state: &mut GameState| {
                event::propose_and_commit(state, ProposedEvent::zone_change(source, Zone::Hand))
            };
            if v1 {
                crate::linked_aura_operation_v1::with_origin_v1_for_test(|| depart(&mut state));
            } else {
                depart(&mut state);
            }
            let digest = started_digest(&state);
            assert_eq!(digest.starts_with("v2:"), !v1, "{digest}");
            assert!(crate::linked_aura_operation_v1::origin_digest_well_formed(
                &digest
            ));
            assert_owner_choice(&mut state, actor.opponent(), aura, host);
            let mut restored = replay(&state);
            validate_state(&restored).unwrap();
            for branch in [&mut state, &mut restored] {
                engine::step(branch, Action::ChooseEffectTarget(Target::Object(host))).unwrap();
                assert_eq!(branch.objects.get(aura).zone, Zone::Battlefield);
                validate_state(branch).unwrap();
            }
            assert_eq!(
                serde_json::to_vec(&state).unwrap(),
                serde_json::to_vec(&restored).unwrap()
            );
        }
    }
}

/// The v2 origin digest is a function of the state alone: a warm history
/// chain, a cold one after a restore, and one extended by appends agree, and
/// any history change moves it.
#[test]
fn origin_digest_v2_ignores_the_chain_cache_and_binds_the_history() {
    use crate::linked_aura_operation_v1::origin_digests_for_test as digests;
    let (state, ..) = linked_aura(PlayerId::P0);
    let (v1, warm) = digests(&state);
    assert_eq!(digests(&state), (v1.clone(), warm.clone()));
    assert_eq!(digests(&replay(&state)), (v1, warm.clone()));
    let mut appended = state.clone();
    let last = appended.engine.event_history.last().unwrap().clone();
    appended.engine.event_history.push(last).defer_crossing_v1();
    let extended = digests(&appended).1;
    assert_ne!(extended, warm);
    assert_eq!(digests(&replay(&appended)).1, extended);
    appended.engine.event_history.pop();
    assert_eq!(digests(&appended).1, warm);
    let mut edited = state.clone();
    let first = edited.engine.event_history[1].clone();
    edited.engine.event_history[0] = first;
    let edited_digest = digests(&edited).1;
    assert_ne!(edited_digest, warm);
    assert_eq!(digests(&replay(&edited)).1, edited_digest);
    // Only the state's own history is omitted from the state bytes.
    let omitted = state
        .engine
        .event_history
        .omitted_v2(|| serde_json::to_value(&state).unwrap());
    assert_eq!(omitted["engine"]["event_history"], serde_json::json!([]));
    assert_ne!(
        serde_json::to_value(&state).unwrap()["engine"]["event_history"],
        serde_json::json!([])
    );
    let mut moved = state.clone();
    moved.turn += 1;
    assert_ne!(digests(&moved).1, warm);
}

/// With a live exile link every fresh answer is a linked operation whose
/// start append is its first charge, before the native step validates the
/// answer. Exact membership refuses an unissued attacker declaration,
/// blocker assignment or trigger order before that charge, at the bound
/// included, with the world, meter and receipts untouched; the issued
/// answers are admitted and their start append is the crossing.
#[test]
fn step_bound_unissued_combat_and_order_answers_are_refused_before_the_operation_start() {
    use crate::step_bound_v1::{steps_since_decision_v1, STEP_BOUND_V1};

    fn refused_untouched(state: &GameState, action: Action) {
        let mut branch = state.clone();
        let budget = branch.engine.event_history.step_budget_v1();
        let refusal = engine::step(&mut branch, action.clone()).unwrap_err();
        assert!(
            refusal.starts_with("answer is outside the decision the driver issued"),
            "{action:?}: {refusal}"
        );
        assert_eq!(branch.engine.event_history.step_budget_v1(), budget);
        assert!(branch.engine.halted.is_none());
        assert_eq!(&branch, state);
    }

    fn crosses_at_its_start_append(state: &GameState, action: Action) {
        let mut branch = state.clone();
        set_prior_steps(&mut branch, STEP_BOUND_V1);
        engine::step(&mut branch, action).unwrap();
        assert_eq!(steps_since_decision_v1(&branch), STEP_BOUND_V1 + 1);
        assert_bound_halt(&mut branch);
    }

    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut state, _source, aura, host) = linked_aura(actor);
        assert_eq!(state.objects.get(aura).zone, Zone::Exile);
        let first = put(&mut state, actor, "Guttersnipe", Zone::Battlefield);
        let second = put(&mut state, actor, "Guttersnipe", Zone::Battlefield);
        let bolt = state.players[actor.index()]
            .hand
            .iter()
            .copied()
            .find(|&card| state.objects.get(card).name == "Lightning Bolt")
            .unwrap();

        // Two Guttersnipe triggers of one controller need an order.
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        engine::step(&mut state, Action::CastSpell(bolt)).unwrap();
        let order = loop {
            match next(&mut state) {
                Decision::ChooseTargets { legal_targets, .. } => {
                    let target = Target::Player(actor.opponent());
                    assert!(legal_targets.contains(&target));
                    engine::step(&mut state, Action::ChooseTarget(target)).unwrap();
                }
                decision @ Decision::OrderTriggers { .. } => break decision,
                other => panic!("expected the Guttersnipe order, got {other:?}"),
            }
        };
        let Decision::OrderTriggers { pending, .. } = &order else {
            unreachable!()
        };
        assert_eq!(pending.len(), 2);
        for prior_steps in [0, STEP_BOUND_V1] {
            let mut at_boundary = state.clone();
            set_prior_steps(&mut at_boundary, prior_steps);
            for unissued in [
                Action::OrderTriggers(vec![0, 0]),
                Action::OrderTriggers(vec![1]),
                Action::OrderTriggers(vec![0, 1, 2]),
                Action::Pass,
            ] {
                refused_untouched(&at_boundary, unissued);
            }
        }
        crosses_at_its_start_append(&state, Action::OrderTriggers(vec![1, 0]));
        engine::step(&mut state, Action::OrderTriggers(vec![1, 0])).unwrap();

        // Resolve the stack, then reach the actor's attack declaration.
        let attack = loop {
            match next(&mut state) {
                decision @ Decision::DeclareAttackers { .. } => break decision,
                Decision::CastSpellOrPass { .. } => {
                    engine::step(&mut state, Action::Pass).unwrap();
                }
                Decision::ChooseTargets { legal_targets, .. } => {
                    let target = Target::Player(actor.opponent());
                    assert!(legal_targets.contains(&target));
                    engine::step(&mut state, Action::ChooseTarget(target)).unwrap();
                }
                other => panic!("expected the attack declaration, got {other:?}"),
            }
        };
        let Decision::DeclareAttackers { eligible, .. } = &attack else {
            unreachable!()
        };
        assert!(eligible.contains(&first) && eligible.contains(&second));
        for prior_steps in [0, STEP_BOUND_V1] {
            let mut at_boundary = state.clone();
            set_prior_steps(&mut at_boundary, prior_steps);
            for unissued in [
                Action::DeclareAttackers(vec![first, first]),
                Action::DeclareAttackers(vec![first, host]),
                Action::Pass,
            ] {
                refused_untouched(&at_boundary, unissued);
            }
        }
        crosses_at_its_start_append(&state, Action::DeclareAttackers(vec![first, second]));
        engine::step(&mut state, Action::DeclareAttackers(vec![first, second])).unwrap();

        // The defender's blocks: the host can block one Guttersnipe once.
        let blocks = loop {
            match next(&mut state) {
                decision @ Decision::DeclareBlockers { .. } => break decision,
                Decision::CastSpellOrPass { .. } => {
                    engine::step(&mut state, Action::Pass).unwrap();
                }
                other => panic!("expected the block declaration, got {other:?}"),
            }
        };
        let Decision::DeclareBlockers { legal_blockers, .. } = &blocks else {
            unreachable!()
        };
        assert!(legal_blockers
            .iter()
            .any(|(attacker, blockers)| *attacker == first && blockers.contains(&host)));
        for prior_steps in [0, STEP_BOUND_V1] {
            let mut at_boundary = state.clone();
            set_prior_steps(&mut at_boundary, prior_steps);
            for unissued in [
                Action::DeclareBlockers(vec![(host, first), (host, second)]),
                Action::DeclareBlockers(vec![(second, first)]),
                Action::DeclareBlockers(vec![(host, host)]),
                Action::DeclareAttackers(Vec::new()),
            ] {
                refused_untouched(&at_boundary, unissued);
            }
        }
        crosses_at_its_start_append(&state, Action::DeclareBlockers(vec![(host, first)]));
    }
}

/// A restored linked checkpoint is a legacy checkpoint: its answer first
/// reissues the decision through the metered driver, whose validation
/// is charged to the interval. A budget the answer alone fits in therefore
/// crosses with the reissue, at the reissue's own operation.
#[test]
fn step_bound_restored_linked_checkpoint_charges_its_reissue() {
    use crate::step_bound_v1::{steps_since_decision_v1, STEP_BOUND_V1};

    let actor = PlayerId::P0;
    let (mut original, source, aura, host) = linked_aura(actor);
    event::propose_and_commit(
        &mut original,
        ProposedEvent::zone_change(source, Zone::Hand),
    );
    assert_owner_choice(&mut original, actor.opponent(), aura, host);
    let action = Action::ChooseEffectTarget(Target::Object(host));
    let mut control = original.clone();
    engine::step(&mut control, action.clone()).unwrap();
    let answer_steps = steps_since_decision_v1(&control);
    let mut reissue = replay(&original);
    let reissued = engine::advance_until_decision_in_driver_v1(&mut reissue);
    assert!(matches!(reissued, Decision::ChooseEffectTargets { .. }));
    let reissue_steps = steps_since_decision_v1(&reissue);
    assert!(reissue_steps >= 1);

    // In process the answer alone fits exactly.
    let mut fits = original.clone();
    set_prior_steps(&mut fits, STEP_BOUND_V1 - answer_steps);
    engine::step(&mut fits, action.clone()).unwrap();
    assert_eq!(steps_since_decision_v1(&fits), STEP_BOUND_V1);
    assert!(fits.engine.halted.is_none());

    // Restored, the same budget pays the reissue first and crosses.
    let mut restored = replay(&original);
    set_prior_steps(&mut restored, STEP_BOUND_V1 - answer_steps);
    engine::step(&mut restored, action).unwrap();
    assert!(steps_since_decision_v1(&restored) > STEP_BOUND_V1);
    assert_bound_halt(&mut restored);
}

/// The crossing sweep over games with a live exile link, where every fresh
/// answer is a linked operation (start receipt, capture, owner choice,
/// checkpoint, replay, completion journals): each charge of each interval,
/// made the crossing, ends that interval there.
#[test]
fn step_bound_every_charge_of_linked_games_ends_its_interval_at_the_crossing() {
    let mut swept = 0;
    let mut late = Vec::new();
    for actor in [PlayerId::P0, PlayerId::P1] {
        for seed in 0..3u64 {
            let (mut state, _source, _aura, _host) = linked_aura(actor);
            put(&mut state, actor, "Guttersnipe", Zone::Battlefield);
            put(
                &mut state,
                actor.opponent(),
                "Llanowar Elves",
                Zone::Battlefield,
            );
            for player in [actor, actor.opponent()] {
                put(&mut state, player, "Lightning Bolt", Zone::Hand);
                put(&mut state, player, "Mountain", Zone::Battlefield);
            }
            let (count, found) = crate::step_bound_v1::sweep_v1::sweep(state, 40, seed);
            swept += count;
            late.extend(found);
        }
    }
    assert!(swept > 100, "{swept}");
    assert!(
        late.is_empty(),
        "{} late: {:?}",
        late.len(),
        late.iter().take(5).collect::<Vec<_>>()
    );
}

/// The crossing sweep over the departure of a live exile link's source and
/// the owner's host answer that follows: capture, owner choice, checkpoint,
/// then the answer's replay, return batch and receipts. Every charge of each
/// interval, made the crossing, ends that interval there.
#[test]
fn step_bound_every_charge_of_a_linked_source_departure_ends_its_interval_at_the_crossing() {
    use crate::step_bound_v1::{take_driver_counts_v1, with_bound_v1};

    for actor in [PlayerId::P0, PlayerId::P1] {
        let (original, source, aura, host) = linked_aura(actor);
        let depart = |world: &mut GameState| {
            event::propose_and_commit(world, ProposedEvent::zone_change(source, Zone::Hand));
            engine::advance_until_decision(world)
        };
        let mut chosen = original.clone();
        take_driver_counts_v1();
        assert!(
            matches!(depart(&mut chosen), Decision::ChooseEffectTargets { source, .. }
            if source == aura)
        );
        let departure_cost = take_driver_counts_v1().into_iter().sum::<u64>();
        assert!(departure_cost > 2);
        for k in 1..=departure_cost {
            let mut branch = original.clone();
            with_bound_v1(k - 1, || {
                take_driver_counts_v1();
                depart(&mut branch);
                let ended = take_driver_counts_v1().into_iter().sum::<u64>();
                assert_eq!(ended, k, "departure crossing at charge {k} ran on");
            });
        }
        let answer = Action::ChooseEffectTarget(Target::Object(host));
        let mut answered = chosen.clone();
        take_driver_counts_v1();
        engine::step(&mut answered, answer.clone()).unwrap();
        engine::advance_until_decision(&mut answered);
        let answer_cost = take_driver_counts_v1().into_iter().sum::<u64>();
        assert!(answer_cost > 2);
        for k in 1..=answer_cost {
            let mut branch = chosen.clone();
            with_bound_v1(k - 1, || {
                take_driver_counts_v1();
                let _ = engine::step(&mut branch, answer.clone());
                engine::advance_until_decision(&mut branch);
                let ended = take_driver_counts_v1().into_iter().sum::<u64>();
                assert_eq!(ended, k, "answer crossing at charge {k} ran on");
            });
        }
    }
}
