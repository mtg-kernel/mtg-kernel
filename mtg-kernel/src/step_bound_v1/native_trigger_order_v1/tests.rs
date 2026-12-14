use super::*;
use crate::card_def::card_id_by_name;
use crate::event::{self, ProposedEvent};
use crate::state::{Step, Zone};
use crate::step_bound_v1::IssuanceV1;

#[test]
fn exact_choice_tree_includes_all_5040_orders_at_seven() {
    // The children exhaust the complement and extend distinct prefixes, so
    // their leaves are disjoint. No game or list of permutations is needed.
    fn visit(here: Occurrences, n: usize) -> usize {
        let expected: Vec<_> = (0..n).filter(|i| !here.prefix.contains(i)).collect();
        assert_eq!(here.remaining, expected);
        if expected.is_empty() {
            assert_eq!(here.prefix.len(), n);
            return 1;
        }
        let mut leaves = 0;
        for index in expected {
            let child = here.after(index).unwrap();
            assert_eq!(
                child.prefix.split_last(),
                Some((&index, here.prefix.as_slice()))
            );
            leaves += visit(child, n);
        }
        leaves
    }
    for (n, leaves) in [(2, 2), (3, 6), (4, 24), (5, 120), (6, 720), (7, 5040)] {
        assert_eq!(visit(Occurrences::new(n).unwrap(), n), leaves);
    }
    for n in [0, 1, 8, usize::MAX] {
        assert!(Occurrences::new(n).is_none());
    }
}

fn enter(state: &mut GameState, counts: [usize; 2]) {
    state.step = Step::Main1;
    let mut events = Vec::new();
    for player in [PlayerId::P0, PlayerId::P1] {
        for _ in 0..counts[player.index()] {
            let card = state.draw_card(player).unwrap();
            events.push(ProposedEvent::zone_change(card, Zone::Battlefield));
        }
    }
    event::propose_and_commit_batch(state, events);
}

/// Simultaneous Pauper ETBs, with a different private card in each hand.
fn batch(p0: usize, p1: usize) -> GameState {
    let deck = |count, private: &str| {
        let mut cards = vec![card_id_by_name("Voldaren Epicure").unwrap(); count];
        cards.push(card_id_by_name(private).unwrap());
        cards
    };
    let mut state =
        GameState::new_from_libraries(&deck(p0, "Mountain"), &deck(p1, "Swamp"), rl::card_name, 17);
    enter(&mut state, [p0, p1]);
    state.draw_card(PlayerId::P0).unwrap();
    state.draw_card(PlayerId::P1).unwrap();
    state.engine.pending_triggers = crate::trigger::collect_and_process(&mut state);
    assert_eq!(state.engine.pending_triggers.len(), p0 + p1);
    state
}

fn open<'a>(
    state: &'a mut GameState,
    surface: &'a mut PolicySurfaceV5,
    decision: &PolicyDecisionV5,
) -> NativeTriggerOrderV1<'a> {
    NativeTriggerOrderV1::try_open(state, surface, decision, TriggerOrderCountsV1::default())
        .unwrap()
        .expect("eligible group")
}

fn assert_same_world(state: &GameState, before: &GameState) {
    assert_eq!(state, before);
    // Neither transient is part of GameState equality.
    let history = &state.engine.event_history;
    let original = &before.engine.event_history;
    assert_eq!(history.step_budget_v1(), original.step_budget_v1());
    assert_eq!(
        history.issuance_v1().offer(),
        original.issuance_v1().offer()
    );
}

