//! `engine::step` admits an answer only against the exact decision issued
//! for its world (`step_bound_v1`, T17 criterion 3), before any charge and
//! at every budget level. A step with no issuance evidence is refused
//! uncharged; a world restored from bytes reissues through the metered
//! driver first.
use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{steps_since_decision_v1, DeferCrossingV1, STEP_BOUND_V1};

fn empty_game() -> GameState {
    GameState::new_from_libraries(&[], &[], |c| format!("card-{c}"), 1)
}

fn pad(state: &mut GameState, steps: u64) {
    let mut budget = state.engine.event_history.step_budget_v1();
    budget.steps = steps;
    state.engine.event_history.set_step_budget_v1(budget);
}

fn refused_untouched(state: &mut GameState, action: Action, expected: &str) {
    let before = state.clone();
    let budget = state.engine.event_history.step_budget_v1();
    let refusal = step(state, action.clone()).unwrap_err();
    assert!(refusal.starts_with(expected), "{action:?}: {refusal}");
    assert_eq!(*state, before, "{action:?} changed the world");
    assert_eq!(state.engine.event_history.step_budget_v1(), budget);
    assert!(state.engine.halted.is_none());
}

const OUTSIDE: &str = "answer is outside the decision the driver issued";
const UNISSUED: &str = "no decision was issued for this answer";

/// Two untapped, unsick creatures of P0 at its declare-attackers step.
fn at_declare_attackers() -> (GameState, ObjectId, ObjectId) {
    let mut state = empty_game();
    let first = put(&mut state, PlayerId::P0, "Guttersnipe", Zone::Battlefield);
    let second = put(&mut state, PlayerId::P0, "Masked Meower", Zone::Battlefield);
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    state.step = Step::DeclareAttackers;
    (state, first, second)
}

#[test]
fn an_issued_declare_attackers_admits_only_its_own_answers_at_every_budget_level() {
    let (mut state, first, second) = at_declare_attackers();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::DeclareAttackers { eligible, .. }
            if eligible.contains(&first) && eligible.contains(&second)
    ));
    for prior_steps in [0, STEP_BOUND_V1 - 1, STEP_BOUND_V1] {
        let mut world = state.clone();
        pad(&mut world, prior_steps);
        for unissued in [
            // Native step would take a priority pass here; it is not offered.
            Action::Pass,
            // Native validation rejects a duplicate only after the answer's
            // first charge on a linked route.
            Action::DeclareAttackers(vec![first, first]),
            Action::DeclareAttackers(vec![first, ObjectId(9_999)]),
            Action::DeclareBlockers(Vec::new()),
            Action::ChooseEffectOption(0),
        ] {
            refused_untouched(&mut world, unissued, OUTSIDE);
        }
    }
    // The issued answers apply, in either order, and consume the issuance.
    for attackers in [vec![first, second], vec![second, first], Vec::new()] {
        let mut world = state.clone();
        step(&mut world, Action::DeclareAttackers(attackers)).unwrap();
        refused_untouched(&mut world, Action::Pass, UNISSUED);
    }
}

#[test]
fn an_issued_declare_blockers_admits_only_legal_assignments() {
    let mut state = empty_game();
    let attacker = put(&mut state, PlayerId::P0, "Masked Meower", Zone::Battlefield);
    let blocker = put(
        &mut state,
        PlayerId::P1,
        "Voldaren Epicure",
        Zone::Battlefield,
    );
    let other = put(&mut state, PlayerId::P1, "Guttersnipe", Zone::Battlefield);
    let own = put(&mut state, PlayerId::P0, "Guttersnipe", Zone::Battlefield);
    state.active_player = PlayerId::P0;
    state.step = Step::DeclareBlockers;
    state.engine.combat.attackers = vec![attacker];
    state.engine.combat.attackers_declared = true;
    let Decision::DeclareBlockers { legal_blockers, .. } = advance_until_decision(&mut state)
    else {
        panic!("expected DeclareBlockers");
    };
    assert_eq!(legal_blockers, vec![(attacker, vec![blocker, other])]);
    for prior_steps in [0, STEP_BOUND_V1] {
        let mut world = state.clone();
        pad(&mut world, prior_steps);
        for unissued in [
            Action::DeclareBlockers(vec![(own, attacker)]),
            Action::DeclareBlockers(vec![(blocker, own)]),
            Action::DeclareBlockers(vec![(blocker, attacker), (blocker, attacker)]),
            Action::DeclareAttackers(Vec::new()),
            Action::Pass,
        ] {
            refused_untouched(&mut world, unissued, OUTSIDE);
        }
    }
    let mut world = state.clone();
    step(
        &mut world,
        Action::DeclareBlockers(vec![(blocker, attacker), (other, attacker)]),
    )
    .unwrap();
}

