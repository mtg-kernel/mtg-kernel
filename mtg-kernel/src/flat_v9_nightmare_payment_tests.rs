//! Recurring Nightmare on a synthetic C5c board. The engine pays both costs.
//! Only the hand-knowledge mode changes between the two sessions.

use super::*;
use crate::flat_policy_v2::{FlatRelativePlayerV2::SelfPlayer, FlatTargetKindV2};
use crate::state::{AbilitySourceContractV4, PaidCostRefV4, StackTargetContractV4};

#[path = "flat_v9_hand_forward_tests.rs"]
mod hand_forward;

const NIGHTMARE: &str = "Recurring Nightmare";
const PUP: &str = "Jackal Pup";
const ELVES: &str = "Llanowar Elves";
const ANGLER: &str = "Gurmag Angler";

struct Nightmare {
    start: GameState,
    card: ObjectId,
    pup: ObjectId,
    elves: ObjectId,
    angler: ObjectId,
}

impl Nightmare {
    fn new(owner: PlayerId) -> Self {
        let mut start = ready_state_for(owner);
        for seat in SEATS {
            for _ in 0..20 {
                put(&mut start, seat, "Plains", Zone::Library);
            }
        }
        let card = put(&mut start, owner, NIGHTMARE, Zone::Battlefield);
        let pup = put(&mut start, owner, PUP, Zone::Battlefield);
        let elves = put(&mut start, owner, ELVES, Zone::Battlefield);
        let angler = put(&mut start, owner, ANGLER, Zone::Graveyard);
        for id in [card, pup, elves, angler] {
            assert_eq!(start.objects.get(id).zone_change_count, 0);
        }
        crate::flat_v9_history_v1::enable_v1(&mut start);
        Self {
            start,
            card,
            pup,
            elves,
            angler,
        }
    }

