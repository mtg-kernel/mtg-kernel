//! Registered absence operands, not Crystal admission.
use super::*;
use crate::policy_observation_v6::tests::{put, ready_state};
#[test]
fn absent_crystal_keeps_registered_shield_damage_and_restore_unchanged() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state();
        let source = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let target = put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        state.engine.active_replacements.push(ActiveReplacement {
            id: 1,
            source: target,
            kind: ReplacementEffectKind::PreventNextDamage {
                target: Target::Object(target),
                remaining: 2,
            },
        });
        let bytes = serde_json::to_vec(&state).unwrap();
        assert!(!requires_successor(&state));
        validate(&state).unwrap();
        assert_eq!(serde_json::to_vec(&state).unwrap(), bytes);
        let mut replay: GameState = serde_json::from_slice(&bytes).unwrap();
        for current in [&mut state, &mut replay] {
            crate::event::propose_and_commit(
                current,
                crate::event::ProposedEvent::damage(source, Target::Object(target), 3),
            );
            assert_eq!(current.objects.get(target).damage, 1);
            assert!(current.engine.active_replacements.is_empty());
            assert!(!requires_successor(current));
            validate(current).unwrap();
        }
        assert_eq!(
            serde_json::to_vec(&state).unwrap(),
            serde_json::to_vec(&replay).unwrap()
        );
    }
}
#[test]
fn nondamage_classifier_requires_every_branch_and_never_guesses_unknown_leaves() {
    let draw = EffectOp::DrawCards {
        player: PlayerRef::Controller,
        count: 1,
    };
    assert!(ordinary_nondamage(&draw));
    assert!(ordinary_nondamage(&EffectOp::Sequence(vec![draw.clone()])));
    assert!(ordinary_nondamage(&EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![draw.clone()]
    }));
    assert!(!ordinary_nondamage(&EffectOp::Sequence(vec![
        draw,
        EffectOp::DealDamage {
            target: TargetRef::Opponent,
            amount: 3
        }
    ])));
    assert!(!ordinary_nondamage(&EffectOp::StandardV1(
        crate::standard_cards_v1::StandardOpV1::SourceLastPowerDamageV1
    )));
}
#[test]
fn payment_comparison_never_accepts_an_unpublished_crystal_marker_on_registered_item() {
    use crate::engine::{self, Action, Decision};
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = crate::policy_observation_v6::tests::ready_state_for(actor);
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        state.players[actor.index()].mana_pool[crate::mana::ManaColor::R.pool_index()] = 1;
        engine::advance_until_decision(&mut state);
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::ChooseTargets { .. }
        ));
        engine::issue_and_step_for_test(
            &mut state,
            Action::ChooseTarget(Target::Player(actor.opponent())),
        )
        .unwrap();
        engine::advance_until_decision(&mut state);
        let original = state
            .stack
            .iter()
            .find(|i| i.source == bolt)
            .unwrap()
            .clone();
        assert!(source_power_payment_matches(&state, &original, &original));
        let mut forged = original.clone();
        forged.v4.crystal_prevention_started_v1 = CrystalPreventionStartedV1(Some(0));
        let before = serde_json::to_vec(&state).unwrap();
        assert!(!source_power_payment_matches(&state, &forged, &original));
        assert_eq!(serde_json::to_vec(&state).unwrap(), before);
    }
}
#[test]
fn absent_stack_wrapper_writes_no_hash_input_or_serialized_field() {
    #[derive(Default)]
    struct Writes(usize);
    impl std::hash::Hasher for Writes {
        fn finish(&self) -> u64 {
            self.0 as u64
        }
        fn write(&mut self, bytes: &[u8]) {
            self.0 += bytes.len();
        }
    }
    let mut hash = Writes::default();
    std::hash::Hash::hash(&CrystalPreventionStartedV1::default(), &mut hash);
    assert_eq!(hash.0, 0);
    let value = serde_json::to_value(crate::state::StackStateV4::default()).unwrap();
    assert!(value.get("crystal_prevention_started_v1").is_none());
    std::hash::Hash::hash(&CrystalPreventionStartedV1(Some(0)), &mut hash);
    assert!(hash.0 > 0);
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn absent_crystal_real_incinerating_keeps_legacy_optional_cost_and_replay() {
    use crate::engine::{self, Action, Decision, OptionalCostChoice};
    use crate::mana::ManaColor;
    for actor in [PlayerId::P0, PlayerId::P1] {
        for pay in [false, true] {
            let mut state = crate::policy_observation_v6::tests::ready_state_for(actor);
            let target = put(
                &mut state,
                actor.opponent(),
                "Llanowar Elves",
                Zone::Battlefield,
            );
            let card = put(&mut state, actor, "Forest", Zone::Hand);
            put(&mut state, actor, "Forest", Zone::Hand);
            put(&mut state, actor, "Forest", Zone::Library);
            let spell = put(&mut state, actor, "Incinerating Blast", Zone::Hand);
            state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
            state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 4;
            assert!(
                matches!(engine::advance_until_decision(&mut state),Decision::CastSpellOrPass {player,..} if player==actor)
            );
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::ChooseTargets { .. }
            ));
            engine::issue_and_step_for_test(
                &mut state,
                Action::ChooseTarget(Target::Object(target)),
            )
            .unwrap();
            engine::advance_until_decision(&mut state);
            for _ in 0..10 {
                let d = engine::advance_until_decision(&mut state);
                if matches!(d,Decision::ChooseOptionalCost {player,..} if player==actor) {
                    break;
                }
                assert!(matches!(d, Decision::CastSpellOrPass { .. }), "{d:?}");
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            assert!(
                matches!(engine::advance_until_decision(&mut state),Decision::ChooseOptionalCost {player,discard_payable:true,..}
                if player==actor)
            );
            assert!(state.engine.pending_effect.is_none());
            assert!(!requires_successor(&state));
            let bytes = serde_json::to_vec(&state).unwrap();
            let mut replay: GameState = serde_json::from_slice(&bytes).unwrap();
            for current in [&mut state, &mut replay] {
                engine::issue_and_step_for_test(
                    current,
                    Action::ChooseOptionalCost(if pay {
                        OptionalCostChoice::Discard
                    } else {
                        OptionalCostChoice::Decline
                    }),
                )
                .unwrap();
                if pay {
                    assert!(matches!(
                        engine::advance_until_decision(current),
                        Decision::Discard { .. }
                    ));
                    engine::issue_and_step_for_test(current, Action::Discard(vec![card])).unwrap();
                }
                for _ in 0..15 {
                    let d = engine::advance_until_decision(current);
                    if current.stack.is_empty() && current.engine.pending_triggers.is_empty() {
                        break;
                    }
                    assert!(matches!(d, Decision::CastSpellOrPass { .. }), "{d:?}");
                    engine::issue_and_step_for_test(current, Action::Pass).unwrap();
                }
                assert_eq!(current.objects.get(spell).zone, Zone::Graveyard);
                assert_eq!(
                    current.objects.get(card).zone,
                    if pay { Zone::Graveyard } else { Zone::Hand }
                );
                assert!(!requires_successor(current));
                validate(current).unwrap();
            }
            assert_eq!(
                serde_json::to_vec(&state).unwrap(),
                serde_json::to_vec(&replay).unwrap()
            );
        }
    }
}

