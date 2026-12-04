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
use crate::step_bound_v1::receipt_tests_v1::around_receipt;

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
    // Picking the Equipment only records the selection; finishing it resumes
    // the paused entry trigger.
    step(&mut state, Action::ChooseEffectTarget(Target::Object(sash))).unwrap();
    let finish = advance_until_decision(&mut state);
    assert!(
        matches!(
            finish,
            Decision::ChooseEffectTargets {
                selected_count: 1,
                ..
            }
        ),
        "{finish:?}"
    );
    let paused = state.clone();

    // The search result is the resumed frame's first receipt.
    let ((below, fit), (mut crossed, stopped)) = around_receipt(
        &paused,
        |state| step(state, Action::FinishEffectSelection),
        |event| {
            matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Library, to: Zone::Hand, .. }
                if *object == sash)
        },
    );
    fit.unwrap();
    assert!(below.objects.get(sash).zone == Zone::Hand);
    let _ = stopped;
    // The loaned row is returned before the crossing propagates: the public
    // stack is the one the resume started from, the paid activation included.
    assert_eq!(crossed.stack, paused.stack);
    assert!(crossed.stack.iter().any(|item| item == &activation));
    assert_eq!(
        advance_until_decision(&mut crossed),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: metamorph,
        }
    );
}