#[test]
fn both_seats_six_then_seven_match_direct_surface_commits() {
    let mut state = batch(6, 7);
    let mut surface = PolicySurfaceV5::new();
    let mut counts = TriggerOrderCountsV1 {
        policy_steps: 19,
        physical_decisions: 11,
    };
    for (actor, private, order) in [
        (PlayerId::P0, "Mountain", &[4, 1, 5, 0, 3, 2][..]),
        (PlayerId::P1, "Swamp", &[6, 2, 3, 0, 4, 1, 5][..]),
    ] {
        let n = order.len();
        let decision = surface.next_decision(&mut state).unwrap();
        let before = state.clone();
        let context = surface.harness_public_context();
        let mut direct = state.clone();
        let mut reference = surface.clone();
        reference
            .apply(
                &mut direct,
                PolicyActionV5::Surface(SurfaceAction::Action(Action::OrderTriggers(
                    order.to_vec(),
                ))),
            )
            .unwrap();
        assert!(direct.engine.halted.is_none());
        assert_eq!(direct.stack.len(), before.stack.len() + n);

        rl::reset_test_policy_v5_materialization_calls();
        let mut driver =
            NativeTriggerOrderV1::try_open(&mut state, &mut surface, &decision, counts)
                .unwrap()
                .unwrap();
        for (k, &index) in order.iter().enumerate() {
            let menu = driver.menu().unwrap().unwrap();
            let observation = menu.observation();
            assert_eq!(observation.acting_player, rl::PlayerSeatV1::from(actor));
            assert_eq!(observation.own_hand.len(), 1);
            assert_eq!(observation.own_hand[0].card_name, private);
            assert!(observation.known_hand_cards[actor.opponent().index()].is_empty());
            assert_eq!(observation.step_index, counts.policy_steps + k as u64);
            assert_eq!(observation.physical_decision_id, counts.physical_decisions);
            assert_eq!(
                (observation.substep_index, observation.substep_count),
                (k as u32, n as u32)
            );
            assert_eq!(menu.ordered_prefix(), &order[..k]);
            let expected: Vec<_> = (0..n).filter(|i| !order[..k].contains(i)).collect();
            assert_eq!(menu.remaining(), expected.as_slice());
            driver.pick(&menu, index).unwrap();
            assert_same_world(driver.state, &before);
            assert_eq!(driver.surface.harness_public_context(), context);
        }
        assert!(driver.menu().unwrap().is_none());
        assert_eq!(rl::test_policy_v5_materialization_calls(), (n as u64, 0));
        let committed = driver.finish().unwrap();
        assert_eq!(committed.policy_steps, counts.policy_steps + n as u64);
        assert_eq!(committed.physical_decisions, counts.physical_decisions + 1);
        counts = committed;
        assert_same_world(&state, &direct);
        assert_eq!(
            surface.harness_public_context(),
            reference.harness_public_context()
        );
        assert!(
            NativeTriggerOrderV1::try_open(&mut state, &mut surface, &decision, counts).is_err()
        );
    }
    assert!(state.engine.pending_triggers.is_empty());
}

#[test]
fn replay_from_the_issued_snapshot_rebuilds_the_prefix_and_final_answer() {
    let mut state = batch(4, 0);
    let mut surface = PolicySurfaceV5::new();
    let decision = surface.next_decision(&mut state).unwrap();
    let mut saved = state.clone();
    let mut saved_surface = surface.clone();

    let mut live = open(&mut state, &mut surface, &decision);
    for index in [2, 0] {
        let menu = live.menu().unwrap().unwrap();
        live.pick(&menu, index).unwrap();
    }
    let partial = live.menu().unwrap().unwrap();
    assert_eq!(partial.ordered_prefix(), &[2, 0]);
    assert_eq!(partial.remaining(), &[1, 3]);
    assert_same_world(live.state, &saved);

    // Replay the recorded indices against new menus from the issued snapshot.
    // A menu from another opening is stale even at an identical prefix.
    let mut replay = open(&mut saved, &mut saved_surface, &decision);
    for &index in partial.ordered_prefix() {
        let menu = replay.menu().unwrap().unwrap();
        replay.pick(&menu, index).unwrap();
    }
    assert!(replay.pick(&partial, 3).is_err());
    for index in [3, 1] {
        let left = live.menu().unwrap().unwrap();
        let right = replay.menu().unwrap().unwrap();
        assert_eq!(left.observation(), right.observation());
        assert_eq!(left.ordered_prefix(), right.ordered_prefix());
        assert_eq!(left.remaining(), right.remaining());
        live.pick(&left, index).unwrap();
        replay.pick(&right, index).unwrap();
    }
    let counts = live.finish().unwrap();
    assert_eq!(counts.policy_steps, 4);
    assert_eq!(counts.physical_decisions, 1);
    assert_eq!(replay.finish().unwrap(), counts);
    assert_same_world(&saved, &state);
    assert_eq!(
        saved_surface.harness_public_context(),
        surface.harness_public_context()
    );
}

