use super::*;
use crate::engine::{self, Action as Answer, CostKind, Decision};
use crate::policy_observation_v6::{tests::ready_state_for, PendingCastObjectCostV6};
use crate::policy_surface_v5::PolicySurfaceV5;
use crate::rl::{self, card_ref};
use crate::state::CastMethodV4;

const FUEL: [&str; 4] = ["Island", "Swamp", "Forest", "Mountain"];

fn graveyard(
    mut state: GameState,
    actor: PlayerId,
    name: &str,
) -> (GameState, ObjectId, [ObjectId; 4]) {
    put(&mut state, actor, "Underworld Breach", Zone::Battlefield);
    let spell = put(&mut state, actor, name, Zone::Graveyard);
    let fuel = FUEL.map(|land| put(&mut state, actor, land, Zone::Graveyard));
    (state, spell, fuel)
}

fn fixed_cost(
    state: &GameState,
    spell: ObjectId,
    required_count: u32,
    picks: &[ObjectId],
) -> PendingCastObjectCostV6 {
    PendingCastObjectCostV6 {
        source: card_ref(state, spell).unwrap(),
        controller: state.objects.get(spell).owner.into(),
        cast_method: CastMethodV4::Escape,
        cost_kind: CostKind::ExileFromGraveyard,
        required_count,
        selected: picks
            .iter()
            .map(|&id| card_ref(state, id).unwrap())
            .collect(),
        remaining_count: required_count - picks.len() as u32,
    }
}

fn public_cost(state: &GameState, expected: Option<&PendingCastObjectCostV6>) -> [[u64; 2]; 2] {
    let surface = PolicySurfaceV5::new();
    SEATS.map(|viewer| {
        // Read the original error before the session maps it to a binding failure.
        let live = rl::observe_policy_v6(state, &surface, viewer, 0, 0, 0, 1).unwrap();
        let history =
            crate::heartfire_history_v1::observe(state, &surface, viewer, 0, 0, 0, 1).unwrap();
        for cost in [
            &live.extensions.pending_cast_object_cost,
            &history.extensions.pending_cast_object_cost,
        ] {
            assert_eq!(cost.as_ref(), expected);
            assert_eq!(
                serde_json::to_vec(cost).unwrap(),
                serde_json::to_vec(&expected).unwrap()
            );
        }
        [
            live.visible_projection_hash,
            history.visible_projection_hash,
        ]
    })
}

#[derive(Debug, PartialEq)]
struct Checkpoint {
    decision: FastActorDecisionV1,
    prompt: Value,
    visible: [[u64; 2]; 2],
    state: u64,
    environment: u64,
}

fn check(
    game: &FastActorSessionV1,
    actor: PlayerId,
    expected: Option<&PendingCastObjectCostV6>,
) -> Checkpoint {
    let visible = public_cost(game.game_state(), expected);
    let d = decision(game);
    assert_eq!(d.acting_player, actor.into());
    let observation = {
        let _scope = crate::flat_policy_v6::v9_scope_v1();
        game.flat_policy_observation_raw_v4(d).unwrap()
    };
    assert_eq!(
        observation.extensions.pending_cast_object_cost.as_ref(),
        expected
    );
    let mut projector = HumanDecisionProjectorV1::new_v4(actor.into());
    let prompt = serde_json::to_value(projector.project_current(game, d).unwrap()).unwrap();
    let actions = prompt["actions"].as_array().unwrap();
    assert_eq!(actions.len(), d.legal_action_count as usize);
    assert!(actions
        .iter()
        .all(|a| !a["label"].as_str().unwrap().is_empty()));
    let cost = &prompt["state"]["extensions"]["pending_cast_object_cost"];
    let (flat, _, _) = crate::flat_policy_v6::tests::v9_tensors_v1(game).unwrap();
    assert!(flat.v4.extensions.cube_flat_action_v9);
    let encoded = flat.v4.extensions.pending_cast_object_cost;
    if let Some(expected) = expected {
        let name =
            |card: &rl::CardStableRefV1| crate::card_def::CARD_DEFS[card.card_db_id as usize].name;
        assert_eq!(cost["source"]["name"], name(&expected.source));
        assert_eq!(cost["required_count"], 3);
        assert_eq!(cost["remaining_count"], expected.remaining_count);
        let selected = cost["selected"].as_array().unwrap();
        assert_eq!(selected.len(), expected.selected.len());
        for (card, pick) in selected.iter().zip(&expected.selected) {
            assert_eq!(card["name"], name(pick));
        }
        let encoded = encoded.unwrap();
        assert_eq!(encoded.required_count, 3);
        assert_eq!(encoded.remaining_count, expected.remaining_count);
        assert_eq!(encoded.selected_objects.len(), selected.len());
    } else {
        assert!(cost.is_null() && encoded.is_none());
    }
    Checkpoint {
        decision: d,
        prompt,
        visible,
        state: game.diagnostic_state_hash(),
        environment: game.privileged_core_environment_hash(),
    }
}

fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

#[test]
fn breach_uses_the_only_payable_omen_form() {
    let actor = PlayerId::P0;
    let (mut state, spell, fuel) = graveyard(ready_state_for(actor), actor, "Sagu Wildling");
    rl::enable_public_shroud_v1(&mut state);
    put(&mut state, actor, "Forest", Zone::Library);
    state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
    engine::issue_and_step_for_test(&mut state, Answer::CastSpell(spell)).unwrap();
    for (i, &id) in fuel[..3].iter().enumerate() {
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::ChooseCostTargets { .. }
        ));
        assert_eq!(
            state.engine.pending_cast.as_ref().unwrap().mode_chosen,
            Some(1)
        );
        let expected = fixed_cost(&state, spell, 3, &fuel[..i]);
        public_cost(&state, Some(&expected));
        engine::step(&mut state, Answer::ChooseCostTarget(id)).unwrap();
    }
    let _ = engine::advance_until_decision(&mut state);
    let item = state.stack.last().unwrap();
    assert_eq!(item.source, spell);
    assert_eq!(item.v4.cast_method, Some(CastMethodV4::Omen));
}

fn refuses(state: &GameState, message: &str) {
    let before = state.clone();
    for viewer in SEATS {
        let live = rl::policy_observation_extensions_cube_v1(state, viewer).unwrap_err();
        let history =
            rl::heartfire_history_v1::normalization_extensions(state, viewer).unwrap_err();
        assert_eq!(live.0, message);
        assert_eq!(history.0, message);
    }
    assert_eq!(*state, before);
}

#[test]
fn breach_refuses_two_groups_from_the_order_choice_through_restore() {
    let actor = PlayerId::P0;
    let (mut state, spell, fuel) = graveyard(ready_state_for(actor), actor, "Abhorrent Oculus");
    for _ in 0..6 {
        put(&mut state, actor, "Island", Zone::Graveyard);
    }
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 3;
    engine::issue_and_step_for_test(&mut state, Answer::CastSpell(spell)).unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::ChooseEffectOption {
            option_count: 2,
            ..
        }
    ));
    let message = "staged Escape has multiple object cost groups";
    refuses(&state, message);
    refuses(&reload(&state), message);
    for order in [0, 1] {
        let mut ordered = state.clone();
        engine::step(&mut ordered, Answer::ChooseEffectOption(order)).unwrap();
        engine::issue_and_step_for_test(&mut ordered, Answer::ChooseCostTarget(fuel[0])).unwrap();
        let _ = engine::advance_until_decision(&mut ordered);
        refuses(&ordered, message);
        refuses(&reload(&ordered), message);
    }
}

#[test]
fn printed_nethergoyf_still_requires_a_card_type_record() {
    let actor = PlayerId::P0;
    let mut state = ready_state_for(actor);
    let spell = put(&mut state, actor, "Nethergoyf", Zone::Graveyard);
    for name in [
        "Island",
        "Lightning Bolt",
        "Ponder",
        "Mishra's Bauble",
        "Forest",
    ] {
        put(&mut state, actor, name, Zone::Graveyard);
    }
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 3;
    engine::issue_and_step_for_test(&mut state, Answer::CastSpell(spell)).unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::ChooseCostTargets { .. }
    ));
    refuses(&state, "Escape exile cost is absent");
}

