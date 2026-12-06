use super::*;
use crate::event::{self, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::policy_observation_v6::tests::put;
use crate::state::Target;
#[allow(unused_imports)] // Some deferring sites are feature-gated.
use crate::step_bound_v1::DeferCrossingV1 as _;
fn ready(actor: PlayerId) -> GameState {
    let mut state = crate::extra_turn_v1::tests::ready(actor);
    put(&mut state, actor, "Forest", Zone::Hand);
    state
}
fn latest(state: &GameState) -> (&BatchV49, usize) {
    let index = state.engine.event_history.len() - 1;
    let CommittedEvent::ConquerorLossBatchV49 { batch } = &state.engine.event_history[index] else {
        panic!("actual physical loss operation missing");
    };
    (batch, index)
}
/// Physical genuine amount-only history; it owns no printed Conqueror trigger.
pub(crate) fn amount_only_sampler_state(actor: PlayerId) -> Option<GameState> {
    if enabled() {
        return None;
    }
    let mut state = ready(actor);
    let recorder = RecorderV49::original(&state).unwrap();
    event::propose_and_commit(&mut state, ProposedEvent::life_loss(actor.opponent(), 3));
    recorder.finish(&mut state);
    validate(&state).unwrap();
    assert!(!matches!(
        crate::engine::advance_until_decision(&mut state),
        crate::engine::Decision::Halted { .. }
    ));
    assert!(state.engine.event_log.is_empty());
    Some(state)
}
#[test]
fn absent_printing_keeps_actual_registered_operations_bytes_and_no_new_history() {
    if enabled() {
        return;
    }
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready(actor);
        let before = serde_json::to_vec(&state).unwrap();
        let hash = state.diagnostic_state_hash();
        assert!(RecorderV49::capture(&state).is_none());
        validate(&state).unwrap();
        assert_eq!(serde_json::to_vec(&state).unwrap(), before);
        assert_eq!(state.diagnostic_state_hash(), hash);
        event::propose_and_commit(&mut state, ProposedEvent::life_loss(actor.opponent(), 2));
        assert!(state
            .engine
            .event_history
            .iter()
            .all(|event| !matches!(event, CommittedEvent::ConquerorLossBatchV49 { .. })));
    }
}
#[test]
fn physical_simultaneous_losses_sum_once_per_player_and_exclude_gain_zero_and_object_damage() {
    if enabled() {
        return;
    }
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready(actor);
        let source = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        let creature = put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        // This is a physical committed-amount primitive, not a registered Conqueror trigger.
        let recorder = RecorderV49::original(&state).unwrap();
        event::propose_and_commit_batch(
            &mut state,
            vec![
                ProposedEvent::life_loss(actor.opponent(), 2),
                ProposedEvent::life_payment(actor.opponent(), 3),
                ProposedEvent::damage(source, Target::Player(actor.opponent()), 4),
                ProposedEvent::life_loss(actor, 1),
                ProposedEvent::life_gain(actor.opponent(), 2),
                ProposedEvent::life_loss(actor.opponent(), 0),
                ProposedEvent::damage(source, Target::Object(creature), 1),
            ],
        );
        recorder.finish(&mut state);
        let (batch, index) = latest(&state);
        assert_eq!(batch.amount_for(actor.opponent()).unwrap(), 9);
        assert_eq!(batch.amount_for(actor).unwrap(), 1);
        assert_eq!(batch.losses.len(), 4);
        batch.validate(&state, index).unwrap();
        let restored: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(restored, state);
        validate(&restored).unwrap();
        assert!(state
            .engine
            .event_log
            .iter()
            .all(|event| !matches!(event, CommittedEvent::ConquerorLossBatchV49 { .. })));
    }
}
#[test]
fn separate_real_loss_operations_keep_distinct_amounts_and_history_preserving_forgeries_refuse() {
    if enabled() {
        return;
    }
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready(actor);
        for amount in [2, 3] {
            let recorder = RecorderV49::original(&state).unwrap();
            event::propose_and_commit(
                &mut state,
                ProposedEvent::life_loss(actor.opponent(), amount),
            );
            recorder.finish(&mut state);
            assert_eq!(
                latest(&state).0.amount_for(actor.opponent()).unwrap(),
                amount
            );
        }
        validate(&state).unwrap();
        for case in 0..3 {
            let mut forged: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            let CommittedEvent::ConquerorLossBatchV49 { batch } =
                forged.engine.event_history.last_mut().unwrap()
            else {
                unreachable!()
            };
            match case {
                0 => batch.losses[0].amount += 1,
                1 => batch.losses[0].player = actor,
                _ => batch.history_start = 0,
            }
            let before = serde_json::to_vec(&forged).unwrap();
            assert!(crate::engine::step(&mut forged, crate::engine::Action::Pass).is_err());
            assert_eq!(serde_json::to_vec(&forged).unwrap(), before);
            let decision = crate::engine::advance_until_decision(&mut forged);
            assert!(matches!(
                decision,
                crate::engine::Decision::Halted {
                    source: ObjectId(0),
                    ..
                }
            ));
            let halted = forged.engine.halted.take();
            assert!(halted.is_some());
            assert_eq!(serde_json::to_vec(&forged).unwrap(), before);
        }
    }
}

