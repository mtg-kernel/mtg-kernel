use super::*;
use crate::environment_randomization_v2::{GameEnvironmentRandomizationV2, PhysicalOwnerV2};

fn with_rng(state: &GameState, environment: bool, seed: u64) -> GameState {
    let mut value = serde_json::to_value(state).unwrap();
    value.as_object_mut().unwrap().remove("rng");
    value
        .as_object_mut()
        .unwrap()
        .remove("environment_randomization_v2");
    if environment {
        let mut rng = GameEnvironmentRandomizationV2::new(seed);
        rng.set_live_shuffle_ordinal(PhysicalOwnerV2::P0, 4);
        rng.set_live_shuffle_ordinal(PhysicalOwnerV2::P1, 9);
        value["environment_randomization_v2"] = serde_json::to_value(rng).unwrap();
    } else {
        value["rng"] = serde_json::json!({"state":seed});
    }
    serde_json::from_value(value).unwrap()
}
fn decision(s: &FastActorSessionV1) -> FastActorDecisionV1 {
    let FastActorResponseV1::Decision(d) = s.current_response() else {
        panic!("decision")
    };
    d
}

#[test]
fn v4_chance_v3_preserves_boundary_ignores_real_seed_and_diversifies_shuffles() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for environment in [false, true] {
            for form in 0..3 {
                let names = if form == 1 {
                    vec!["Squadron Hawk", "Squadron Hawk", "Forest", "Mountain"]
                } else {
                    vec!["Forest", "Forest", "Island", "Mountain"]
                };
                let original =
                    library_tests::sampling_fixture(actor, form, &names, false, true, false);
                let a = FastActorSessionV1::from_v3_fixture_state(with_rng(
                    &original,
                    environment,
                    111,
                ));
                let b = FastActorSessionV1::from_v3_fixture_state(with_rng(
                    &original,
                    environment,
                    999,
                ));
                let before = a.state.clone();
                let d = decision(&a);
                let known = a.state.players[actor.index()].library[0];
                assert_ne!(a.state, b.state);
                assert_eq!(
                    a.kernel_search_visible_key_v4(8),
                    b.kernel_search_visible_key_v4(8)
                );
                let x = a
                    .kernel_search_redeterminized_clone_mode_v4(
                        81,
                        V4SearchSampleMode::FutureChanceV3,
                    )
                    .unwrap();
                let y = b
                    .kernel_search_redeterminized_clone_mode_v4(
                        81,
                        V4SearchSampleMode::FutureChanceV3,
                    )
                    .unwrap();
                assert_eq!(x.state, y.state);
                assert_eq!(
                    x.current.as_ref().unwrap().candidates,
                    y.current.as_ref().unwrap().candidates
                );
                assert_eq!(
                    boundary(&a, d, V4SearchSampleMode::FutureChanceV3).unwrap(),
                    boundary(&x, d, V4SearchSampleMode::FutureChanceV3).unwrap()
                );
                assert_eq!(
                    super::tests::tensor_and_output(&a),
                    super::tests::tensor_and_output(&x)
                );
                assert_eq!(
                    a.kernel_search_action_token_v4(d),
                    x.kernel_search_action_token_v4(d)
                );
                assert_eq!(x.state.players[actor.index()].library[0], known);
                if environment {
                    let rng = x.state.environment_randomization_v2().unwrap();
                    assert_eq!(rng.next_live_shuffle_ordinal(PhysicalOwnerV2::P0), 4);
                    assert_eq!(rng.next_live_shuffle_ordinal(PhysicalOwnerV2::P1), 9);
                } else {
                    assert!(x.state.legacy_rng().is_some());
                }
                let positions: std::collections::BTreeSet<_> = (1..=32)
                    .map(|seed| {
                        let mut sample = a
                            .kernel_search_redeterminized_clone_mode_v4(
                                seed,
                                V4SearchSampleMode::FutureChanceV3,
                            )
                            .unwrap();
                        sample.state.shuffle_library(actor).unwrap();
                        assert!(sample.state.known_library_cards(actor, actor).is_empty());
                        sample.state.players[actor.index()]
                            .library
                            .iter()
                            .position(|id| *id == known)
                            .unwrap()
                    })
                    .collect();
                assert!(positions.len() > 1, "future known-card slot remained fixed");
                assert_eq!(before, a.state);
                let old = a.kernel_search_redeterminized_clone_library_v2(81).unwrap();
                assert_eq!(a.state.legacy_rng(), old.state.legacy_rng());
                assert_eq!(
                    a.state.environment_randomization_v2(),
                    old.state.environment_randomization_v2()
                );
            }
        }
    }
}

