//! Synthetic London prefixes and first-draw controls. The four-prompt
//! comparison stops just after upkeep. first_draw plays on through Recall.
use super::*;
use crate::limited_session_v1::{
    LIMITED_CANONICAL_EFFECT_ROWS_SCHEMA_V1 as CANONICAL,
    LIMITED_LONDON_HANDOFF_SCHEMA_V1 as HANDOFF, LIMITED_PUBLIC_SHROUD_SCHEMA_V1 as DEALT,
};
use crate::priority_action_windows_v1::SeatPriorityWindowsV1::EngineWindowsV1;
use crate::rl::{parse_strict_json_value, PlayerSeatV1, ZoneIndependentStepV1::Upkeep};
use crate::rl_session::pauper_london_v1::PauperMulliganModeV1::Learned;
use crate::rl_session::{FastActorResponseV1, FastActorSessionV1};
use crate::sideboard::DeckFormatV1::Limited40V1;

mod first_draw;

const PROFILE: &str = r#"{"cube_hand_profile":"cube-hand/v2","hand_knowledge_by_name_v2":true}"#;
const LIMIT: u64 = 3000;
const PICK_STREAM: u64 = 0x7033_5041_5249_5459;
// The first two picks are keeps. Vary only the starting seat.
const SEED: u64 = 0x7033_5041_5249_545b;

// The outer profile is a fixture precondition. The server only parses the
// closed Limited request, which must reject hand flags on the wire.
fn fixture_server(profile: &str) -> Option<LimitedJsonlServerV1> {
    let expected = json!({
        "cube_hand_profile": "cube-hand/v2",
        "hand_knowledge_by_name_v2": true,
    });
    (parse_strict_json_value(profile).ok()? == expected)
        .then(LimitedJsonlServerV1::new_for_cube_dealt_v2)
}

fn decks() -> [Deck; 2] {
    [("Forest", "Island"), ("Swamp", "Plains")].map(|(a, b)| {
        let mut deck = Deck::default();
        deck.push(id(a), 23);
        deck.push(id(b), 17);
        deck.entries.sort_unstable_by_key(|row| row.id);
        deck
    })
}

fn reset_request(decks: &[Deck; 2], starter: PlayerId, schema: u32) -> Value {
    json!({
        "request_type": "reset", "schema_version": schema, "request_id": "reset",
        "episode_id": SEED, "env_seed": SEED, "starting_player": PlayerSeatV1::from(starter),
        "max_physical_decisions": LIMIT, "max_policy_steps": LIMIT,
        "decks": decks.each_ref().map(Deck::to_session_json),
    })
}

fn fast_reset(
    decks: &[Deck; 2],
    starter: PlayerId,
    by_name: bool,
    env_seed: u64,
) -> FastActorSessionV1 {
    let mainboards = decks.each_ref().map(Deck::card_ids);
    for cards in &mainboards {
        assert_eq!(cards.len(), 40);
        assert!(cards.is_sorted());
    }
    FastActorSessionV1::reset_cube_pauper_london_windows_deck_format_v1(
        SEED,
        env_seed,
        LIMIT,
        LIMIT,
        ["basics-0".into(), "basics-1".into()],
        mainboards,
        starter,
        [Learned; 2],
        [EngineWindowsV1; 2],
        Some(Limited40V1),
        by_name,
    )
    .unwrap()
}

fn confirmed_pair(server: &LimitedJsonlServerV1, fast: &FastActorSessionV1) -> bool {
    let enabled = |s: &GameState| s.hand_knowledge_by_name_v2 && !s.hand_departures_by_name_v1;
    server.cube_dealt_reset_v2() == ConfirmedByNameV2
        && enabled(state(server))
        && enabled(fast.game_state())
}

fn opening_cards(game: &GameState) -> [Vec<u16>; 2] {
    game.players.each_ref().map(|player| {
        assert_eq!(player.hand.len(), 7);
        assert_eq!(player.library.len(), 33);
        player
            .hand
            .iter()
            .chain(&player.library)
            .map(|&object| game.objects.get(object).card_def)
            .collect()
    })
}

fn decision(line: &str, request_id: &str, schema: u32) -> Box<RlSessionDecisionV1> {
    let reply: LimitedReplyV1 = serde_json::from_str(line).unwrap();
    assert_eq!(reply.request_id.as_deref(), Some(request_id));
    assert_eq!(reply.schema_version, schema);
    let effect_rows = matches!(schema, CANONICAL | HANDOFF).then_some("canonical_v1");
    assert_eq!(reply.effect_rows.as_deref(), effect_rows);
    assert_eq!(reply.priority_mode.as_deref(), Some("engine_windows_v1"));
    assert_eq!(reply.mulligan_rules.as_deref(), Some("london_v1"));
    assert_eq!(reply.combat_rules.as_deref(), Some("foundations_v1"));
    assert_eq!(reply.observation_rules.as_deref(), Some("public_shroud_v1"));
    match reply.body {
        LimitedReplyBodyV1::Decision { decision } => decision,
        other => panic!("expected a live JSON decision for {request_id}, got {other:?}"),
    }
}

