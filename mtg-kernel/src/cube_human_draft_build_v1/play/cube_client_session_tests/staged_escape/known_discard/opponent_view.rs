use super::*;
use crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2;

struct OpponentView {
    frame: Vec<u8>,
    tensor: NativeFlatDecisionTensorV2,
    pairs: Vec<i64>,
}

impl OpponentView {
    fn assert_same(&self, other: &Self, case: &str) {
        assert_eq!(self.frame.len(), other.frame.len(), "{case} frame length");
        for (i, (x, y)) in self.frame.iter().zip(&other.frame).enumerate() {
            assert_eq!(x, y, "{case} decision frame byte {i}");
        }
        let (a, b) = (&self.tensor, &other.tensor);
        // PartialEq covers all columns but equates positive and negative zero.
        for (column, left, right) in [
            ("state", &a.state, &b.state),
            ("objects", &a.object_features, &b.object_features),
            ("edges", &a.edge_features, &b.edge_features),
            ("actions", &a.action_features, &b.action_features),
            ("refs", &a.action_ref_features, &b.action_ref_features),
        ] {
            assert_eq!(left.len(), right.len(), "{case} {column}");
            for (i, (x, y)) in left.iter().zip(right).enumerate() {
                assert_eq!(x.to_bits(), y.to_bits(), "{case} {column}[{i}]");
            }
        }
        assert!(a == b, "{case} changed a FlatV9 column");
        assert!(self.pairs == other.pairs, "{case} changed FlatV9 pairing");
    }
}

fn frame(prompt: HumanDecisionV1) -> Vec<u8> {
    let actions = prompt.actions.len();
    let text = LocalCardText(BTreeMap::from([
        (id("Underworld Breach"), "escape".into()),
        (id("Bone Shards"), "removal".into()),
        (id("Island"), "blue".into()),
        (id("Ponder"), "cantrip".into()),
        (id("Llanowar Elves"), "elf".into()),
        (id("Birds of Paradise"), "bird".into()),
        (id("Lightning Bolt"), "burn".into()),
        (id("Forest"), "green".into()),
        (id("Mountain"), "red".into()),
        (id("Plains"), "white".into()),
        (id("Swamp"), "black".into()),
    ]));
    let mut transport = DraftTransport {
        schema: PLAY_SCHEMA,
        input: io::empty(),
        output: Vec::new(),
        line: Vec::new(),
    };
    // Use the same synthetic episode and prompt numbers for each fork.
    transport
        .send("decision", decision_view(1, 2, &text, prompt))
        .unwrap();
    let view = &serde_json::from_slice::<Value>(&transport.output).unwrap()["view"];
    assert_eq!(view["card_text"]["Ponder"], "cantrip");
    assert_eq!(view["card_text"]["Lightning Bolt"], "burn");
    let decision = &view["decision"];
    assert_eq!(decision["prompt_seq"], 2);
    assert_eq!(decision["actions"].as_array().unwrap().len(), actions);
    transport.output
}

fn observe(game: &mut FastActorSessionV1, actor: PlayerId, expected: &[ObjectId]) -> OpponentView {
    let viewer = actor.opponent();
    let d = decision(game);
    assert_eq!(d.acting_player, viewer.into());
    let state = game.game_state();
    assert_eq!(state.priority_player, viewer);
    let rows = state.known_hand_cards(viewer, actor);
    let order: Vec<_> = rows.iter().map(|row| row.object).collect();
    assert_eq!(order.as_slice(), expected);
    let (raw, _, _) = {
        let _scope = crate::flat_policy_v6::v9_scope_v1();
        game.human_current_decision_input_v4(d, viewer.into())
            .unwrap()
    };
    assert!(raw.extensions.pending_staged_escape_v1.is_none());
    let known = &raw.known_hand_cards[actor.index()];
    assert_eq!(known.len(), expected.len());
    for (row, &id) in known.iter().zip(expected) {
        assert_eq!(row.stable, rl::card_ref(state, id).unwrap());
    }

    let prompt = HumanDecisionProjectorV1::new_v4(viewer.into())
        .project_current(game, d)
        .unwrap();
    assert_eq!(prompt.human_seat, viewer.into());
    assert_eq!(prompt.state.public.priority_player, viewer.into());
    assert_eq!(prompt.state.public.stack.len(), 1);
    assert_eq!(prompt.state.public.stack[0].source.name, "Bone Shards");
    let shown = &prompt.state.known_hand_cards[actor.index()];
    assert_shown_hand(shown, expected.len() - 1);
    assert_eq!(prompt.actions.len(), d.legal_action_count as usize);
    assert!(prompt.actions.iter().any(|a| a.label == PASS));
    assert!(prompt
        .actions
        .iter()
        .any(|a| a.label.starts_with("Begin casting Lightning Bolt")));
    let frame = frame(prompt);
    let (_, tensor, pairs) = crate::flat_policy_v6::tests::v9_tensors_v1(game).unwrap();
    OpponentView {
        frame,
        tensor,
        pairs,
    }
}