    fn pay(&self, by_name: bool) -> FastActorSessionV1 {
        let mut state = self.start.clone();
        if by_name {
            state.enable_hand_knowledge_by_name_v2();
        }
        let mut game = FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state);
        // While announcing, the actor's nodes are Nightmare, Pup, Elves, Angler.
        let mut take = |menu: &[Action], index, nodes: &[i64]| {
            let d = decision_v1(&game);
            assert_eq!(player_of_v1(d.acting_player), self.start.active_player);
            let (_, rows) = game.current_origin_and_candidates_v9().unwrap();
            assert_eq!(rows.len(), menu.len());
            for (row, action) in rows.iter().zip(menu) {
                assert_eq!(
                    row.policy_action,
                    PolicyActionV5::Surface(SurfaceAction::Action(action.clone()))
                );
            }
            let read = Scorer::default().read(&game);
            assert_eq!(read.input.action_ref_node_indices, nodes);
            answer(&mut game, index);
        };
        take(
            &[
                Action::ActivateManaAbility(self.elves),
                Action::ActivateAbility(self.card, 0),
                Action::Pass,
            ],
            1,
            &[2, 0],
        );
        take(
            &[Action::ChooseTarget(Target::Object(self.angler))],
            0,
            &[0, 3],
        );
        take(
            &[
                Action::ChooseCostTarget(self.pup),
                Action::ChooseCostTarget(self.elves),
            ],
            0,
            &[0, 1, 0, 2],
        );
        game
    }

    fn check_payment(&self, state: &GameState, actor: PlayerId, by_name: bool) {
        let owner = self.start.active_player;
        assert_eq!(state.hand_knowledge_by_name_v2, by_name);
        assert!(!state.hand_departures_by_name_v1);
        assert!(state.reveal_knowledge_v4.is_none());
        let history = state.flat_v9_history_v1.as_ref().unwrap();
        assert_eq!(history.turn_sequence, 1);
        assert_eq!(history.current_active, Some(owner));
        assert_eq!(state.active_player, owner);
        assert_eq!(state.priority_player, actor);
        assert_eq!(state.step, Step::Main1);
        assert_eq!(state.engine.priority_passes[owner.index()], actor != owner);
        assert!(!state.engine.priority_passes[owner.opponent().index()]);
        let player = &state.players[owner.index()];
        assert_eq!(player.hand, [self.card]);
        assert_eq!(player.battlefield, [self.elves]);
        assert_eq!(player.graveyard, [self.angler, self.pup]);
        let known = state.known_hand_cards(owner.opponent(), owner);
        assert_eq!(known.len(), 1);
        assert_eq!(
            (known[0].object, known[0].zone_change_count),
            (self.card, 1)
        );

        assert_eq!(state.stack.len(), 1);
        let item = &state.stack[0];
        assert_eq!(item.kind, crate::state::StackItemKind::ActivatedAbility);
        assert!(!item.is_copy);
        assert_eq!((item.source, item.controller), (self.card, owner));
        assert_eq!(item.v4.activated_ability_index, Some(0));
        let source = AbilitySourceContractV4::capture(&self.start, self.card);
        assert_eq!(
            (source.zone, source.zone_change_count),
            (Zone::Battlefield, 0)
        );
        assert_eq!(item.v4.ability_source_contract, Some(source));
        assert_eq!(item.targets, [Target::Object(self.angler)]);
        assert_eq!(
            item.v4.target_contracts,
            [StackTargetContractV4::of_object(&self.start, self.angler)]
        );
        let paid = [self.pup, self.card].map(|id| PaidCostRefV4::capture(state, id));
        assert_eq!(item.v4.paid_cost_refs, paid);
        assert_eq!(
            paid.map(|p| (p.zone, p.zone_change_count, p.visible_to_mask)),
            [(Zone::Graveyard, 1, 3), (Zone::Hand, 1, 3)]
        );
    }

    fn checkpoint(
        &self,
        game: &FastActorSessionV1,
        actor: PlayerId,
        by_name: bool,
    ) -> (Reading, serde_json::Value) {
        let state = game.game_state();
        let owner = self.start.active_player;
        let responding = actor != owner;
        self.check_payment(state, actor, by_name);
        let d = decision_v1(game);
        assert_eq!(player_of_v1(d.acting_player), actor);
        let read = Scorer::default().read(game);
        check_graph(&read, responding, by_name);

        // Read the complete in-memory reference input, with no substitutions.
        let case = case_export_v1(game, String::new()).expect("Nightmare priority must encode");
        check_exported_tensor(&case["tensor"], &read);
        let obs = &case["observation"];
        assert_eq!(*obs, game.flat_v9_observation_json_v1(d).unwrap());
        let before = card_ref(&self.start, self.card).unwrap();
        let returned = card_ref(state, self.card).unwrap();
        let pup = card_ref(state, self.pup).unwrap();
        let angler = card_ref(&self.start, self.angler).unwrap();
        let stack = obs["projection"]["stack"].as_array().unwrap();
        assert_eq!(stack.len(), 1);
        assert_eq!(stack[0]["stack_index"], 0);
        assert_eq!(stack[0]["source"], serde_json::json!(before));
        assert_eq!(stack[0]["stack_item_kind"], "activated_ability");
        assert_eq!(
            stack[0]["targets"],
            serde_json::json!([TargetRefV1::Object { object: angler }])
        );
        assert_eq!(
            stack[0]["paid_cost_refs"],
            serde_json::json!([pup, returned])
        );
        let history = obs["extensions"]["historical_public_sources"]
            .as_array()
            .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0]["source"], stack[0]["source"]);
        assert_eq!(history[0]["stack_item_kind"], stack[0]["stack_item_kind"]);
        assert_eq!(
            history[0]["context"],
            serde_json::json!({"kind": "stack", "stack_index": 0})
        );
        let known = &obs["known_hand_cards"];
        assert!(known[owner.opponent().index()]
            .as_array()
            .unwrap()
            .is_empty());
        let known = known[owner.index()].as_array().unwrap();
        let hand = obs["own_hand"].as_array().unwrap();
        assert_eq!(
            (known.len(), hand.len()),
            if responding { (1, 0) } else { (0, 1) }
        );
        let visible = if responding { known } else { hand };
        assert_eq!(visible[0]["stable"], stack[0]["paid_cost_refs"][1]);
        self.check_menu(game, actor, &case["legal_actions"], &read);

        let bytes = serde_json::to_vec(state).unwrap();
        let saved: GameState = serde_json::from_slice(&bytes).unwrap();
        self.check_payment(&saved, actor, by_name);
        let loaded = rebuilt_at_v1(game, saved, &[], &[]).unwrap();
        self.check_payment(loaded.game_state(), actor, by_name);
        assert_eq!(loaded.game_state().stack, state.stack);
        assert_eq!(
            loaded.game_state().flat_v9_history_v1,
            state.flat_v9_history_v1
        );
        let mut expected = d;
        expected.environment_revision = decision_v1(&loaded).environment_revision;
        assert_eq!(decision_v1(&loaded), expected);
        assert_eq!(
            loaded.current_origin_and_candidates_v9(),
            game.current_origin_and_candidates_v9()
        );
        assert_eq!(case_export_v1(&loaded, String::new()).unwrap(), case);
        assert_same(&read, &Scorer::default().read(&loaded));
        (read, case)
    }

    fn check_menu(
        &self,
        game: &FastActorSessionV1,
        actor: PlayerId,
        wire: &serde_json::Value,
        read: &Reading,
    ) {
        let active = actor == self.start.active_player;
        let actor = PlayerSeatV1::from(actor);
        let mut menu = Vec::new();
        let mut refs = Vec::new();
        let mut actions = Vec::new();
        if active {
            menu.push(CorePolicyActionCandidateV1 {
                semantic: ActionSemanticV1::ActivateManaAbility {
                    actor,
                    source: card_ref(game.game_state(), self.elves).unwrap(),
                    mana_choice: Some(ManaColor::G),
                    cost_target: None,
                },
                policy_action: PolicyActionV5::Surface(SurfaceAction::Action(
                    Action::ActivateManaAbility(self.elves),
                )),
            });
            refs.push(FlatScorerActionRefV2 {
                card_token: token(ELVES),
                model_object_index: 1,
                ..Default::default()
            });
            actions.push(FlatScorerActionCoreV2 {
                kind: ActionKind::ActivateManaAbility,
                mana_choice: 5,
                ref_len: 1,
                ..Default::default()
            });
        }
        menu.push(CorePolicyActionCandidateV1 {
            semantic: ActionSemanticV1::Pass { actor },
            policy_action: PolicyActionV5::Surface(SurfaceAction::Action(Action::Pass)),
        });
        actions.push(FlatScorerActionCoreV2 {
            kind: ActionKind::Pass,
            ref_start: refs.len() as u32,
            ..Default::default()
        });
        let (_, candidates) = game.current_origin_and_candidates_v9().unwrap();
        assert_eq!(candidates, menu.as_slice());
        assert_eq!(decision_v1(game).legal_action_count as usize, menu.len());
        assert_eq!(wire.as_array().unwrap().len(), menu.len());
        for (i, row) in menu.into_iter().enumerate() {
            let action = crate::rl::make_legal_action_v5(i as u32, row.semantic, None).unwrap();
            assert_eq!(wire[i], serde_json::to_value(action).unwrap());
        }
        assert_eq!(read.rows.actions, actions);
        assert_eq!(read.rows.action_refs, refs);
        let input = &read.input;
        assert_eq!(
            input.action_features.len(),
            actions.len() * V8_ACTION_FEATURE_DIM_V1
        );
        assert_eq!(input.action_ref_action_indices, vec![0; refs.len()]);
        assert_eq!(input.action_ref_node_indices, vec![1; refs.len()]);
        assert_eq!(
            input.action_ref_card_ids,
            vec![i64::from(token(ELVES)); refs.len()]
        );
        assert!(read.pairs.is_empty());
    }
}

