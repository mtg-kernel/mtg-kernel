use super::*;
use crate::human_bo3_v1::{cube_state_for_test, HumanVisibleStateV1};
use crate::policy_observation_v6::ObservationV6;

fn assert_hand(state: &GameState, actor: PlayerId, expected: &[ObjectId]) {
    let hand = &state.players[actor.index()].hand;
    assert_eq!(hand.len(), expected.len());
    for &card in expected {
        assert!(hand.contains(&card));
        assert_eq!(state.objects.get(card).zone, Zone::Hand);
    }
}

fn opponent(
    state: &GameState,
    actor: PlayerId,
    expected: &[(&str, ObjectId)],
) -> (
    ObservationV6,
    history::HeartfireHistoryObservationV1,
    HumanVisibleStateV1,
) {
    assert!(state.hand_knowledge_by_name_v2);
    let viewer = actor.opponent();
    let view = live(state, viewer);
    let h = history::observe(state, &PolicySurfaceV5::new(), viewer, 0, 0, 0, 1).unwrap();
    history::validate(&h).unwrap();
    let human = cube_state_for_test(&view);
    assert_eq!(view.known_hand_cards, h.known_hand_cards);
    assert_eq!(
        view.extensions.pending_staged_escape_v1,
        h.extensions.pending_staged_escape_v1
    );
    let known = state.known_hand_cards(viewer, actor);
    let visible = &view.known_hand_cards[actor.index()];
    let shown = &human.known_hand_cards[actor.index()];
    assert_eq!(known.len(), expected.len());
    assert_eq!(visible.len(), expected.len());
    assert_eq!(shown.len(), expected.len());
    for &(name, object) in expected {
        let card = rl::card_ref(state, object).unwrap();
        assert_eq!(card.zone, Zone::Hand);
        assert!(known.iter().any(|entry| entry.object == object));
        assert!(visible
            .iter()
            .any(|c| c.stable == card && c.card_name == name));
        assert!(shown.iter().any(|c| c.stable.name == name));
    }
    (view, h, human)
}

fn assert_picks<T: std::fmt::Debug + PartialEq>(
    cost: &PendingStagedEscapeV1<T>,
    discard: Option<T>,
    exiles: &[Option<T>],
) {
    let EscapeStageV1::Paying {
        breach: true,
        costs_chosen: true,
        order_chosen: true,
        groups,
        ..
    } = &cost.stage
    else {
        panic!("expected discard before Breach exile")
    };
    assert_eq!(groups.len(), 2);
    assert!(!groups[0].escape);
    assert_eq!(groups[0].kind, CostKind::DiscardCards);
    assert_eq!(groups[0].count, Some(1));
    assert_eq!(groups[0].selected, [discard]);
    assert!(groups[1].escape);
    assert_eq!(groups[1].kind, CostKind::ExileFromGraveyard);
    assert_eq!(groups[1].count, Some(3));
    assert_eq!(groups[1].selected, exiles);
}

fn assert_human_picks(view: &HumanVisibleStateV1, actor: PlayerId, viewer: PlayerId, used: usize) {
    let pending = view.extensions.pending_staged_escape_v1.as_ref().unwrap();
    let discard = (viewer == actor).then(|| {
        let EscapeStageV1::Paying { groups, .. } = &pending.stage else {
            panic!("expected payment")
        };
        // Handles are prompt-local. The reused pick must be the same hand
        // card in both groups of this prompt, even with two identical names.
        let card = groups[0].selected[0].as_ref().unwrap();
        assert_eq!(card.name, "Island");
        assert!(view.own_hand.iter().any(|c| c.stable == *card));
        card.clone()
    });
    let forest = view.public.graveyards[actor.index()]
        .iter()
        .find(|c| c.stable.name == "Forest")
        .unwrap();
    let exiles = [discard.clone(), Some(forest.stable.clone())];
    assert_picks(pending, discard, &exiles[..used]);
}

fn paid_visibility(
    state: &GameState,
    actor: PlayerId,
    ponder: ObjectId,
) -> (Vec<String>, Vec<String>) {
    let (view, _, human) = opponent(state, actor, &[("Ponder", ponder)]);
    assert!(view.extensions.pending_staged_escape_v1.is_none());
    assert!(human.extensions.pending_staged_escape_v1.is_none());
    // Payment makes different physical Islands public. Compare names across branches.
    let known = human.known_hand_cards[actor.index()]
        .iter()
        .map(|c| c.stable.name.clone())
        .collect();
    let mut exiled: Vec<_> = human
        .public
        .exile
        .into_iter()
        .map(|c| c.stable.name)
        .collect();
    exiled.sort_unstable();
    assert_eq!(exiled, ["Forest", "Island", "Mountain"]);
    (known, exiled)
}

