use super::*;
use crate::ids::PlayerId;
use crate::policy_observation_v6::tests::{
    put, reach_ward_payment, ready_state_for, ward_multi_targeter_state,
    ward_same_source_abilities_state,
};
use crate::policy_surface_v5::PolicySurfaceV5;
use crate::rl::{
    observe_policy_v5, observe_policy_v6, PendingTriggerKindV2, PendingTriggerSemanticV2,
    TargetRefV1,
};
use crate::rl_session::FastActorResponseV1;
use crate::state::{GameState, Zone};

fn state(actor: PlayerId, top: &str) -> GameState {
    let mut state = ready_state_for(actor);
    put(&mut state, actor, "Forest", Zone::Hand);
    put(&mut state, actor.opponent(), top, Zone::Library);
    put(&mut state, actor.opponent(), "Plains", Zone::Library);
    state
}

fn view(state: &GameState) -> ObservationV6 {
    observe_policy_v6(state, &PolicySurfaceV5::new(), PlayerId::P0, 0, 0, 0, 1).unwrap()
}

fn priority(source: &Card) -> Vec<Action> {
    vec![
        Action::Pass { actor: Seat::P0 },
        Action::PlayLand {
            actor: Seat::P0,
            source: source.clone(),
        },
    ]
}

fn live(state: &GameState) -> ActorGraphV1 {
    let s = FastActorSessionV1::from_v3_fixture_state(state.clone());
    let FastActorResponseV1::Decision(d) = s.current_response() else {
        panic!("priority expected")
    };
    let before = s.diagnostic_state_hash();
    let graph = s.actor_graph_v1(d).unwrap();
    assert_eq!(graph.live_rows.len(), 2);
    for (action, &n) in s
        .diagnostic_current_action_semantics()
        .unwrap()
        .iter()
        .zip(&graph.live_rows)
    {
        let name = match action {
            Action::Pass { .. } => "PassAbility",
            Action::PlayLand { .. } => "PlayLand",
            other => panic!("unexpected fixture action {other:?}"),
        };
        assert_eq!(
            graph.record.indices[links(&graph, n, "name")[0]],
            feature(name)
        );
    }
    let mut stale = d;
    stale.step += 1;
    assert_eq!(s.actor_graph_v1(stale), Err(Error::InvalidDecision));
    assert_eq!(s.actor_graph_v1(d).unwrap(), graph);
    assert_eq!(before, s.diagnostic_state_hash());
    graph
}

fn links(g: &ActorGraphV1, node: usize, name: &str) -> Vec<usize> {
    let r = &g.record;
    (0..r.edge_parent.len())
        .filter(|&i| r.edge_parent[i] == node && r.edge_label[i] == feature(name))
        .map(|i| r.edge_child[i])
        .collect()
}

fn check_case(name: &str, graph: ActorGraphV1) {
    let cases: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../data/actor_graph_v1/public_cases_v1.json"
    ))
    .unwrap();
    assert_eq!(serde_json::to_value(graph).unwrap(), cases[name], "{name}");
}

#[test]
fn actor_graph_v1_reveal_and_shuffle_in_both_live_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut a = state(actor, "Island");
        let mut b = state(actor, "Mountain");
        let hidden = live(&a);
        assert_eq!(live(&b), hidden);
        let owner = actor.opponent();
        let mut other = a.clone();
        other.reveal_library_top(owner, owner, 1);
        assert_eq!(live(&other), hidden);
        a.reveal_library_top(actor, owner, 1);
        b.reveal_library_top(actor, owner, 1);
        assert_ne!(live(&a), hidden);
        assert_ne!(live(&a), live(&b));
        for world in [&mut a, &mut b] {
            world.shuffle_library(owner).unwrap();
            assert_eq!(live(world), hidden);
        }
    }
}

