//! #1793: the questions about echo that damaging mana pays, as a network
//! without digests reads them. Under `no-state-digest-v1` and `no-digests-v1`
//! the path of a question reaches no input, so "pay or sacrifice" and "tap
//! this land or sacrifice" on one board looked the same. Now one board asks
//! only one of them. Compared here are the tensors themselves, for either
//! player, live and after a load.
//!
//! A row still says only which option it is. Which land and color it stands
//! for follows from the board and the order pinned below.
//!
//! The starting zones are synthetic. The echo trigger is a real one.

use super::*;
use crate::effect::PendingEffectChoice;
use crate::eternal_premodern_p2d_v1::menu_tap;

/// (land, color): a tap by the land's place in `LANDS`.
type TapV1 = (usize, ManaColor);

/// Avalanche Riders' echo is {3}{R}. All four lands have to pay, and one of
/// the last two has to add the {R}.
const LANDS: [&str; 4] = ["Forest", "Forest", "Battlefield Forge", "Karplusan Forest"];

/// The first question's taps in the order of the rows, each with the taps the
/// next question offers. None means "pay or sacrifice".
const ROWS: [(TapV1, &[TapV1]); 4] = [
    ((2, ManaColor::R), &[]),
    ((2, ManaColor::W), &[(3, ManaColor::R)]),
    ((3, ManaColor::R), &[]),
    ((3, ManaColor::G), &[(2, ManaColor::R)]),
];

/// Passes priority in `state` until `ready` holds, and lets the Riders' other
/// trigger destroy the first land it can.
fn pass_v1(state: &mut GameState, ready: impl Fn(&GameState) -> bool) {
    for _ in 0..64 {
        match engine::advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if ready(state) => return,
            Decision::CastSpellOrPass { .. } => engine::step(state, Action::Pass).unwrap(),
            Decision::ChooseTargets { legal_targets, .. } => {
                engine::step(state, Action::ChooseTarget(legal_targets[0])).unwrap();
            }
            other => panic!("on the way to the upkeep: {other:?}"),
        }
    }
    panic!("never ready");
}

/// A Cube session at the echo question of `actor`'s Avalanche Riders, whose
/// controller has `lands`.
fn at_echo_v1(actor: PlayerId, lands: &[&str]) -> (FastActorSessionV1, ObjectId, Vec<ObjectId>) {
    let opponent = actor.opponent();
    let mut state = cube_ready_v1(actor);
    put(&mut state, opponent, "Island", Zone::Battlefield);
    let riders = put(&mut state, actor, "Avalanche Riders", Zone::Hand);
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(riders, Zone::Battlefield),
    );
    pass_v1(&mut state, |state| {
        state.stack.is_empty() && state.engine.pending_triggers.is_empty()
    });
    let lands: Vec<_> = lands
        .iter()
        .map(|name| put(&mut state, actor, name, Zone::Battlefield))
        .collect();
    state.active_player = opponent;
    state.priority_player = opponent;
    state.step = Step::End;
    pass_v1(&mut state, |state| {
        state.active_player == actor
            && state.step == Step::Upkeep
            && state.stack.iter().any(|item| item.source == riders)
    });
    let mut run = RunV1::cube(label_v1("echo", actor), actor, state);
    run.pass_until("the echo question", |menu| {
        menu.iter()
            .any(|row| matches!(row, ActionSemanticV1::ChooseEffectOption { .. }))
    });
    (run.session, riders, lands)
}

/// `session`'s game saved and loaded at its live decision.
fn loaded_v1(session: &FastActorSessionV1) -> FastActorSessionV1 {
    let bytes = serde_json::to_vec(session.game_state()).unwrap();
    rebuilt_at_v1(session, serde_json::from_slice(&bytes).unwrap(), &[], &[]).unwrap()
}

/// The digests of all that a network reads of the live decision under
/// `no-state-digest-v1` and under `no-digests-v1`.
fn inputs_v1(session: &FastActorSessionV1) -> [String; 2] {
    [true, false].map(|action_digest| {
        let mut owned = OwnedV1::default();
        let decision = session
            .encode_current_flat_scoring_decision_owned_v9(
                decision_v1(session),
                &mut FlatDecisionEncoderV4::default(),
                &mut owned.buffers(),
            )
            .unwrap();
        let mut tensorizer = NativeFlatTensorizerV9::default();
        tensorizer.set_state_digest_v1(false);
        tensorizer.set_action_digest_v1(action_digest);
        let (mut tensor, mut pairs) = (NativeFlatDecisionTensorV2::default(), Vec::new());
        tensorizer
            .fill(
                FlatScoringDecisionViewV9 {
                    v4: owned.view(&decision.v4),
                    columns: &decision.columns,
                },
                &mut tensor,
                &mut pairs,
            )
            .unwrap();
        let digest = crate::expanded_deck_training_v1::no_state_digest_v1::STATE_DIGEST_COLUMNS_V1;
        assert!(tensor.state[digest].iter().all(|x| x.to_bits() == 0));
        tensor_digest_v1(&tensor, &pairs)
    })
}