fn check_graph(read: &Reading, responding: bool, by_name: bool) {
    use crate::flat_policy_v2::FlatZoneV2::{Battlefield, Graveyard, Hand};

    let (rows, t) = (&read.rows, &read.input);
    assert!(read.decision.v4.extensions.cube_flat_action_v9);
    assert!(read.decision.columns.edges.is_empty());
    assert!(t.state.ends_with(&read.decision.columns.state));

    // Node 0 is the returned card, 1 Elves, 2 Angler, 3 Pup. The historical
    // battlefield source comes last. Only the by-name opponent gets a separate
    // node for the second payment, immediately before that source.
    let detached = responding && by_name;
    let (source, payment) = if detached { (5, 4) } else { (4, 0) };
    let raw = object_node_to_raw_v9(rows.view(&read.decision.v4)).unwrap();
    let order: &[usize] = match (responding, by_name) {
        (false, _) => &[0, 1, 2, 3, 4],
        (true, false) => &[3, 0, 1, 2, 4],
        (true, true) => &[3, 0, 1, 2, 4, 5],
    };
    assert_eq!(raw, order);
    assert_eq!(rows.objects.len(), order.len());
    assert_eq!(
        t.object_node_ids,
        (0..order.len() as i64).collect::<Vec<_>>()
    );
    let (owner, field, yard) = if responding {
        (
            Opponent,
            Group::OpponentBattlefield,
            Group::OpponentGraveyard,
        )
    } else {
        (SelfPlayer, Group::SelfBattlefield, Group::SelfGraveyard)
    };
    let mut expected = vec![
        if responding {
            (
                NIGHTMARE,
                Group::KnownOpponentHand,
                Kind::KnownHand,
                Hand,
                0,
            )
        } else {
            (NIGHTMARE, Group::SelfHand, Kind::Card, Hand, 0)
        },
        (ELVES, field, Kind::Card, Battlefield, 0),
        (ANGLER, yard, Kind::Card, Graveyard, 0),
        (PUP, yard, Kind::Card, Graveyard, 1),
    ];
    if detached {
        expected.push((
            NIGHTMARE,
            Group::HistoricalPaidCost,
            Kind::PaidCost,
            Hand,
            1,
        ));
    }
    expected.push((
        NIGHTMARE,
        Group::PendingContext,
        Kind::Pending,
        Battlefield,
        0,
    ));
    assert_eq!(expected.len(), order.len());
    assert_eq!(t.object_groups.len(), expected.len());
    assert_eq!(t.object_card_ids.len(), expected.len());
    for (node, (name, group, kind, zone, ordinal)) in expected.into_iter().enumerate() {
        let row = &rows.objects[raw[node]];
        assert_eq!(
            (row.card_token, row.group, row.source_kind),
            (token(name), group, kind)
        );
        assert_eq!((row.zone, row.visible_ordinal), (Some(zone), ordinal));
        assert_eq!((row.owner, row.controller), (owner, owner));
        assert_eq!(t.object_card_ids[node], i64::from(token(name)));
        assert_eq!(t.object_groups[node], group as i64);
    }

    check_links(read, &raw, source, payment, responding);
}

