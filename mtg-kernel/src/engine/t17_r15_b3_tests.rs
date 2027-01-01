use super::*;
use crate::policy_observation_v6::tests::{put, ready_state};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

#[test]
fn recurring_nightmare_crossing_skips_the_entry_checkpoint_query() {
    let mut state = ready_state();
    put(&mut state, P1, "Island", Zone::Library);
    let nightmare = put(&mut state, P0, "Recurring Nightmare", Zone::Battlefield);
    let cost = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let returned = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);

    issue_and_step_for_test(&mut state, Action::ActivateAbility(nightmare, 0)).unwrap();
    for _ in 0..8 {
        let action = match advance_until_decision(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                let target = Target::Object(returned);
                assert!(legal_targets.contains(&target));
                Action::ChooseTarget(target)
            }
            Decision::ChooseCostTargets { candidates, .. } => {
                assert!(candidates.contains(&cost));
                Action::ChooseCostTarget(cost)
            }
            Decision::CastSpellOrPass { .. } => break,
            other => panic!("unexpected Recurring Nightmare decision: {other:?}"),
        };
        step(&mut state, action).unwrap();
    }
    let item = state
        .stack
        .last()
        .expect("paid Recurring Nightmare ability");
    assert_eq!(item.source, nightmare);
    assert_eq!(item.kind, StackItemKind::ActivatedAbility);
    assert_eq!(state.objects.get(nightmare).zone, Zone::Hand);
    assert_eq!(state.objects.get(cost).zone, Zone::Graveyard);

    let ((fit, completed), (crossed, _)) =
        t17_r12_open_sites_tests::at_bound(&state, nightmare, resolve_top_of_stack, |event| {
            matches!(event, CommittedEvent::ZoneChange {
                object, from: Zone::Graveyard, to: Zone::Battlefield, ..
            } if *object == returned)
        });
    assert_eq!(completed, ResolutionProgress::Complete);
    for scene in [&fit, &crossed] {
        assert_eq!(scene.objects.get(returned).zone, Zone::Battlefield);
        assert_eq!(scene.objects.get(nightmare).zone, Zone::Hand);
        assert_eq!(scene.objects.get(cost).zone, Zone::Graveyard);
        assert!(scene.stack.is_empty());
        assert!(scene.engine.pending_effect.is_none());
    }
}

#[test]
fn private_draw_commit_refuses_a_crossed_brainstorm_context() {
    let mut state = ready_state();
    put(&mut state, P1, "Island", Zone::Library);
    let first = put(&mut state, P0, "Island", Zone::Library);
    let second = put(&mut state, P0, "Forest", Zone::Library);
    let spell = put(&mut state, P0, "Brainstorm", Zone::Hand);
    state.players[P0.index()].mana_pool[crate::mana::ManaColor::U.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
    let decision = advance_until_decision(&mut state);
    assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
    assert!(state.engine.pending_cast.is_none());
    let item = state.stack.last().expect("paid Brainstorm spell");
    assert_eq!(item.source, spell);
    let legal = stack_target_legalities(item, &state).unwrap();
    let ctx = resolution_exec_ctx_v1(
        &state,
        item,
        event::niv_damage_origin_for_resolving_item_v1(&state, item),
        copy_legal_targets_v1(&state, item, &legal),
    );

    // The first draw cuts the live interval. Call the native commit path
    // directly to exercise its entry check without the public commit latch.
    let ((fit, ()), (crossed, ())) = t17_r12_open_sites_tests::at_bound(
        &state,
        ctx.source,
        |scene| {
            // Brainstorm's resolution steps run directly, so mark that
            // resolution as `resolve_top_of_stack` does.
            crate::step_bound_v1::with_resolving_source_v1(scene, ctx.source, |scene| {
                event::propose_draw_attempt(scene, ctx.controller);
                event::commit_without_linked_aura_v1(
                    scene,
                    event::ProposedEvent::draw(ctx.controller),
                    None,
                );
            });
        },
        |event| matches!(event, CommittedEvent::Draw { object: Some(id), .. } if *id == first),
    );
    assert_eq!(fit.players[P0.index()].hand, [first, second]);
    assert!(fit.players[P0.index()].library.is_empty());
    assert_eq!(crossed.players[P0.index()].hand, [first]);
    assert_eq!(crossed.players[P0.index()].library, [second]);
    assert_eq!(crossed.stack, state.stack);
}