#[test]
fn bone_shards_forgets_one_known_island_only_when_breach_payment_commits() {
    for actor in SEATS {
        let viewer = actor.opponent();
        let (mut state, spell) = breach(actor, "Bone Shards", ManaColor::B, 1);
        assert!(state.hand_knowledge_by_name_v2);
        let revealed = put(&mut state, actor, "Island", Zone::Hand);
        let ponder = put(&mut state, actor, "Ponder", Zone::Hand);
        let known = [("Island", revealed), ("Ponder", ponder)];
        for (_, card) in known {
            state.reveal_hand_card(viewer, actor, card).unwrap();
        }
        let drawn = put(&mut state, actor, "Island", Zone::Library);
        assert_eq!(state.draw_card(actor), Some(drawn));
        let [victim, other] = ["Llanowar Elves", "Birds of Paradise"]
            .map(|name| put(&mut state, viewer, name, Zone::Battlefield));
        let [forest, mountain, _, _] = ["Forest", "Mountain", "Plains", "Swamp"]
            .map(|name| put(&mut state, actor, name, Zone::Graveyard));
        let mut game = start(actor, state);
        opponent(game.game_state(), actor, &known);
        cast(&mut game, spell);
        if matches!(menu(&game)[0], Action::ChooseSpellMode { .. }) {
            play(&mut game, |a| {
                matches!(a, Action::ChooseSpellMode { mode_index: 1, .. })
            });
        }
        pick(&mut game, victim);
        option(&mut game, 0);
        opponent(game.game_state(), actor, &known);

        // Fork the same discard menu. The play helper replays each displayed
        // action from the snapshot and JSON state, including the final payment.
        let snapshot = game.snapshot_v1();
        let prefix = point(&game);
        let [first, second] = [(revealed, drawn), (drawn, revealed)].map(|(discard, kept)| {
            game.restore_v1(&snapshot);
            assert_eq!(point(&game), prefix);
            let selected = rl::card_ref(game.game_state(), discard).unwrap();
            let fuel = rl::card_ref(game.game_state(), forest).unwrap();
            let own_exiles = [Some(selected.clone()), Some(fuel.clone())];
            let public_exiles = [None, Some(fuel)];
            let mut hidden = Vec::new();
            for (used, card) in [discard, discard, forest].into_iter().enumerate() {
                pick(&mut game, card);
                let state = game.game_state();
                assert_hand(state, actor, &[revealed, drawn, ponder]);
                assert!(state.exile.is_empty() && state.stack.is_empty());
                for id in [forest, mountain] {
                    assert!(state.players[actor.index()].graveyard.contains(&id));
                    assert_eq!(state.objects.get(id).zone, Zone::Graveyard);
                }
                assert_picks(&cost(&game), Some(selected.clone()), &own_exiles[..used]);
                let prompt = HumanDecisionProjectorV1::new_v4(actor.into())
                    .project_current(&game, decision(&game))
                    .unwrap();
                assert_human_picks(&prompt.state, actor, actor, used);
                let (view, h, human) = opponent(state, actor, &known);
                assert_picks(
                    view.extensions.pending_staged_escape_v1.as_ref().unwrap(),
                    None,
                    &public_exiles[..used],
                );
                assert_human_picks(&human, actor, viewer, used);
                hidden.push(serde_json::to_vec(&(view, h, human)).unwrap());
            }

            pick(&mut game, mountain);
            let state = game.game_state();
            let item = state.stack.last().unwrap();
            assert_eq!(item.source, spell);
            assert_eq!(item.v4.cast_method, Some(CastMethodV4::Escape));
            assert_eq!(item.targets, [Target::Object(victim)]);
            assert_eq!(item.discarded, [discard]);
            assert_eq!(state.objects.get(victim).zone, Zone::Battlefield);
            assert_eq!(state.exile.len(), 3);
            for id in [discard, forest, mountain] {
                assert!(state.exile.contains(&id));
                assert_eq!(state.objects.get(id).zone, Zone::Exile);
            }
            assert_hand(state, actor, &[kept, ponder]);
            let paid = paid_visibility(state, actor, ponder);

            resolve(&mut game, spell, Zone::Graveyard);
            let state = game.game_state();
            assert_eq!(state.objects.get(victim).zone, Zone::Graveyard);
            assert_eq!(state.objects.get(other).zone, Zone::Battlefield);
            assert_hand(state, actor, &[kept, ponder]);
            assert_eq!(paid_visibility(state, actor, ponder), paid);
            (hidden, paid)
        });
        for (used, (a, b)) in first.0.iter().zip(&second.0).enumerate() {
            assert!(a == b, "{actor:?} discard visible after {used} exile picks");
        }
        assert_eq!(first.1, second.1);
    }
}
