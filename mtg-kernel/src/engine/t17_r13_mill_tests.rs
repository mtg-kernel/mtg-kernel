//! T17 round 13 (PR #1070): a crossing in a zone-change batch ends its
//! caller's work. `effect::commit_zone_change_batch` returned `Ok` after a
//! crossing, so a public mill went on to its completion work (the FlatV9
//! mill hook) after the crossing; it now returns the crossing to the
//! boundary that settles it (the Opus sweep's H-A1c).

use super::t17_r12_open_sites_tests::at_bound;
use super::*;
use crate::policy_observation_v6::tests::put;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

#[test]
fn thought_scour_mill_crossing_stops_before_the_mill_completion() {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    put(&mut state, P1, "Island", Zone::Library);
    let milled = [
        put(&mut state, P0, "Island", Zone::Library),
        put(&mut state, P0, "Swamp", Zone::Library),
        put(&mut state, P0, "Forest", Zone::Library),
    ];
    let scour = put(&mut state, P0, "Thought Scour", Zone::Hand);
    state.players[0].mana_pool[crate::mana::ManaColor::U.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(scour)).unwrap();
    for _ in 0..4 {
        match advance_until_decision(&mut state) {
            Decision::ChooseTargets { .. } => {
                step(&mut state, Action::ChooseTarget(Target::Player(P0))).unwrap();
            }
            Decision::CastSpellOrPass { .. } => break,
            other => panic!("unexpected decision casting Thought Scour: {other:?}"),
        }
    }
    assert_eq!(state.stack.last().map(|item| item.source), Some(scour));
    // The caster passes; the opponent's pass resolves Thought Scour, which
    // asks the caster to select the two milled cards. The measured interval
    // is the answer after which the cards move (the answer and the driver's
    // advance after it).
    step(&mut state, Action::Pass).unwrap();
    assert!(
        matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player: P1, .. }
        ),
        "the opponent holds priority over Thought Scour"
    );
    let mut action = Action::Pass;
    let mut chosen = Vec::new();
    let mut last = None;
    for _ in 0..6 {
        let before = state.clone();
        step(&mut state, action.clone()).unwrap();
        let decision = advance_until_decision(&mut state);
        if milled
            .iter()
            .any(|&card| state.objects.get(card).zone == Zone::Graveyard)
        {
            last = Some((before, action));
            break;
        }
        action = match decision {
            Decision::ChooseEffectTargets {
                source,
                legal_targets,
                can_finish,
                ..
            } if source == scour => {
                match legal_targets
                    .iter()
                    .find(|target| !chosen.contains(*target))
                    .copied()
                {
                    Some(target) if !can_finish => {
                        chosen.push(target);
                        Action::ChooseEffectTarget(target)
                    }
                    _ => Action::FinishEffectSelection,
                }
            }
            other => panic!("unexpected decision resolving Thought Scour: {other:?}"),
        };
    }
    let (state, action) = last.expect("Thought Scour's mill ran");
    let library = state.players[0].library.len();
    let hand = state.players[0].hand.len();
    let milled_first = |event: &CommittedEvent| {
        matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Library, to: Zone::Graveyard, .. }
            if milled.contains(object))
    };
    // `at_bound` checks the exact fit, that the first milled card's receipt
    // is the crossing and the last event, that nothing is charged or noted
    // after it (the "public mill completion" marker included), and the
    // bound halt naming Thought Scour.
    let ((fit, _), (crossed, _)) = at_bound(
        &state,
        scour,
        |s: &mut GameState| {
            let answered = step(s, action.clone());
            (answered, advance_until_decision_in_driver_v1(s))
        },
        milled_first,
    );
    // At the exact fit the mill completes and the card is drawn.
    assert_eq!(fit.players[0].library.len(), library - 3);
    assert_eq!(fit.players[0].hand.len(), hand + 1);
    // At the crossing nothing of the mill's tail runs: no second card and no
    // draw.
    assert_eq!(crossed.players[0].hand.len(), hand);
    assert_eq!(
        crossed.players[0]
            .library
            .iter()
            .filter(|card| milled.contains(card))
            .count(),
        2,
        "only the first card left the library"
    );
}