#[test]
fn titans_keep_fixed_escape_bytes_with_and_without_breach() {
    let actor = PlayerId::P0;
    for (name, colors) in [
        ("Uro, Titan of Nature's Wrath", [ManaColor::G, ManaColor::U]),
        ("Phlage, Titan of Fire's Fury", [ManaColor::R, ManaColor::W]),
    ] {
        for route in [None, Some(0), Some(1)] {
            let mut state = ready_state_for(actor);
            if route.is_some() {
                put(&mut state, actor, "Underworld Breach", Zone::Battlefield);
            }
            let spell = put(&mut state, actor, name, Zone::Graveyard);
            let fuel = ["Island", "Forest", "Swamp", "Plains", "Mountain", "Island"]
                .map(|land| put(&mut state, actor, land, Zone::Graveyard));
            for color in colors {
                state.players[0].mana_pool[color.pool_index()] = 2;
            }
            engine::issue_and_step_for_test(&mut state, Answer::CastSpell(spell)).unwrap();
            if let Some(option) = route {
                engine::issue_and_step_for_test(&mut state, Answer::ChooseEffectOption(option))
                    .unwrap();
            }
            let count = if route == Some(1) { 3 } else { 5 };
            for (i, &pick) in fuel[..count].iter().enumerate() {
                assert!(matches!(
                    engine::advance_until_decision(&mut state),
                    Decision::ChooseCostTargets { .. }
                ));
                public_cost(
                    &state,
                    Some(&fixed_cost(&state, spell, count as u32, &fuel[..i])),
                );
                engine::step(&mut state, Answer::ChooseCostTarget(pick)).unwrap();
            }
        }
    }
}

#[test]
fn cube_breach_plays_and_replays_each_payment_from_either_seat() {
    for actor in SEATS {
        for name in ["Lotus Petal", "Lightning Bolt"] {
            let (mut state, spell, fuel) = graveyard(cube_client_state_for(actor), actor, name);
            let target = actor.opponent();
            let life = state.players[target.index()].life;
            if name == "Lightning Bolt" {
                state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
            }
            crate::flat_v9_history_v1::enable_v1(&mut state);
            let mut game = client(actor, state);
            assert!(game.is_cube_v1());
            check(&game, actor, None);
            choose(&mut game, actor, &format!("Begin casting {name}"));
            if name == "Lightning Bolt" {
                check(
                    &game,
                    actor,
                    Some(&fixed_cost(game.game_state(), spell, 3, &[])),
                );
                choose(&mut game, actor, "Target opponent with Lightning Bolt");
            }
            for (i, land) in FUEL[..3].iter().enumerate() {
                let cost = fixed_cost(game.game_state(), spell, 3, &fuel[..i]);
                let before = check(&game, actor, Some(&cost));
                let label = format!("Exile {land} [");
                let suffix = format!("({} left to pick)", cost.remaining_count);
                assert!(before.prompt["actions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|a| {
                        let text = a["label"].as_str().unwrap();
                        text.starts_with(&label)
                            && text.contains(&format!("] from your graveyard for {name} ["))
                            && text.ends_with(&suffix)
                    }));
                let snapshot = game.snapshot_v1();
                let loaded = reload(game.game_state());
                choose(&mut game, actor, &label);
                let next = (i < 2).then(|| fixed_cost(game.game_state(), spell, 3, &fuel[..=i]));
                let after = check(&game, actor, next.as_ref());
                game.restore_v1(&snapshot);
                assert_eq!(check(&game, actor, Some(&cost)), before);
                *game.kernel_search_state_mut_for_test_v1() = loaded;
                assert_eq!(check(&game, actor, Some(&cost)), before);
                choose(&mut game, actor, &label);
                assert_eq!(check(&game, actor, next.as_ref()), after);
            }
            assert_eq!(game.game_state().stack.last().unwrap().source, spell);
            choose(&mut game, actor, PASS);
            check(&game, target, None);
            choose(&mut game, target, PASS);
            check(&game, actor, None);
            let state = game.game_state();
            assert!(state.stack.is_empty());
            assert!(fuel[..3]
                .iter()
                .all(|&id| state.objects.get(id).zone == Zone::Exile));
            assert_eq!(state.objects.get(fuel[3]).zone, Zone::Graveyard);
            if name == "Lightning Bolt" {
                assert_eq!(state.players[target.index()].life, life - 3);
                assert_eq!(state.objects.get(spell).zone, Zone::Graveyard);
            } else {
                assert_eq!(state.objects.get(spell).zone, Zone::Battlefield);
            }
        }
    }
}
