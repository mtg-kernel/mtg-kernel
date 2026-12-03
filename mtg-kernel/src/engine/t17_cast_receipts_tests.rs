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