fn check_links(read: &Reading, raw: &[usize], source: usize, payment: usize, responding: bool) {
    let (rows, t) = (&read.rows, &read.input);
    let ext = &read.decision.v4.extensions;
    let src = raw[source] as u32;
    assert_eq!(ext.appended_object_indices, [src]);
    assert_eq!(ext.historical_public_sources.len(), 1);
    let record = &ext.historical_public_sources[0];
    assert_eq!(
        record.context,
        HistoricalSourceContextV7::Stack { stack_index: 0 }
    );
    assert_eq!(record.stack_item_kind, StackItemKindV2::ActivatedAbility);
    assert_eq!(record.model_object_index, src);

    // The raw stack header has no tensor edge. Its one object target has
    // secondary order 1 in the relations and slot 0 in the graph.
    let offset = usize::from(responding);
    assert_eq!(rows.relations.len(), 4 + offset);
    let links = [
        (Role::StackTarget, source, 0, FlatTargetKindV2::None),
        (Role::StackTarget, 2, 1, FlatTargetKindV2::Object),
        (Role::PaidCost, 3, 0, FlatTargetKindV2::None),
        (Role::PaidCost, payment, 1, FlatTargetKindV2::None),
    ];
    for (i, (role, target, position, target_kind)) in links.into_iter().enumerate() {
        let link = &rows.relations[i];
        assert_eq!((link.role, link.source_object), (role, Some(src)));
        assert_eq!(link.target_object, Some(raw[target] as u32));
        assert_eq!(
            (
                link.primary_order,
                link.secondary_order,
                link.associated_order
            ),
            (0, position, 0)
        );
        if role == Role::PaidCost {
            assert_eq!(link.payload, Payload::None);
        } else {
            let Payload::Stack(data) = link.payload else {
                panic!("missing stack payload");
            };
            assert_eq!(
                data.controller,
                if responding { Opponent } else { SelfPlayer }
            );
            assert_eq!(data.target_kind, target_kind);
        }
    }
    assert_eq!(t.edge_source_indices.len(), 4 + offset);
    assert_eq!(t.edge_target_indices.len(), 4 + offset);
    if responding {
        assert_eq!(
            rows.relations[4],
            FlatRelationV2 {
                role: Role::KnownHand,
                source_object: Some(3),
                target_object: Some(3),
                primary_order: 1,
                payload: Payload::Known { owner: Opponent },
                ..Default::default()
            }
        );
        let known = edge_row_v9(Role::KnownHand, 1, 0, 0, &[0.0, 1.0, 0.0]).unwrap();
        read.check_edge(0, 0, 0, &known);
    }
    for (i, (role, target, slot)) in [
        (Role::StackTarget, 2, 0),
        (Role::PaidCost, 3, 0),
        (Role::PaidCost, payment, 1),
        (Role::PendingContext, source, 35),
    ]
    .into_iter()
    .enumerate()
    {
        let edge = edge_row_v9(role, 0, slot, 0, &[]).unwrap();
        read.check_edge(offset + i, source, target, &edge);
    }
}

