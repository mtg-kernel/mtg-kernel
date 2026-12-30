use super::*;
use crate::eternal_lurrus_v1::{lurrus_state, TurnGrantV1};
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::receipt_tests_v1::around_receipt;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    put(&mut state, PlayerId::P1, "Island", Zone::Library);
    state
}

fn lava_dart() -> (GameState, ObjectId) {
    let mut state = world();
    let player = PlayerId::P0;
    let dart = put(&mut state, player, "Lava Dart", Zone::Graveyard);
    put(&mut state, player, "Mountain", Zone::Battlefield);
    state.players[player.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    let grant = TurnGrantV1 {
        card: ObjectLinkV4 {
            object: dart,
            zone_change_count: state.objects.get(dart).zone_change_count,
        },
        turn: state.turn_key_v1(),
        active: player,
    };
    lurrus_state(&mut state).flashback_grants.push(grant);
    (state, dart)
}

#[test]
fn graveyard_route_offer_stops_before_cast_announcement() {
    let (state, dart) = lava_dart();
    let ((below, ()), (crossed, ())) = around_receipt(
        &state,
        |state| begin_cast(state, PlayerId::P0, dart),
        |event| matches!(event, CommittedEvent::SphinxLoreCastOptionsV1 { .. }),
    );
    assert!(below.engine.pending_cast.is_some());
    assert_eq!(below.objects.get(dart).zone, Zone::Stack);
    assert!(crossed.engine.pending_cast.is_none());
    assert!(crossed.stack.is_empty());
    assert_eq!(crossed.objects.get(dart).zone, Zone::Graveyard);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, dart))
    );
}

#[test]
fn paid_graveyard_route_stops_before_finalizing_cast() {
    let (mut state, dart) = lava_dart();
    begin_cast(&mut state, PlayerId::P0, dart);
    let pending = state.engine.pending_cast.as_ref().unwrap();
    let choice = pending.sphinx_lore_v1.unwrap();
    let routes = &sphinx_lore_cast_v1::options_record(&state, choice.options_history_index)
        .unwrap()
        .routes;
    let index = routes
        .iter()
        .position(|route| *route == sphinx_lore_cast_v1::RouteV1::Snapcaster)
        .unwrap();
    apply_pending_cast_effect_option(&mut state, index.try_into().unwrap()).unwrap();
    apply_choose_target(&mut state, Target::Player(PlayerId::P1)).unwrap();
    assert_cast_receipt_boundary(&state, dart, |event| {
        matches!(event, CommittedEvent::SphinxLoreCastSelectedV1 { .. })
    });
}

#[test]
fn deluge_life_x_receipt_stops_before_finalizing_cast() {
    for x in [0, 2] {
        let mut state = world();
        let deluge = put(&mut state, PlayerId::P0, "Toxic Deluge", Zone::Hand);
        let initial_life = state.players[0].life;
        state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
        begin_cast(&mut state, PlayerId::P0, deluge);
        apply_pending_cast_effect_option(&mut state, x).unwrap();
        let crossed = assert_cast_receipt_boundary(&state, deluge, |event| {
            matches!(event, CommittedEvent::CastLifeXPaidV1 { spell, amount, .. }
                if *spell == deluge && *amount == x)
        });
        assert_eq!(crossed.players[0].life, initial_life - i32::from(x));
        let Some(CommittedEvent::CastLifeXPaidV1 { loss, .. }) =
            crossed.engine.event_history.last()
        else {
            panic!("life-X receipt must be the crossing");
        };
        if x == 0 {
            assert!(loss.is_none());
        } else {
            let (at, paid) = loss.unwrap();
            assert_eq!(paid, i32::from(x));
            assert!(matches!(crossed.engine.event_history.get(at as usize),
                Some(CommittedEvent::LifeLoss { player: PlayerId::P0, amount }) if *amount == paid));
        }
    }
}

fn assert_cast_receipt_boundary(
    state: &GameState,
    spell: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> GameState {
    let ((below, _), (crossed, stopped)) =
        around_receipt(state, |state| finalize_cast(state, Vec::new()), receipt);
    stopped.unwrap();
    assert!(below.objects.get(spell).v4.finalized_cast_binding.is_some());
    assert!(crossed
        .objects
        .get(spell)
        .v4
        .finalized_cast_binding
        .is_none());
    assert_eq!(crossed.stack, state.stack);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, spell))
    );
    crossed
}

/// The cast's own trigger checkpoint charges its first SBA sweep, the
/// cast's last charge. When that sweep crosses, the cast grants no
/// priority: the other player's pass stays as it was.
#[test]
fn crossed_cast_trigger_checkpoint_grants_no_priority() {
    use crate::step_bound_v1::{receipt_tests_v1::start_at, steps_since_decision_v1};
    let bound = crate::step_bound_v1::STEP_BOUND_V1;
    let mut state = world();
    let bolt = put(&mut state, PlayerId::P1, "Lightning Bolt", Zone::Hand);
    state.players[1].mana_pool[ManaColor::R.pool_index()] = 1;
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass {
            player: PlayerId::P0,
            ..
        }
    ));
    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass {
            player: PlayerId::P1,
            ..
        }
    ));
    let passes = state.engine.priority_passes;
    assert_ne!(passes, [false, false]);
    begin_cast(&mut state, PlayerId::P1, bolt);
    apply_choose_target(&mut state, Target::Player(PlayerId::P0)).unwrap();

    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    finalize_cast(&mut pilot, Vec::new()).unwrap();
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=128).contains(&cost), "cast cost: {cost}");
    let receipts = |state: &GameState| {
        let history = &state.engine.event_history;
        history
            .range_v2(..history.len())
            .iter()
            .cloned()
            .collect::<Vec<_>>()
    };

    // With the sweep at 65,536 the cast completes and grants priority.
    let mut fit = state.clone();
    start_at(&mut fit, bound - cost);
    finalize_cast(&mut fit, Vec::new()).unwrap();
    assert_eq!(steps_since_decision_v1(&fit), bound);
    assert_eq!(receipts(&fit), receipts(&pilot));
    assert_eq!(fit.engine.priority_passes, [false, false]);
    assert_eq!(fit.priority_player, PlayerId::P1);

    // At 65,537 the sweep crosses after every receipt of the cast.
    let mut crossed = state.clone();
    start_at(&mut crossed, bound + 1 - cost);
    finalize_cast(&mut crossed, Vec::new()).unwrap();
    assert_eq!(steps_since_decision_v1(&crossed), bound + 1);
    assert_eq!(receipts(&crossed), receipts(&fit));
    assert_eq!(crossed.stack, fit.stack);
    assert_eq!(crossed.stack.last().unwrap().source, bolt);
    assert_eq!(crossed.engine.pending_triggers, fit.engine.pending_triggers);
    assert_eq!(crossed.engine.priority_passes, passes);
    assert_eq!(crossed.priority_player, PlayerId::P1);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, bolt))
    );
    assert_eq!(
        advance_until_decision(&mut crossed),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: bolt,
        }
    );
}
