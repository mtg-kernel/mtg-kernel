use super::*;
use crate::policy_observation_v6::tests::ready_state_for;

#[test]
fn registered_absence_preserves_proposal_and_state_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let state = ready_state_for(actor);
        let before = serde_json::to_vec(&state).unwrap();
        let mut damage =
            match ProposedEvent::damage(ObjectId(0), Target::Player(actor.opponent()), 3) {
                ProposedEvent::Damage(d) => d,
                _ => unreachable!(),
            };
        let original = damage.clone();
        replace(&state, &mut damage).unwrap();
        assert_eq!(damage, original);
        assert!(!requires_successor(&state));
        assert_eq!(serde_json::to_vec(&state).unwrap(), before);
    }
}

#[test]
fn absent_combat_successor_does_not_publish_or_mutate_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state_for(actor);
        let before = serde_json::to_vec(&state).unwrap();
        let hash = state.state_hash();
        assert!(!combat::begin(
            &mut state,
            &[ProposedEvent::damage(
                ObjectId(0),
                Target::Player(actor.opponent()),
                3
            )],
            false
        )
        .unwrap());
        combat::validate(&state).unwrap();
        assert!(combat::decision(&state).unwrap().is_none());
        assert_eq!(serde_json::to_vec(&state).unwrap(), before);
        assert_eq!(state.state_hash(), hash);
    }
}

#[test]
fn absent_applied_multiplier_wrapper_contributes_no_hash_bytes() {
    use std::hash::{Hash, Hasher};
    #[derive(Default)]
    struct Bytes(Vec<u8>);
    impl Hasher for Bytes {
        fn finish(&self) -> u64 {
            0
        }
        fn write(&mut self, b: &[u8]) {
            self.0.extend_from_slice(b);
        }
    }
    let mut h = Bytes::default();
    ordering::AppliedMultipliersV38::default().hash(&mut h);
    ordering::PreparedBatchOptionsV38::default().hash(&mut h);
    combat::StateV38::default().hash(&mut h);
    assert!(h.0.is_empty());
}

