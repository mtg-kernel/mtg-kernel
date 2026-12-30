//! Exercise the actual schema-5 reset, including wire retries and the first
//! observer decision after either of two indistinguishable land plays.
use super::{LimitedJsonlServerV1, LimitedReplyBodyV1, LimitedReplyV1};
use crate::card_def::card_id_by_name;
use crate::cube_draft_v1::{derive_seed, Deck, SeedStream};
use crate::ids::{ObjectId, PlayerId};
use crate::rl::{ActionSemanticV1 as Action, TargetRefV1};
use crate::rl_session::CubeDealtResetV2::{ConfirmedByNameV2, OpeningWorkBound, Unconfirmed};
use crate::rl_session::{RlSessionDecisionV1, RlSessionResponseV1};
use crate::state::{GameState, SplitMix64, Step, Zone};
use serde_json::{json, Value};

mod coupled_hand;

fn reset(decks: &[Deck; 2], env_seed: u64) -> Value {
    json!({
        "schema_version": 5, "request_type": "reset", "request_id": "reset",
        "episode_id": 7, "env_seed": env_seed,
        "max_physical_decisions": 512, "max_policy_steps": 1024, "max_stack_objects": 128,
        "decks": decks.each_ref().map(Deck::to_session_json),
    })
}

fn state(server: &LimitedJsonlServerV1) -> &GameState {
    server.active.as_ref().unwrap().game_state()
}

fn land_deck(name: &str) -> Deck {
    let mut deck = Deck::default();
    deck.push(card_id_by_name(name).unwrap(), 40);
    deck
}

#[test]
fn issue1342_only_a_fresh_cube_reset_confirms_the_profile() {
    let decks = [land_deck("Forest"), land_deck("Island")];
    let request = reset(&decks, 42);
    let mut legacy = LimitedJsonlServerV1::new_with_public_shroud_v1();
    let mut cube = LimitedJsonlServerV1::new_for_cube_dealt_v2();
    let wire = request.to_string();
    let initial = cube.handle_line(&wire);
    assert_eq!(cube.cube_dealt_reset_v2(), ConfirmedByNameV2);
    assert_eq!(initial, legacy.handle_line(&wire));
    assert_eq!(legacy.cube_dealt_reset_v2(), Unconfirmed);
    let reply: Value = serde_json::from_str(&initial).unwrap();
    assert_eq!(reply["schema_version"], 5);
    assert_eq!(reply["priority_mode"], "engine_windows_v1");
    assert_eq!(reply["observation_rules"], "public_shroud_v1");
    assert_eq!(reply["mulligan_rules"], "london_v1");
    assert_eq!(reply["combat_rules"], "foundations_v1");
    assert_eq!(reply["response_type"], "decision");
    assert_eq!(cube.active.as_ref().unwrap().max_stack_objects(), Some(128));
    let mut saved = serde_json::to_value(state(&cube)).unwrap();
    assert_eq!(
        saved
            .as_object_mut()
            .unwrap()
            .remove("hand_knowledge_by_name_v2"),
        Some(json!(true))
    );
    assert_eq!(saved, serde_json::to_value(state(&legacy)).unwrap());
    assert!(!state(&legacy).hand_knowledge_by_name_v2);
    assert!(!state(&cube).hand_departures_by_name_v1);

    // The cached prompt is valid, but no second reset occurred.
    let original = state(&cube).diagnostic_state_hash();
    assert_eq!(cube.handle_line(&wire), initial);
    assert_eq!(cube.cube_dealt_reset_v2(), Unconfirmed);
    let mut next = request.clone();
    next["request_id"] = json!("new");
    cube.handle_line(&next.to_string());
    assert_eq!(cube.cube_dealt_reset_v2(), ConfirmedByNameV2);
    let mut bad = request.clone();
    bad["request_id"] = json!("bad");
    bad["episode_id"] = json!(999);
    bad["decks"][1]["cards"][0]["count"] = json!(39);
    let error: Value = serde_json::from_str(&cube.handle_line(&bad.to_string())).unwrap();
    assert_eq!(error["error"]["code"], "unsupported_deck");
    assert_eq!(cube.cube_dealt_reset_v2(), Unconfirmed);
    assert_eq!(state(&cube).diagnostic_state_hash(), original);
    assert!(state(&cube).hand_knowledge_by_name_v2);

    cube.handle_line(&next.to_string());
    assert_eq!(cube.cube_dealt_reset_v2(), ConfirmedByNameV2);
    next["hand_knowledge_by_name_v2"] = json!(true);
    for server in [&mut legacy, &mut cube] {
        let reply: Value = serde_json::from_str(&server.handle_line(&next.to_string())).unwrap();
        assert_eq!(reply["error"]["code"], "malformed_request");
        assert_eq!(server.cube_dealt_reset_v2(), Unconfirmed);
    }

    let mut typed = LimitedJsonlServerV1::new_for_cube_dealt_v2();
    typed.handle_request(&serde_json::from_value(request).unwrap());
    assert_eq!(typed.cube_dealt_reset_v2(), ConfirmedByNameV2);
    let error = typed.handle_request(&serde_json::from_value(bad).unwrap());
    assert!(matches!(error.body, LimitedReplyBodyV1::Error { .. }));
    assert_eq!(typed.cube_dealt_reset_v2(), Unconfirmed);
    assert_eq!(state(&typed).diagnostic_state_hash(), original);
}