#[test]
fn v4_search_key_and_scores_track_the_observer_not_the_private_order() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let owner = actor.opponent();
        let world = |swapped: bool, revealed: bool| {
            let mut state = super::tests::state(actor);
            if swapped {
                state.players[owner.index()].library.swap(0, 1);
            }
            if revealed {
                state.reveal_library_top(actor, owner, 1);
            }
            FastActorSessionV1::from_v3_fixture_state(state)
        };
        let key = |s: &FastActorSessionV1| s.kernel_search_visible_key_v4(8).unwrap();
        let inputs = |s: &FastActorSessionV1| {
            (
                s.diagnostic_current_action_semantics().unwrap(),
                s.kernel_search_action_token_v4(decision(s)).unwrap(),
                super::tests::tensor_and_output(s),
            )
        };
        let hidden = world(false, false);
        let swapped = world(true, false);
        assert_ne!(hidden.state, swapped.state);
        assert_eq!(key(&hidden), key(&swapped));
        assert_eq!(inputs(&hidden), inputs(&swapped));
        let known = world(false, true);
        let other = world(true, true);
        assert_ne!(key(&hidden), key(&known));
        assert_ne!(key(&known), key(&other));
        let (known_tensor, _, _) = super::tests::tensor_and_output(&known);
        let (other_tensor, _, _) = super::tests::tensor_and_output(&other);
        assert_ne!(known_tensor, other_tensor);
        for s in [&hidden, &swapped, &known, &other] {
            let expected = inputs(s);
            let mut reassigned = false;
            for seed in [81, 999] {
                let sample = s
                    .kernel_search_redeterminized_clone_mode_v4(
                        seed,
                        V4SearchSampleMode::FutureChanceV3,
                    )
                    .unwrap();
                let prior = &s.state.players[owner.index()];
                let after = &sample.state.players[owner.index()];
                reassigned |= after.hand != prior.hand || after.library != prior.library;
                assert_eq!(key(&sample), key(s));
                assert_eq!(inputs(&sample), expected);
                assert_eq!(
                    sample.state.known_library_cards(actor, owner),
                    s.state.known_library_cards(actor, owner)
                );
            }
            assert!(reassigned, "changing only future RNG is insufficient");
        }
    }
}