#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
mod future_printed {
    use super::*;
    use crate::engine::{self, Action, Decision};
    use crate::event::{self, CommittedEvent};
    use crate::mana::ManaColor;
    use crate::policy_observation_v6::tests::put;
    fn ready(actor: PlayerId) -> GameState {
        let mut state = ready_state_for(actor);
        for player in [actor, actor.opponent()] {
            for _ in 0..12 {
                put(&mut state, player, "Forest", Zone::Library);
            }
        }
        state
    }
    fn finish(state: &mut GameState) {
        for _ in 0..20 {
            // Target or equip selection can leave automatic publication work
            // even while the stack is empty. Finalize before checking closure.
            let decision = engine::advance_until_decision(state);
            if state.stack.is_empty()
                && state.engine.pending_cast.is_none()
                && state.engine.pending_activation.is_none()
                && state.engine.pending_effect.is_none()
                && state.engine.pending_triggers.is_empty()
            {
                assert!(
                    matches!(decision, Decision::CastSpellOrPass { .. }),
                    "actual finished priority: {decision:?}"
                );
                return;
            }
            match decision {
                Decision::CastSpellOrPass { .. } => {
                    engine::issue_and_step_for_test(state, Action::Pass).unwrap()
                }
                Decision::ChooseEffectOption {
                    option_count: 1, ..
                } if crate::effect::crystal_prevention_v1::is_choice(state) => {
                    // The real one-option replacement prompt is a forced
                    // choice, including a sole Twinflame doubling operation.
                    engine::issue_and_step_for_test(state, Action::ChooseEffectOption(0)).unwrap();
                }
                _ => panic!("actual unfinished stack or activation: {decision:?}"),
            }
        }
        panic!("actual stack did not finish")
    }
    fn cast(state: &mut GameState, actor: PlayerId) -> ObjectId {
        let source = put(state, actor, "Twinflame Tyrant", Zone::Hand);
        assert!(owns_definition(state.objects.get(source).card_def));
        let before = serde_json::to_vec(state).unwrap();
        assert!(engine::issue_and_step_for_test(state, Action::CastSpell(source)).is_err());
        assert_eq!(serde_json::to_vec(state).unwrap(), before);
        state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 3;
        state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 2;
        engine::issue_and_step_for_test(state, Action::CastSpell(source)).unwrap();
        finish(state);
        assert_eq!(state.objects.get(source).zone, Zone::Battlefield);
        source
    }
    fn bolt(state: &mut GameState, actor: PlayerId, target: Target) {
        let source = put(state, actor, "Lightning Bolt", Zone::Hand);
        state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        engine::issue_and_step_for_test(state, Action::CastSpell(source)).unwrap();
        engine::issue_and_step_for_test(state, Action::ChooseTarget(target)).unwrap();
        finish(state);
        assert_eq!(state.objects.get(source).zone, Zone::Graveyard);
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn actual_cast_player_damage_multiple_live_sources_and_restore_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(actor);
            let tyrant = cast(&mut state, actor);
            let baseline = state.players[actor.opponent().index()].life;
            let saved = serde_json::to_vec(&state).unwrap();
            let mut restored = serde_json::from_slice(&saved).unwrap();
            for branch in [&mut state, &mut restored] {
                bolt(branch, actor, Target::Player(actor.opponent()));
                assert_eq!(branch.players[actor.opponent().index()].life, baseline - 6);
                assert!(crate::rl::observe_v1(branch, actor, 0).is_err());
                assert!(crate::rl::observe_v2(
                    branch,
                    &crate::surface_v2::HarnessSurfaceV2::new(),
                    actor,
                    0
                )
                .is_err());
            }
            assert_eq!(
                serde_json::to_vec(&state).unwrap(),
                serde_json::to_vec(&restored).unwrap()
            );
            cast(&mut state, actor);
            let before = state.players[actor.opponent().index()].life;
            bolt(&mut state, actor, Target::Player(actor.opponent()));
            assert_eq!(state.players[actor.opponent().index()].life, before - 12);
            assert_eq!(controller(&state, tyrant), Some(actor));
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn actual_damage_recipient_control_zero_combat_and_consumable_order_refusal_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(actor);
            cast(&mut state, actor);
            let own = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
            let enemy = put(
                &mut state,
                actor.opponent(),
                "Shivan Dragon",
                Zone::Battlefield,
            );
            // Typed accepted combat packet, not a claimed attack declaration.
            let mut combat = match ProposedEvent::damage(own, Target::Object(enemy), 1) {
                ProposedEvent::Damage(d) => d,
                _ => unreachable!(),
            };
            combat.is_combat = true;
            event::propose_and_commit_batch(&mut state, vec![ProposedEvent::Damage(combat)]);
            assert_eq!(state.objects.get(enemy).damage, 2);
            event::propose_and_commit(
                &mut state,
                ProposedEvent::damage(own, Target::Object(own), 1),
            );
            assert_eq!(state.objects.get(own).damage, 1);
            let before = state.engine.event_history.len();
            event::propose_and_commit(
                &mut state,
                ProposedEvent::damage(own, Target::Object(enemy), 0),
            );
            assert!(!state.engine.event_history[before..]
                .iter()
                .any(|e| matches!(e, CommittedEvent::Damage{ amount, .. } if *amount != 0)));
            state
                .engine
                .active_replacements
                .push(event::ActiveReplacement {
                    id: 90_038,
                    source: enemy,
                    kind: event::ReplacementEffectKind::PreventNextDamage {
                        target: Target::Object(enemy),
                        remaining: 2,
                    },
                });
            let before = serde_json::to_vec(&state).unwrap();
            let proposal = ProposedEvent::damage(own, Target::Object(enemy), 3);
            assert!(event::apply_replacements(&mut state, proposal).is_none());
            let halted = state.engine.halted.take();
            assert!(halted.is_some());
            assert_eq!(serde_json::to_vec(&state).unwrap(), before);
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn genuine_bolt_owned_scalar_order_has_zero_or_three_damage_and_retained_input_proof_both_seats(
    ) {
        use crate::effect::crystal_prevention_v1::PreventionV1;
        use crate::effect::{EffectOptionChoicePurpose, PendingEffectChoice};
        for actor in [PlayerId::P0, PlayerId::P1] {
            for double_first in [false, true] {
                let mut state = ready(actor);
                cast(&mut state, actor);
                let recipient = put(
                    &mut state,
                    actor.opponent(),
                    "Shivan Dragon",
                    Zone::Battlefield,
                );
                // Genuine existing numeric shield primitive; no counterfeit spell producer.
                state
                    .engine
                    .active_replacements
                    .push(event::ActiveReplacement {
                        id: 90_039,
                        source: recipient,
                        kind: event::ReplacementEffectKind::PreventNextDamage {
                            target: Target::Object(recipient),
                            remaining: 3,
                        },
                    });
                let spell = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
                state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
                engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
                engine::issue_and_step_for_test(
                    &mut state,
                    Action::ChooseTarget(Target::Object(recipient)),
                )
                .unwrap();
                for _ in 0..12 {
                    let decision = engine::advance_until_decision(&mut state);
                    if state.engine.pending_effect.as_ref().is_some_and(|p| {
                        matches!(
                            p.choice,
                            Some(PendingEffectChoice::ChooseOption {
                                purpose: EffectOptionChoicePurpose::CrystalPreventionV1 { .. },
                                ..
                            })
                        )
                    }) {
                        assert!(matches!(decision, Decision::ChooseEffectOption { .. }));
                        break;
                    }
                    assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
                    engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
                }
                let bytes = serde_json::to_vec(&state).unwrap();
                let mut restored: GameState = serde_json::from_slice(&bytes).unwrap();
                for branch in [&mut state, &mut restored] {
                    let pending = branch.engine.pending_effect.as_ref().unwrap();
                    let Some(PendingEffectChoice::ChooseOption {
                        player,
                        purpose: EffectOptionChoicePurpose::CrystalPreventionV1 { choice },
                        ..
                    }) = pending.choice.as_ref()
                    else {
                        panic!("actual affected-player order")
                    };
                    assert_eq!(*player, actor.opponent());
                    let index = choice
                        .options
                        .iter()
                        .position(|o| {
                            if double_first {
                                matches!(o, PreventionV1::Multiplier(_))
                            } else {
                                matches!(o, PreventionV1::Replacement(_))
                            }
                        })
                        .unwrap();
                    engine::issue_and_step_for_test(
                        branch,
                        Action::ChooseEffectOption(index as u16),
                    )
                    .unwrap();
                    if double_first {
                        let Some(PendingEffectChoice::ChooseOption {
                            purpose: EffectOptionChoicePurpose::CrystalPreventionV1 { choice },
                            ..
                        }) = branch
                            .engine
                            .pending_effect
                            .as_ref()
                            .unwrap()
                            .choice
                            .as_ref()
                        else {
                            panic!("real remaining shield")
                        };
                        assert_eq!(choice.remaining_amount, 6);
                        assert_eq!(choice.applied_multipliers.0.len(), 1);
                        assert_eq!(choice.options.len(), 1);
                        engine::issue_and_step_for_test(branch, Action::ChooseEffectOption(0))
                            .unwrap();
                    }
                    finish(branch);
                    assert_eq!(
                        branch.objects.get(recipient).damage,
                        if double_first { 3 } else { 0 }
                    );
                    assert_eq!(branch.objects.get(spell).zone, Zone::Graveyard);
                    crate::effect::validate_pending_effect_choice(branch).unwrap();
                }
                assert_eq!(
                    serde_json::to_vec(&state).unwrap(),
                    serde_json::to_vec(&restored).unwrap()
                );
                for input in [true, false] {
                    let mut bad: GameState =
                        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
                    let index = bad
                        .engine
                        .event_history
                        .iter()
                        .position(|e| {
                            if input {
                                matches!(e, CommittedEvent::TwinflameReplacementInputV38 { .. })
                            } else {
                                matches!(e, CommittedEvent::TwinflameReplacementOperationV38 { .. })
                            }
                        })
                        .unwrap();
                    bad.engine.event_history[index] = CommittedEvent::LifeGain {
                        player: actor,
                        amount: 0,
                    };
                    let before = serde_json::to_vec(&bad).unwrap();
                    assert!(engine::issue_and_step_for_test(&mut bad, Action::Pass).is_err());
                    assert_eq!(serde_json::to_vec(&bad).unwrap(), before);
                }
            }
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn genuine_bushwhack_batch_orders_both_players_before_damage_and_binds_outcomes_both_seats() {
        use crate::effect::crystal_prevention_v1::PreventionV1;
        use crate::effect::{EffectOptionChoicePurpose, PendingEffectChoice};
        for actor in [PlayerId::P0, PlayerId::P1] {
            for double_first in [false, true] {
                let mut state = ready(actor);
                cast(&mut state, actor);
                // The second active printing is a physical opposing static operand.
                // The actual spell and both fight participants use registered definitions.
                put(
                    &mut state,
                    actor.opponent(),
                    "Twinflame Tyrant",
                    Zone::Battlefield,
                );
                let fighters = [
                    put(&mut state, actor, "Shivan Dragon", Zone::Battlefield),
                    put(
                        &mut state,
                        actor.opponent(),
                        "Shivan Dragon",
                        Zone::Battlefield,
                    ),
                ];
                for (slot, fighter) in fighters.iter().enumerate() {
                    state.objects.get_mut(*fighter).v4.lifelink_keyword_counters = 1;
                    state
                        .engine
                        .active_replacements
                        .push(event::ActiveReplacement {
                            id: 90_040 + slot as u32,
                            source: *fighter,
                            kind: event::ReplacementEffectKind::PreventNextDamage {
                                target: Target::Object(*fighter),
                                remaining: 5,
                            },
                        });
                }
                let spell = put(&mut state, actor, "Bushwhack", Zone::Hand);
                state.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = 1;
                engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
                assert!(matches!(
                    engine::advance_until_decision(&mut state),
                    Decision::ChooseSpellMode { .. }
                ));
                engine::issue_and_step_for_test(&mut state, Action::ChooseSpellMode(1)).unwrap();
                for fighter in fighters {
                    assert!(
                        matches!(engine::advance_until_decision(&mut state), Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&Target::Object(fighter)))
                    );
                    engine::issue_and_step_for_test(
                        &mut state,
                        Action::ChooseTarget(Target::Object(fighter)),
                    )
                    .unwrap();
                }
                for _ in 0..12 {
                    let decision = engine::advance_until_decision(&mut state);
                    if state.engine.pending_effect.as_ref().is_some_and(|p| {
                        matches!(
                            p.choice,
                            Some(PendingEffectChoice::ChooseOption {
                                purpose: EffectOptionChoicePurpose::CrystalPreventionV1 { .. },
                                ..
                            })
                        )
                    }) {
                        assert!(matches!(decision, Decision::ChooseEffectOption { .. }));
                        break;
                    }
                    assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
                    engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
                }
                let lives = state.players.each_ref().map(|p| p.life);
                let before = serde_json::to_vec(&state).unwrap();
                let mut replay: GameState = serde_json::from_slice(&before).unwrap();
                for branch in [&mut state, &mut replay] {
                    for chooser in [actor, actor.opponent()] {
                        let Some(PendingEffectChoice::ChooseOption {
                            player,
                            purpose: EffectOptionChoicePurpose::CrystalPreventionV1 { choice },
                            ..
                        }) = branch
                            .engine
                            .pending_effect
                            .as_ref()
                            .unwrap()
                            .choice
                            .as_ref()
                        else {
                            panic!("real affected batch menu")
                        };
                        assert_eq!(*player, chooser);
                        assert!(fighters
                            .iter()
                            .all(|id| branch.objects.get(*id).damage == 0));
                        assert_eq!(branch.players.each_ref().map(|p| p.life), lives);
                        let option = choice
                            .options
                            .iter()
                            .position(|option| {
                                if double_first {
                                    matches!(option, PreventionV1::Multiplier(_))
                                } else {
                                    matches!(option, PreventionV1::Replacement(_))
                                }
                            })
                            .unwrap();
                        engine::issue_and_step_for_test(
                            branch,
                            Action::ChooseEffectOption(option as u16),
                        )
                        .unwrap();
                        if double_first {
                            engine::issue_and_step_for_test(branch, Action::ChooseEffectOption(0))
                                .unwrap();
                        }
                    }
                    finish(branch);
                    assert_eq!(branch.objects.get(spell).zone, Zone::Graveyard);
                    for fighter in fighters {
                        let dealt = branch
                            .engine
                            .event_history
                            .iter()
                            .filter_map(|event| match event {
                                CommittedEvent::Damage { target, amount, .. }
                                    if *target == Target::Object(fighter) =>
                                {
                                    Some(*amount)
                                }
                                _ => None,
                            })
                            .sum::<i32>();
                        assert_eq!(dealt, if double_first { 5 } else { 0 });
                        assert_eq!(
                            branch.objects.get(fighter).zone,
                            if double_first {
                                Zone::Graveyard
                            } else {
                                Zone::Battlefield
                            }
                        );
                        // Lethal damage moves a fighter to a new graveyard
                        // incarnation, whose damage marks are cleared.
                        assert_eq!(branch.objects.get(fighter).damage, 0);
                    }
                    for player in [actor, actor.opponent()] {
                        assert_eq!(
                            branch.players[player.index()].life,
                            lives[player.index()] + if double_first { 5 } else { 0 }
                        );
                    }
                    crate::effect::validate_pending_effect_choice(branch).unwrap();
                }
                assert_eq!(
                    serde_json::to_vec(&state).unwrap(),
                    serde_json::to_vec(&replay).unwrap()
                );
                for kind in 0..3 {
                    let mut malformed: GameState =
                        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
                    let at = malformed
                        .engine
                        .event_history
                        .iter()
                        .position(|event| match kind {
                            0 => matches!(event, CommittedEvent::CrystalBatchPreparedV3 { .. }),
                            1 => {
                                matches!(event, CommittedEvent::TwinflameReplacementInputV38 { .. })
                            }
                            _ => matches!(
                                event,
                                CommittedEvent::TwinflameReplacementOperationV38 { .. }
                            ),
                        })
                        .unwrap();
                    malformed.engine.event_history[at] = CommittedEvent::LifeGain {
                        player: actor,
                        amount: 0,
                    };
                    let bytes = serde_json::to_vec(&malformed).unwrap();
                    assert!(engine::issue_and_step_for_test(&mut malformed, Action::Pass).is_err());
                    assert_eq!(serde_json::to_vec(&malformed).unwrap(), bytes);
                }
            }
        }
    }
    /// The crossing sweep through a real Twinflame combat with a shared
    /// shield: allocation, replacement order, damage commit, wave binding,
    /// markers and the combat operation receipt. Every charge, made the
    /// crossing, ends its interval there.
    #[test]
    fn step_bound_every_charge_of_a_twinflame_combat_ends_its_interval_at_the_crossing() {
        let mut late = Vec::new();
        let mut swept = 0;
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(actor);
            let tyrant = cast(&mut state, actor);
            let dragon = put(&mut state, actor, "Shivan Dragon", Zone::Battlefield);
            for source in [tyrant, dragon] {
                state.objects.get_mut(source).summoning_sick = false;
                state.objects.get_mut(source).v4.lifelink_keyword_counters = 1;
            }
            state
                .engine
                .active_replacements
                .push(event::ActiveReplacement {
                    id: 90_051,
                    source: dragon,
                    kind: event::ReplacementEffectKind::PreventNextDamage {
                        target: Target::Player(actor.opponent()),
                        remaining: 3,
                    },
                });
            let mut script = Vec::new();
            for _ in 0..24 {
                let decision = engine::advance_until_decision(&mut state);
                if matches!(decision, Decision::DeclareAttackers { .. }) {
                    break;
                }
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            script.push(Action::DeclareAttackers(vec![tyrant, dragon]));
            for seed in 0..2 {
                let (count, found) = crate::step_bound_v1::sweep_v1::sweep_scripted(
                    state.clone(),
                    &script,
                    24,
                    seed,
                );
                swept += count;
                late.extend(found);
            }
        }
        assert!(swept > 50, "{swept}");
        assert!(
            late.is_empty(),
            "{} late: {:?}",
            late.len(),
            late.iter().take(5).collect::<Vec<_>>()
        );
    }

    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn step_bound_combat_answer_settles_its_crossing_before_sizing_the_next_menu_both_seats() {
        use crate::step_bound_v1::{steps_since_decision_v1, STEP_BOUND_V1};
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(actor);
            let tyrant = cast(&mut state, actor);
            let dragon = put(&mut state, actor, "Shivan Dragon", Zone::Battlefield);
            for source in [tyrant, dragon] {
                state.objects.get_mut(source).summoning_sick = false;
                state.objects.get_mut(source).v4.lifelink_keyword_counters = 1;
            }
            state
                .engine
                .active_replacements
                .push(event::ActiveReplacement {
                    id: 90_050,
                    source: dragon,
                    kind: event::ReplacementEffectKind::PreventNextDamage {
                        target: Target::Player(actor.opponent()),
                        remaining: 3,
                    },
                });
            for _ in 0..24 {
                let decision = engine::advance_until_decision(&mut state);
                if matches!(decision, Decision::DeclareAttackers { .. }) {
                    break;
                }
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            engine::issue_and_step_for_test(
                &mut state,
                Action::DeclareAttackers(vec![tyrant, dragon]),
            )
            .unwrap();
            for _ in 0..24 {
                let decision = engine::advance_until_decision(&mut state);
                if combat::has_pending(&state) {
                    break;
                }
                if matches!(decision, Decision::DeclareBlockers { .. }) {
                    engine::issue_and_step_for_test(
                        &mut state,
                        Action::DeclareBlockers(Vec::new()),
                    )
                    .unwrap();
                } else {
                    engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
                }
            }
            // The real allocation menu of the shared shield.
            assert!(matches!(
                combat::decision(&state).unwrap(),
                Some(Decision::ChooseEffectOption {
                    option_count: 2,
                    ..
                })
            ));
            let answer = Action::ChooseEffectOption(0);
            let mut control = state.clone();
            combat::take_drive_menus_v1();
            engine::issue_and_step_for_test(&mut control, answer.clone()).unwrap();
            assert_eq!(combat::take_drive_menus_v1(), 1);
            assert!(control.engine.halted.is_none());
            let answer_steps = steps_since_decision_v1(&control);
            assert!((1..STEP_BOUND_V1).contains(&answer_steps));
            for prior_steps in [
                STEP_BOUND_V1 - answer_steps,
                STEP_BOUND_V1 + 1 - answer_steps,
                STEP_BOUND_V1,
            ] {
                let mut branch = state.clone();
                let mut budget = branch.engine.event_history.step_budget_v1();
                budget.steps = prior_steps;
                branch.engine.event_history.set_step_budget_v1(budget);
                engine::issue_and_step_for_test(&mut branch, answer.clone()).unwrap();
                if prior_steps + answer_steps == STEP_BOUND_V1 {
                    assert_eq!(combat::take_drive_menus_v1(), 1);
                    assert_eq!(steps_since_decision_v1(&branch), STEP_BOUND_V1);
                    assert!(branch.engine.halted.is_none());
                    assert_eq!(branch, control);
                    continue;
                }
                // The answer's append crossed: the driver settles before it
                // sizes the selected packet's replacement menu.
                assert_eq!(combat::take_drive_menus_v1(), 0);
                // Whether the crossing is the answer's last charge or, from a
                // full budget, its first (the input append), nothing is
                // charged after it: exactly 65,537.
                assert_eq!(steps_since_decision_v1(&branch), STEP_BOUND_V1 + 1);
                let source = branch
                    .engine
                    .event_history
                    .step_budget_v1()
                    .halt_source
                    .expect("crossing records its halt");
                assert_eq!(
                    branch.engine.halted,
                    Some((engine::UnsupportedMechanic::StepBoundExceeded, source))
                );
                assert_eq!(
                    engine::advance_until_decision(&mut branch),
                    Decision::Halted {
                        mechanic: engine::UnsupportedMechanic::StepBoundExceeded,
                        source,
                    }
                );
            }
            // The selected packet's shield menu. A real replacement answer
            // applies the shared shield; from 65,536 its input append is the
            // crossing, so no shield applies and nothing commits.
            let shield = |state: &GameState| {
                state
                    .engine
                    .active_replacements
                    .iter()
                    .find(|replacement| replacement.id == 90_050)
                    .cloned()
            };
            assert!(matches!(
                combat::decision(&control).unwrap(),
                Some(Decision::ChooseEffectOption { .. })
            ));
            let before = shield(&control);
            assert!(before.is_some());
            let mut applied = control.clone();
            engine::issue_and_step_for_test(&mut applied, answer.clone()).unwrap();
            assert_ne!(shield(&applied), before);
            // The shield menu is the driver's next decision: it is issued
            // first, then the interval is padded to the bound.
            let mut crossed = control.clone();
            let _ = engine::advance_until_decision(&mut crossed);
            let mut budget = crossed.engine.event_history.step_budget_v1();
            budget.steps = STEP_BOUND_V1;
            crossed.engine.event_history.set_step_budget_v1(budget);
            let history_len = crossed.engine.event_history.len();
            combat::take_drive_menus_v1();
            engine::step(&mut crossed, answer.clone()).unwrap();
            assert_eq!(combat::take_drive_menus_v1(), 0);
            assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
            assert_eq!(crossed.engine.event_history.len(), history_len + 1);
            assert_eq!(shield(&crossed), before);
            let source = crossed
                .engine
                .event_history
                .step_budget_v1()
                .halt_source
                .expect("crossing records its halt");
            assert_eq!(
                engine::advance_until_decision(&mut crossed),
                Decision::Halted {
                    mechanic: engine::UnsupportedMechanic::StepBoundExceeded,
                    source,
                }
            );
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn actual_combat_shared_player_shield_orders_packets_before_simultaneous_damage_both_seats() {
        use crate::effect::crystal_prevention_v1::PreventionV1;
        for actor in [PlayerId::P0, PlayerId::P1] {
            for double_first in [false, true] {
                let mut state = ready(actor);
                let tyrant = cast(&mut state, actor);
                let dragon = put(&mut state, actor, "Shivan Dragon", Zone::Battlefield);
                // Labeled physical maturity and keyword-counter operands before actual declaration.
                for source in [tyrant, dragon] {
                    state.objects.get_mut(source).summoning_sick = false;
                    state.objects.get_mut(source).v4.lifelink_keyword_counters = 1;
                }
                state
                    .engine
                    .active_replacements
                    .push(event::ActiveReplacement {
                        id: 90_050,
                        source: dragon,
                        kind: event::ReplacementEffectKind::PreventNextDamage {
                            target: Target::Player(actor.opponent()),
                            remaining: 3,
                        },
                    });
                for _ in 0..24 {
                    let decision = engine::advance_until_decision(&mut state);
                    if matches!(decision, Decision::DeclareAttackers { .. }) {
                        break;
                    }
                    assert!(
                        matches!(decision, Decision::CastSpellOrPass { .. }),
                        "{decision:?}"
                    );
                    engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
                }
                engine::issue_and_step_for_test(
                    &mut state,
                    Action::DeclareAttackers(vec![tyrant, dragon]),
                )
                .unwrap();
                let mut blocked = false;
                for _ in 0..24 {
                    let decision = engine::advance_until_decision(&mut state);
                    if combat::has_pending(&state) {
                        break;
                    }
                    if matches!(decision, Decision::DeclareBlockers { .. }) {
                        assert!(!blocked);
                        blocked = true;
                        engine::issue_and_step_for_test(
                            &mut state,
                            Action::DeclareBlockers(Vec::new()),
                        )
                        .unwrap();
                    } else {
                        assert!(
                            matches!(decision, Decision::CastSpellOrPass { .. }),
                            "{decision:?}"
                        );
                        engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
                    }
                }
                assert!(blocked);
                assert!(
                    matches!(combat::decision(&state).unwrap(),Some(Decision::ChooseEffectOption {player,option_count:2,..}) if player==actor.opponent())
                );
                assert!(state.engine.pending_effect.is_none());
                assert!(state.stack.is_empty());
                let original = serde_json::to_vec(&state).unwrap();
                let saved_pending = state.engine.twinflame_combat_v38.clone();
                let lives = state.players.each_ref().map(|p| p.life);
                let mut replay: GameState = serde_json::from_slice(&original).unwrap();
                for branch in [&mut state, &mut replay] {
                    // Allocation first selects the genuine three-power Tyrant packet.
                    engine::issue_and_step_for_test(branch, Action::ChooseEffectOption(0)).unwrap();
                    let pending = branch.engine.twinflame_combat_v38.0.as_ref().unwrap();
                    let packet = &pending.packets[pending.selected.unwrap()];
                    assert_eq!(packet.source, tyrant);
                    assert_eq!(packet.original_amount, 3);
                    assert_eq!(branch.players.each_ref().map(|p| p.life), lives);
                    let index = packet
                        .options
                        .iter()
                        .position(|option| {
                            if double_first {
                                matches!(option, PreventionV1::Multiplier(_))
                            } else {
                                matches!(option, PreventionV1::Replacement(_))
                            }
                        })
                        .unwrap();
                    engine::issue_and_step_for_test(
                        branch,
                        Action::ChooseEffectOption(index as u16),
                    )
                    .unwrap();
                    // Remaining single replacements execute under the same private wave owner.
                    assert!(!combat::has_pending(branch));
                    combat::validate(branch).unwrap();
                    let total = if double_first { 13 } else { 10 };
                    assert_eq!(
                        branch.players[actor.opponent().index()].life,
                        lives[actor.opponent().index()] - total
                    );
                    assert_eq!(
                        branch.players[actor.index()].life,
                        lives[actor.index()] + total
                    );
                    assert!(branch
                        .engine
                        .active_replacements
                        .iter()
                        .all(|r| r.id != 90_050));
                    assert_eq!(branch.step, crate::state::Step::CombatDamage);
                }
                assert_eq!(
                    serde_json::to_vec(&state).unwrap(),
                    serde_json::to_vec(&replay).unwrap()
                );
                for mutation in 0..4 {
                    let mut bad: GameState =
                        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
                    if mutation == 0 {
                        bad.engine.twinflame_combat_v38 = saved_pending.clone();
                    } else {
                        let at = bad
                            .engine
                            .event_history
                            .iter()
                            .position(|event| match mutation {
                                1 => matches!(
                                    event,
                                    CommittedEvent::TwinflameCombatPublishedV38 { .. }
                                ),
                                2 => {
                                    matches!(event, CommittedEvent::TwinflameCombatInputV38 { .. })
                                }
                                _ => matches!(
                                    event,
                                    CommittedEvent::TwinflameCombatOperationV38 { .. }
                                ),
                            })
                            .unwrap();
                        bad.engine.event_history[at] = CommittedEvent::LifeGain {
                            player: actor,
                            amount: 0,
                        };
                    }
                    let bytes = serde_json::to_vec(&bad).unwrap();
                    assert!(engine::issue_and_step_for_test(&mut bad, Action::Pass).is_err());
                    assert_eq!(serde_json::to_vec(&bad).unwrap(), bytes);
                }
                let mut bad: GameState = serde_json::from_slice(&original).unwrap();
                bad.engine
                    .active_replacements
                    .iter_mut()
                    .find(|r| r.id == 90_050)
                    .unwrap()
                    .kind = event::ReplacementEffectKind::PreventNextDamage {
                    target: Target::Player(actor.opponent()),
                    remaining: 99,
                };
                let bytes = serde_json::to_vec(&bad).unwrap();
                assert!(
                    engine::issue_and_step_for_test(&mut bad, Action::ChooseEffectOption(0))
                        .is_err()
                );
                assert_eq!(serde_json::to_vec(&bad).unwrap(), bytes);
            }
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn actual_gorehorn_raid_without_numeric_prevention_uses_owned_doubled_outcome_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(actor);
            let tyrant = cast(&mut state, actor);
            for player in [actor, actor.opponent()] {
                put(&mut state, player, "Mountain", Zone::Battlefield);
                put(&mut state, player, "Lightning Bolt", Zone::Hand);
            }
            let attacker = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
            state.objects.get_mut(attacker).summoning_sick = false;
            for _ in 0..24 {
                let decision = engine::advance_until_decision(&mut state);
                if matches!(decision, Decision::DeclareAttackers { .. }) {
                    break;
                }
                assert!(
                    matches!(decision, Decision::CastSpellOrPass { .. }),
                    "{decision:?}"
                );
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            engine::issue_and_step_for_test(&mut state, Action::DeclareAttackers(vec![attacker]))
                .unwrap();
            for _ in 0..40 {
                let decision = engine::advance_until_decision(&mut state);
                if state.step == crate::state::Step::Main2
                    && matches!(decision, Decision::CastSpellOrPass { player, .. } if player == actor)
                {
                    break;
                }
                match decision {
                    Decision::CastSpellOrPass { .. } => {
                        engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
                    }
                    Decision::DeclareBlockers { .. } => {
                        engine::issue_and_step_for_test(&mut state, Action::DeclareBlockers(vec![]))
                            .unwrap()
                    }
                    other => panic!("actual Raid traversal {other:?}"),
                }
            }
            assert_eq!(state.step, crate::state::Step::Main2);
            let raider = put(&mut state, actor, "Gorehorn Raider", Zone::Hand);
            state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 4;
            state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(raider)).unwrap();
            for _ in 0..24 {
                let decision = engine::advance_until_decision(&mut state);
                if let Decision::ChooseTargets {
                    player,
                    legal_targets,
                    ..
                } = decision
                {
                    assert_eq!(player, actor);
                    assert!(legal_targets.contains(&Target::Player(actor.opponent())));
                    engine::issue_and_step_for_test(
                        &mut state,
                        Action::ChooseTarget(Target::Player(actor.opponent())),
                    )
                    .unwrap();
                    break;
                }
                assert!(
                    matches!(decision, Decision::CastSpellOrPass { .. }),
                    "{decision:?}"
                );
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            let lives = state.players.each_ref().map(|p| p.life);
            let saved = serde_json::to_vec(&state).unwrap();
            let mut restored = serde_json::from_slice(&saved).unwrap();
            for branch in [&mut state, &mut restored] {
                finish(branch);
                assert_eq!(
                    branch.players[actor.opponent().index()].life,
                    lives[actor.opponent().index()] - 4
                );
                assert!(branch.engine.event_history.iter().any(|e| matches!(e,
                    CommittedEvent::TwinflameDamagePreparationV38 { preparation }
                        if preparation.input.source == raider && preparation.input.amount == 2)));
                crate::effect::crystal_prevention_v1::validate(branch).unwrap();
                crate::gorehorn_damage_v1::validate_state(branch).unwrap();
                assert_eq!(branch.objects.get(tyrant).zone, Zone::Battlefield);
            }
            assert_eq!(
                serde_json::to_vec(&state).unwrap(),
                serde_json::to_vec(&restored).unwrap()
            );
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn actual_sure_strike_and_double_strike_have_two_owned_combat_waves_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            for foundations in [false, true] {
                for double_first in [false, true] {
                    let mut state = ready(actor);
                    let tyrant = cast(&mut state, actor);
                    let swiftblade = put(&mut state, actor, "Swiftblade Vindicator", Zone::Hand);
                    state.players[actor.index()].mana_pool[ManaColor::W.pool_index()] = 1;
                    state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
                    engine::issue_and_step_for_test(&mut state, Action::CastSpell(swiftblade))
                        .unwrap();
                    finish(&mut state);
                    let strike = put(&mut state, actor, "Sure Strike", Zone::Hand);
                    state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 1;
                    state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
                    engine::issue_and_step_for_test(&mut state, Action::CastSpell(strike)).unwrap();
                    engine::issue_and_step_for_test(
                        &mut state,
                        Action::ChooseTarget(Target::Object(tyrant)),
                    )
                    .unwrap();
                    finish(&mut state);
                    assert_eq!(engine::effective_power(&state, tyrant), 6);
                    assert!(engine::has_effective_keyword(
                        &state,
                        tyrant,
                        crate::card_def::Keywords::FIRST_STRIKE
                    ));
                    assert!(engine::has_effective_keyword(
                        &state,
                        swiftblade,
                        crate::card_def::Keywords::DOUBLE_STRIKE
                    ));
                    for source in [tyrant, swiftblade] {
                        state.objects.get_mut(source).summoning_sick = false;
                        state.objects.get_mut(source).v4.lifelink_keyword_counters = 1;
                    }
                    if foundations {
                        crate::combat_damage_v1::enable_foundations_combat_v1(&mut state).unwrap();
                    }
                    state
                        .engine
                        .active_replacements
                        .push(event::ActiveReplacement {
                            id: 90_055,
                            source: swiftblade,
                            kind: event::ReplacementEffectKind::PreventNextDamage {
                                target: Target::Player(actor.opponent()),
                                remaining: 3,
                            },
                        });
                    for _ in 0..24 {
                        let decision = engine::advance_until_decision(&mut state);
                        if matches!(decision, Decision::DeclareAttackers { .. }) {
                            break;
                        }
                        assert!(
                            matches!(decision, Decision::CastSpellOrPass { .. }),
                            "{decision:?}"
                        );
                        engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
                    }
                    engine::issue_and_step_for_test(
                        &mut state,
                        Action::DeclareAttackers(vec![tyrant, swiftblade]),
                    )
                    .unwrap();
                    for _ in 0..24 {
                        let decision = engine::advance_until_decision(&mut state);
                        if combat::has_pending(&state) {
                            break;
                        }
                        match decision {
                            Decision::DeclareBlockers { .. } => engine::issue_and_step_for_test(
                                &mut state,
                                Action::DeclareBlockers(vec![]),
                            )
                            .unwrap(),
                            Decision::CastSpellOrPass { .. } => {
                                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
                            }
                            other => panic!("actual first-strike entry {other:?}"),
                        }
                    }
                    assert!(combat::has_pending(&state));
                    let lives = state.players.each_ref().map(|p| p.life);
                    let saved = serde_json::to_vec(&state).unwrap();
                    let mut restored = serde_json::from_slice(&saved).unwrap();
                    for branch in [&mut state, &mut restored] {
                        // The affected player allocates the shared shield to the six-power first-strike packet.
                        engine::issue_and_step_for_test(branch, Action::ChooseEffectOption(0))
                            .unwrap();
                        let pending = branch.engine.twinflame_combat_v38.0.as_ref().unwrap();
                        let packet = &pending.packets[pending.selected.unwrap()];
                        assert_eq!(packet.source, tyrant);
                        let option = packet.options.iter().position(|p| if double_first {
                            matches!(p, crate::effect::crystal_prevention_v1::PreventionV1::Multiplier(_))
                        } else { matches!(p, crate::effect::crystal_prevention_v1::PreventionV1::Replacement(_)) }).unwrap();
                        engine::issue_and_step_for_test(
                            branch,
                            Action::ChooseEffectOption(option as u16),
                        )
                        .unwrap();
                        assert!(!combat::has_pending(branch));
                        for _ in 0..16 {
                            let count = branch
                                .engine
                                .event_history
                                .iter()
                                .filter(|e| {
                                    matches!(e, CommittedEvent::TwinflameCombatPublishedV38 { .. })
                                })
                                .count();
                            if count == 2 {
                                break;
                            }
                            let decision = engine::advance_until_decision(branch);
                            assert!(
                                matches!(decision, Decision::CastSpellOrPass { .. }),
                                "{decision:?}"
                            );
                            engine::issue_and_step_for_test(branch, Action::Pass).unwrap();
                        }
                        assert!(!combat::has_pending(branch));
                        combat::validate(branch).unwrap();
                        let total = if double_first { 13 } else { 10 };
                        assert_eq!(
                            branch.players[actor.opponent().index()].life,
                            lives[actor.opponent().index()] - total
                        );
                        assert_eq!(
                            branch.players[actor.index()].life,
                            lives[actor.index()] + total
                        );
                        let waves: Vec<_> = branch
                            .engine
                            .event_history
                            .iter()
                            .filter_map(|e| match e {
                                CommittedEvent::TwinflameCombatPublishedV38 { publication } => {
                                    Some(publication)
                                }
                                _ => None,
                            })
                            .collect();
                        assert_eq!(waves.len(), 2);
                        assert_eq!(waves[0].packets.len(), 2);
                        assert_eq!(waves[1].packets.len(), 1);
                        assert_eq!(waves[1].packets[0].source, swiftblade);
                        assert!(!branch
                            .engine
                            .active_replacements
                            .iter()
                            .any(|r| r.id == 90_055));
                    }
                    assert_eq!(
                        serde_json::to_vec(&state).unwrap(),
                        serde_json::to_vec(&restored).unwrap()
                    );
                }
            }
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn real_bite_down_owned_menu_refuses_overflow_before_mutation_and_accepts_prevention_first_both_seats(
    ) {
        use crate::effect::crystal_prevention_v1::PreventionV1;
        use crate::effect::{EffectOptionChoicePurpose, PendingEffectChoice};
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(actor);
            cast(&mut state, actor);
            let dealing = put(&mut state, actor, "Shivan Dragon", Zone::Battlefield);
            let recipient = put(
                &mut state,
                actor.opponent(),
                "Shivan Dragon",
                Zone::Battlefield,
            );
            // Labeled real counter operand, sampled by the actual registered power-damage root.
            state.objects.get_mut(dealing).counters.plus1_plus1 = i32::MAX / 2 - 4;
            let original_amount = engine::effective_power(&state, dealing);
            assert_eq!(original_amount, i32::MAX / 2 + 1);
            state
                .engine
                .active_replacements
                .push(event::ActiveReplacement {
                    id: 90_058,
                    source: recipient,
                    kind: event::ReplacementEffectKind::PreventNextDamage {
                        target: Target::Object(recipient),
                        remaining: original_amount,
                    },
                });
            let spell = put(&mut state, actor, "Bite Down", Zone::Hand);
            state.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = 1;
            state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 1;
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
            engine::issue_and_step_for_test(
                &mut state,
                Action::ChooseTarget(Target::Object(dealing)),
            )
            .unwrap();
            engine::issue_and_step_for_test(
                &mut state,
                Action::ChooseTarget(Target::Object(recipient)),
            )
            .unwrap();
            for _ in 0..24 {
                let decision = engine::advance_until_decision(&mut state);
                if crate::effect::crystal_prevention_v1::is_choice(&state) {
                    break;
                }
                assert!(
                    matches!(decision, Decision::CastSpellOrPass { .. }),
                    "{decision:?}"
                );
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            let pending = state.engine.pending_effect.as_ref().unwrap();
            let Some(PendingEffectChoice::ChooseOption {
                purpose: EffectOptionChoicePurpose::CrystalPreventionV1 { choice },
                ..
            }) = pending.choice.as_ref()
            else {
                panic!("actual power-damage menu missing")
            };
            assert_eq!(choice.original_amount, original_amount);
            let multiplier = choice
                .options
                .iter()
                .position(|o| matches!(o, PreventionV1::Multiplier(_)))
                .unwrap();
            let prevention = choice
                .options
                .iter()
                .position(|o| matches!(o, PreventionV1::Replacement(_)))
                .unwrap();
            let saved = serde_json::to_vec(&state).unwrap();
            for _ in 0..2 {
                state = serde_json::from_slice(&saved).unwrap();
                assert!(engine::issue_and_step_for_test(
                    &mut state,
                    Action::ChooseEffectOption(multiplier as u16)
                )
                .is_err());
                assert_eq!(serde_json::to_vec(&state).unwrap(), saved);
            }
            let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
            for branch in [&mut state, &mut restored] {
                engine::issue_and_step_for_test(
                    branch,
                    Action::ChooseEffectOption(prevention as u16),
                )
                .unwrap();
                finish(branch);
                assert_eq!(branch.objects.get(recipient).zone, Zone::Battlefield);
                assert_eq!(branch.objects.get(recipient).damage, 0);
                assert_eq!(branch.objects.get(spell).zone, Zone::Graveyard);
                crate::effect::crystal_prevention_v1::validate(branch).unwrap();
            }
            assert_eq!(
                serde_json::to_vec(&state).unwrap(),
                serde_json::to_vec(&restored).unwrap()
            );
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn large_real_bite_down_with_guaranteed_barricade_prevention_commits_zero_without_overflow_both_seats(
    ) {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(actor);
            cast(&mut state, actor);
            let dealing = put(&mut state, actor, "Shivan Dragon", Zone::Battlefield);
            let recipient = put(
                &mut state,
                actor.opponent(),
                "Shivan Dragon",
                Zone::Battlefield,
            );
            // Independent registered static prevention operand and original real counters.
            put(
                &mut state,
                actor.opponent(),
                "Crystal Barricade",
                Zone::Battlefield,
            );
            state.objects.get_mut(dealing).counters.plus1_plus1 = i32::MAX / 2 - 4;
            assert_eq!(engine::effective_power(&state, dealing), i32::MAX / 2 + 1);
            assert!(state.engine.active_replacements.is_empty());
            let spell = put(&mut state, actor, "Bite Down", Zone::Hand);
            state.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = 1;
            state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 1;
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
            engine::issue_and_step_for_test(
                &mut state,
                Action::ChooseTarget(Target::Object(dealing)),
            )
            .unwrap();
            engine::issue_and_step_for_test(
                &mut state,
                Action::ChooseTarget(Target::Object(recipient)),
            )
            .unwrap();
            let saved = serde_json::to_vec(&state).unwrap();
            let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
            for branch in [&mut state, &mut restored] {
                finish(branch);
                assert_eq!(branch.objects.get(recipient).zone, Zone::Battlefield);
                assert_eq!(branch.objects.get(recipient).damage, 0);
                assert_eq!(branch.objects.get(spell).zone, Zone::Graveyard);
                crate::effect::crystal_prevention_v1::validate(branch).unwrap();
                assert!(branch.engine.event_history.iter().any(|e| matches!(e,
                    CommittedEvent::CrystalDamageOperationV3 { operation }
                        if operation.input.source == dealing && operation.input.amount == i32::MAX / 2 + 1
                            && operation.output.is_none() && operation.damage_history.is_none())));
            }
            assert_eq!(
                serde_json::to_vec(&state).unwrap(),
                serde_json::to_vec(&restored).unwrap()
            );
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn actual_lotleth_dynamic_damage_samples_original_graveyard_before_ordering_both_seats() {
        use crate::effect::crystal_prevention_v1::PreventionV1;
        use crate::effect::{EffectOptionChoicePurpose, PendingEffectChoice};
        for actor in [PlayerId::P0, PlayerId::P1] {
            for double_first in [false, true] {
                let mut state = ready(actor);
                cast(&mut state, actor);
                put(&mut state, actor, "Llanowar Elves", Zone::Graveyard);
                put(&mut state, actor, "Shivan Dragon", Zone::Graveyard);
                put(&mut state, actor, "Forest", Zone::Graveyard);
                let giant = put(&mut state, actor, "Lotleth Giant", Zone::Hand);
                state
                    .engine
                    .active_replacements
                    .push(event::ActiveReplacement {
                        id: 90_059,
                        source: giant,
                        kind: event::ReplacementEffectKind::PreventNextDamage {
                            target: Target::Player(actor.opponent()),
                            remaining: 2,
                        },
                    });
                state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 1;
                state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 6;
                engine::issue_and_step_for_test(&mut state, Action::CastSpell(giant)).unwrap();
                let mut targeted = false;
                for _ in 0..32 {
                    let decision = engine::advance_until_decision(&mut state);
                    if crate::effect::crystal_prevention_v1::is_choice(&state) {
                        break;
                    }
                    match decision {
                        Decision::ChooseTargets {
                            player,
                            legal_targets,
                            ..
                        } => {
                            assert!(!targeted);
                            assert_eq!(player, actor);
                            assert_eq!(legal_targets, vec![Target::Player(actor.opponent())]);
                            engine::issue_and_step_for_test(
                                &mut state,
                                Action::ChooseTarget(Target::Player(actor.opponent())),
                            )
                            .unwrap();
                            targeted = true;
                        }
                        Decision::CastSpellOrPass { .. } => {
                            engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
                        }
                        other => panic!("actual Lotleth ETB traversal {other:?}"),
                    }
                }
                assert!(targeted);
                let Some(PendingEffectChoice::ChooseOption {
                    purpose: EffectOptionChoicePurpose::CrystalPreventionV1 { choice },
                    ..
                }) = state
                    .engine
                    .pending_effect
                    .as_ref()
                    .unwrap()
                    .choice
                    .as_ref()
                else {
                    panic!("actual dynamic menu missing")
                };
                assert_eq!(choice.original_amount, 2);
                let option = choice
                    .options
                    .iter()
                    .position(|o| {
                        if double_first {
                            matches!(o, PreventionV1::Multiplier(_))
                        } else {
                            matches!(o, PreventionV1::Replacement(_))
                        }
                    })
                    .unwrap();
                let lives = state.players.each_ref().map(|p| p.life);
                let saved = serde_json::to_vec(&state).unwrap();
                let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
                for branch in [&mut state, &mut restored] {
                    engine::issue_and_step_for_test(
                        branch,
                        Action::ChooseEffectOption(option as u16),
                    )
                    .unwrap();
                    finish(branch);
                    assert_eq!(
                        branch.players[actor.opponent().index()].life,
                        lives[actor.opponent().index()] - if double_first { 2 } else { 0 }
                    );
                    crate::effect::crystal_prevention_v1::validate(branch).unwrap();
                    sampling::validate(branch).unwrap();
                }
                assert_eq!(
                    serde_json::to_vec(&state).unwrap(),
                    serde_json::to_vec(&restored).unwrap()
                );
                let mut malformed: GameState = serde_json::from_slice(&saved).unwrap();
                let at = malformed
                    .engine
                    .event_history
                    .iter()
                    .position(|e| {
                        matches!(e, CommittedEvent::TwinflameDynamicDamageSampleV38 { .. })
                    })
                    .unwrap();
                malformed.engine.event_history[at] = CommittedEvent::LifeGain {
                    player: actor,
                    amount: 0,
                };
                let bytes = serde_json::to_vec(&malformed).unwrap();
                assert!(engine::issue_and_step_for_test(&mut malformed, Action::Pass).is_err());
                assert_eq!(serde_json::to_vec(&malformed).unwrap(), bytes);
            }
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    #[ignore = "requires genuine Cast Into the Fire registration; absent from current catalog and frozen FDN target"]
    fn genuine_cast_into_fire_multi_target_ordering_and_returned_target_exclusion_both_seats() {
        use crate::effect::crystal_prevention_v1::PreventionV1;
        use crate::effect::{EffectOptionChoicePurpose, PendingEffectChoice};
        for actor in [PlayerId::P0, PlayerId::P1] {
            for returned in [false, true] {
                for double_first in [false, true] {
                    let mut state = ready(actor);
                    cast(&mut state, actor);
                    let own = put(&mut state, actor, "Shivan Dragon", Zone::Battlefield);
                    let opposing = put(
                        &mut state,
                        actor.opponent(),
                        "Shivan Dragon",
                        Zone::Battlefield,
                    );
                    state
                        .engine
                        .active_replacements
                        .push(event::ActiveReplacement {
                            id: 90_060,
                            source: opposing,
                            kind: event::ReplacementEffectKind::PreventNextDamage {
                                target: Target::Object(opposing),
                                remaining: 1,
                            },
                        });
                    let spell = put(&mut state, actor, "Cast Into the Fire", Zone::Hand);
                    state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 1;
                    state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
                    engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
                    assert!(matches!(
                        engine::advance_until_decision(&mut state),
                        Decision::ChooseSpellMode { .. }
                    ));
                    engine::issue_and_step_for_test(&mut state, Action::ChooseSpellMode(0))
                        .unwrap();
                    engine::issue_and_step_for_test(
                        &mut state,
                        Action::ChooseTarget(Target::Object(own)),
                    )
                    .unwrap();
                    engine::issue_and_step_for_test(
                        &mut state,
                        Action::ChooseTarget(Target::Object(opposing)),
                    )
                    .unwrap();
                    if returned {
                        let old = state.objects.get(own).zone_change_count;
                        event::propose_and_commit(
                            &mut state,
                            event::ProposedEvent::zone_change(own, Zone::Hand),
                        );
                        event::propose_and_commit(
                            &mut state,
                            event::ProposedEvent::zone_change(own, Zone::Battlefield),
                        );
                        assert_eq!(state.objects.get(own).zone_change_count, old + 2);
                    }
                    for _ in 0..24 {
                        let decision = engine::advance_until_decision(&mut state);
                        if crate::effect::crystal_prevention_v1::is_choice(&state) {
                            break;
                        }
                        assert!(
                            matches!(decision, Decision::CastSpellOrPass { .. }),
                            "{decision:?}"
                        );
                        engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
                    }
                    assert_eq!(state.objects.get(own).damage, 0);
                    assert_eq!(state.objects.get(opposing).damage, 0);
                    let Some(PendingEffectChoice::ChooseOption {
                        purpose: EffectOptionChoicePurpose::CrystalPreventionV1 { choice },
                        ..
                    }) = state
                        .engine
                        .pending_effect
                        .as_ref()
                        .unwrap()
                        .choice
                        .as_ref()
                    else {
                        panic!("actual multi-target menu missing")
                    };
                    assert_eq!(choice.target, Target::Object(opposing));
                    assert_eq!(choice.original_amount, 1);
                    let slot = choice
                        .options
                        .iter()
                        .position(|option| {
                            if double_first {
                                matches!(option, PreventionV1::Multiplier(_))
                            } else {
                                matches!(option, PreventionV1::Replacement(_))
                            }
                        })
                        .unwrap();
                    let saved = serde_json::to_vec(&state).unwrap();
                    let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
                    for branch in [&mut state, &mut restored] {
                        engine::issue_and_step_for_test(
                            branch,
                            Action::ChooseEffectOption(slot as u16),
                        )
                        .unwrap();
                        finish(branch);
                        assert_eq!(branch.objects.get(own).damage, if returned { 0 } else { 1 });
                        assert_eq!(
                            branch.objects.get(opposing).damage,
                            if double_first { 1 } else { 0 }
                        );
                        assert_eq!(branch.objects.get(spell).zone, Zone::Graveyard);
                        crate::effect::crystal_prevention_v1::validate(branch).unwrap();
                        let captures: Vec<_> = branch
                            .engine
                            .event_history
                            .iter()
                            .filter_map(|e| match e {
                                CommittedEvent::CrystalBatchPreparedV3 { capture }
                                    if matches!(
                                        capture.op,
                                        crate::effect::EffectOp::DamageAllTargets { amount: 1 }
                                    ) =>
                                {
                                    Some(capture)
                                }
                                _ => None,
                            })
                            .collect();
                        assert_eq!(captures.len(), 1);
                        assert_eq!(captures[0].proposals.len(), if returned { 1 } else { 2 });
                        assert!(captures[0].proposals.iter().all(|p| p.source == spell));
                    }
                    assert_eq!(
                        serde_json::to_vec(&state).unwrap(),
                        serde_json::to_vec(&restored).unwrap()
                    );
                }
            }
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn genuine_fiery_opaque_program_finishes_equipment_and_shield_after_actual_replacement_answer_both_seats(
    ) {
        use crate::effect::crystal_prevention_v1::PreventionV1;
        use crate::effect::{EffectOptionChoicePurpose, PendingEffectChoice};
        for actor in [PlayerId::P0, PlayerId::P1] {
            for equipment_chosen in [false, true] {
                for double_first in [false, true] {
                    let mut state = ready(actor);
                    let creature = put(&mut state, actor, "Shivan Dragon", Zone::Battlefield);
                    let equipment = put(&mut state, actor, "Viridian Longbow", Zone::Battlefield);
                    state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 3;
                    engine::issue_and_step_for_test(
                        &mut state,
                        Action::ActivateAbility(equipment, 0),
                    )
                    .unwrap();
                    engine::issue_and_step_for_test(
                        &mut state,
                        Action::ChooseTarget(Target::Object(creature)),
                    )
                    .unwrap();
                    finish(&mut state);
                    assert_eq!(
                        state.objects.get(equipment).v4.attached_to.unwrap().object,
                        creature
                    );
                    // Accepted physical control primitive after genuine equip, preserving exact ownership/incarnation.
                    crate::standard_cards_v1::gain_control(&mut state, creature, actor.opponent());
                    cast(&mut state, actor);
                    state
                        .engine
                        .active_replacements
                        .push(event::ActiveReplacement {
                            id: 90_061,
                            source: equipment,
                            kind: event::ReplacementEffectKind::PreventNextDamage {
                                target: Target::Object(creature),
                                remaining: 5,
                            },
                        });
                    let spell = put(&mut state, actor, "Fiery Annihilation", Zone::Hand);
                    state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 2;
                    state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
                    engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
                    engine::issue_and_step_for_test(
                        &mut state,
                        Action::ChooseTarget(Target::Object(creature)),
                    )
                    .unwrap();
                    assert!(matches!(
                        engine::advance_until_decision(&mut state),
                        Decision::ChooseTargets {
                            can_finish: true,
                            ..
                        }
                    ));
                    engine::issue_and_step_for_test(
                        &mut state,
                        if equipment_chosen {
                            Action::ChooseTarget(Target::Object(equipment))
                        } else {
                            Action::FinishEffectSelection
                        },
                    )
                    .unwrap();
                    for _ in 0..24 {
                        let decision = engine::advance_until_decision(&mut state);
                        if crate::effect::crystal_prevention_v1::is_choice(&state) {
                            break;
                        }
                        assert!(
                            matches!(decision, Decision::CastSpellOrPass { .. }),
                            "{decision:?}"
                        );
                        engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
                    }
                    assert_eq!(state.objects.get(creature).damage, 0);
                    assert_eq!(state.objects.get(equipment).zone, Zone::Battlefield);
                    assert!(!state
                        .engine
                        .event_history
                        .iter()
                        .any(|e| matches!(e, CommittedEvent::TwinflameFieryFinishedV38 { .. })));
                    let Some(PendingEffectChoice::ChooseOption {
                        purpose: EffectOptionChoicePurpose::CrystalPreventionV1 { choice },
                        ..
                    }) = state
                        .engine
                        .pending_effect
                        .as_ref()
                        .unwrap()
                        .choice
                        .as_ref()
                    else {
                        panic!("actual opaque Fiery menu missing")
                    };
                    assert_eq!(choice.original_amount, 5);
                    let option = choice
                        .options
                        .iter()
                        .position(|o| {
                            if double_first {
                                matches!(o, PreventionV1::Multiplier(_))
                            } else {
                                matches!(o, PreventionV1::Replacement(_))
                            }
                        })
                        .unwrap();
                    let saved = serde_json::to_vec(&state).unwrap();
                    let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
                    for branch in [&mut state, &mut restored] {
                        engine::issue_and_step_for_test(
                            branch,
                            Action::ChooseEffectOption(option as u16),
                        )
                        .unwrap();
                        crate::effect::validate_pending_effect_choice(branch).unwrap_or_else(|error| {
                            panic!("Fiery after-answer continuation: actor={actor:?}, equipment={equipment_chosen}, double_first={double_first}: {error}")
                        });
                        finish(branch);
                        assert_eq!(branch.objects.get(spell).zone, Zone::Graveyard);
                        assert_eq!(
                            branch.objects.get(creature).zone,
                            if double_first {
                                Zone::Exile
                            } else {
                                Zone::Battlefield
                            }
                        );
                        assert_eq!(
                            branch.objects.get(equipment).zone,
                            if equipment_chosen {
                                Zone::Exile
                            } else {
                                Zone::Battlefield
                            }
                        );
                        fiery::validate(branch).unwrap();
                        crate::effect::crystal_prevention_v1::validate(branch).unwrap();
                        let operations: Vec<_> = branch
                            .engine
                            .event_history
                            .iter()
                            .filter_map(|e| match e {
                                CommittedEvent::TwinflameFieryFinishedV38 { operation } => {
                                    Some(operation)
                                }
                                _ => None,
                            })
                            .collect();
                        assert_eq!(operations.len(), 1);
                        assert_eq!(operations[0].equipment_move.is_some(), equipment_chosen);
                        assert!(operations[0].installation.is_some());
                    }
                    assert_eq!(
                        serde_json::to_vec(&state).unwrap(),
                        serde_json::to_vec(&restored).unwrap()
                    );
                    for kind in 0..2 {
                        let mut malformed: GameState =
                            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
                        let at = malformed
                            .engine
                            .event_history
                            .iter()
                            .position(|e| {
                                if kind == 0 {
                                    matches!(e, CommittedEvent::TwinflameFieryCaptureV38 { .. })
                                } else {
                                    matches!(e, CommittedEvent::TwinflameFieryFinishedV38 { .. })
                                }
                            })
                            .unwrap();
                        malformed.engine.event_history[at] = CommittedEvent::LifeGain {
                            player: actor,
                            amount: 0,
                        };
                        let bytes = serde_json::to_vec(&malformed).unwrap();
                        assert!(
                            engine::issue_and_step_for_test(&mut malformed, Action::Pass).is_err()
                        );
                        assert_eq!(serde_json::to_vec(&malformed).unwrap(), bytes);
                    }
                }
            }
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn large_genuine_bushwhack_full_prevention_retains_other_packet_lifelink_and_replay_both_seats()
    {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready(actor);
            cast(&mut state, actor);
            let own = put(&mut state, actor, "Shivan Dragon", Zone::Battlefield);
            let opposing = put(
                &mut state,
                actor.opponent(),
                "Shivan Dragon",
                Zone::Battlefield,
            );
            put(
                &mut state,
                actor.opponent(),
                "Crystal Barricade",
                Zone::Battlefield,
            );
            state.objects.get_mut(own).counters.plus1_plus1 = i32::MAX / 2 - 4;
            state.objects.get_mut(own).v4.lifelink_keyword_counters = 1;
            state.objects.get_mut(opposing).v4.lifelink_keyword_counters = 1;
            assert_eq!(engine::effective_power(&state, own), i32::MAX / 2 + 1);
            assert!(state.engine.active_replacements.is_empty());
            let spell = put(&mut state, actor, "Bushwhack", Zone::Hand);
            state.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = 1;
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::ChooseSpellMode { .. }
            ));
            engine::issue_and_step_for_test(&mut state, Action::ChooseSpellMode(1)).unwrap();
            engine::issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(own)))
                .unwrap();
            engine::issue_and_step_for_test(
                &mut state,
                Action::ChooseTarget(Target::Object(opposing)),
            )
            .unwrap();
            let lives = state.players.each_ref().map(|p| p.life);
            let saved = serde_json::to_vec(&state).unwrap();
            let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
            for branch in [&mut state, &mut restored] {
                finish(branch);
                assert_eq!(branch.objects.get(own).damage, 5);
                assert_eq!(branch.objects.get(opposing).damage, 0);
                assert_eq!(branch.players[actor.index()].life, lives[actor.index()]);
                assert_eq!(
                    branch.players[actor.opponent().index()].life,
                    lives[actor.opponent().index()] + 5
                );
                assert_eq!(branch.objects.get(spell).zone, Zone::Graveyard);
                crate::effect::crystal_prevention_v1::validate(branch).unwrap();
            }
            assert_eq!(
                serde_json::to_vec(&state).unwrap(),
                serde_json::to_vec(&restored).unwrap()
            );
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn actual_bolt_queries_current_tyrant_controller_suppression_departure_and_return_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            for case in 0..4 {
                let mut state = ready(actor);
                let tyrant = cast(&mut state, actor);
                match case {
                    0 => {
                        crate::standard_cards_v1::gain_control(&mut state, tyrant, actor.opponent())
                    }
                    1 => {
                        let witness = put(&mut state, actor, "Witness Protection", Zone::Hand);
                        state.players[actor.index()].mana_pool[ManaColor::U.pool_index()] = 1;
                        engine::issue_and_step_for_test(&mut state, Action::CastSpell(witness))
                            .unwrap();
                        engine::issue_and_step_for_test(
                            &mut state,
                            Action::ChooseTarget(Target::Object(tyrant)),
                        )
                        .unwrap();
                        finish(&mut state);
                        assert_eq!(state.objects.get(witness).zone, Zone::Battlefield);
                        assert!(
                            !crate::continuous_characteristics_v1::printed_abilities_active(
                                &state, tyrant
                            )
                        );
                    }
                    _ => {
                        let old = state.objects.get(tyrant).zone_change_count;
                        event::propose_and_commit(
                            &mut state,
                            event::ProposedEvent::zone_change(tyrant, Zone::Hand),
                        );
                        if case == 3 {
                            event::propose_and_commit(
                                &mut state,
                                event::ProposedEvent::zone_change(tyrant, Zone::Battlefield),
                            );
                            assert_eq!(state.objects.get(tyrant).zone_change_count, old + 2);
                        }
                    }
                }
                let lives = state.players.each_ref().map(|p| p.life);
                let saved = serde_json::to_vec(&state).unwrap();
                let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
                for branch in [&mut state, &mut restored] {
                    bolt(branch, actor, Target::Player(actor.opponent()));
                    assert_eq!(
                        branch.players[actor.opponent().index()].life,
                        lives[actor.opponent().index()] - if case == 3 { 6 } else { 3 }
                    );
                }
                assert_eq!(
                    serde_json::to_vec(&state).unwrap(),
                    serde_json::to_vec(&restored).unwrap()
                );
            }
        }
    }
    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn genuine_stolen_firebrand_captured_damage_controller_survives_sacrifice_and_reentry_both_seats(
    ) {
        for actor in [PlayerId::P0, PlayerId::P1] {
            for return_source in [false, true] {
                let mut state = ready(actor);
                cast(&mut state, actor);
                let firebrand = put(
                    &mut state,
                    actor.opponent(),
                    "Fanatical Firebrand",
                    Zone::Hand,
                );
                event::propose_and_commit(
                    &mut state,
                    event::ProposedEvent::zone_change_to_battlefield_under_controller(
                        firebrand, actor,
                    ),
                );
                assert!(engine::has_effective_keyword(
                    &state,
                    firebrand,
                    crate::card_def::Keywords::HASTE
                ));
                let original = state.objects.get(firebrand).zone_change_count;
                engine::issue_and_step_for_test(&mut state, Action::ActivateAbility(firebrand, 0))
                    .unwrap();
                engine::issue_and_step_for_test(
                    &mut state,
                    Action::ChooseTarget(Target::Player(actor.opponent())),
                )
                .unwrap();
                let decision = engine::advance_until_decision(&mut state);
                assert!(
                    matches!(decision, Decision::CastSpellOrPass { .. }),
                    "{decision:?}"
                );
                assert_eq!(state.objects.get(firebrand).zone, Zone::Graveyard);
                assert_eq!(state.objects.get(firebrand).controller, actor.opponent());
                if return_source {
                    event::propose_and_commit(
                        &mut state,
                        event::ProposedEvent::zone_change(firebrand, Zone::Battlefield),
                    );
                    assert_eq!(state.objects.get(firebrand).zone_change_count, original + 2);
                    assert_eq!(state.objects.get(firebrand).controller, actor.opponent());
                }
                let lives = state.players.each_ref().map(|p| p.life);
                let saved = serde_json::to_vec(&state).unwrap();
                let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
                for branch in [&mut state, &mut restored] {
                    finish(branch);
                    assert_eq!(
                        branch.players[actor.opponent().index()].life,
                        lives[actor.opponent().index()] - 2
                    );
                    assert!(branch.engine.event_history.iter().any(
                        |e| matches!(e,CommittedEvent::Damage{source,target,amount:2,..}
                        if *source==firebrand && *target==Target::Player(actor.opponent()))
                    ));
                    crate::effect::crystal_prevention_v1::validate(branch).unwrap();
                }
                assert_eq!(
                    serde_json::to_vec(&state).unwrap(),
                    serde_json::to_vec(&restored).unwrap()
                );
            }
        }
    }
}
