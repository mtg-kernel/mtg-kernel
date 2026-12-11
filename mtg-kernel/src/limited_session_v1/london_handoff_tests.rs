use super::*;
use serde_json::{json, Value};

fn reset(schema: u32, cards: Value) -> String {
    json!({
        "request_type": "reset", "request_id": "reset", "schema_version": schema,
        "episode_id": 7, "env_seed": 19092, "starting_player": "p1",
        "max_physical_decisions": 128, "max_policy_steps": 128,
        "decks": [{"cards": cards}, {"cards": [{"name": "Island", "count": 40}]}]
    })
    .to_string()
}

#[test]
fn london_handoff_preserves_schema_6_markers_and_refuses_cross_schema_resets() {
    let request = |schema| reset(schema, json!([{"name": "Forest", "count": 40}]));
    assert_eq!(LIMITED_LONDON_HANDOFF_SCHEMA_V1, 7);
    let mut server = LimitedJsonlServerV1::new_with_london_handoff_v1();
    let wire = server.handle_line(&request(7));
    let mut opening: Value = serde_json::from_str(&wire).unwrap();
    assert_eq!(opening["schema_version"], 7);
    assert_eq!(opening["priority_mode"], "engine_windows_v1");
    assert_eq!(opening["combat_rules"], "foundations_v1");
    assert_eq!(opening["mulligan_rules"], "london_v1");
    assert_eq!(opening["effect_rows"], "canonical_v1");
    assert_eq!(opening["observation_rules"], "public_shroud_v1");
    assert_eq!(opening["decision"]["schema_version"], 5);
    assert_eq!(opening["decision"]["acting_player"], "p1");

    let mut canonical = LimitedJsonlServerV1::new_with_canonical_effect_rows_v1();
    let legacy: Value = serde_json::from_str(&canonical.handle_line(&request(6))).unwrap();
    // The handoff has not happened yet. Only the outer version can differ.
    opening["schema_version"] = json!(6);
    assert_eq!(opening, legacy);

    // A saved opening must still know which handoff to perform. The old
    // state has no new field, and the new mode is the only state difference.
    let current = server.active.as_ref().unwrap().game_state();
    let old = canonical.active.as_ref().unwrap().game_state();
    assert_ne!(current.diagnostic_state_hash(), old.diagnostic_state_hash());
    let mut saved = serde_json::to_value(current).unwrap();
    assert_eq!(
        saved.as_object_mut().unwrap().remove("london_handoff_v1"),
        Some(json!(true))
    );
    assert_eq!(saved, serde_json::to_value(old).unwrap());

    for (schema, mut old) in [
        (5, LimitedJsonlServerV1::new_with_public_shroud_v1()),
        (6, canonical),
    ] {
        let refused: Value = serde_json::from_str(&old.handle_line(&request(7))).unwrap();
        assert_eq!(refused["schema_version"], schema);
        assert_eq!(refused["error"]["code"], "schema_version_mismatch");
        let refused: Value = serde_json::from_str(&server.handle_line(&request(schema))).unwrap();
        assert_eq!(refused["schema_version"], 7);
        assert_eq!(refused["error"]["code"], "schema_version_mismatch");
        assert_eq!(server.handle_line(&request(7)), wire);
    }
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn first_upkeep_cycle_after_london_redraw_offers_miracle_only_for_the_new_draw() {
    use crate::rl::{
        ActionSemanticV1::{
            self, ActivateAbility, ChooseEffectOption, ChooseLondonBottom, ChooseLondonMulligan,
            Pass,
        },
        PlayerSeatV1::{P0, P1},
        ZoneIndependentStepV1::Upkeep,
    };

    fn exchange(server: &mut LimitedJsonlServerV1, line: &str) -> Box<RlSessionDecisionV1> {
        let wire = server.handle_line(line);
        assert_eq!(server.handle_line(line), wire);
        let reply: LimitedReplyV1 = serde_json::from_str(&wire).unwrap();
        assert_eq!(reply.schema_version, 7);
        assert_eq!(reply.effect_rows.as_deref(), Some("canonical_v1"));
        match reply.body {
            LimitedReplyBodyV1::Decision { decision } => decision,
            other => panic!("expected a decision, got {other:?}"),
        }
    }

    fn in_hand(d: &RlSessionDecisionV1, name: &str) -> crate::rl::CardStableRefV1 {
        d.observation
            .own_hand
            .iter()
            .find(|c| c.card_name == name)
            .unwrap_or_else(|| panic!("missing {name} at step {}", d.step))
            .stable
            .clone()
    }

    fn draws(d: &RlSessionDecisionV1) -> [u32; 2] {
        let status = &d.observation.projection.surface.player_status;
        status.each_ref().map(|s| s.draws_this_turn)
    }

    // Seed 19092 deals Fanatic first to P0 twice, then leaves Terminus on top.
    let cards = json!([
        {"name": "Swamp", "count": 6},
        {"name": "Metamorphosis Fanatic", "count": 1},
        {"name": "Street Wraith", "count": 1},
        {"name": "Terminus", "count": 1},
        {"name": "Plains", "count": 31}
    ]);
    let mut server = LimitedJsonlServerV1::new_with_london_handoff_v1();
    let mut d = exchange(&mut server, &reset(7, cards));
    let mut step = |before: &RlSessionDecisionV1, expected: ActionSemanticV1| {
        let action = before
            .legal_actions
            .iter()
            .find(|a| a.semantic == expected)
            .unwrap_or_else(|| panic!("expected {expected:?}, got {:?}", before.legal_actions));
        let line = json!({
            "request_type": "step", "request_id": format!("step-{}", before.step),
            "schema_version": 7, "episode_id": before.episode_id, "expected_step": before.step,
            "selected_index": action.selected_index, "selected_action_id": action.stable_id,
        });
        exchange(&mut server, &line.to_string())
    };
    let announce = |actor, mulligan_count, mulligan| ChooseLondonMulligan {
        actor,
        mulligan_count,
        mulligan,
    };
    d = step(&d, announce(P1, 0, false));
    assert_eq!(d.observation.own_hand[0].card_name, "Metamorphosis Fanatic");
    d = step(&d, announce(P0, 0, true));
    assert_eq!(d.observation.own_hand[0].card_name, "Metamorphosis Fanatic");
    d = step(
        &d,
        ChooseLondonBottom {
            actor: P0,
            remaining: 1,
            card: in_hand(&d, "Swamp"),
        },
    );
    assert_eq!(d.observation.own_hand.len(), 6);
    assert_eq!(draws(&d), [14, 7]);
    assert!(d
        .observation
        .own_hand
        .iter()
        .all(|c| c.card_name != "Swamp" && c.card_name != "Terminus"));
    d = step(&d, announce(P0, 1, false));

    // The opening and redraw must both yield to ordinary P1 priority.
    assert_eq!(d.acting_player, P1);
    assert_eq!(d.observation.projection.surface.phase, Upkeep);
    assert_eq!(draws(&d), [0, 0]);
    d = step(&d, Pass { actor: P1 });
    d = step(
        &d,
        ActivateAbility {
            actor: P0,
            source: in_hand(&d, "Street Wraith"),
            ability_index: 0,
            granted_ability: Default::default(),
        },
    );
    d = step(&d, Pass { actor: P0 });
    d = step(&d, Pass { actor: P1 });

    let surface = &d.observation.projection.surface;
    assert_eq!(
        (surface.turn, surface.phase, surface.active_player),
        (1, Upkeep, P1)
    );
    assert_eq!(d.acting_player, P0);
    assert_eq!(draws(&d), [1, 0]);
    let drawn = in_hand(&d, "Terminus");
    let reveal = |option_index| ChooseEffectOption {
        actor: P0,
        source: drawn.clone(),
        option_index,
        option_count: 2,
    };
    assert_eq!(d.legal_actions.len(), 2);
    assert_eq!(d.legal_actions[0].semantic, reveal(0));
    assert_eq!(d.legal_actions[1].semantic, reveal(1));
    // Declining the reveal consumes the offer and resumes the active player's upkeep.
    d = step(&d, reveal(0));
    assert_eq!(d.acting_player, P1);
    assert_eq!(d.observation.projection.surface.phase, Upkeep);
    assert!(d
        .legal_actions
        .iter()
        .any(|a| matches!(a.semantic, Pass { actor: P1 })));
}