#[test]
fn typed_nondamage_effects_preserve_their_own_dispatch_and_reject_nested_damage() {
    let safe = vec![
        EffectOp::MoveObject {
            object: ObjectRef::ThisSource,
            to_zone: Zone::Battlefield,
        },
        EffectOp::CreateToken {
            token_def: 0,
            controller: PlayerRef::Controller,
        },
        EffectOp::PutPlusOnePlusOneCounter {
            object: ObjectRef::Target(0),
        },
        EffectOp::DestroyObject {
            object: ObjectRef::Target(0),
        },
        EffectOp::GrantKeywordTargetUntilEndOfTurn {
            object: ObjectRef::Target(0),
            keyword: crate::card_def::Keywords::INDESTRUCTIBLE,
        },
        EffectOp::ReturnAbilitySourceFromGraveyard { tapped: true },
    ];
    assert!(ordinary_nondamage(&EffectOp::Sequence(safe.clone())));
    for op in safe {
        assert!(ordinary_nondamage(&op));
        assert!(!ordinary_nondamage(&EffectOp::Choice {
            controller: PlayerRef::Controller,
            options: vec![
                op,
                EffectOp::DealDamage {
                    target: TargetRef::Opponent,
                    amount: 1
                }
            ],
        }));
    }
    assert!(!ordinary_nondamage(&EffectOp::MayPayManaThen {
        player: PlayerRef::Controller,
        colored: vec![],
        generic: 0,
        then: Box::new(EffectOp::DealDamage {
            target: TargetRef::Opponent,
            amount: 1
        }),
    }));
    assert!(!ordinary_nondamage(&EffectOp::BindAuthorityEntryGainLifeV1));
}

