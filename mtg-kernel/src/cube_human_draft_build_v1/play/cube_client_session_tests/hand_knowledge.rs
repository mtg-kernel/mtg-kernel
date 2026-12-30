use super::*;
use crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2;

fn old_start(actor: PlayerId) -> Value {
    json!({
        "episode": 1, "environment_seed": 2, "action_seed": 3,
        "human_seat": PlayerSeatV1::from(actor), "policy": "Uniform stand-in",
    })
}

fn decks() -> [Deck; 2] {
    ["Island", "Mountain"].map(|name| canonical_deck(&[id(name); 40]))
}

fn frame(prompt: HumanDecisionV1, seq: u64, text: &LocalCardText) -> Vec<u8> {
    let mut transport = DraftTransport {
        schema: PLAY_SCHEMA,
        input: io::empty(),
        output: Vec::new(),
        line: Vec::new(),
    };
    transport
        .send("decision", decision_view(1, seq, text, prompt))
        .unwrap();
    transport.output
}

#[test]
fn game_started_replays_the_deal_and_first_prompt_with_or_without_the_flag() {
    for actor in SEATS {
        let dir = test_directory();
        let path = dir.join("private.jsonl");
        let journal = PodJournal(Mutex::new(File::create(&path).unwrap()));
        let decks = decks();
        let seats = decks.each_ref();
        let text = LocalCardText(BTreeMap::from([
            (id("Island"), "blue".into()),
            (id("Mountain"), "red".into()),
        ]));
        let input = concat!(
            "{\"kind\":\"mulligan\",\"episode\":1,\"prompt_seq\":1}\n",
            "{\"kind\":\"keep\",\"episode\":1,\"prompt_seq\":2}\n",
            "{\"kind\":\"bottom\",\"episode\":1,\"prompt_seq\":3,\"order\":[2]}\n",
            "{\"kind\":\"concede\",\"episode\":1,\"prompt_seq\":4}\n",
        );
        let mut output = Vec::new();
        serve_uniform_human_game(
            HumanGameConfig {
                episode: 1,
                environment_seed: 2,
                action_seed: 3,
                human_seat: actor.into(),
                caps: A2_GAME_CAPS,
            },
            seats,
            &text,
            &journal,
            io::Cursor::new(input),
            &mut output,
        )
        .unwrap();
        drop(journal);
        let record: Value = serde_json::from_str(
            std::fs::read_to_string(path)
                .unwrap()
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(record["event"], "game_started");
        let mut expected = old_start(actor);
        expected["hand_knowledge_by_name_v2"] = json!(true);
        assert_eq!(record["payload"], expected);
        assert!(!std::str::from_utf8(&output)
            .unwrap()
            .contains("hand_knowledge_by_name_v2"));
        let deal = |mut opening: HumanOpeningV1| {
            opening.mulligan().unwrap();
            opening.keep().unwrap();
            opening.bottom(&[2]).unwrap();
            opening.into_session().unwrap()
        };
        let fresh = deal(
            HumanOpeningV1::new_cube_limited(1, 2, A2_GAME_CAPS, seats.map(Deck::card_ids), actor)
                .unwrap(),
        );
        assert!(fresh.game_state().hand_knowledge_by_name_v2);
        for (payload, enabled) in [(record["payload"].clone(), true), (old_start(actor), false)] {
            let start: HumanGameStart = serde_json::from_value(payload.clone()).unwrap();
            assert_eq!(serde_json::to_value(&start).unwrap(), payload);
            let mut game = deal(start.opening(seats, A2_GAME_CAPS).unwrap());
            let mut expected = fresh.game_state().clone();
            expected.hand_knowledge_by_name_v2 = enabled;
            assert_eq!(
                serde_json::to_vec(game.game_state()).unwrap(),
                serde_json::to_vec(&expected).unwrap()
            );
            let mut rng = SplitMix64::seed(start.action_seed);
            while decision(&game).acting_player != start.human_seat {
                let d = decision(&game);
                let index = uniform_index(&mut rng, d.legal_action_count as usize);
                game.step(d.episode_id, d.step, index as u32).unwrap();
            }
            let mut projector = HumanDecisionProjectorV1::new_v4(actor.into());
            let prompt = projector.project_current(&game, decision(&game)).unwrap();
            let bytes = frame(prompt, 4, &text);
            assert_eq!(
                output.split_inclusive(|b| *b == b'\n').nth(3).unwrap(),
                bytes
            );
        }
    }
}

fn step_matching(game: &mut FastActorSessionV1, matches: impl Fn(&Action) -> bool) {
    let d = decision(game);
    let rows = game.diagnostic_current_action_semantics().unwrap();
    let index = rows
        .iter()
        .position(matches)
        .unwrap_or_else(|| panic!("unexpected rows {rows:?}"));
    game.step(d.episode_id, d.step, index as u32).unwrap();
}

#[derive(Debug, PartialEq)]
struct Observation {
    islands: usize,
    frame: Vec<u8>,
    tensor: NativeFlatDecisionTensorV2,
    bits: Vec<u32>,
    pairs: Vec<i64>,
}

fn play(game: &mut FastActorSessionV1, actor: PlayerId, land: ObjectId, seq: u64) -> Observation {
    step_matching(
        game,
        |row| matches!(row, Action::PlayLand { source, .. } if source.arena_id == land.0),
    );
    assert_eq!(game.game_state().objects.get(land).zone, Zone::Battlefield);
    choose(game, actor.opponent(), PASS);
    let mut projector = HumanDecisionProjectorV1::new_v4(actor.into());
    let prompt = projector.project_current(game, decision(game)).unwrap();
    let known = &prompt.state.known_hand_cards[actor.opponent().index()];
    let islands = known.iter().filter(|c| c.stable.name == "Island").count();
    assert_eq!(known.len(), islands + 1);
    assert!(known.iter().any(|c| c.stable.name == "Ponder"));
    let text = LocalCardText(BTreeMap::from([
        (id("Island"), "blue".into()),
        (id("Ponder"), "cantrip".into()),
    ]));
    let frame = frame(prompt, seq, &text);
    let view = &serde_json::from_slice::<Value>(&frame).unwrap()["view"];
    assert_eq!(view["card_text"]["Ponder"], "cantrip");
    assert_eq!(view["card_text"]["Island"], "blue");
    assert_eq!(view["decision"]["prompt_seq"], seq);
    let (_, tensor, pairs) = crate::flat_policy_v6::tests::v9_tensors_v1(game).unwrap();
    // PartialEq checks every column but treats signed zeroes as equal.
    let bits = [
        &tensor.state,
        &tensor.object_features,
        &tensor.edge_features,
        &tensor.action_features,
        &tensor.action_ref_features,
    ]
    .into_iter()
    .flatten()
    .map(|v| v.to_bits())
    .collect();
    Observation {
        islands,
        frame,
        tensor,
        bits,
        pairs,
    }
}

fn branches(actor: PlayerId, enabled: bool, both_known: bool, reverse: bool) -> [Observation; 2] {
    let other = actor.opponent();
    let mut state = cube_client_state_for(actor);
    state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 1;
    put(&mut state, actor, "Thoughtseize", Zone::Hand);
    let islands = [0, 1].map(|_| put(&mut state, other, "Island", Zone::Library));
    assert_eq!(state.draw_card(other), Some(islands[0]));
    if both_known {
        assert_eq!(state.draw_card(other), Some(islands[1]));
    }
    let bolt = put(&mut state, other, "Lightning Bolt", Zone::Hand);
    put(&mut state, other, "Ponder", Zone::Hand);
    if reverse {
        state.players[other.index()].hand.reverse();
    }
    for seat in SEATS {
        put(&mut state, seat, "Forest", Zone::Library);
    }
    crate::flat_v9_history_v1::enable_v1(&mut state);
    let mut game = if enabled {
        client(actor, state)
    } else {
        let start: HumanGameStart = serde_json::from_value(old_start(actor)).unwrap();
        let mut opening = start.opening(decks().each_ref(), A2_GAME_CAPS).unwrap();
        opening.keep().unwrap();
        let mut game = opening.into_session().unwrap();
        state.hand_knowledge_by_name_v2 = false;
        game.install_cube_client_position_for_test(state);
        game
    };
    choose(&mut game, actor, "Begin casting Thoughtseize");
    choose(&mut game, actor, "Target opponent with Thoughtseize");
    choose(&mut game, actor, PASS);
    choose(&mut game, other, PASS);
    let menu = choose(&mut game, actor, "Select Lightning Bolt [");
    assert_eq!(
        menu.state.known_hand_cards[other.index()].len(),
        3 + usize::from(both_known)
    );
    assert_eq!(game.game_state().objects.get(bolt).zone, Zone::Graveyard);
    // Keep, cast, target, pass and discard were the first five human prompts.
    let mut seq = 6;
    while game.game_state().active_player != other || game.game_state().step != Step::Main1 {
        assert!(decision(&game).step < 128);
        if decision(&game).acting_player == actor.into() {
            seq += 1;
        }
        step_matching(&mut game, |row| matches!(row, Action::Pass { .. }));
    }
    assert_eq!(decision(&game).acting_player, other.into());
    assert!(islands
        .iter()
        .all(|&id| game.game_state().objects.get(id).zone == Zone::Hand));
    let snapshot = game.snapshot_v1();
    let saved = serde_json::to_vec(game.game_state()).unwrap();
    islands.map(|land| {
        game.restore_v1(&snapshot);
        let original = play(&mut game, actor, land, seq);
        game.restore_v1(&snapshot);
        *game.kernel_search_state_mut_for_test_v1() = serde_json::from_slice(&saved).unwrap();
        assert_eq!(game.game_state().hand_knowledge_by_name_v2, enabled);
        assert_eq!(serde_json::to_vec(game.game_state()).unwrap(), saved);
        assert_eq!(play(&mut game, actor, land, seq), original);
        original
    })
}

#[test]
fn thoughtseize_forgets_one_island_by_name_for_either_seat() {
    for actor in SEATS {
        for both_known in [false, true] {
            let [first, second] = branches(actor, true, both_known, false);
            assert_eq!(first.islands, usize::from(both_known));
            assert_eq!(first, second);
            let [a, b] = branches(actor, true, both_known, true);
            assert_eq!(first, a);
            assert_eq!(first, b);
        }
    }
}

#[test]
fn legacy_thoughtseize_distinguishes_the_privately_drawn_island() {
    for actor in SEATS {
        for reverse in [false, true] {
            let [first, second] = branches(actor, false, false, reverse);
            assert_eq!((first.islands, second.islands), (0, 1));
            assert_ne!(first.frame, second.frame);
        }
    }
}
