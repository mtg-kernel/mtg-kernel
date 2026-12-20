use super::*;
use crate::human_bo3_v1::{cube_state_for_test, HumanPrivateCardV1, HumanVisibleStateV1};
use crate::policy_observation_v6::ObservationV6;
use std::collections::BTreeSet;

fn assert_hand(state: &GameState, actor: PlayerId, expected: &[ObjectId]) {
    let hand = &state.players[actor.index()].hand;
    assert_eq!(hand.len(), expected.len());
    for &card in expected {
        assert!(hand.contains(&card));
        assert_eq!(state.objects.get(card).zone, Zone::Hand);
    }
}

fn assert_shown_hand(cards: &[HumanPrivateCardV1], islands: usize) {
    let mut handles = BTreeSet::new();
    let mut names = Vec::new();
    for card in cards {
        assert_eq!(card.stable.zone, Zone::Hand);
        assert!(handles.insert(&card.stable.handle));
        names.push(card.stable.name.as_str());
    }
    names.sort_unstable();
    let mut expected = vec!["Island"; islands];
    expected.push("Ponder");
    assert_eq!(names, expected);
}

struct Revealed {
    actor: PlayerId,
    by_name: bool,
    islands: Vec<ObjectId>,
    ponder: ObjectId,
}

fn opponent(
    state: &GameState,
    revealed: &Revealed,
    islands: usize,
) -> (
    ObservationV6,
    history::HeartfireHistoryObservationV1,
    HumanVisibleStateV1,
) {
    assert!(!state.hand_departures_by_name_v1);
    assert_eq!(state.hand_knowledge_by_name_v2, revealed.by_name);
    let actor = revealed.actor;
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
    assert_eq!(known.len(), islands + 1);
    assert_eq!(visible.len(), known.len());
    let mut seen = BTreeSet::new();
    for entry in known {
        assert!(seen.insert(entry.object));
        let card = rl::card_ref(state, entry.object).unwrap();
        assert_eq!(card.zone, Zone::Hand);
        assert_eq!(card.zone_change_count, entry.zone_change_count);
        let name = if entry.object == revealed.ponder {
            "Ponder"
        } else {
            assert!(revealed.islands.contains(&entry.object));
            "Island"
        };
        assert!(visible
            .iter()
            .any(|c| c.stable == card && c.card_name == name));
    }
    assert!(seen.contains(&revealed.ponder));
    assert_shown_hand(&human.known_hand_cards[actor.index()], islands);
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
        // card in both groups of this prompt, even with identical names.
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
    revealed: &Revealed,
    exiles: [ObjectId; 3],
    islands: usize,
) -> Vec<String> {
    let (view, h, human) = opponent(state, revealed, islands);
    assert!(view.extensions.pending_staged_escape_v1.is_none());
    assert!(human.extensions.pending_staged_escape_v1.is_none());
    let public = &view.projection.surface;
    let seat = revealed.actor.index();
    assert_eq!(public.hand_counts[seat], state.players[seat].hand.len());
    assert_eq!(public.hand_counts, h.projection.surface.hand_counts);
    assert_eq!(public.hand_counts, human.public.hand_counts);
    assert_eq!(public.exile, h.projection.surface.exile);
    assert_eq!(public.stack, h.projection.surface.stack);
    assert_eq!(public.stack.len(), state.stack.len());
    assert_eq!(human.public.stack.len(), state.stack.len());

    // V6 and history now expose the chosen physical ID, which differs by branch.
    assert_eq!(state.exile.len(), 3);
    assert_eq!(public.exile.len(), 3);
    for id in exiles {
        assert!(state.exile.contains(&id));
        let card = rl::card_ref(state, id).unwrap();
        assert_eq!(card.zone, Zone::Exile);
        assert!(public.exile.iter().any(|c| c.stable == card));
    }
    let shown = &human.known_hand_cards[seat];
    let mut handles: BTreeSet<_> = shown.iter().map(|c| &c.stable.handle).collect();
    let mut exiled = Vec::new();
    for card in &human.public.exile {
        assert_eq!(card.stable.zone, Zone::Exile);
        assert!(handles.insert(&card.stable.handle));
        exiled.push(card.stable.name.as_str());
    }
    exiled.sort_unstable();
    assert_eq!(exiled, ["Forest", "Island", "Mountain"]);
    if let Some(item) = public.stack.first() {
        assert_eq!(item.cast_method, Some(CastMethodV4::Escape));
        assert_eq!(item.source.arena_id, state.stack[0].source.0);
        let (grave, fuel) = item.paid_cost_refs.split_first().unwrap();
        let island = rl::card_ref(state, exiles[0]).unwrap();
        assert_eq!(grave.arena_id, island.arena_id);
        assert_eq!(grave.zone, Zone::Graveyard);
        assert_eq!(grave.zone_change_count + 1, island.zone_change_count);
        assert_eq!(fuel.len(), 3);
        assert!(public.exile.iter().all(|c| fuel.contains(&c.stable)));

        // The same Island has separate human handles for the earlier discard
        // and the live exile. Only the exile receipt shares the live handle.
        let spell = &human.public.stack[0];
        assert_eq!(spell.source.name, "Bone Shards");
        let (grave, fuel) = spell.paid_cost_refs.split_first().unwrap();
        assert_eq!(grave.name, "Island");
        assert_eq!(grave.zone, Zone::Graveyard);
        assert!(handles.insert(&grave.handle));
        assert_eq!(fuel.len(), 3);
        assert!(human.public.exile.iter().all(|c| fuel.contains(&c.stable)));
    }

    // Compare knowledge by name across choices and prompts, never by handle.
    let mut names: Vec<_> = shown.iter().map(|c| c.stable.name.clone()).collect();
    names.sort_unstable();
    names
}