#[test]
fn registered_fight_primitive_without_crystal_keeps_generic_batch_and_restore() {
    let op = EffectOp::FightObjects {
        first: ObjectRef::Target(0),
        second: ObjectRef::Target(1),
        target_spec: crate::card_def::TargetSpec::ControlledCreatureThenOpponentCreature,
    };
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state();
        let spell = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        let first = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let second = put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        let mut ctx = ExecCtx::no_targets(spell, actor);
        ctx.targets = vec![Target::Object(first), Target::Object(second)];
        ctx.target_contracts = ctx
            .targets
            .iter()
            .map(|target| crate::state::StackTargetContractV4::capture(&state, *target))
            .collect();
        let bytes = serde_json::to_vec(&state).unwrap();
        let mut replay: GameState = serde_json::from_slice(&bytes).unwrap();
        for current in [&mut state, &mut replay] {
            assert!(!requires_successor(current));
            crate::effect::execute(&op, &ctx, current);
            assert_eq!(current.objects.get(first).damage, 1);
            assert_eq!(current.objects.get(second).damage, 1);
            assert!(!current.engine.event_history.iter().any(|event| matches!(
                event,
                CommittedEvent::CrystalBatchPreparedV3 { .. }
                    | CommittedEvent::CrystalExecutionV1 { .. }
            )));
            validate(current).unwrap();
            assert!(!requires_successor(current));
        }
        assert_eq!(
            serde_json::to_vec(&state).unwrap(),
            serde_json::to_vec(&replay).unwrap()
        );
        assert_eq!(state.state_hash(), replay.state_hash());
    }
}

