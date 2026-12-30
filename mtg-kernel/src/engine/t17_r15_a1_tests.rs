use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1, receipt_tests_v1::start_at, steps_since_decision_v1,
    take_driver_counts_v1, PreviewMeterV1, STEP_BOUND_V1,
};

fn retraced_fireblast_after_cost_picks() -> (GameState, ObjectId) {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    let player = PlayerId::P0;
    let opponent = PlayerId::P1;
    state.step = Step::Main1;
    state.active_player = player;
    state.priority_player = player;
    put(&mut state, player, "Island", Zone::Library);
    put(&mut state, opponent, "Island", Zone::Library);
    put(&mut state, player, "Mountain", Zone::Battlefield);
    put(&mut state, player, "Mountain", Zone::Battlefield);
    put(&mut state, player, "Forest", Zone::Hand);
    let spell = put(&mut state, player, "Fireblast", Zone::Graveyard);
    crate::eternal_vintage_e7b_v1::e7b_state(&mut state).wrenn_emblems[player.index()] = 1;
    state.players[player.index()].mana_pool[mana::ManaColor::R.pool_index()] = 6;

    issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseTargets { spell: source, .. } if source == spell
    ));
    step(&mut state, Action::ChooseTarget(Target::Player(opponent))).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseCastMode { spell: source, .. } if source == spell
    ));
    step(&mut state, Action::ChooseCastMode(CastMode::Alternative)).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseEffectOption { source, option_count: 2, .. } if source == spell
    ));
    step(&mut state, Action::ChooseEffectOption(0)).unwrap();
    for _ in 0..3 {
        let Decision::ChooseCostTargets {
            source, candidates, ..
        } = advance_until_decision(&mut state)
        else {
            panic!("Fireblast has three ordered cost picks");
        };
        assert_eq!(source, spell);
        step(&mut state, Action::ChooseCostTarget(candidates[0])).unwrap();
    }
    (state, spell)
}

fn advance_at(state: &mut GameState, start: u64) -> (Decision, u64) {
    start_at(state, start);
    take_driver_counts_v1();
    let decision = advance_until_decision(state);
    let count = take_driver_counts_v1().pop().unwrap();
    (decision, count)
}

#[test]
fn retained_finish_cast_validation_carries_its_compound_preview() {
    let (mut state, spell) = retraced_fireblast_after_cost_picks();
    let pending = state.engine.pending_cast.clone().unwrap();
    let def = &card_def::CARD_DEFS[state.objects.get(spell).card_def as usize];
    let costs = compound_cast_cost_v1::Costs::pending(&state, &pending, def).unwrap();
    let order = pending.graveyard_cost_first_v1.unwrap();
    assert!(!order, "Fireblast previews the two Mountains first");

    // A direct quote of the real cast provides the preview's count.
    let mut quoted = state.clone();
    start_at(&mut quoted, 0);
    let meter = PreviewMeterV1::carried(&quoted);
    assert!(costs.can_finish(&quoted, &pending, order, &pending.sacrifice_chosen, &meter));
    assert!(!meter.carry_to(&mut quoted));
    let quote_steps = steps_since_decision_v1(&quoted);
    assert!(quote_steps > 0);

    // The compound itself owns its discard. A retained FinishCast record is
    // inconsistent, but the driver previews the cast before finding that.
    let discard = |controller| PendingDiscard {
        player: pending.controller,
        count: 1,
        resume: DiscardResume::FinishCast {
            source_contract: pending.source_contract,
            controller,
        },
    };
    let refusal = Decision::Halted {
        mechanic: UnsupportedMechanic::InvalidEffectContinuation,
        source: spell,
    };
    let mut rejected_early = state.clone();
    rejected_early.engine.pending_discard = Some(discard(pending.controller.opponent()));
    let (decision, driver_steps) = advance_at(&mut rejected_early, 0);
    assert_eq!(decision, refusal);
    assert!(driver_steps > 0);

    state.engine.pending_discard = Some(discard(pending.controller));
    let mut fit = state.clone();
    let (decision, count) = advance_at(&mut fit, STEP_BOUND_V1 - driver_steps - quote_steps);
    assert_eq!(decision, refusal);
    assert_eq!(count, STEP_BOUND_V1, "the exact fit includes the quote");
    fit.engine.halted = None;
    assert_eq!(fit, state);

    let halt = Decision::Halted {
        mechanic: UnsupportedMechanic::StepBoundExceeded,
        source: spell,
    };
    for remaining in 0..quote_steps {
        let mut crossed = state.clone();
        late_charges_v1::take();
        late_writes_v1::take();
        let (decision, count) = advance_at(&mut crossed, STEP_BOUND_V1 - driver_steps - remaining);
        assert_eq!(decision, halt);
        assert_eq!(count, STEP_BOUND_V1 + 1);
        assert!(late_charges_v1::crossing_site().is_some());
        assert!(late_charges_v1::take().is_empty());
        assert!(late_writes_v1::take().is_empty());
        assert_eq!(
            crossed.engine.halted,
            Some((UnsupportedMechanic::StepBoundExceeded, spell))
        );
        crossed.engine.halted = None;
        assert_eq!(crossed, state);
    }
}