#[test]
fn v4_pending_library_branch_replays_the_prefix_shuffle_and_next_draw() {
    // One Hawk is selected already. Pick a second, then finish while a third
    // is still available. The known Forest must survive sampling but lose
    // its position after the real library shuffle.
    let names = [
        "Forest",
        "Squadron Hawk",
        "Squadron Hawk",
        "Squadron Hawk",
        "Mountain",
        "Island",
    ];
    let mode = V4SearchSampleMode::FutureChanceV3;
    let visible = |s: &FastActorSessionV1| {
        let d = decision(s);
        (
            s.kernel_search_visible_key_v4(8).unwrap(),
            s.kernel_search_action_token_v4(d).unwrap(),
            s.diagnostic_current_action_semantics().unwrap(),
            super::tests::tensor_and_output(s),
        )
    };
    for actor in [PlayerId::P0, PlayerId::P1] {
        for environment in [false, true] {
            // A real Hawk entry records a journal that frozen sampling cannot
            // rebind. Check both samplers before replaying the staged trigger.
            if crate::garruks_uprising_v1::records_entry_observations() {
                let state = crate::rl_session::search_library_fixture_v3(
                    actor, 1, &names, false, true, true,
                );
                let live =
                    FastActorSessionV1::from_v3_fixture_state(with_rng(&state, environment, 111));
                let initial = live.state.clone();
                let expected = visible(&live);
                assert!(initial
                    .engine
                    .event_history
                    .iter()
                    .any(crate::garruks_uprising_v1::is_history));
                // Both reject the entry journal before shuffling, but only
                // FutureChanceV3 classifies a hidden reference separately.
                for (sampler, refusal) in [
                    (
                        V4SearchSampleMode::LibraryChoiceV2,
                        Error::HiddenStateContract,
                    ),
                    (
                        V4SearchSampleMode::FutureChanceV3,
                        Error::HiddenReferenceConflict,
                    ),
                ] {
                    assert_eq!(
                        live.kernel_search_redeterminized_clone_mode_v4(81, sampler)
                            .err(),
                        Some(refusal),
                        "{sampler:?} {actor:?} environment={environment}"
                    );
                    assert_eq!(live.state, initial);
                    assert_eq!(visible(&live), expected);
                }
            }
            let state = library_tests::sampling_fixture(actor, 1, &names, false, true, true);
            let root =
                FastActorSessionV1::from_v3_fixture_state(with_rng(&state, environment, 111));
            let initial = root.state.clone();
            let expected = visible(&root);
            let sample = |seed| {
                root.kernel_search_redeterminized_clone_mode_v4(seed, mode)
                    .unwrap()
            };
            let mut branch = sample(81);
            let sibling = branch.clone();
            let saved = sibling.state.clone();
            assert_eq!(visible(&branch), expected);
            let known = initial.known_library_cards(actor, actor);
            assert_eq!(known.len(), 1);
            assert_eq!(saved.known_library_cards(actor, actor), known);

            let mut prefix = Vec::new();
            for finish in [false, true] {
                let d = decision(&branch);
                let token = branch.kernel_search_action_token_v4(d).unwrap();
                let menu = branch.diagnostic_current_action_semantics().unwrap();
                let index = menu
                    .iter()
                    .position(|action| match action {
                        ActionSemanticV1::ChooseEffectTarget { .. } => !finish,
                        ActionSemanticV1::FinishEffectSelection { .. } => finish,
                        _ => false,
                    })
                    .unwrap() as u32;
                let response = branch.kernel_search_consume_v4(d, token, index).unwrap();
                prefix.push((d, token, menu, index, response));
                assert_eq!(root.state, initial);
                assert_eq!(sibling.state, saved);
                assert_eq!(visible(&root), expected);
                assert_eq!(visible(&sibling), expected);
            }
            assert!(branch.state.engine.halted.is_none());
            assert!(branch.state.known_library_cards(actor, actor).is_empty());
            assert_eq!(branch.state.players[actor.index()].hand.len(), 2);
            if environment {
                let owner = if actor == PlayerId::P0 {
                    PhysicalOwnerV2::P0
                } else {
                    PhysicalOwnerV2::P1
                };
                let ordinal = |s: &GameState| {
                    s.environment_randomization_v2()
                        .unwrap()
                        .next_live_shuffle_ordinal(owner)
                };
                assert_eq!(ordinal(&branch.state), ordinal(&saved) + 1);
            } else {
                assert_ne!(branch.state.legacy_rng(), saved.legacy_rng());
            }

            // Recreate the sampled world from the original, not from the
            // advanced session. No menu lookup may substitute a new index.
            let mut replay = sample(81);
            assert_eq!(replay.state, saved);
            for (d, token, menu, index, response) in &prefix {
                assert_eq!(decision(&replay), *d);
                assert_eq!(&replay.diagnostic_current_action_semantics().unwrap(), menu);
                assert_eq!(
                    &replay.kernel_search_consume_v4(*d, *token, *index).unwrap(),
                    response
                );
            }
            assert_eq!(branch.state, replay.state);
            let top = branch.state.players[actor.index()].library[0];
            assert_eq!(branch.state.draw_card(actor), Some(top));
            assert_eq!(replay.state.draw_card(actor), Some(top));
            assert_eq!(branch.state, replay.state);
            // Hold the actual game seed and choice prefix fixed. A different
            // sampled world must be able to produce a different card name.
            let top_def = branch.state.objects.get(top).card_def;
            assert!((1..=32).any(|seed| {
                let mut alternate = sample(seed);
                if alternate.state.players[actor.index()].library
                    == initial.players[actor.index()].library
                {
                    return false;
                }
                assert_eq!(alternate.state.known_library_cards(actor, actor), known);
                for (d, token, _, index, _) in &prefix {
                    alternate
                        .kernel_search_consume_v4(*d, *token, *index)
                        .unwrap();
                }
                let drawn = alternate.state.draw_card(actor).unwrap();
                alternate.state.objects.get(drawn).card_def != top_def
            }));
            assert_eq!(root.state, initial);
            assert_eq!(sibling.state, saved);
        }
    }
}