#[test]
fn physical_prevention_records_only_actual_surviving_player_loss() {
    if enabled() {
        return;
    }
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready(actor);
        let source = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        state
            .engine
            .active_replacements
            .push(event::ActiveReplacement {
                id: 701,
                source,
                kind: event::ReplacementEffectKind::PreventNextDamage {
                    target: Target::Player(actor.opponent()),
                    remaining: 4,
                },
            });
        let recorder = RecorderV49::original(&state).unwrap();
        event::propose_and_commit(
            &mut state,
            ProposedEvent::damage(source, Target::Player(actor.opponent()), 6),
        );
        recorder.finish(&mut state);
        assert_eq!(latest(&state).0.amount_for(actor.opponent()).unwrap(), 2);
        validate(&state).unwrap();
        state
            .engine
            .active_replacements
            .push(event::ActiveReplacement {
                id: 702,
                source,
                kind: event::ReplacementEffectKind::PreventNextDamage {
                    target: Target::Player(actor.opponent()),
                    remaining: 4,
                },
            });
        let recorder = RecorderV49::original(&state).unwrap();
        let before = state.engine.event_history.len();
        event::propose_and_commit(
            &mut state,
            ProposedEvent::damage(source, Target::Player(actor.opponent()), 3),
        );
        recorder.finish(&mut state);
        assert_eq!(state.engine.event_history.len(), before);
    }
}