fn original_client(actor: PlayerId, mut state: GameState) -> FastActorSessionV1 {
    // Use the same opening as an old Cube journal, with both name rules off.
    crate::flat_v9_history_v1::enable_v1(&mut state);
    let mut opening = HumanOpeningV1::cube_limited_with_hand_knowledge(
        1,
        2,
        A2_GAME_CAPS,
        [vec![id("Island"); 40], vec![id("Mountain"); 40]],
        actor,
        false,
    )
    .unwrap();
    opening.keep().unwrap();
    let mut game = opening.into_session().unwrap();
    assert!(!game.game_state().hand_departures_by_name_v1);
    assert!(!game.game_state().hand_knowledge_by_name_v2);
    game.install_cube_client_position_for_test(state);
    game
}

#[test]
fn bone_shards_forgets_one_known_island_only_when_breach_payment_commits() {
    for by_name in [true, false] {
        check_both_seats(by_name, 1);
        // With two known copies, a second decrement would erase the survivor.
        check_both_seats(by_name, 2);
    }
}

fn check_both_seats(by_name: bool, count: usize) {
    for actor in SEATS {
        let viewer = actor.opponent();
        let (mut state, spell) = breach(actor, "Bone Shards", ManaColor::B, 1);
        assert!(state.hand_knowledge_by_name_v2);
        if !by_name {
            // Match the original opening before any reveal, draw or session advance.
            state.hand_knowledge_by_name_v2 = false;
        }
        let first = put(&mut state, actor, "Island", Zone::Hand);
        let ponder = put(&mut state, actor, "Ponder", Zone::Hand);
        for card in [first, ponder] {
            state.reveal_hand_card(viewer, actor, card).unwrap();
        }
        let mut islands = vec![first];
        for _ in 1..count {
            let id = put(&mut state, actor, "Island", Zone::Hand);
            state.reveal_distinct_hand_card(viewer, actor, id).unwrap();
            islands.push(id);
        }
        let revealed = Revealed {
            actor,
            by_name,
            islands,
            ponder,
        };
        let drawn = put(&mut state, actor, "Island", Zone::Library);
        assert_eq!(state.draw_card(actor), Some(drawn));
        let mut hand = revealed.islands.clone();
        hand.extend([ponder, drawn]);
        let [victim, other] = ["Llanowar Elves", "Birds of Paradise"]
            .map(|name| put(&mut state, viewer, name, Zone::Battlefield));
        let [forest, mountain, _, _] = ["Forest", "Mountain", "Plains", "Swamp"]
            .map(|name| put(&mut state, actor, name, Zone::Graveyard));
        let mut game = if by_name {
            start(actor, state)
        } else {
            original_client(actor, state)
        };
        opponent(game.game_state(), &revealed, count);
        cast(&mut game, spell);
        if matches!(menu(&game)[0], Action::ChooseSpellMode { .. }) {
            play(&mut game, |a| {
                matches!(a, Action::ChooseSpellMode { mode_index: 1, .. })
            });
        }
        pick(&mut game, victim);
        option(&mut game, 0);
        opponent(game.game_state(), &revealed, count);

        // Announcing reserves a stack row. The target and paid costs are
        // published on that same row only when the last payment commits.
        let announced = game.game_state().stack.clone();
        assert_eq!(announced.len(), 1);
        let pending = &announced[0];
        assert_eq!(pending.source, spell);
        assert_eq!(pending.controller, actor);
        assert_eq!(pending.v4.cast_method, Some(CastMethodV4::Escape));
        assert!(pending.targets.is_empty());
        assert!(pending.discarded.is_empty());
        assert!(pending.v4.paid_cost_refs.is_empty());

        // Fork one displayed discard decision. For each action, play submits
        // live, restores the session snapshot, checks the decision again,
        // replaces GameState with its JSON round trip and resubmits the row.
        let snapshot = game.snapshot_v1();
        let prefix = point(&game);
        let [from_reveal, from_draw] = [first, drawn].map(|discard| {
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
                assert_hand(state, actor, &hand);
                assert!(state.exile.is_empty());
                assert_eq!(state.engine.pending_cast.as_ref().unwrap().spell, spell);
                assert_eq!(state.objects.get(spell).zone, Zone::Stack);
                assert_eq!(state.stack, announced);
                for id in [forest, mountain] {
                    assert!(state.players[actor.index()].graveyard.contains(&id));
                    assert_eq!(state.objects.get(id).zone, Zone::Graveyard);
                }
                assert_picks(&cost(&game), Some(selected.clone()), &own_exiles[..used]);
                let prompt = HumanDecisionProjectorV1::new_v4(actor.into())
                    .project_current(&game, decision(&game))
                    .unwrap();
                assert_shown_hand(&prompt.state.own_hand, count + 1);
                assert_human_picks(&prompt.state, actor, actor, used);
                let (view, h, human) = opponent(state, &revealed, count);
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
            assert!(state.engine.pending_cast.is_none());
            assert_eq!(state.stack.len(), 1);
            let item = &state.stack[0];
            assert_eq!(item.v4.stack_item_id, pending.v4.stack_item_id);
            assert_eq!(item.source, spell);
            assert_eq!(item.v4.cast_method, Some(CastMethodV4::Escape));
            assert_eq!(item.targets, [Target::Object(victim)]);
            assert_eq!(item.discarded, [discard]);
            assert_eq!(state.objects.get(victim).zone, Zone::Battlefield);
            let exiles = [discard, forest, mountain];
            let kept: Vec<_> = hand.iter().copied().filter(|&id| id != discard).collect();
            assert_hand(state, actor, &kept);
            let remaining = count - usize::from(by_name || discard == first);
            let paid = paid_visibility(state, &revealed, exiles, remaining);

            resolve(&mut game, spell, Zone::Graveyard);
            let state = game.game_state();
            assert!(state.stack.is_empty());
            assert_eq!(state.objects.get(victim).zone, Zone::Graveyard);
            assert_eq!(state.objects.get(other).zone, Zone::Battlefield);
            assert_hand(state, actor, &kept);
            assert_eq!(paid_visibility(state, &revealed, exiles, remaining), paid);
            (hidden, paid)
        });
        for (used, (a, b)) in from_reveal.0.iter().zip(&from_draw.0).enumerate() {
            assert!(a == b, "{actor:?} discard visible after {used} exile picks");
        }
        if by_name {
            assert_eq!(from_reveal.1, from_draw.1);
        } else {
            assert_eq!(from_draw.1.len(), from_reveal.1.len() + 1);
        }
    }
}

mod opponent_view;