fn compare_prompt(
    d: &RlSessionDecisionV1,
    fast: &FastActorSessionV1,
    step: u64,
    actor: PlayerSeatV1,
) {
    let current = match fast.current_response() {
        FastActorResponseV1::Decision(current) => current,
        other => panic!("expected a live fast decision at {step}, got {other:?}"),
    };
    assert_eq!((d.episode_id, current.episode_id), (SEED, SEED));
    assert_eq!((d.step, current.step), (step, step));
    assert_eq!((d.acting_player, current.acting_player), (actor, actor));
    assert_eq!(d.physical_decision_id, current.physical_decision_id);
    assert_eq!(d.physical_decision_id, step);
    let rows = d
        .legal_actions
        .iter()
        .map(|row| row.semantic.clone())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), current.legal_action_count as usize);
    assert_eq!(
        rows,
        fast.diagnostic_current_action_semantics().unwrap(),
        "ordered menu at step {step} for {actor:?}"
    );
    if step < 2 {
        assert_eq!(
            rows,
            [false, true].map(|mulligan| Action::ChooseLondonMulligan {
                actor,
                mulligan_count: 0,
                mulligan,
            })
        );
    } else {
        let surface = &d.observation.projection.surface;
        let game = fast.game_state();
        assert_eq!(surface.phase, Upkeep);
        assert_eq!(game.step, Step::Upkeep);
        // Both keeps leave seven opening draws in schemas 5 and 6. Fast
        // starts the turn at zero. Equal passes on basics can hide this.
        for (json, native) in surface.player_status.iter().zip(&game.players) {
            assert_eq!((json.draws_this_turn, native.draws_this_turn), (7, 0));
        }
        assert!(game.london_mulligans_v1.is_none());
        assert_eq!(rows, [Action::Pass { actor }]);
    }
}

fn pick(picks: &mut SplitMix64, count: usize) -> usize {
    assert_ne!(count, 0);
    (picks.next_u64() % count as u64) as usize
}

#[test]
fn issue1342_coupled_singleton_consumes_the_first_word() {
    // SplitMix64(0) begins odd, even. Skipping the singleton changes the binary pick.
    let mut picks = SplitMix64::seed(0);
    assert_eq!(pick(&mut picks, 1), 0);
    assert_eq!(pick(&mut picks, 2), 0);
    assert_eq!(pick(&mut SplitMix64::seed(0), 2), 1);
}

#[test]
fn issue1342_coupled_london_and_upkeep_for_both_starters() {
    play_opening(DEALT);
    play_opening(CANONICAL);
}

fn play_opening(schema: u32) {
    let decks = decks();
    for starter in [PlayerId::P0, PlayerId::P1] {
        let mut server = fixture_server(PROFILE).unwrap();
        assert_eq!(server.schema_version(), 5);
        // Client matches and pilots play schema 5, and the by-name census
        // plays schema 7. The second pass here adds canonical effect rows to
        // schema 5, in this private fixture only.
        if schema == CANONICAL {
            server.canonical_effect_rows = true;
        }
        assert_eq!(server.cube_dealt_reset_v2(), Unconfirmed);
        let wire = reset_request(&decks, starter, schema).to_string();
        let mut d = decision(&server.handle_line(&wire), "reset", schema);
        assert_eq!(server.cube_dealt_reset_v2(), ConfirmedByNameV2);
        let mut fast = fast_reset(&decks, starter, true, SEED);
        assert!(confirmed_pair(&server, &fast));
        assert_eq!(fast.pauper_london_modes_v1(), Some([Learned; 2]));
        assert!(!state(&server).london_handoff_v1);
        let dealt = opening_cards(state(&server));
        assert_eq!(dealt, opening_cards(fast.game_state()));

        let actors = [starter, starter.opponent()].map(PlayerSeatV1::from);
        let mut picks = SplitMix64::seed(SEED ^ PICK_STREAM);
        for step in 0..4 {
            compare_prompt(&d, &fast, step, actors[step as usize % 2]);
            let selected = pick(&mut picks, d.legal_actions.len());
            let row = &d.legal_actions[selected];
            let ordinal = u32::try_from(selected).unwrap();
            assert_eq!(row.selected_index, ordinal);
            let request_id = format!("step-{step}");
            let request = json!({
                "request_type": "step", "schema_version": schema, "request_id": request_id,
                "episode_id": SEED, "expected_step": step,
                "selected_index": ordinal, "selected_action_id": row.stable_id,
            });
            let response = server.handle_line(&request.to_string());
            let next = fast.step(SEED, step, ordinal).unwrap();
            assert_eq!(server.cube_dealt_reset_v2(), Unconfirmed);
            d = decision(&response, &request_id, schema);
            assert!(matches!(next, FastActorResponseV1::Decision(_)), "{next:?}");
        }
        // The prefix ends with both upkeep passes submitted and a live continuation.
        assert_eq!(d.step, 4);
        assert_eq!(fast.policy_step_count(), 4);
        assert_eq!(fast.physical_decision_count(), 4);
        assert_eq!(d.physical_decision_id, 4);
        // SplitMix64 state after exactly four increments from SEED ^ PICK_STREAM (2).
        assert_eq!(picks, SplitMix64::seed(0x78dd_e6e5_fd29_f056));
    }
}