#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) mod future_printed {
    use super::*;
    use crate::effect::EffectOp;
    use crate::engine::{self, Action, Decision};
    use crate::mana::ManaColor;
    fn next(state: &mut GameState) -> Decision {
        let decision = engine::advance_until_decision(state);
        assert!(!matches!(decision, Decision::Halted { .. }), "{decision:?}");
        decision
    }
    pub(crate) fn finish(state: &mut GameState) {
        for _ in 0..50 {
            let decision = next(state);
            if state.stack.is_empty()
                && state.engine.pending_triggers.is_empty()
                && matches!(decision, Decision::CastSpellOrPass { .. })
            {
                return;
            }
            match decision {
                Decision::CastSpellOrPass { .. } => {
                    engine::issue_and_step_for_test(state, Action::Pass).unwrap()
                }
                Decision::OrderTriggers { pending, .. } => engine::issue_and_step_for_test(
                    state,
                    Action::OrderTriggers((0..pending.len()).collect()),
                )
                .unwrap(),
                other => panic!("actual Conqueror completion {other:?}"),
            }
        }
        panic!("actual completion missing");
    }
    pub(crate) fn paid(actor: PlayerId) -> (GameState, ObjectId) {
        let mut state = ready(actor);
        put(&mut state, actor.opponent(), "Lightning Bolt", Zone::Hand);
        let source = put(&mut state, actor, "Bloodthirsty Conqueror", Zone::Hand);
        state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 2;
        state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 3;
        assert!(
            matches!(next(&mut state), Decision::CastSpellOrPass { player, .. } if player == actor)
        );
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
        finish(&mut state);
        assert_eq!(state.objects.get(source).zone, Zone::Battlefield);
        (state, source)
    }
    fn readonly(mut state: GameState) {
        state = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        let before = serde_json::to_vec(&state).unwrap();
        assert!(engine::issue_and_step_for_test(&mut state, Action::Pass).is_err());
        assert_eq!(serde_json::to_vec(&state).unwrap(), before);
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::Halted { .. }
        ));
        assert!(state.engine.halted.take().is_some());
        assert_eq!(serde_json::to_vec(&state).unwrap(), before);
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn genuine_paid_capture_held_publication_removal_gain_and_closed_forgeries_refuse_original_journals(
    ) {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let (mut state, source) = paid(actor);
            event::propose_and_commit(&mut state, ProposedEvent::life_loss(actor.opponent(), 4));
            let mut lost = state.clone();
            lost.engine
                .event_log
                .retain(|event| !matches!(event, CommittedEvent::ConquerorCapturedV49 { .. }));
            readonly(lost);
            next(&mut state);
            let item = state
                .stack
                .iter()
                .find(|item| {
                    item.source == source
                        && matches!(
                            item.inline_effect,
                            Some(EffectOp::ConquerorGainFromCaptureV49 { .. })
                        )
                })
                .unwrap()
                .clone();
            let publication = state.engine.event_history.iter().position(|event| matches!(event, CommittedEvent::ConquerorJournalV49 { journal } if matches!(journal.as_ref(), custody::JournalV49::Published { item: published, .. } if published.as_ref() == &item))).unwrap() as u64;
            for case in 0..4 {
                let mut forged = state.clone();
                match case {
                    0 => forged
                        .stack
                        .retain(|row| row.v4.stack_item_id != item.v4.stack_item_id),
                    1 => {
                        forged.engine.event_history.remove(publication as usize);
                    }
                    2 => {
                        forged
                            .stack
                            .retain(|row| row.v4.stack_item_id != item.v4.stack_item_id);
                        let removal = forged.engine.event_history.len() as u64;
                        forged
                            .engine
                            .event_history
                            .push(CommittedEvent::ConquerorJournalV49 {
                                journal: Box::new(custody::JournalV49::Removed {
                                    publication,
                                    input: u64::MAX,
                                    countered: true,
                                }),
                            })
                            .defer_crossing_v1();
                        forged
                            .engine
                            .event_history
                            .push(CommittedEvent::ConquerorJournalV49 {
                                journal: Box::new(custody::JournalV49::Closed {
                                    removal,
                                    gain: None,
                                }),
                            })
                            .defer_crossing_v1();
                    }
                    _ => {
                        let mut changed = item.clone();
                        changed.controller = actor.opponent();
                        *forged
                            .stack
                            .iter_mut()
                            .find(|row| row.v4.stack_item_id == item.v4.stack_item_id)
                            .unwrap() = changed.clone();
                        let CommittedEvent::ConquerorJournalV49 { journal } =
                            &mut forged.engine.event_history[publication as usize]
                        else {
                            unreachable!()
                        };
                        let custody::JournalV49::Published { item, .. } = journal.as_mut() else {
                            unreachable!()
                        };
                        **item = changed;
                    }
                }
                readonly(forged);
            }
            let mut countered =
                serde_json::from_slice::<GameState>(&serde_json::to_vec(&state).unwrap()).unwrap();
            // Genuine accepted typed counter-removal primitive, not a fabricated printed spell.
            engine::counter_stack_item_by_id(&mut countered, item.v4.stack_item_id).unwrap();
            validate(&countered).unwrap();
            assert_eq!(countered.players[actor.index()].life, 20);
            finish(&mut state);
            assert_eq!(state.players[actor.index()].life, 24);
            let mut erased = state.clone();
            erased.engine.event_history.retain(|event| !matches!(event, CommittedEvent::ConquerorJournalV49 { journal } if matches!(journal.as_ref(), custody::JournalV49::GainInput { .. } | custody::JournalV49::Gain { .. } | custody::JournalV49::Closed { .. })));
            readonly(erased);
        }
    }
    #[test]
    fn genuine_paid_hatcher_conqueror_panda_gain_keeps_enclosing_replay_and_restore_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(actor);
            let conqueror = put(&mut state, actor, "Bloodthirsty Conqueror", Zone::Hand);
            let panda = put(&mut state, actor, "Fiendish Panda", Zone::Hand);
            let hatcher = put(&mut state, actor, "Drake Hatcher", Zone::Hand);
            let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
            for (object, pool) in [
                (conqueror, [(ManaColor::B, 2), (ManaColor::C, 3)]),
                (panda, [(ManaColor::B, 1), (ManaColor::W, 3)]),
                (hatcher, [(ManaColor::U, 1), (ManaColor::C, 1)]),
            ] {
                assert!(
                    matches!(next(&mut state), Decision::CastSpellOrPass { player, .. } if player == actor)
                );
                for (color, amount) in pool {
                    state.players[actor.index()].mana_pool[color.pool_index()] = amount;
                }
                engine::issue_and_step_for_test(&mut state, Action::CastSpell(object)).unwrap();
                assert!(
                    matches!(next(&mut state), Decision::CastSpellOrPass { player, .. } if player == actor)
                );
                assert!(state.engine.pending_cast.is_none());
                assert_eq!(state.objects.get(object).zone, Zone::Stack);
                assert!(state.stack.iter().any(|item| item.source == object));
                assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
                finish(&mut state);
                assert_eq!(state.objects.get(object).zone, Zone::Battlefield);
            }
            assert!(crate::drake_hatcher_v1::custody::relevant(&state));
            state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
            let Decision::ChooseTargets {
                player,
                legal_targets,
                ..
            } = next(&mut state)
            else {
                panic!("actual paid Bolt target menu absent");
            };
            assert_eq!(player, actor);
            assert!(legal_targets.contains(&Target::Player(actor.opponent())));
            engine::issue_and_step_for_test(
                &mut state,
                Action::ChooseTarget(Target::Player(actor.opponent())),
            )
            .unwrap();
            assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
            assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
            assert!(state.stack.iter().any(|item| item.source == bolt));
            for _ in 0..32 {
                let decision = next(&mut state);
                if state.stack.iter().any(|item| {
                    item.source == conqueror
                        && matches!(
                            item.inline_effect,
                            Some(EffectOp::ConquerorGainFromCaptureV49 { .. })
                        )
                }) {
                    break;
                }
                match decision {
                    Decision::CastSpellOrPass { .. } => {
                        engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
                    }
                    Decision::OrderTriggers { pending, .. } => engine::issue_and_step_for_test(
                        &mut state,
                        Action::OrderTriggers((0..pending.len()).collect()),
                    )
                    .unwrap(),
                    other => panic!("paid Bolt/Conqueror publication {other:?}"),
                }
            }
            assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
            let item = state
                .stack
                .iter()
                .find(|item| {
                    item.source == conqueror
                        && matches!(
                            item.inline_effect,
                            Some(EffectOp::ConquerorGainFromCaptureV49 { .. })
                        )
                })
                .unwrap()
                .clone();
            assert_eq!(item.controller, actor);
            assert!(custody::acquire(&state, &item).unwrap().is_some());
            let before = state.clone();
            let mut foreign = item.clone();
            foreign.controller = actor.opponent();
            assert!(custody::acquire(&state, &foreign).is_err());
            assert_eq!(state, before);
            let mut restored: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            for game in [&mut state, &mut restored] {
                finish(game);
                validate(game).unwrap();
                crate::drake_hatcher_v1::custody::validate(game).unwrap();
                crate::fiendish_panda_v1::validate_state(game).unwrap();
                assert_eq!(game.players[actor.index()].life, 23);
                assert_eq!(game.players[actor.opponent().index()].life, 17);
                assert_eq!(game.objects.get(panda).counters.plus1_plus1, 1);
                assert_eq!(
                    game.engine
                        .event_history
                        .iter()
                        .filter(|event| matches!(event,
                    CommittedEvent::LifeGain { player, amount: 3 } if *player == actor))
                        .count(),
                    1
                );
                assert!(game
                    .engine
                    .event_history
                    .iter()
                    .any(|event| matches!(event, CommittedEvent::DrakeJournalV1 { .. })));
                assert!(game.engine.halted.is_none());
            }
            assert_eq!(state, restored);
            let sidecar = state
                .engine
                .event_history
                .iter()
                .position(|event| {
                    matches!(event, CommittedEvent::ConquerorGainReplayBorrowV49 { .. })
                })
                .unwrap();
            assert_eq!(
                state
                    .engine
                    .event_history
                    .iter()
                    .filter(|event| matches!(
                        event,
                        CommittedEvent::ConquerorGainReplayBorrowV49 { .. }
                    ))
                    .count(),
                1
            );
            for case in 0..7 {
                let mut bad = state.clone();
                match case {
                    0 => {
                        bad.engine.event_history.remove(sidecar);
                    }
                    1 => {
                        bad.engine
                            .event_history
                            .push(bad.engine.event_history[sidecar].clone())
                            .defer_crossing_v1();
                    }
                    2 => {
                        bad.engine.event_history.swap(sidecar, sidecar + 1);
                    }
                    3 => {
                        let CommittedEvent::ConquerorGainReplayBorrowV49 {
                            input_history_index,
                            ..
                        } = &mut bad.engine.event_history[sidecar]
                        else {
                            unreachable!()
                        };
                        *input_history_index = u64::MAX;
                    }
                    4 | 5 => {
                        // Negative serialized receipt edits. These do not mint
                        // a positive Runner or bypass a real native operation.
                        let mut value =
                            serde_json::to_value(&bad.engine.event_history[sidecar]).unwrap();
                        let runner = &mut value["ConquerorGainReplayBorrowV49"]["borrow"]["runner"];
                        if case == 4 {
                            *runner = serde_json::Value::Null;
                        } else {
                            let rows = runner["original_stack"].as_array_mut().unwrap();
                            let row = rows
                                .iter_mut()
                                .find(|row| {
                                    row["source"] == serde_json::to_value(conqueror).unwrap()
                                })
                                .unwrap();
                            row["controller"] = serde_json::to_value(actor.opponent()).unwrap();
                        }
                        bad.engine.event_history[sidecar] = serde_json::from_value(value).unwrap();
                    }
                    _ => {
                        bad.engine
                            .event_log
                            .push(bad.engine.event_history[sidecar].clone());
                    }
                }
                let before = bad.clone();
                assert!(validate(&bad).is_err(), "sidecar corruption {case}");
                assert_eq!(bad, before);
                readonly(bad);
            }

            // Exercise the actual earlier positive paid fixture with no Drake:
            // its gain retains the original V49 path and has no new sidecar.
            let (mut plain, _) = paid(actor);
            assert!(!crate::drake_hatcher_v1::custody::relevant(&plain));
            event::propose_and_commit(&mut plain, ProposedEvent::life_loss(actor.opponent(), 4));
            finish(&mut plain);
            validate(&plain).unwrap();
            assert_eq!(plain.players[actor.index()].life, 24);
            assert!(plain.engine.event_history.iter().all(|event| !matches!(
                event,
                CommittedEvent::ConquerorGainReplayBorrowV49 { .. }
            )));
            let mut orphan = plain.clone();
            orphan
                .engine
                .event_history
                .push(state.engine.event_history[sidecar].clone())
                .defer_crossing_v1();
            let before = orphan.clone();
            assert!(validate(&orphan).is_err());
            assert_eq!(orphan, before);
        }
    }

    /// Issue 753: a Banishing Light that holds a card makes every Advance run
    /// under an enclosing linked operation Runner, so the real gain commits
    /// directly. The saved gain world never serializes that Runner, so its
    /// replay must borrow it, as the Drake path does, or the replay wraps the
    /// gain in a new Event operation and custody refuses the genuine game.
    #[test]
    fn genuine_paid_gain_while_banishing_light_holds_a_card_replays_under_its_runner_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let (mut state, conqueror) = paid(actor);
            let held = put(
                &mut state,
                actor.opponent(),
                "Healer's Hawk",
                Zone::Battlefield,
            );
            let banishing = put(&mut state, actor, "Banishing Light", Zone::Hand);
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(banishing, Zone::Battlefield),
            );
            assert!(
                matches!(next(&mut state), Decision::ChooseTargets { player, legal_targets, .. }
                if player == actor && legal_targets.contains(&Target::Object(held)))
            );
            engine::issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(held)))
                .unwrap();
            finish(&mut state);
            assert_eq!(state.objects.get(held).zone, Zone::Exile);
            assert!(!state.engine.linked_exile_records.is_empty());
            assert!(!crate::drake_hatcher_v1::custody::relevant(&state));
            validate(&state).unwrap();
            event::propose_and_commit(&mut state, ProposedEvent::life_loss(actor.opponent(), 4));
            let mut restored: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            for game in [&mut state, &mut restored] {
                finish(game);
                assert!(game.engine.halted.is_none());
                assert_eq!(game.players[actor.index()].life, 24);
                assert_eq!(
                    game.engine
                        .event_history
                        .iter()
                        .filter(|event| matches!(event,
                    CommittedEvent::LifeGain { player, amount: 4 } if *player == actor))
                        .count(),
                    1
                );
                assert!(!game.engine.event_history.iter().any(|event| matches!(
                    event,
                    CommittedEvent::BanishingAuraOperationStartedV1 { operation, .. }
                    if matches!(operation.as_ref(),
                        crate::linked_aura_operation_v1::OperationV1::Event(
                            ProposedEvent::LifeGain(_)
                        ))
                )));
                validate(game).unwrap();
            }
            assert_eq!(state, restored);
            assert!(state.stack.iter().all(|item| item.source != conqueror));
            let sidecars = state
                .engine
                .event_history
                .iter()
                .enumerate()
                .filter(|(_, event)| {
                    matches!(event, CommittedEvent::ConquerorGainReplayBorrowV49 { .. })
                })
                .map(|(at, _)| at)
                .collect::<Vec<_>>();
            let [sidecar] = sidecars.as_slice() else {
                panic!("one Runner borrow for the Banishing gain: {sidecars:?}");
            };
            let sidecar = *sidecar;
            // The completed game, sidecar included, restores and validates.
            let mut completed: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            assert_eq!(completed, state);
            validate(&completed).unwrap();
            assert!(!matches!(next(&mut completed), Decision::Halted { .. }));
            for case in 0..5 {
                let mut bad = state.clone();
                if case == 0 {
                    // Erase the sidecar and keep every later journal index
                    // coherent, so the refusal comes from the Runner-less
                    // replay itself, not from a shifted journal position.
                    bad.engine.event_history.remove(sidecar);
                    for at in sidecar..bad.engine.event_history.len() {
                        let CommittedEvent::ConquerorJournalV49 { journal } =
                            &mut bad.engine.event_history[at]
                        else {
                            continue;
                        };
                        match journal.as_mut() {
                            custody::JournalV49::Gain {
                                gain_history_index, ..
                            } if *gain_history_index > sidecar as u64 => {
                                *gain_history_index -= 1;
                            }
                            custody::JournalV49::Closed {
                                gain: Some(gain), ..
                            } if *gain > sidecar as u64 => *gain -= 1,
                            _ => {}
                        }
                    }
                    assert_eq!(
                        validate(&bad),
                        Err("Conqueror gain and its actual downstream captures changed".into())
                    );
                } else {
                    let mut value =
                        serde_json::to_value(&bad.engine.event_history[sidecar]).unwrap();
                    let runner = &mut value["ConquerorGainReplayBorrowV49"]["borrow"]["runner"];
                    let refusal = match case {
                        1 => {
                            *runner = serde_json::Value::Null;
                            "Conqueror gain replay borrow lost its Runner"
                        }
                        2 => {
                            runner["original_sha256"] = serde_json::json!("v2:not-a-digest");
                            "Conqueror gain replay Runner lost its origin digest"
                        }
                        3 => {
                            runner["original_history_len"] = serde_json::json!(0);
                            "Conqueror gain replay Runner began outside its resolution"
                        }
                        _ => {
                            runner["original_history_len"] = serde_json::json!(u32::MAX);
                            "Conqueror gain replay Runner began outside its resolution"
                        }
                    };
                    bad.engine.event_history[sidecar] = serde_json::from_value(value).unwrap();
                    assert_eq!(validate(&bad), Err(refusal.into()));
                }
                let before = bad.clone();
                assert!(
                    validate(&bad).is_err(),
                    "Banishing sidecar corruption {case}"
                );
                assert_eq!(bad, before);
                readonly(bad);
            }
        }
    }

    /// Issue 753 review: a Heraldic Banner in hand also makes every Advance
    /// own a Runner, but a Runner-less replay of a plain gain commits the same
    /// lone LifeGain. That gain records no sidecar, so its history and its
    /// serialized state keep the bytes they had before the fix. The printed
    /// digests are compared with a run of this test at main.
    #[test]
    fn genuine_paid_gain_with_heraldic_banner_in_hand_records_no_runner_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let (mut state, _) = paid(actor);
            put(&mut state, actor, "Heraldic Banner", Zone::Hand);
            assert!(!crate::drake_hatcher_v1::custody::relevant(&state));
            assert!(state.engine.linked_exile_records.is_empty());
            assert!(crate::linked_aura_operation_v1::needs_surrounding_operation_owner(&state));
            event::propose_and_commit(&mut state, ProposedEvent::life_loss(actor.opponent(), 4));
            finish(&mut state);
            validate(&state).unwrap();
            assert!(state.engine.halted.is_none());
            assert_eq!(state.players[actor.index()].life, 24);
            assert!(state.engine.event_history.iter().any(|event| matches!(
                event,
                CommittedEvent::ConquerorJournalV49 { journal }
                if matches!(journal.as_ref(), custody::JournalV49::Gain { .. })
            )));
            assert!(state.engine.event_history.iter().all(|event| !matches!(
                event,
                CommittedEvent::ConquerorGainReplayBorrowV49 { .. }
            )));
            use sha2::Digest as _;
            let bytes = serde_json::to_vec(&state).unwrap();
            let events = state.engine.event_history.iter().collect::<Vec<_>>();
            let history = serde_json::to_vec(&events).unwrap();
            eprintln!(
                "issue753 banner {actor:?}: history {} events sha256 {:x}, state sha256 {:x}",
                state.engine.event_history.len(),
                sha2::Sha256::digest(&history),
                sha2::Sha256::digest(&bytes),
            );
        }
    }

    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn original_post_event_universe_prevents_coherent_derived_observer_erasure_and_supports_simultaneous_departure(
    ) {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let (mut state, source) = paid(actor);
            event::propose_and_commit(&mut state, ProposedEvent::life_loss(actor.opponent(), 2));
            let mut forged = state.clone();
            for event in &mut forged.engine.event_history {
                if let CommittedEvent::ConquerorLossBatchV49 { batch } = event {
                    batch.observers.clear();
                }
            }
            forged
                .engine
                .event_history
                .retain(|event| !matches!(event, CommittedEvent::ConquerorCapturedV49 { .. }));
            forged
                .engine
                .event_log
                .retain(|event| !matches!(event, CommittedEvent::ConquerorCapturedV49 { .. }));
            readonly(forged);
            for reverse in [false, true] {
                let (mut simultaneous, original) = paid(actor);
                let mut packets = vec![
                    ProposedEvent::zone_change(original, Zone::Graveyard),
                    ProposedEvent::life_loss(actor.opponent(), 3),
                ];
                if reverse {
                    packets.reverse();
                }
                event::propose_and_commit_batch(&mut simultaneous, packets);
                assert_eq!(simultaneous.objects.get(original).zone, Zone::Graveyard);
                assert!(!simultaneous
                    .engine
                    .event_history
                    .iter()
                    .any(|event| matches!(event, CommittedEvent::ConquerorCapturedV49 { .. })));
                validate(&simultaneous).unwrap();
            }
            assert_eq!(state.objects.get(source).zone, Zone::Battlefield);
        }
    }
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn registered_catalog_without_actual_observer_keeps_ordinary_loss_and_legacy_projection_both_seats()
{
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut automatic = ready(actor);
        let before_life = automatic.players[actor.opponent().index()].life;
        // Real ordinary event, with no printed Conqueror observer.
        crate::event::propose_and_commit(
            &mut automatic,
            ProposedEvent::life_loss(actor.opponent(), 3),
        );
        assert_eq!(
            automatic.players[actor.opponent().index()].life,
            before_life - 3
        );
        assert!(!has_history(&automatic));
        assert!(automatic.engine.event_history.iter().any(|event|
            matches!(event, CommittedEvent::LifeLoss { player, amount:3, .. } if *player==actor.opponent())));
        require_legacy_consumer(&automatic).unwrap();
        let projection = crate::rl::observe_v1(&automatic, actor, 0).unwrap();
        for restored in [
            automatic.clone(),
            serde_json::from_slice(&serde_json::to_vec(&automatic).unwrap()).unwrap(),
        ] {
            let before = serde_json::to_vec(&restored).unwrap();
            validate(&restored).unwrap();
            assert_eq!(
                crate::rl::observe_v1(&restored, actor, 0).unwrap(),
                projection
            );
            require_legacy_visible(&restored, Some(actor)).unwrap();
            assert_eq!(serde_json::to_vec(&restored).unwrap(), before);
        }
    }
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn visible_partial_conqueror_refuses_legacy_without_unknown_opponent_identity_leak_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut unknown = ready(actor);
        let source = put(
            &mut unknown,
            actor.opponent(),
            "Bloodthirsty Conqueror",
            Zone::Hand,
        );
        let mut alternative = ready(actor);
        put(
            &mut alternative,
            actor.opponent(),
            "Lightning Bolt",
            Zone::Hand,
        );
        for branch in [&mut unknown, &mut alternative] {
            event::propose_and_commit(branch, ProposedEvent::life_loss(actor.opponent(), 1));
            assert!(!has_history(branch));
        }
        assert_eq!(
            crate::rl::observe_v1(&unknown, actor, 0).unwrap(),
            crate::rl::observe_v1(&alternative, actor, 0).unwrap()
        );
        let before = serde_json::to_vec(&unknown).unwrap();
        assert!(crate::rl::observe_v1(&unknown, actor.opponent(), 0).is_err());
        assert_eq!(serde_json::to_vec(&unknown).unwrap(), before);
        event::propose_and_commit(
            &mut unknown,
            ProposedEvent::zone_change(source, Zone::Battlefield),
        );
        let before = serde_json::to_vec(&unknown).unwrap();
        assert!(require_legacy_consumer(&unknown).is_err());
        assert_eq!(serde_json::to_vec(&unknown).unwrap(), before);
        event::propose_and_commit(&mut unknown, ProposedEvent::life_loss(actor, 2));
        assert!(has_history(&unknown));
        event::propose_and_commit(
            &mut unknown,
            ProposedEvent::zone_change(source, Zone::Graveyard),
        );
        for restored in [
            unknown.clone(),
            serde_json::from_slice(&serde_json::to_vec(&unknown).unwrap()).unwrap(),
        ] {
            let before = serde_json::to_vec(&restored).unwrap();
            assert!(require_legacy_consumer(&restored).is_err());
            assert!(crate::rl::observe_v1(&restored, actor, 0).is_err());
            assert_eq!(serde_json::to_vec(&restored).unwrap(), before);
        }
    }
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn ordinary_losses_before_paid_entry_and_after_departure_keep_owned_input_completeness_both_seats()
{
    use crate::engine::{self, Action, Decision};
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready(actor);
        event::propose_and_commit(&mut state, ProposedEvent::life_loss(actor.opponent(), 1));
        assert!(!has_history(&state));
        let source = put(&mut state, actor, "Bloodthirsty Conqueror", Zone::Hand);
        state.players[actor.index()].mana_pool[crate::mana::ManaColor::C.pool_index()] = 3;
        state.players[actor.index()].mana_pool[crate::mana::ManaColor::B.pool_index()] = 2;
        assert!(
            matches!(engine::advance_until_decision(&mut state),Decision::CastSpellOrPass{player,..} if player==actor)
        );
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
        future_printed::finish(&mut state);
        assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
        assert_eq!(state.objects.get(source).zone, Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::life_loss(actor.opponent(), 2));
        validate(&state).unwrap();
        let mut erased = state.clone();
        // Preserve the independent real input and original loss. Only the
        // derived batch is removed, so every owning phase must still refuse.
        for event in &mut erased.engine.event_history {
            if matches!(event, CommittedEvent::ConquerorLossBatchV49 { .. }) {
                *event = CommittedEvent::Tap { object: source };
            }
        }
        let before = serde_json::to_vec(&erased).unwrap();
        assert!(validate(&erased).is_err());
        assert_eq!(serde_json::to_vec(&erased).unwrap(), before);
        future_printed::finish(&mut state);
        assert_eq!(state.players[actor.index()].life, 22);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(source, Zone::Graveyard),
        );
        let count = state
            .engine
            .event_history
            .iter()
            .filter(|event| matches!(event, CommittedEvent::ConquerorObserverInputV49 { .. }))
            .count();
        event::propose_and_commit(&mut state, ProposedEvent::life_loss(actor.opponent(), 3));
        assert_eq!(
            state
                .engine
                .event_history
                .iter()
                .filter(|event| matches!(event, CommittedEvent::ConquerorObserverInputV49 { .. }))
                .count(),
            count
        );
        validate(&state).unwrap();
        let restored: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        validate(&restored).unwrap();
        assert_eq!(restored, state);
        assert!(require_legacy_consumer(&restored).is_err());
    }
}