#[test]
fn flat_v9_nightmare_same_response_transport_requires_distinct_payment_graphs() {
    for owner in SEATS {
        let board = Nightmare::new(owner);
        let mut games = [false, true].map(|by_name| board.pay(by_name));
        for actor in [owner, owner.opponent()] {
            let [legacy, named] = &games;
            assert_eq!(decision_v1(legacy), decision_v1(named));
            assert_eq!(legacy.game_state().stack, named.game_state().stack);
            let (linked, old) = board.checkpoint(legacy, actor, false);
            let (by_name, new) = board.checkpoint(named, actor, true);
            assert_eq!(
                without_hand_rule_v1(&old["observation"], false),
                without_hand_rule_v1(&new["observation"], true)
            );
            assert_eq!(old["legal_actions"], new["legal_actions"]);
            if actor == owner {
                assert_same(&linked, &by_name);
                for game in &mut games {
                    answer(game, 1);
                }
            } else {
                assert_ne!(old["tensor"], new["tensor"]);
                assert_eq!(
                    bits(&linked.input.edge_features),
                    bits(&by_name.input.edge_features)
                );
                assert_eq!(
                    bits(&linked.input.action_features),
                    bits(&by_name.input.action_features)
                );
            }
        }
    }
}

#[test]
fn flat_v9_hand_pairs_for_python() {
    // One writer for both constructed positions. Neither uses a T13 reset.
    let mut pairs = Vec::new();
    let mut record = |kind: &str, actor: PlayerId, cases: [serde_json::Value; 2]| {
        let [original, named] = &cases;
        // The inputs differ only by the key that names the rule by name.
        let inputs = [(original, false), (named, true)].map(|(case, by_name)| {
            let observation = without_hand_rule_v1(&case["observation"], by_name);
            serde_json::to_vec(&[&observation, &case["legal_actions"]]).unwrap()
        });
        assert_eq!(inputs[0], inputs[1]);
        assert_eq!(original["tensor"] == named["tensor"], kind == "owner");
        pairs.push(serde_json::json!({
            "kind": kind, "actor": actor.index(), "original": original, "by_name": named,
        }));
    };
    for seat in SEATS {
        let responses = [false, true].map(|by_name| {
            let example = miracle_in_mode(seat, World::First, by_name);
            let state = example.game.game_state();
            assert_eq!(state.hand_knowledge_by_name_v2, by_name);
            assert!(!state.hand_departures_by_name_v1);
            assert_eq!(player_of_v1(decision_v1(&example.game).acting_player), seat);
            if by_name {
                example.by_name_export(Window::Response, 0).case
            } else {
                example.export(Window::Response, 0).case
            }
        });
        record("miracle", seat, responses);

        let board = Nightmare::new(seat);
        let mut games = [false, true].map(|named| board.pay(named));
        for actor in [seat, seat.opponent()] {
            let cases = [false, true].map(|named| {
                let game = &games[usize::from(named)];
                board.checkpoint(game, actor, named).1
            });
            if actor == seat {
                record("owner", actor, cases);
                for game in &mut games {
                    answer(game, 1);
                }
            } else {
                record("nightmare", actor, cases);
            }
        }
    }
    assert_eq!(pairs.len(), 6);
    if let Some(path) = std::env::var_os("MTG_KERNEL_FLAT_V9_HAND_PAIRS_OUT") {
        let data = serde_json::json!({"schema": "flat-v9-hand-pairs-1", "pairs": pairs});
        std::fs::write(path, serde_json::to_vec(&data).unwrap()).unwrap();
    }
}