#[test]
fn issue1342_work_bound_keeps_the_untouched_opening_world() {
    let wire = reset(&[land_deck("Forest"), land_deck("Island")], 42).to_string();
    crate::step_bound_v1::with_bound_v1(0, || {
        let mut legacy = LimitedJsonlServerV1::new_with_public_shroud_v1();
        let mut cube = LimitedJsonlServerV1::new_for_cube_dealt_v2();
        let reply = cube.handle_line(&wire);
        assert_eq!(reply, legacy.handle_line(&wire));
        assert_eq!(cube.cube_dealt_reset_v2(), OpeningWorkBound);
        assert!(!state(&cube).hand_knowledge_by_name_v2);
        assert!(!state(&cube).hand_departures_by_name_v1);
        assert!(!state(&cube).public_shroud_v1);
        assert_eq!(
            serde_json::to_vec(state(&cube)).unwrap(),
            serde_json::to_vec(state(&legacy)).unwrap()
        );
    });
}

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap()
}

fn island_deal(observer: PlayerId) -> String {
    let decks = [PlayerId::P0, PlayerId::P1].map(|seat| {
        let mut deck = Deck::default();
        if seat == observer {
            deck.push(id("Swamp"), 39);
            deck.push(id("Thoughtseize"), 1);
        } else {
            deck.push(id("Plains"), 32);
            deck.push(id("Island"), 7);
            deck.push(id("Lightning Bolt"), 1);
        }
        deck.entries.sort_unstable_by_key(|row| row.id);
        deck
    });
    let cards = decks.each_ref().map(Deck::card_ids);
    let island = id("Island");
    let bolt = id("Lightning Bolt");
    let spell = id("Thoughtseize");
    // Select by the opening shuffle alone, using the census environment stream.
    let env_seed = (0..50_000)
        .map(|seed| derive_seed(seed, SeedStream::GameEnv, 0))
        .find(|&seed| {
            let mut rng = SplitMix64::seed(seed);
            let hands = cards
                .each_ref()
                .map(|ids| crate::rl::shuffled(ids, &mut rng));
            let other = &hands[observer.opponent().index()];
            hands[observer.index()][..7].contains(&spell)
                && other[..7].contains(&bolt)
                && other[..7].iter().filter(|&&card| card == island).count() == 1
                && other[7] == island
        })
        .expect("a deal with one revealed Island and a second one on top");
    reset(&decks, env_seed).to_string()
}

fn choose(
    server: &mut LimitedJsonlServerV1,
    select: impl Fn(&Action) -> bool,
) -> Box<RlSessionDecisionV1> {
    let session = server.active.as_ref().unwrap();
    let RlSessionResponseV1::Decision(d) = session.current_response() else {
        panic!("expected a live Limited decision");
    };
    assert!(d.step < 180);
    let action = d
        .legal_actions
        .iter()
        .find(|action| select(&action.semantic))
        .unwrap_or_else(|| panic!("unexpected menu at step {}: {:?}", d.step, d.legal_actions));
    let line = json!({
        "schema_version": 5, "request_type": "step", "request_id": format!("step-{}", d.step),
        "episode_id": d.episode_id, "expected_step": d.step,
        "selected_index": action.selected_index, "selected_action_id": action.stable_id,
    });
    let raw = server.handle_line(&line.to_string());
    assert_eq!(server.cube_dealt_reset_v2(), Unconfirmed);
    let reply: LimitedReplyV1 = serde_json::from_str(&raw).unwrap();
    match reply.body {
        LimitedReplyBodyV1::Decision { decision } => decision,
        other => panic!("unexpected reply at step {}: {other:?}", d.step),
    }
}