/// The taps the live question's rows stand for, before the last row, which
/// sacrifices. "Pay or sacrifice" gives an empty list. `None` if no question
/// with options waits.
fn taps_v1(session: &FastActorSessionV1) -> Option<Vec<(ObjectId, ManaColor)>> {
    let pending = session.game_state().engine.pending_effect.as_ref()?;
    let Some(PendingEffectChoice::ChooseOption { options, .. }) = &pending.choice else {
        return None;
    };
    let rows = session.diagnostic_current_action_semantics().unwrap();
    assert_eq!(rows.len(), options.len());
    Some(options.iter().filter_map(menu_tap).collect())
}

fn answered_v1(session: &FastActorSessionV1, index: usize) -> FastActorSessionV1 {
    let mut next = session.clone();
    let d = decision_v1(&next);
    next.step(d.episode_id, d.step, u32::try_from(index).unwrap())
        .unwrap();
    next
}

/// Each row's tap, followed through the second tap it may need and through
/// declining. Two questions with the same inputs, in either contract, mean
/// the same.
#[test]
fn issue1793_echo_rows_mean_the_same_whenever_their_inputs_without_digests_are_equal() {
    for actor in SEATS {
        let (live, riders, lands) = at_echo_v1(actor, &LANDS);
        let taps = |rows: &[TapV1]| {
            rows.iter()
                .map(|&(land, color)| (lands[land], color))
                .collect::<Vec<_>>()
        };
        let life = |session: &FastActorSessionV1| session.game_state().players[actor.index()].life;
        let zone = |session: &FastActorSessionV1| session.game_state().objects.get(riders).zone;
        let before = life(&live);
        let mut asked = Vec::new();
        for start in [live.clone(), loaded_v1(&live)] {
            let first = taps_v1(&start).unwrap();
            assert_eq!(first, taps(&ROWS.map(|(tap, _)| tap)));
            assert_eq!(life(&start), before);
            asked.push((inputs_v1(&start), first));

            let declined = answered_v1(&start, ROWS.len());
            assert_eq!(
                (zone(&declined), life(&declined)),
                (Zone::Graveyard, before)
            );
            for (row, &((land, color), next)) in ROWS.iter().enumerate() {
                let mut branch = answered_v1(&start, row);
                let state = branch.game_state();
                let tapped = lands.iter().filter(|&&id| state.objects.get(id).tapped);
                assert_eq!(tapped.copied().collect::<Vec<_>>(), [lands[land]]);
                let mut pool = [0; 6];
                pool[color.pool_index()] = 1;
                assert_eq!(state.players[actor.index()].mana_pool, pool);
                let mut paid = before - 1;
                assert_eq!(life(&branch), paid);

                let second = taps_v1(&branch).unwrap();
                assert_eq!(second, taps(next));
                asked.push((inputs_v1(&branch), second));
                let declined = answered_v1(&branch, 1);
                assert_eq!((zone(&declined), life(&declined)), (Zone::Graveyard, paid));
                if !next.is_empty() {
                    branch = loaded_v1(&answered_v1(&branch, 0));
                    paid -= 1;
                    assert_eq!(life(&branch), paid);
                    let third = taps_v1(&branch).unwrap();
                    assert!(third.is_empty(), "pay or sacrifice");
                    asked.push((inputs_v1(&branch), third));
                }
                let done = answered_v1(&branch, 0);
                assert_eq!((zone(&done), life(&done)), (Zone::Battlefield, paid));
            }
        }
        for contract in [0, 1] {
            let mut repeated = 0;
            for (at, (inputs, meaning)) in asked.iter().enumerate() {
                for (other, other_meaning) in &asked[at + 1..] {
                    if inputs[contract] == other[contract] {
                        assert_eq!(meaning, other_meaning);
                        repeated += 1;
                    }
                }
            }
            assert!(repeated > 0, "a loaded game asks the same again");
        }
    }
}

/// The pair that collided: a board where only the Karplusan Forest's {R} pays.
/// The tap is asked at once. The old question on the same board, here made
/// from a payable one by tapping its Mountain, gives a network nothing to read.
#[test]
fn issue1793_the_old_echo_question_gives_no_input_where_the_tap_is_asked() {
    for actor in SEATS {
        let board = ["Forest", "Forest", "Forest", "Karplusan Forest", "Mountain"];
        let (payable, _, lands) = at_echo_v1(actor, &board);
        assert_eq!(taps_v1(&payable), Some(vec![]), "pay or sacrifice");
        let _ = inputs_v1(&payable);

        let mut old = payable.game_state().clone();
        old.objects.get_mut(lands[4]).tapped = true;
        assert!(rebuilt_at_v1(&payable, old, &[], &[]).is_err());

        let (asked, _, lands) = at_echo_v1(actor, &board[..4]);
        assert_eq!(taps_v1(&asked), Some(vec![(lands[3], ManaColor::R)]));
        let (tap, pay) = (inputs_v1(&asked), inputs_v1(&answered_v1(&asked, 0)));
        for contract in [0, 1] {
            assert_ne!(tap[contract], pay[contract]);
        }
        assert_eq!(tap, inputs_v1(&loaded_v1(&asked)));
    }
}