#[test]
fn issue1342_coupled_only_accepts_explicit_named_v2_outside_the_wire() {
    for bad in [
        "{",
        "{}",
        r#"["cube-hand/v2",true]"#,
        r#"{"cube_hand_profile":"cube-hand/v2"}"#,
        r#"{"hand_knowledge_by_name_v2":true}"#,
        r#"{"cube_hand_profile":"cube-hand/v1","hand_knowledge_by_name_v2":true}"#,
        r#"{"cube_hand_profile":"cube-hand/v2","hand_knowledge_by_name_v2":false}"#,
        r#"{"cube_hand_profile":"cube-hand/v2","hand_knowledge_by_name_v2":"true"}"#,
        r#"{"cube_hand_profile":"cube-hand/v2","hand_knowledge_by_name_v2":null}"#,
        r#"{"cube_hand_profile":"cube-hand/v2","hand_knowledge_by_name_v2":true,"x":1}"#,
        &PROFILE.replace("true", r#"true,"hand_knowledge_by_name_v2":true"#),
        &PROFILE.replace("true", r#"true,"cube_hand_profile":"cube-hand/v2""#),
        &PROFILE.replace("true", r#"true,"hand_departures_by_name_v1":true"#),
    ] {
        assert!(fixture_server(bad).is_none(), "{bad}");
    }
    let mut server = fixture_server(PROFILE).unwrap();
    let mut request = reset_request(&decks(), PlayerId::P0, DEALT);
    request["hand_knowledge_by_name_v2"] = json!(true);
    let reply: Value = serde_json::from_str(&server.handle_line(&request.to_string())).unwrap();
    assert_eq!(reply["error"]["code"], "malformed_request");
    assert_eq!(server.cube_dealt_reset_v2(), Unconfirmed);
}

#[test]
fn issue1342_coupled_rejects_mixed_cached_and_failed_reset_evidence() {
    let decks = decks();
    let mut request = reset_request(&decks, PlayerId::P0, DEALT);
    let wire = request.to_string();
    let mut server = fixture_server(PROFILE).unwrap();
    let mut legacy = LimitedJsonlServerV1::new_with_public_shroud_v1();
    let response = server.handle_line(&wire);
    assert_eq!(response, legacy.handle_line(&wire));
    let fast = fast_reset(&decks, PlayerId::P0, true, SEED);
    assert!(confirmed_pair(&server, &fast));
    assert!(!confirmed_pair(&legacy, &fast));
    let unmarked = fast_reset(&decks, PlayerId::P0, false, SEED);
    assert!(!confirmed_pair(&server, &unmarked));

    assert_eq!(server.handle_line(&wire), response);
    assert_eq!(server.cube_dealt_reset_v2(), Unconfirmed);
    assert!(!confirmed_pair(&server, &fast));

    request["request_id"] = json!("fresh");
    let fresh = server.handle_line(&request.to_string());
    assert_eq!(decision(&fresh, "fresh", DEALT).step, 0);
    assert_eq!(server.cube_dealt_reset_v2(), ConfirmedByNameV2);
    let before = state(&server).diagnostic_state_hash();
    request["request_id"] = json!("bad");
    request["episode_id"] = json!(SEED + 1);
    request["decks"][1]["cards"] = json!([{"name": "Plains", "count": 39}]);
    let error: Value = serde_json::from_str(&server.handle_line(&request.to_string())).unwrap();
    assert_eq!(error["error"]["code"], "unsupported_deck");
    assert_eq!(state(&server).diagnostic_state_hash(), before);
    assert!(state(&server).hand_knowledge_by_name_v2);
    assert_eq!(server.cube_dealt_reset_v2(), Unconfirmed);
    assert!(!confirmed_pair(&server, &fast));
}

#[test]
fn issue1342_coupled_opening_bound_leaves_the_deal_untouched() {
    let wire = reset_request(&decks(), PlayerId::P1, DEALT).to_string();
    crate::step_bound_v1::with_bound_v1(0, || {
        let mut server = fixture_server(PROFILE).unwrap();
        let mut legacy = LimitedJsonlServerV1::new_with_public_shroud_v1();
        let response = server.handle_line(&wire);
        assert_eq!(response, legacy.handle_line(&wire));
        let reply: LimitedReplyV1 = serde_json::from_str(&response).unwrap();
        assert!(matches!(reply.body, LimitedReplyBodyV1::Terminal { .. }));
        assert_eq!(server.cube_dealt_reset_v2(), OpeningWorkBound);
        assert!(!state(&server).hand_knowledge_by_name_v2);
        assert!(!state(&server).hand_departures_by_name_v1);
        assert!(!state(&server).public_shroud_v1);
        assert_eq!(
            serde_json::to_vec(state(&server)).unwrap(),
            serde_json::to_vec(state(&legacy)).unwrap()
        );
    });
}