#[test]
fn equal_occurrences_require_distinct_picks_including_the_last() {
    let source = card_id_by_name("Gixian Infiltrator").unwrap();
    let land = card_id_by_name("Swamp").unwrap();
    let mut state = GameState::new_from_libraries(&[source, land, land], &[], rl::card_name, 11);
    enter(&mut state, [3, 0]);
    let lands: Vec<_> = state.players[0]
        .battlefield
        .iter()
        .copied()
        .filter(|&id| state.objects.get(id).card_def == land)
        .collect();
    assert_eq!(lands.len(), 2);
    event::commit_sacrifice_death_group_v1(&mut state, &lands);
    state.engine.pending_triggers = crate::trigger::collect_and_process(&mut state);
    let mut surface = PolicySurfaceV5::new();
    let decision = surface.next_decision(&mut state).unwrap();
    let before = state.clone();

    let mut driver = open(&mut state, &mut surface, &decision);
    let first = driver.menu().unwrap().unwrap();
    let rows = &first
        .observation()
        .projection
        .surface
        .engine_context
        .pending_triggers;
    assert_eq!(rows[0], rows[1]);
    assert_eq!(first.remaining(), &[0, 1]);
    assert!(driver.pick(&first, 2).is_err());
    driver.pick(&first, 1).unwrap();
    assert!(driver.pick(&first, 0).is_err());
    let last = driver.menu().unwrap().unwrap();
    assert_eq!(last.ordered_prefix(), &[1]);
    assert_eq!(last.remaining(), &[0]);
    assert!(driver.pick(&last, 1).is_err());
    assert!(driver.finish().is_err());
    assert_same_world(&state, &before);

    let mut retry = open(&mut state, &mut surface, &decision);
    assert!(retry.pick(&first, 1).is_err());
    let fresh = retry.menu().unwrap().unwrap();
    retry.pick(&fresh, 1).unwrap();
    assert!(retry.pick(&last, 0).is_err());
    let forced = retry.menu().unwrap().unwrap();
    retry.pick(&forced, 0).unwrap();
    assert!(retry.pick(&forced, 0).is_err());
    assert_eq!(retry.finish().unwrap().policy_steps, 2);
    assert_eq!(state.stack.len(), 2);
}

#[test]
fn malformed_prefix_and_foreign_branch_cannot_choose_even_a_common_remainder() {
    let mut state = batch(3, 0);
    let mut surface = PolicySurfaceV5::new();
    let decision = surface.next_decision(&mut state).unwrap();
    let mut driver = open(&mut state, &mut surface, &decision);
    for index in [2, 0] {
        let menu = driver.menu().unwrap().unwrap();
        driver.pick(&menu, index).unwrap();
    }
    for bad in [vec![0, 2], vec![2, 2], vec![2, 3], vec![]] {
        let mut forged = driver.menu().unwrap().unwrap();
        Arc::make_mut(&mut forged.choices).prefix = bad;
        assert!(driver.pick(&forged, 1).is_err());
    }
    let valid = driver.menu().unwrap().unwrap();
    assert_eq!(valid.ordered_prefix(), &[2, 0]);
    driver.pick(&valid, 1).unwrap();
    driver.finish().unwrap();
}

#[test]
fn seven_keeps_legacy_permutations_and_eight_keeps_its_refusal() {
    let mut state = batch(7, 0);
    let mut surface = PolicySurfaceV5::new();
    let decision = surface.next_decision(&mut state).unwrap();
    assert_eq!(
        rl::core_policy_action_candidates_v5(&decision, &state)
            .unwrap()
            .len(),
        5040
    );
    let mut state = batch(8, 0);
    let mut surface = PolicySurfaceV5::new();
    let decision = surface.next_decision(&mut state).unwrap();
    let before = state.clone();
    assert!(NativeTriggerOrderV1::try_open(
        &mut state,
        &mut surface,
        &decision,
        Default::default()
    )
    .unwrap()
    .is_none());
    assert_eq!(
        rl::policy_legal_action_candidates_v5(&decision, &surface, &state)
            .unwrap_err()
            .0,
        "trigger order decision has 8 pending triggers, exceeding fail-closed cap 7"
    );
    assert_same_world(&state, &before);
}