fn check_seat(actor: PlayerId) {
    let viewer = actor.opponent();
    let (mut state, spell) = breach(actor, "Bone Shards", ManaColor::B, 1);
    assert!(state.hand_knowledge_by_name_v2);
    let [a, ponder, b] =
        ["Island", "Ponder", "Island"].map(|name| put(&mut state, actor, name, Zone::Hand));
    for card in [a, ponder] {
        state.reveal_hand_card(viewer, actor, card).unwrap();
    }
    let c = put(&mut state, actor, "Island", Zone::Library);
    let [victim, _] = ["Llanowar Elves", "Birds of Paradise"]
        .map(|name| put(&mut state, viewer, name, Zone::Battlefield));
    put(&mut state, viewer, "Lightning Bolt", Zone::Hand);
    state.players[viewer.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    let [forest, mountain, _, _] = ["Forest", "Mountain", "Plains", "Swamp"]
        .map(|name| put(&mut state, actor, name, Zone::Graveyard));

    let announce = |mut state: GameState, reveal_b: bool| {
        let mut revealed = Revealed {
            actor,
            by_name: true,
            islands: vec![a],
            ponder,
        };
        if reveal_b {
            state.reveal_distinct_hand_card(viewer, actor, b).unwrap();
            revealed.islands.push(b);
        }
        assert_eq!(state.draw_card(actor), Some(c));
        let mut game = start(actor, state);
        cast(&mut game, spell);
        if matches!(menu(&game)[0], Action::ChooseSpellMode { .. }) {
            play(&mut game, |row| {
                matches!(row, Action::ChooseSpellMode { mode_index: 1, .. })
            });
        }
        pick(&mut game, victim);
        option(&mut game, 0);
        assert_hand(game.game_state(), actor, &[a, ponder, b, c]);
        opponent(game.game_state(), &revealed, revealed.islands.len());
        (game, revealed)
    };

    let pay = |game: &mut FastActorSessionV1, known: &Revealed, discard, expected: &[ObjectId]| {
        for card in [discard, discard, forest, mountain] {
            pick(game, card);
        }
        if decision(game).acting_player == actor.into() {
            pass(game);
        }
        let capture = |game: &mut FastActorSessionV1| {
            let state = game.game_state();
            assert!(state.engine.pending_cast.is_none());
            assert_eq!(state.stack.len(), 1);
            let item = &state.stack[0];
            assert_eq!(item.source, spell);
            assert_eq!(state.objects.get(spell).zone, Zone::Stack);
            assert_eq!(item.controller, actor);
            assert_eq!(item.v4.cast_method, Some(CastMethodV4::Escape));
            assert_eq!(item.targets, [Target::Object(victim)]);
            assert_eq!(item.discarded, [discard]);
            assert_eq!(state.objects.get(victim).zone, Zone::Battlefield);
            let kept: Vec<_> = [a, ponder, b, c]
                .into_iter()
                .filter(|&id| id != discard)
                .collect();
            assert_hand(state, actor, &kept);
            // C has already changed zones once on the private draw.
            let paid = &item.v4.paid_cost_refs;
            assert_eq!(paid.len(), 4);
            assert_eq!(paid[0].object, discard);
            assert_eq!(paid[0].zone, Zone::Graveyard);
            assert_eq!(paid[0].zone_change_count, 1 + u32::from(discard == c));
            // Picks start with the discarded card. Payment follows graveyard order.
            let order = [forest, mountain, discard];
            assert_eq!(state.exile, order);
            let generations = [1, 1, paid[0].zone_change_count + 1];
            for (i, row) in paid[1..].iter().enumerate() {
                assert_eq!(row.object, order[i]);
                assert_eq!(row.zone, Zone::Exile);
                assert_eq!(row.zone_change_count, generations[i]);
            }
            let exiles = [discard, forest, mountain];
            paid_visibility(state, known, exiles, expected.len() - 1);
            observe(game, actor, expected)
        };
        let live = capture(game);
        *game.kernel_search_state_mut_for_test_v1() = reload(game.game_state());
        live.assert_same(&capture(game), "GameState JSON reload");
        live
    };

    let (mut game, revealed) = announce(state.clone(), true);
    let prefix = game.snapshot_v1();
    // Paying B leaves [A, Ponder]. Paying A or the private C leaves [Ponder, B].
    let forks = [(a, [ponder, b]), (b, [a, ponder]), (c, [ponder, b])];
    let [from_a, from_b, from_c] = forks.map(|(discard, expected)| {
        game.restore_v1(&prefix);
        pay(&mut game, &revealed, discard, &expected)
    });
    from_a.assert_same(&from_b, "A vs B");
    from_a.assert_same(&from_c, "A vs C");

    // Same C payment and physical cards, with only B's reveal withheld.
    let (mut control, single) = announce(state, false);
    let hidden = pay(&mut control, &single, c, &[ponder]);
    assert!(from_c.frame != hidden.frame);
    assert_eq!(
        from_c.tensor.object_card_ids.len(),
        hidden.tensor.object_card_ids.len() + 1
    );
}

#[test]
fn bone_shards_opponent_view_is_independent_of_the_island_paid() {
    for actor in SEATS {
        check_seat(actor);
    }
}