#[test]
fn a_step_without_issuance_evidence_is_refused_uncharged() {
    let mut state = empty_game();
    put(&mut state, PlayerId::P0, "Guttersnipe", Zone::Hand);
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    state.step = Step::Main1;
    // No driver exposed this world: nothing is admitted, nothing charged.
    refused_untouched(&mut state, Action::Pass, UNISSUED);
    // The driver issues the priority window; its own answer is admitted.
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    step(&mut state, Action::Pass).unwrap();
    // That answer consumed the issuance: a second answer needs a new one.
    refused_untouched(&mut state, Action::Pass, UNISSUED);
    advance_until_decision(&mut state);
    step(&mut state, Action::Pass).unwrap();
}

#[test]
fn a_restored_world_reissues_through_the_metered_driver_before_admission() {
    let mut state = empty_game();
    let creature = put(&mut state, PlayerId::P0, "Guttersnipe", Zone::Hand);
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    state.step = Step::Main1;
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    let restored: GameState = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(restored, state);
    // The cost of the driver's advance at this boundary.
    let mut probe = restored.clone();
    advance_until_decision_in_driver_v1(&mut probe);
    let reissue = steps_since_decision_v1(&probe);
    assert!(reissue >= 1);
    // In process the issued answer is charged its own work only; restored,
    // the reissue is charged first, and the world is the same.
    let mut in_process = state.clone();
    step(&mut in_process, Action::Pass).unwrap();
    let mut answered = restored.clone();
    step(&mut answered, Action::Pass).unwrap();
    assert_eq!(answered, in_process);
    assert_eq!(
        steps_since_decision_v1(&answered),
        steps_since_decision_v1(&in_process) + reissue
    );
    // An unissued answer of a restored world pays the reissue once; repeated
    // ones charge nothing more and never change the world.
    let mut refused = restored.clone();
    assert!(step(&mut refused, Action::PlayLand(creature))
        .unwrap_err()
        .starts_with(OUTSIDE));
    assert_eq!(steps_since_decision_v1(&refused), reissue);
    assert_eq!(refused, restored);
    assert_eq!(
        refused
            .engine
            .event_history
            .issuance_v1()
            .offer()
            .map(|offer| offer.issuer),
        Some(crate::step_bound_v1::IssuerV1::Reissued)
    );
    for _ in 0..3 {
        refused_untouched(&mut refused, Action::PlayLand(creature), OUTSIDE);
    }
    // At the bound the reissue itself is the crossing: it settles with its
    // own source, and no answer is admitted.
    let mut crossing = restored.clone();
    pad(&mut crossing, STEP_BOUND_V1);
    step(&mut crossing, Action::Pass).unwrap();
    assert_eq!(steps_since_decision_v1(&crossing), STEP_BOUND_V1 + 1);
    assert!(matches!(
        crossing.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, _))
    ));
    assert_eq!(crossing.priority_player, restored.priority_player);
    assert_eq!(
        crossing.engine.priority_passes,
        restored.engine.priority_passes
    );
}

/// The matcher is exact for decision kinds whose answers carry a payload
/// (entry color and type, optional cost, variable kicker, discard, Eternal
/// opening): a whole action kind is never admitted wholesale.
/// A restored world whose driver must still do work before it reaches a
/// decision (here both players already passed priority on an empty stack,
/// so the step must end) is not at the decision it was saved with: the
/// staged reissue's work is charged, but nothing is admitted and the game
/// is untouched. A repeated answer finds no issuance and is refused
/// uncharged; the caller's own advance then performs that work.
#[test]
fn a_restored_world_away_from_its_decision_admits_nothing_and_stays_untouched() {
    let mut state = empty_game();
    put(&mut state, PlayerId::P0, "Guttersnipe", Zone::Hand);
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    state.step = Step::Main1;
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    assert!(state.stack.is_empty());
    state.engine.priority_passes = [true, true];
    let restored: GameState = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();

    let mut answered = restored.clone();
    let refusal = step(&mut answered, Action::Pass).unwrap_err();
    assert!(
        refusal.starts_with("the world is not at the decision its driver issues"),
        "{refusal}"
    );
    let charged = steps_since_decision_v1(&answered);
    assert!(charged >= 1);
    assert_eq!(answered, restored);
    assert_eq!(answered.step, Step::Main1);
    assert!(answered.engine.halted.is_none());
    for _ in 0..3 {
        refused_untouched(&mut answered, Action::Pass, UNISSUED);
    }
    assert_eq!(steps_since_decision_v1(&answered), charged);

    let next = advance_until_decision(&mut answered);
    assert!(!matches!(next, Decision::Halted { .. }), "{next:?}");
    assert_ne!(answered.step, Step::Main1);
}

