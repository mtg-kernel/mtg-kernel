//! T17 round 16: the owned-resume stack loan (`effect::resume_owned_tutelage_v1`)
//! on the reviewer's Cube Gate 1 path. Absorbing Man copies Goblin
//! Bombardment; a Phyrexian Metamorph put onto the battlefield by Reanimate
//! copies Absorbing Man and sacrifices itself to its own Bombardment ability;
//! while that paid activation waits, Shallow Grave returns the Metamorph as a
//! copy of Stoneforge Mystic. The copy's entry trigger resumes through the
//! native waiting-source route, so a crossing on its resumed frame must
//! return the loaned row before the crossing propagates.

use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    receipt_tests_v1::{scoped_watch_move, MOVE_CHARGE},
    STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

/// Answers decisions with `answer` until it returns `None`; that decision is
/// returned unanswered.
fn drive(
    state: &mut GameState,
    mut answer: impl FnMut(&GameState, &Decision) -> Option<Action>,
) -> Decision {
    for _ in 0..64 {
        let decision = advance_until_decision(state);
        let Some(action) = answer(state, &decision) else {
            return decision;
        };
        step(state, action.clone())
            .unwrap_or_else(|error| panic!("{action:?} refused at {decision:?}: {error}"));
    }
    panic!("the fixture did not reach its decision");
}