#[test]
fn actor_graph_v1_golden_columns_and_reverse_policy_order() {
    let mut game = state(PlayerId::P0, "Island");
    let v = view(&game);
    let source = &v.own_hand[0].stable;
    check_case("priority", encode(&v, &priority(source)).unwrap());
    game.reveal_library_top(PlayerId::P0, PlayerId::P1, 1);
    check_case(
        "known_Island",
        encode(&view(&game), &priority(source)).unwrap(),
    );
    let mut mountain = state(PlayerId::P0, "Mountain");
    mountain.reveal_library_top(PlayerId::P0, PlayerId::P1, 1);
    check_case(
        "known_Mountain",
        encode(&view(&mountain), &priority(source)).unwrap(),
    );

    // The following synthetic menus test column layout only. They do not
    // assert that the source Forest offers these abilities in a real game.
    let actor = Seat::P0;
    let targets = [Seat::P1, Seat::P0].map(|player| Action::ChooseTarget {
        actor,
        source: source.clone(),
        remaining: 1,
        target: TargetRefV1::Player { player },
    });
    check_case("targets", encode(&v, &targets).unwrap());
    let boolean = [true, false].map(|value| Action::ChooseEffectBoolean {
        actor,
        source: source.clone(),
        value,
    });
    check_case("boolean", encode(&v, &boolean).unwrap());
    let numbers = [0, 1, 2].map(|number| Action::ChooseEffectNumber {
        actor,
        source: source.clone(),
        number,
        minimum: 0,
        maximum: 2,
    });
    check_case("amount", encode(&v, &numbers).unwrap());
    assert_eq!(
        encode(&v, &[targets[0].clone(), targets[0].clone()]),
        Err(Error::UnsupportedMenu)
    );
    assert_eq!(encode(&v, &boolean[..1]), Err(Error::UnsupportedMenu));
    assert_eq!(
        encode(&v, &[targets[0].clone(), boolean[0].clone()]),
        Err(Error::UnsupportedMenu)
    );
}

#[test]
fn actor_graph_v1_one_node_per_duplicate_trigger_and_ordered_prefix() {
    let game = state(PlayerId::P0, "Island");
    let mut v =
        observe_policy_v5(&game, &PolicySurfaceV5::new(), PlayerId::P0, 0, 0, 0, 1).unwrap();
    let trigger = PendingTriggerSemanticV2 {
        source: Some(v.own_hand[0].stable.clone()),
        controller: Seat::P0,
        trigger_kind: PendingTriggerKindV2::TriggeredAbility,
        kicked: false,
        counter_distribution: None,
        counter_transfer: None,
    };
    v.projection.surface.engine_context.pending_triggers = vec![trigger.clone(); 3];
    check_case("triggers", trigger_graph_v1(&v, &[1], &[2, 0]).unwrap());
    let two = trigger_graph_v1(&v, &[1], &[0, 2]).unwrap();
    assert_ne!(two.live_rows[0], two.live_rows[1]);
    assert_eq!(
        links(&two, two.live_rows[0], "source"),
        links(&two, two.live_rows[1], "source")
    );
    assert_ne!(
        trigger_graph_v1(&v, &[1, 0], &[2]),
        trigger_graph_v1(&v, &[0, 1], &[2])
    );
    for (prefix, tail) in [(&[1][..], &[1, 2][..]), (&[0, 3], &[2]), (&[0, 1, 2], &[])] {
        assert_eq!(
            trigger_graph_v1(&v, prefix, tail),
            Err(Error::InvalidPrefix)
        );
    }
    v.projection.surface.engine_context.pending_triggers = vec![trigger; 7];
    for cut in 0..7 {
        let order = [6, 0, 5, 1, 4, 3, 2];
        let g = trigger_graph_v1(&v, &order[..cut], &order[cut..]).unwrap();
        assert_eq!(g.live_rows.len(), 7 - cut);
        assert_eq!(g.record.policy_node.len(), 7 - cut);
        assert_eq!(links(&g, 0, "TriggerOrderOptionPile").len(), 7 - cut);
    }
}

#[test]
fn actor_graph_v1_renumbering_is_invisible_and_stale_references_are_rejected() {
    let mut game = state(PlayerId::P0, "Island");
    game.reveal_library_top(PlayerId::P0, PlayerId::P1, 1);
    let mut v = view(&game);
    let old = v.own_hand[0].stable.clone();
    let before = encode(&v, &priority(&old)).unwrap();
    v.own_hand[0].stable.arena_id += 420;
    v.own_hand[0].stable.zone_change_count += 11;
    v.known_library_cards[1][0].card.stable.arena_id += 731;
    v.visible_projection_hash ^= 63;
    v.step_index += 471;
    let menu = priority(&v.own_hand[0].stable);
    assert_eq!(encode(&v, &menu).unwrap(), before);
    assert_eq!(encode(&v, &priority(&old)), Err(Error::UnresolvedReference));
    let fact = &v.known_library_cards[1][0].card.stable;
    assert_eq!(encode(&v, &priority(fact)), Err(Error::UnresolvedReference));
    v.own_hand[0].stable.zone_change_count += 1;
    assert_eq!(encode(&v, &menu), Err(Error::UnresolvedReference));
    v.projection.poison_counters = Some([0, 1]);
    assert_eq!(encode(&v, &menu), Err(Error::UnsupportedObservation));
}