#[test]
fn registered_self_fight_is_one_twice_power_packet_with_current_lifelink_and_restore() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state();
        let source = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let contract = crate::state::AbilitySourceContractV4::capture(&state, source);
        state.players[actor.index()]
            .battlefield
            .retain(|id| *id != source);
        state.players[actor.opponent().index()]
            .battlefield
            .push(source);
        state.objects.get_mut(source).controller = actor.opponent();
        state.objects.get_mut(source).v4.lifelink_keyword_counters = 1;
        let mut ctx = ExecCtx::no_targets(source, actor);
        ctx.ability_source_contract = Some(contract);
        ctx.targets = vec![Target::Object(source)];
        ctx.target_contracts = vec![crate::state::StackTargetContractV4::capture(
            &state,
            Target::Object(source),
        )];
        let op = EffectOp::FightObjects {
            first: ObjectRef::ThisSource,
            second: ObjectRef::Target(0),
            target_spec: crate::card_def::TargetSpec::OpponentControlledCreature,
        };
        let life = state.players[actor.opponent().index()].life;
        let mut replay: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        for current in [&mut state, &mut replay] {
            crate::effect::execute(&op, &ctx, current);
            assert_eq!(current.objects.get(source).damage, 2);
            assert_eq!(current.players[actor.opponent().index()].life, life + 2);
            let packets = current
                .engine
                .event_history
                .iter()
                .filter_map(|event| match event {
                    CommittedEvent::Damage {
                        source: dealt,
                        target,
                        amount,
                    } if *dealt == source => Some((*target, *amount)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(packets, vec![(Target::Object(source), 2)]);
            assert!(!requires_successor(current));
        }
        assert_eq!(
            serde_json::to_vec(&state).unwrap(),
            serde_json::to_vec(&replay).unwrap()
        );
    }
}

#[test]
fn registered_snap_keeps_its_true_land_choice_on_the_nondamage_path() {
    let id = crate::card_def::card_id_by_name("Snap").expect("registered base Snap");
    let definition = &crate::card_def::CARD_DEFS[id as usize];
    assert!(definition.is_executable());
    let root = (definition.spell_effect)().expect("Snap spell program");
    assert!(super::ordinary_nondamage(&root));
    assert!(!super::has_damage(&root));
    assert!(
        matches!(root,crate::effect::EffectOp::Sequence(ref ops) if matches!(ops.as_slice(),[
            crate::effect::EffectOp::MoveObject {object:crate::effect::ObjectRef::Target(0),to_zone:crate::state::Zone::Hand},
            crate::effect::EffectOp::UntapUpToLands {chooser:crate::effect::PlayerRef::Controller,max_targets:2},
        ]))
    );
}

#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[path = "crystal_prevention_owned_frame_tests.rs"]
mod owned_frame;

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn genuine_replaced_counter_power_primitive_keeps_actual_count_and_sample_across_restore() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = crate::policy_observation_v6::tests::ready_state_for(actor);
        let season = put(&mut state, actor, "Doubling Season", Zone::Hand);
        crate::event::propose_and_commit(
            &mut state,
            crate::event::ProposedEvent::zone_change(season, Zone::Battlefield),
        );
        let source = put(&mut state, actor, "Forest", Zone::Battlefield);
        let dealer = put(&mut state, actor, "Savannah Lions", Zone::Battlefield);
        let recipient = put(
            &mut state,
            actor.opponent(),
            "Shivan Dragon",
            Zone::Battlefield,
        );
        assert_eq!(
            crate::engine::checked_effective_pt(&state, recipient).unwrap(),
            (5, 5)
        );
        let bite = crate::card_def::card_id_by_name("Bite Down").unwrap();
        let mut op = (crate::card_def::CARD_DEFS[usize::from(bite)].spell_effect)().unwrap();
        let EffectOp::CreatureTargetPowerDamage { plus1_plus1, .. } = &mut op else {
            panic!("actual Bite Down target contract changed")
        };
        // Explicit counter-bearing power-damage primitive using the genuine
        // target contract. This is not a claimed Bite Down printed counter
        // ability or an invented registered Infectious Bite definition.
        assert_eq!(*plus1_plus1, 0);
        *plus1_plus1 = 1;
        let mut ctx = ExecCtx::no_targets(source, actor);
        ctx.targets = vec![Target::Object(dealer), Target::Object(recipient)];
        ctx.target_contracts = ctx
            .targets
            .iter()
            .map(|target| crate::state::StackTargetContractV4::capture(&state, *target))
            .collect();
        let original = serde_json::to_vec(&state).unwrap();
        let mut result = None;
        for _ in 0..3 {
            let mut branch: GameState = serde_json::from_slice(&original).unwrap();
            let previous = branch.engine.event_history.len() - 1;
            let capture = capture_creature_power(&mut branch, &ctx, &op, &[]).unwrap();
            let until = branch.engine.event_history.len();
            assert_eq!(branch.objects.get(dealer).counters.plus1_plus1, 2);
            assert_eq!(capture.counter_history.len(), 1);
            assert_eq!(capture.signed_power, 4);
            validate_creature_power_capture(&branch, &capture, &ctx, &op, &[], previous, until)
                .unwrap();
            let mut rewritten = capture.clone();
            rewritten
                .source_after
                .as_mut()
                .unwrap()
                .counters
                .plus1_plus1 = 1;
            let before = serde_json::to_vec(&branch).unwrap();
            assert!(validate_creature_power_capture(
                &branch,
                &rewritten,
                &ctx,
                &op,
                &[],
                previous,
                until
            )
            .is_err());
            assert_eq!(serde_json::to_vec(&branch).unwrap(), before);
            crate::doubling_season_v48::validate_token_journals(&branch).unwrap();
            let damage = capture.damage.as_ref().unwrap().proposed();
            crate::event::propose_and_commit(
                &mut branch,
                crate::event::ProposedEvent::Damage(damage),
            );
            assert_eq!(branch.objects.get(recipient).damage, 4);
            assert_eq!(branch.objects.get(recipient).zone, Zone::Battlefield);
            let restored: GameState =
                serde_json::from_slice(&serde_json::to_vec(&branch).unwrap()).unwrap();
            assert_eq!(restored, branch);
            if let Some(expected) = &result {
                assert_eq!(&branch, expected);
            }
            result = Some(branch);
        }
    }
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn closed_crystal_prevention_proof_rejects_live_state_tamper_after_cached_cursor() {
    use crate::engine::{self, Action, Decision};
    use crate::event_history_v1::proof_tests_v1;

    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut state = crate::policy_observation_v6::tests::ready_state_for(actor);
    let barricade = put(&mut state, opponent, "Crystal Barricade", Zone::Battlefield);
    let target = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
    state.engine.next_replacement_id = 78;
    state.engine.active_replacements.push(ActiveReplacement {
        id: 77,
        source: barricade,
        kind: ReplacementEffectKind::PreventNextDamage {
            target: Target::Object(target),
            remaining: 2,
        },
    });
    let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    state.players[actor.index()].mana_pool[crate::mana::ManaColor::R.pool_index()] = 1;
    engine::advance_until_decision(&mut state);
    engine::issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::ChooseTargets { .. }
    ));
    engine::issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(target)))
        .unwrap();
    for _ in 0..16 {
        let decision = engine::advance_until_decision(&mut state);
        if state.stack.is_empty() && state.engine.pending_effect.is_none() {
            break;
        }
        match decision {
            Decision::CastSpellOrPass { .. } => {
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
            }
            Decision::ChooseEffectOption { .. } => {
                engine::issue_and_step_for_test(&mut state, Action::ChooseEffectOption(0)).unwrap();
            }
            other => panic!("unexpected decision during Crystal resolution: {other:?}"),
        }
    }
    assert!(boundaries(&state).next().is_some());
    assert!(state.stack.is_empty());
    assert!(state.engine.pending_effect.is_none());

    // First post-closure call establishes the proof; second call hits the proof.
    validate(&state).unwrap();
    let before = proof_tests_v1::uses();
    validate(&state).unwrap();
    assert_eq!(proof_tests_v1::uses(), before + 1);

    let closed_boundary = boundaries(&state).next().unwrap().clone();

    // 1. Live active_replacements tamper: resurrect or alter tracked shield ID 77.
    let mut shield_tamper = state.clone();
    shield_tamper.engine.active_replacements.clear();
    shield_tamper
        .engine
        .active_replacements
        .push(ActiveReplacement {
            id: 77,
            source: barricade,
            kind: ReplacementEffectKind::PreventNextDamage {
                target: Target::Object(target),
                remaining: 99,
            },
        });
    assert!(validate(&shield_tamper).is_err());

    // 2. Live stack tamper: reintroduce closed item onto state.stack.
    let mut stack_tamper = state.clone();
    stack_tamper.stack.push((*closed_boundary.item).clone());
    assert!(validate(&stack_tamper).is_err());

    // 3. Live event_log tamper: private Crystal boundary leaked into event_log.
    let mut log_tamper = state.clone();
    log_tamper
        .engine
        .event_log
        .push(CommittedEvent::CrystalPreventionBoundaryV1 {
            boundary: Box::new(closed_boundary.clone()),
        });
    assert!(validate(&log_tamper).is_err());

    // 4. Live objects tamper: corrupt source card_def so owned_root mismatches.
    let mut object_tamper = state.clone();
    object_tamper.objects.get_mut(bolt).card_def =
        crate::card_def::card_id_by_name("Forest").unwrap();
    assert!(validate(&object_tamper).is_err());
}