#[test]
fn requires_the_live_issued_decision_and_exact_group_boundary() {
    let mut state = batch(3, 2);
    let mut surface = PolicySurfaceV5::new();
    let decision = surface.next_decision(&mut state).unwrap();
    let reject = |state: &mut GameState,
                  surface: &mut PolicySurfaceV5,
                  decision: &PolicyDecisionV5| {
        let before = state.clone();
        assert!(
            NativeTriggerOrderV1::try_open(state, surface, decision, Default::default()).is_err()
        );
        assert_same_world(state, &before);
    };

    let mut raw = batch(3, 2);
    let wrapped = PolicyDecisionV5::Surface(SurfaceDecision::Decision(
        engine::advance_until_decision(&mut raw),
    ));
    reject(&mut raw, &mut surface, &wrapped);

    let mut forged = decision.clone();
    let PolicyDecisionV5::Surface(SurfaceDecision::Decision(Decision::OrderTriggers {
        pending,
        ..
    })) = &mut forged
    else {
        panic!("missing order")
    };
    pending.swap(0, 1);
    reject(&mut state, &mut surface, &forged);

    let mut stale = state.clone();
    stale.players[0].life -= 1;
    reject(&mut stale, &mut surface, &decision);
    for evidence in [IssuanceV1::Unissued, IssuanceV1::Restored] {
        let mut bare = state.clone();
        bare.engine.event_history.set_issuance_v1(evidence);
        reject(&mut bare, &mut surface, &decision);
    }
    // These edits keep the issued world fingerprint, including the queue length.
    let mut swapped = state.clone();
    swapped.engine.pending_triggers.swap(0, 1);
    assert_eq!(IssuedWorldV1::of(&swapped), IssuedWorldV1::of(&state));
    reject(&mut swapped, &mut surface, &decision);
    let mut longer = state.clone();
    longer.engine.pending_triggers[3].controller = PlayerId::P0;
    assert_eq!(IssuedWorldV1::of(&longer), IssuedWorldV1::of(&state));
    reject(&mut longer, &mut surface, &decision);

    use crate::policy_surface_v5::{CombatContextV1, CombatScanKindV1};
    surface.set_combat_context_v1(
        &CombatContextV1 {
            kind: CombatScanKindV1::Attackers,
            player: PlayerId::P0,
            attacker: None,
            candidates: state.players[0].battlefield.clone(),
            cursor: 0,
            selected: vec![],
            blockers: None,
        },
        1,
    );
    reject(&mut state, &mut surface, &decision);
    assert!(surface.scan_active());
}

#[test]
fn crossed_work_and_terminals_admit_no_menu() {
    let mut state = batch(2, 0);
    let mut surface = PolicySurfaceV5::new();
    let decision = surface.next_decision(&mut state).unwrap();
    let mut ended = state.clone();
    ended.players[1].has_lost = true;
    assert!(NativeTriggerOrderV1::try_open(
        &mut ended,
        &mut surface,
        &decision,
        Default::default()
    )
    .is_err());

    let mut meter = state.engine.event_history.step_budget_v1();
    meter.steps = step_bound_v1::STEP_BOUND_V1 + 1;
    state.engine.event_history.set_step_budget_v1(meter);
    step_bound_v1::late_fingerprints_v1::take();
    rl::reset_test_policy_v5_materialization_calls();
    assert!(NativeTriggerOrderV1::try_open(
        &mut state,
        &mut surface,
        &decision,
        Default::default()
    )
    .is_err());
    assert_eq!(state.engine.event_history.step_budget_v1(), meter);
    assert_eq!(step_bound_v1::late_fingerprints_v1::take(), 0);
    let terminal = surface.next_decision(&mut state).unwrap();
    assert!(terminal.is_terminal());
    assert!(matches!(
        state.engine.event_history.issuance_v1(),
        IssuanceV1::Terminal(_)
    ));
    for input in [&decision, &terminal] {
        assert!(NativeTriggerOrderV1::try_open(
            &mut state,
            &mut surface,
            input,
            Default::default()
        )
        .is_err());
    }
    assert_eq!(rl::test_policy_v5_materialization_calls(), (0, 0));
}

#[test]
fn observation_refusal_never_falls_back_to_raw_pending_sources() {
    let mut state = batch(2, 0);
    let mut surface = PolicySurfaceV5::new();
    let decision = surface.next_decision(&mut state).unwrap();
    let object_id = state.engine.pending_triggers[0].source;
    state.engine.until_end_of_turn.push(
        engine::UntilEndOfTurnEffect::ResolvedObjectControlEffect {
            object_id,
            object_zone_change_count: state.objects.get(object_id).zone_change_count,
            previous_controller: PlayerId::P1,
            controller: PlayerId::P0,
            timestamp: 1,
        },
    );
    let refusal = rl::observe_policy_v5(&state, &surface, PlayerId::P0, 0, 0, 0, 2).unwrap_err();
    let before = state.clone();
    let driver = open(&mut state, &mut surface, &decision);
    assert_eq!(driver.menu().err().unwrap(), refusal.0);
    assert_same_world(driver.state, &before);
}