fn pass(server: &mut LimitedJsonlServerV1) -> Box<RlSessionDecisionV1> {
    choose(server, |action| matches!(action, Action::Pass { .. }))
}

fn main_phase(server: &mut LimitedJsonlServerV1, player: PlayerId) {
    while state(server).active_player != player || state(server).step != Step::Main1 {
        pass(server);
    }
}

fn islands(state: &GameState, player: PlayerId) -> Vec<ObjectId> {
    state.players[player.index()]
        .hand
        .iter()
        .copied()
        .filter(|&card| state.objects.get(card).card_def == id("Island"))
        .collect()
}

fn known_islands(state: &GameState, observer: PlayerId) -> usize {
    state
        .known_hand_cards(observer, observer.opponent())
        .iter()
        .filter(|row| state.objects.get(row.object).card_def == id("Island"))
        .count()
}

fn play_either_island(
    mut server: LimitedJsonlServerV1,
    wire: &str,
    observer: PlayerId,
) -> [usize; 2] {
    let other = observer.opponent();
    server.handle_line(wire);
    for _ in 0..2 {
        choose(&mut server, |row| {
            matches!(
                row,
                Action::ChooseLondonMulligan {
                    mulligan: false,
                    ..
                }
            )
        });
    }
    main_phase(&mut server, observer);
    choose(
        &mut server,
        |row| matches!(row, Action::PlayLand { source, .. } if source.card_db_id == id("Swamp")),
    );
    choose(
        &mut server,
        |row| matches!(row, Action::CastSpell { source, .. } if source.card_db_id == id("Thoughtseize")),
    );
    choose(&mut server, |row| {
        matches!(
            row,
            Action::ChooseTarget {
                target: TargetRefV1::Player { player },
                ..
            } if *player == other.into()
        )
    });
    pass(&mut server);
    pass(&mut server);
    choose(&mut server, |row| {
        matches!(
            row,
            Action::ChooseEffectTarget {
                target: TargetRefV1::Object { object },
                ..
            } if object.card_db_id == id("Lightning Bolt")
        )
    });
    let shown = islands(state(&server), other);
    assert_eq!(shown.len(), 1);
    main_phase(&mut server, other);
    let both = islands(state(&server), other);
    assert_eq!(both.len(), 2);
    assert_eq!(known_islands(state(&server), observer), 1);
    let drawn = both.into_iter().find(|&card| card != shown[0]).unwrap();
    let snapshot = server.active.as_ref().unwrap().snapshot_v5();
    [shown[0], drawn].map(|land| {
        server.active.as_mut().unwrap().restore_v5(&snapshot);
        choose(
            &mut server,
            |row| matches!(row, Action::PlayLand { source, .. } if source.arena_id == land.0),
        );
        assert_eq!(state(&server).objects.get(land).zone, Zone::Battlefield);
        let decision = pass(&mut server);
        assert_eq!(decision.acting_player, observer.into());
        let known = decision.observation.known_hand_cards[other.index()]
            .iter()
            .filter(|card| card.stable.card_db_id == id("Island"))
            .count();
        assert_eq!(known, known_islands(state(&server), observer));
        known
    })
}

#[test]
fn issue1342_dealt_island_departures_for_both_observer_seats() {
    for observer in [PlayerId::P0, PlayerId::P1] {
        let wire = island_deal(observer);
        let legacy = LimitedJsonlServerV1::new_with_public_shroud_v1();
        let cube = LimitedJsonlServerV1::new_for_cube_dealt_v2();
        assert_eq!(play_either_island(legacy, &wire, observer), [0, 1]);
        assert_eq!(play_either_island(cube, &wire, observer), [0, 0]);
    }
}
