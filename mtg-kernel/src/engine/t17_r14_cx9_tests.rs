use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1,
    receipt_tests_v1::{scoped_watch_move, start_at, MOVE_CHARGE},
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    // Keep every source distinct from the driver's no-source sentinel.
    put(&mut state, P1, "Island", Zone::Library);
    state
}

fn priority_over(state: &mut GameState, player: PlayerId, source: ObjectId, kind: StackItemKind) {
    let decision = advance_until_decision(state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { player: offered, .. } if offered == player),
        "expected priority over {source:?}, got {decision:?}"
    );
    assert_eq!(
        state.stack.last().map(|item| (item.source, item.kind)),
        Some((source, kind)),
    );
}

#[test]
fn icetill_explorer_single_card_mill_crossing_halts() {
    let mut state = world();
    let explorer = put(&mut state, P0, "Icetill Explorer", Zone::Battlefield);
    let land = put(&mut state, P0, "Forest", Zone::Hand);
    let milled = put(&mut state, P0, "Island", Zone::Library);
    put(&mut state, P0, "Plains", Zone::Library);
    issue_and_step_for_test(&mut state, Action::PlayLand(land)).unwrap();
    priority_over(&mut state, P0, explorer, StackItemKind::TriggeredAbility);
    step(&mut state, Action::Pass).unwrap();
    priority_over(&mut state, P1, explorer, StackItemKind::TriggeredAbility);

    let ((fit, completed), (crossed, halted)) = t17_r12_open_sites_tests::at_bound(
        &state,
        explorer,
        |scene| {
            step(scene, Action::Pass).unwrap();
            advance_until_decision_in_driver_v1(scene)
        },
        |event| matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Library, to: Zone::Graveyard, .. } if *object == milled),
    );
    assert!(matches!(completed, Decision::CastSpellOrPass { .. }));
    assert_eq!(fit.objects.get(milled).zone, Zone::Graveyard);
    assert_eq!(
        halted,
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: explorer,
        }
    );
    assert_eq!(crossed.objects.get(milled).zone, Zone::Graveyard);
}

#[test]
fn brightglass_gearhulk_carries_a_crossing_in_the_staged_search() {
    let mut state = world();
    let first = put(&mut state, P0, "Novice Inspector", Zone::Library);
    let second = put(&mut state, P0, "Gingerbrute", Zone::Library);
    let rest = put(&mut state, P0, "Forest", Zone::Library);
    let gearhulk = put(&mut state, P0, "Brightglass Gearhulk", Zone::Hand);
    for color in [ManaColor::G, ManaColor::W] {
        state.players[P0.index()].mana_pool[color.pool_index()] = 2;
    }
    issue_and_step_for_test(&mut state, Action::CastSpell(gearhulk)).unwrap();
    for kind in [StackItemKind::Spell, StackItemKind::TriggeredAbility] {
        for player in [P0, P1] {
            priority_over(&mut state, player, gearhulk, kind);
            step(&mut state, Action::Pass).unwrap();
        }
    }
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseEffectOption { source, option_count: 2, .. } if source == gearhulk
    ));
    step(&mut state, Action::ChooseEffectOption(1)).unwrap();
    for pick in [first, second] {
        let target = Target::Object(pick);
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectTargets { source, legal_targets, .. }
                if source == gearhulk && legal_targets.contains(&target)
        ));
        if pick == first {
            step(&mut state, Action::ChooseEffectTarget(target)).unwrap();
        }
    }

    // The second pick closes the selection. Count the answer and the advance
    // that commits the staged search as one interval.
    let resolve = |scene: &mut GameState| {
        step(scene, Action::ChooseEffectTarget(Target::Object(second))).unwrap();
        advance_until_decision_in_driver_v1(scene)
    };
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    let (completed, (move_step, overrun)) = {
        let _watch = scoped_watch_move(first, Zone::Library, Zone::Hand);
        let completed = resolve(&mut pilot);
        (
            completed,
            MOVE_CHARGE.take().expect("the search moves the first pick"),
        )
    };
    assert!(matches!(completed, Decision::CastSpellOrPass { .. }));
    let cost = steps_since_decision_v1(&pilot);
    assert!(!overrun);
    assert!((1..=128).contains(&cost));
    assert!((1..=cost).contains(&move_step));

    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    assert_eq!(resolve(&mut fit), completed);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit.engine.event_history, pilot.engine.event_history);
    assert_eq!(fit.players[P0.index()].library, [rest]);
    assert_eq!(fit.objects.get(first).zone, Zone::Hand);
    assert_eq!(fit.objects.get(second).zone, Zone::Hand);

    // The receipt watcher observes the charge on the discarded world. The
    // live history and journal still contain exactly their pre-answer data.
    let mut crossed = state.clone();
    start_at(&mut crossed, STEP_BOUND_V1 + 1 - move_step);
    late_charges_v1::take();
    late_writes_v1::take();
    let (halted, charge) = {
        let _watch = scoped_watch_move(first, Zone::Library, Zone::Hand);
        let halted = resolve(&mut crossed);
        (halted, MOVE_CHARGE.take())
    };
    let late_charges = late_charges_v1::take();
    let late_writes = late_writes_v1::take();
    assert_eq!(charge, Some((STEP_BOUND_V1 + 1, true)));
    assert_eq!(
        halted,
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: gearhulk,
        }
    );
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, gearhulk)),
    );
    assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
    assert!(late_charges.is_empty(), "late charges: {late_charges:?}");
    assert!(late_writes.is_empty(), "late writes: {late_writes:?}");
    assert_eq!(crossed.engine.event_history, state.engine.event_history);
    assert_eq!(
        crossed.observation_journal.notes(),
        state.observation_journal.notes(),
    );
    assert_eq!(
        crossed.players[P0.index()].library,
        state.players[P0.index()].library
    );
    assert!(crossed.stack.is_empty(), "the held ability was pushed back");
}