#[test]
fn actor_graph_v1_ward_tracks_stack_occurrences_and_rejects_a_reentered_source() {
    let (mut game, _) = ward_same_source_abilities_state();
    let v = view(&game);
    let g = encode(&v, &[Action::Pass { actor: Seat::P0 }]).unwrap();
    let nodes = g
        .record
        .indices
        .iter()
        .enumerate()
        .filter_map(|(i, &id)| (id == feature("STACK_OBJECT")).then_some(i))
        .collect::<Vec<_>>();
    let queued = &v.extensions.queued_ward_payments;
    assert_eq!(queued.len(), 2);
    let targets: Vec<_> = queued
        .iter()
        .map(|q| {
            let n = nodes[q.stack_index as usize];
            let target = nodes[q.payment.targeting_stack_index as usize];
            assert_eq!(links(&g, n, "WardTarget"), [target]);
            target
        })
        .collect();
    assert_ne!(targets[0], targets[1]);
    assert_eq!(
        links(&g, targets[0], "CardSource"),
        links(&g, targets[1], "CardSource")
    );
    assert_eq!(links(&g, targets[0], "TARGET@0").len(), 1);
    reach_ward_payment(&mut game);
    let pending = view(&game);
    let boolean = |v: &ObservationV6| {
        [false, true].map(|value| Action::ChooseEffectBoolean {
            actor: Seat::P0,
            source: v
                .projection
                .surface
                .engine_context
                .pending_effect
                .as_ref()
                .unwrap()
                .source
                .clone()
                .unwrap(),
            value,
        })
    };
    let g = encode(&pending, &boolean(&pending)).unwrap();
    assert_eq!(links(&g, 0, "WardTarget").len(), 1);
    let (mut changed, _, terror) = ward_multi_targeter_state();
    for zone in [Zone::Graveyard, Zone::Battlefield] {
        crate::event::propose_and_commit(
            &mut changed,
            crate::event::ProposedEvent::zone_change(terror, zone),
        );
    }
    reach_ward_payment(&mut changed);
    let v = view(&changed);
    assert_eq!(encode(&v, &boolean(&v)), Err(Error::UnresolvedReference));
}

#[test]
#[cfg(not(feature = "limited-fdn-fixtures"))]
fn actor_graph_v1_real_blocker_prefixes_and_temporary_haste() {
    let data: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../data/flat_policy_v8/blocker_parity_fixture_v1.json"
    ))
    .unwrap();
    let mut cases = 0;
    let mut with_haste = 0;
    for case in data["cases"].as_array().unwrap() {
        let mut v: ObservationV6 = serde_json::from_value(case["observation"].clone()).unwrap();
        let actions: Vec<crate::rl::LegalActionV5> =
            serde_json::from_value(case["legal_actions"].clone()).unwrap();
        let menu = actions.into_iter().map(|a| a.semantic).collect::<Vec<_>>();
        let first = encode(&v, &menu).unwrap();
        assert_eq!(first.live_rows, [0, 1]);
        assert_eq!(
            first
                .record
                .edge_label
                .iter()
                .filter(|&&x| x == feature("PendingBlock"))
                .count(),
            1
        );
        let scan = v
            .projection
            .policy_surface_context
            .private_combat_selection
            .as_mut()
            .unwrap();
        scan.selected.clear();
        v.projection
            .surface
            .surface_context
            .private_blockers
            .as_mut()
            .unwrap()
            .accumulated
            .clear();
        let clean = encode(&v, &menu).unwrap();
        assert_ne!(clean, first);
        assert!(!clean.record.edge_label.contains(&feature("PendingBlock")));
        if let Some(effect) = v
            .projection
            .surface
            .continuous_effects
            .iter_mut()
            .find(|e| e.grants_haste)
        {
            effect.grants_haste = false;
            let without = encode(&v, &menu).unwrap();
            assert_ne!(without, clean);
            assert!(clean.record.indices.contains(&feature("GrantsHaste")));
            assert!(!without.record.indices.contains(&feature("GrantsHaste")));
            with_haste += 1;
        }
        cases += 1;
    }
    assert_eq!((cases, with_haste), (4, 1));
}