#[test]
fn v4_chance_v3_empty_partial_and_physical_step() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for (form, names, partial) in [
            (0, vec!["Lightning Bolt", "Counterspell"], false),
            (
                1,
                vec!["Squadron Hawk", "Squadron Hawk", "Squadron Hawk", "Forest"],
                true,
            ),
            (2, vec!["Forest", "Mountain", "Island"], false),
        ] {
            let state = library_tests::sampling_fixture(actor, form, &names, false, false, partial);
            let s = FastActorSessionV1::from_v3_fixture_state(state);
            let before = s.state.clone();
            let sample = s
                .kernel_search_redeterminized_clone_mode_v4(81, V4SearchSampleMode::FutureChanceV3)
                .unwrap();
            let d = decision(&sample);
            let token = sample.kernel_search_action_token_v4(d).unwrap();
            for i in 0..d.legal_action_count {
                let mut via = sample.clone();
                let mut direct = sample.clone();
                assert_eq!(
                    via.kernel_search_consume_v4(d, token, i).unwrap(),
                    direct.step(d.episode_id, d.step, i).unwrap()
                );
                assert_eq!(via.state, direct.state);
            }
            assert_eq!(before, s.state);
        }
    }
}

#[test]
#[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
fn v4_chance_v3_bound_report_invariant_to_real_seed_both_modes_and_seats() {
    use crate::model_guided_search_core_v4::{Error as SearchError, Limits};
    use crate::paired_bo1_harness_v1::PairedBo1PolicyInputV1;
    use crate::sideboard_play_policy_v1::FrozenPlayPolicyV1;
    let limits = Limits {
        simulations: 16,
        transitions: 64,
        depth: 4,
        seed: 29,
    };
    for actor in [PlayerId::P0, PlayerId::P1] {
        for environment in [false, true] {
            let state = library_tests::fixture(
                actor,
                0,
                &["Forest", "Forest", "Island", "Mountain"],
                false,
                true,
                false,
            );
            let a = FastActorSessionV1::from_v3_fixture_state(with_rng(&state, environment, 111));
            let b = FastActorSessionV1::from_v3_fixture_state(with_rng(&state, environment, 999));
            let before = a.state.clone();
            let mut policy = FrozenPlayPolicyV1::training_fixture_v4();
            policy.score_fast_session_v1(&a).unwrap();
            let x = PairedBo1PolicyInputV1::new(&a, decision(&a))
                .report_search_future_v3(&policy, limits)
                .unwrap();
            let y = PairedBo1PolicyInputV1::new(&b, decision(&b))
                .report_search_future_v3(&policy, limits)
                .unwrap();
            assert_eq!(x, y);
            assert_eq!(before, a.state);
            let mut stale = decision(&a);
            stale.step += 1;
            assert_eq!(
                PairedBo1PolicyInputV1::new(&a, stale).report_search_future_v3(&policy, limits),
                Err(SearchError::InvalidAdapterBinding)
            );
        }
    }
}