#[test]
fn owner_specific_payloads_are_matched_exactly() {
    let state = empty_game();
    let player = PlayerId::P0;
    let target = Target::Object(ObjectId(7));
    let color = Decision::ChooseEntryColorV36 {
        player,
        entry_ordinal: 0,
        colors: crate::heraldic_banner_v1::COLORS,
    };
    assert!(decision_offers_v1(
        &state,
        &color,
        &Action::ChooseEffectOption(4)
    ));
    for unissued in [
        Action::ChooseEffectOption(5),
        Action::ChooseEffectTarget(target),
        Action::FinishEffectSelection,
        Action::ChooseEffectBoolean(true),
    ] {
        assert!(
            !decision_offers_v1(&state, &color, &unissued),
            "{unissued:?}"
        );
    }
    let chosen = crate::creature_types_v60::CreatureTypeV60::ALL[0];
    let types = Decision::ChooseEntryCreatureTypeV1 {
        player,
        entry_ordinal: 0,
        types: vec![chosen],
    };
    assert!(decision_offers_v1(
        &state,
        &types,
        &Action::ChooseEffectOption(chosen.choice_index())
    ));
    assert!(!decision_offers_v1(
        &state,
        &types,
        &Action::ChooseEffectOption(chosen.choice_index() + 1)
    ));
    assert!(!decision_offers_v1(
        &state,
        &types,
        &Action::ChooseEffectTarget(target)
    ));
    let optional = Decision::ChooseOptionalCost {
        player,
        discard_payable: true,
        sacrifice_payable: false,
        return_permanent_payable: false,
    };
    for (choice, offered) in [
        (OptionalCostChoice::Decline, true),
        (OptionalCostChoice::Discard, true),
        (OptionalCostChoice::SacrificeLand, false),
        (OptionalCostChoice::ReturnPermanent, false),
    ] {
        assert_eq!(
            decision_offers_v1(&state, &optional, &Action::ChooseOptionalCost(choice)),
            offered
        );
    }
    assert!(!decision_offers_v1(
        &state,
        &optional,
        &Action::ChooseOptionalCostStage(true)
    ));
    let kicker = Decision::ChooseVariableCastKicker {
        player,
        spell: ObjectId(3),
        can_decline: false,
    };
    assert!(decision_offers_v1(
        &state,
        &kicker,
        &Action::ChooseKicker(true)
    ));
    assert!(!decision_offers_v1(
        &state,
        &kicker,
        &Action::ChooseKicker(false)
    ));
    assert!(!decision_offers_v1(
        &state,
        &kicker,
        &Action::ChooseEffectOption(0)
    ));
    let discard = Decision::Discard {
        player,
        count: 2,
        choices: vec![ObjectId(1), ObjectId(2), ObjectId(3)],
    };
    assert!(decision_offers_v1(
        &state,
        &discard,
        &Action::Discard(vec![ObjectId(3), ObjectId(1)])
    ));
    for unissued in [
        vec![ObjectId(1)],
        vec![ObjectId(1), ObjectId(1)],
        vec![ObjectId(1), ObjectId(4)],
        vec![ObjectId(1), ObjectId(2), ObjectId(3)],
    ] {
        assert!(!decision_offers_v1(
            &state,
            &discard,
            &Action::Discard(unissued)
        ));
    }
    let opening = Decision::ChooseEternalOpeningV1 {
        player,
        legal_cards: vec![ObjectId(5)],
    };
    assert!(decision_offers_v1(
        &state,
        &opening,
        &Action::FinishEffectSelection
    ));
    assert!(decision_offers_v1(
        &state,
        &opening,
        &Action::ChooseEffectTarget(Target::Object(ObjectId(5)))
    ));
    assert!(!decision_offers_v1(
        &state,
        &opening,
        &Action::ChooseEffectTarget(target)
    ));
    assert!(!decision_offers_v1(
        &state,
        &opening,
        &Action::ChooseEffectOption(0)
    ));
    let halted = Decision::Halted {
        mechanic: UnsupportedMechanic::StepBoundExceeded,
        source: ObjectId(0),
    };
    assert!(!decision_offers_v1(&state, &halted, &Action::Pass));
    // Charges past the bound never reach the matcher: the deferring end of a
    // signal keeps the latch, and the next step settles it.
    let mut crossed = empty_game();
    pad(&mut crossed, STEP_BOUND_V1);
    crossed
        .engine
        .event_history
        .note_step_v1()
        .defer_crossing_v1();
    assert!(step(&mut crossed, Action::Pass).is_err());
    assert!(matches!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, _))
    ));
}