#[test]
fn forced_scans_non_crystal_history_validates_ordered_donated_archive() {
    let mut state = ready_state();
    let source = put(
        &mut state,
        PlayerId::P0,
        "Llanowar Elves",
        Zone::Battlefield,
    );
    let target = put(
        &mut state,
        PlayerId::P1,
        "Llanowar Elves",
        Zone::Battlefield,
    );
    crate::event::propose_and_commit(
        &mut state,
        crate::event::ProposedEvent::damage(source, Target::Object(target), 1),
    );
    assert!(!state.engine.event_history.is_empty());
    validate(&state).unwrap();
    assert_eq!(validate_ordered_donated_archive(&state), Ok(()));
    crate::event_history_v1::guard_tests_v1::with_scans_forced(|| {
        assert_eq!(validate_ordered_donated_archive(&state), Ok(()));
    });

    // Ensure non-Crystal events under forced scans do not spuriously enter validate(state).
    let mut marker_without_history = state;
    marker_without_history.engine.twinflame_combat_v38 =
        crate::twinflame_tyrant_v1::combat::StateV38(Some(
            crate::twinflame_tyrant_v1::combat::PendingV38 {
                publication: 0,
                latest: 0,
                remaining: Vec::new(),
                selected: None,
                packets: Vec::new(),
                outcomes: Vec::new(),
                shields: Vec::new(),
            },
        ));
    assert!(validate(&marker_without_history).is_err());
    assert_eq!(
        validate_ordered_donated_archive(&marker_without_history),
        Ok(())
    );
    crate::event_history_v1::guard_tests_v1::with_scans_forced(|| {
        assert_eq!(
            validate_ordered_donated_archive(&marker_without_history),
            Ok(())
        );
    });
}