fn pass_or_stop(state: &GameState, decision: &Decision) -> Option<Action> {
    match decision {
        Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => Some(Action::Pass),
        _ => None,
    }
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn absorbing_metamorph_bombardment_loan_returns_the_stack_at_a_resumed_crossing() {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state =
        GameState::new_from_libraries(&[island; 10], &[island; 10], crate::rl::card_name, 17);
    state.step = Step::Draw;
    state.active_player = P0;
    state.priority_player = P0;
    let absorbing = put(&mut state, P0, "Absorbing Man", Zone::Battlefield);
    let bombardment = put(&mut state, P0, "Goblin Bombardment", Zone::Battlefield);
    let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Graveyard);
    let reanimate = put(&mut state, P0, "Reanimate", Zone::Hand);
    let grave = put(&mut state, P0, "Shallow Grave", Zone::Hand);
    let mystic = put(&mut state, P1, "Stoneforge Mystic", Zone::Battlefield);
    let sash = put(&mut state, P0, "Lion Sash", Zone::Library);

    // Absorbing Man's precombat-main trigger copies Goblin Bombardment.
    let mut copied = false;
    let main = drive(&mut state, |state, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(bombardment)) =>
        {
            copied = true;
            Some(Action::ChooseTarget(Target::Object(bombardment)))
        }
        Decision::CastSpellOrPass { .. }
            if !state.stack.is_empty() || state.step != Step::Main1 || !copied =>
        {
            Some(Action::Pass)
        }
        Decision::CastSpellOrPass { .. } => None,
        other => panic!("unexpected decision before Main1: {other:?}"),
    });
    assert!(matches!(main, Decision::CastSpellOrPass { player: P0, .. }));
    assert!(copied);
    assert!(object_has_type(&state, absorbing, CardType::Creature));

    // Reanimate puts the Metamorph onto the battlefield as a copy of Absorbing Man.
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(reanimate)).unwrap();
    // The copy is a second legendary Absorbing Man: keep the Metamorph.
    let entered = drive(&mut state, |state, decision| match decision {
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(metamorph))),
        Decision::ChooseEffectTargets { source, .. } if *source == metamorph => {
            Some(Action::ChooseEffectTarget(Target::Object(absorbing)))
        }
        Decision::ChooseLegendPermanent { candidates, .. } if candidates.contains(&metamorph) => {
            Some(Action::ChooseLegendPermanent(metamorph))
        }
        other => pass_or_stop(state, other),
    });
    assert_eq!(state.objects.get(absorbing).zone, Zone::Graveyard);
    assert_eq!(state.objects.get(metamorph).zone, Zone::Battlefield);
    assert_eq!(
        state.objects.get(metamorph).card_def,
        card_def::card_id_by_name("Goblin Bombardment").unwrap()
    );

    // The Metamorph sacrifices itself to its own Bombardment ability.
    let Decision::CastSpellOrPass {
        activatable_abilities,
        ..
    } = &entered
    else {
        panic!("expected priority after the entry: {entered:?}");
    };
    let index = activatable_abilities
        .iter()
        .find(|(source, _)| *source == metamorph)
        .map(|(_, index)| *index)
        .unwrap_or_else(|| panic!("the Metamorph copy offers no ability: {entered:?}"));
    issue_and_step_for_test(&mut state, Action::ActivateAbility(metamorph, index)).unwrap();
    let waiting = drive(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Player(P1))),
        Decision::ChooseCostTargets { candidates, .. } if candidates.contains(&metamorph) => {
            Some(Action::ChooseCostTarget(metamorph))
        }
        _ => None,
    });
    assert!(matches!(
        waiting,
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    assert_eq!(state.objects.get(metamorph).zone, Zone::Graveyard);
    let activation = state
        .stack
        .last()
        .cloned()
        .expect("the paid activation waits");
    assert_eq!(activation.source, metamorph);

    // Shallow Grave returns the Metamorph as a copy of Stoneforge Mystic; its
    // entry trigger resolves above the waiting activation and pauses on the
    // search.
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(grave)).unwrap();
    let pick = drive(&mut state, |state, decision| match decision {
        Decision::ChooseEffectTargets {
            source,
            legal_targets,
            ..
        } if *source == metamorph && legal_targets.contains(&Target::Object(mystic)) => {
            Some(Action::ChooseEffectTarget(Target::Object(mystic)))
        }
        Decision::ChooseEffectOption { source, .. } if *source == metamorph => {
            Some(Action::ChooseEffectOption(1))
        }
        Decision::ChooseEffectTargets {
            source,
            legal_targets,
            ..
        } if *source == metamorph && legal_targets.contains(&Target::Object(sash)) => None,
        other => pass_or_stop(state, other),
    });
    assert!(
        matches!(pick, Decision::ChooseEffectTargets { .. }),
        "{pick:?}"
    );
    assert!(state.stack.iter().any(|item| item == &activation));
    let paused = state.clone();

    // The search result, the Equipment's move to hand, is the resumed frame's
    // first receipt. The answer records the pick; the driver then resumes the
    // paused entry trigger, so the watch covers both. Only the step count of
    // the budget changes: the rest of the paused meter stays as the pause left
    // it, as the real answer sees it (`start_at` would reset it).
    let pick_at = |steps: u64| {
        let mut state = paused.clone();
        let mut budget = state.engine.event_history.step_budget_v1();
        budget.steps = steps;
        state.engine.event_history.set_step_budget_v1(budget);
        let _watch = scoped_watch_move(sash, Zone::Library, Zone::Hand);
        step(&mut state, Action::ChooseEffectTarget(Target::Object(sash))).unwrap();
        let decision = advance_until_decision(&mut state);
        let charge = MOVE_CHARGE.get().expect("the search moved the Equipment");
        (state, charge, decision)
    };
    let (_, (move_step, pilot_crossed), _) = pick_at(0);
    assert!(!pilot_crossed);
    let (fit, charge, _) = pick_at(STEP_BOUND_V1 - move_step);
    assert_eq!(charge, (STEP_BOUND_V1, false));
    assert_eq!(fit.objects.get(sash).zone, Zone::Hand);
    let (crossed, charge, terminal) = pick_at(STEP_BOUND_V1 + 1 - move_step);
    assert_eq!(charge, (STEP_BOUND_V1 + 1, true));
    assert_eq!(
        terminal,
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: metamorph,
        }
    );
    // The loaned row is returned before the crossing propagates. The public
    // stack is the one the resume started from: the paused stack without the
    // entry trigger the driver holds aside, the paid activation included. The
    // old order left the loaned trigger row on the stack.
    let mut resume_entry = paused.stack.clone();
    let held = resume_entry.pop().expect("the entry trigger is resolving");
    assert_eq!(held.kind, StackItemKind::TriggeredAbility);
    assert_eq!(held.source, metamorph);
    assert_eq!(crossed.stack, resume_entry);
    assert!(crossed.stack.iter().any(|item| item == &activation));
    assert!(!crossed
        .stack
        .iter()
        .any(|item| item.v4.stack_item_id == held.v4.stack_item_id));
}
