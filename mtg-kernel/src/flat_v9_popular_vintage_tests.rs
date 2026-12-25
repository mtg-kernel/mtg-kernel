//! The Vintage cards of the December 2026 catalog (`popular_vintage_v1.rs`)
//! in a Cube-contract session: FlatV9 encodes every decision of both seats,
//! on the engine-windows fixture and on the production Cube reset. Each
//! choice of these cards also has to encode the same after a save and a load,
//! with every object renumbered, and with other cards wherever the acting
//! seat doesn't know the card (`check_b21_v1`).

use super::*;

/// The two session kinds each card is played on.
const KINDS: [bool; 2] = [false, true];

fn ready(actor: PlayerId, cube: bool) -> GameState {
    if cube {
        cube_ready_v1(actor)
    } else {
        ready_v1(actor)
    }
}

fn play(name: &str, actor: PlayerId, cube: bool, state: GameState) -> RunV1 {
    let kind = if cube { "cube" } else { "windows" };
    let label = label_v1(&format!("{name}-{kind}"), actor);
    if cube {
        RunV1::cube(label, actor, state)
    } else {
        RunV1::new(label, actor, state)
    }
}

/// Checks the live decision of `seat` as the module text says.
#[track_caller]
fn check(run: &mut RunV1, seat: PlayerId) {
    assert_eq!(
        decision_v1(&run.session).acting_player,
        PlayerSeatV1::from(seat),
        "{}",
        run.text()
    );
    assert_eq!(run.visit(), OutcomeV1::Encodes, "{}", run.text());
    let visit = run.visits.last().unwrap();
    if let Err(error) = check_b21_v1(
        &run.session,
        visit.digest.as_deref(),
        visit.stack_targets,
        &visit.substeps,
        None,
    ) {
        panic!("{error}\n{}", run.text());
    }
}

/// Checks and answers the live decision of `seat` with a target row for
/// each of `cards`.
#[track_caller]
fn choose_cards(run: &mut RunV1, seat: PlayerId, cards: &[ObjectId]) {
    for &card in cards {
        check(run, seat);
        run.take("a card", object_target_v1(card));
    }
}

/// Plays on with empty stack and no choice left, and checks that no decision
/// of the whole run was refused.
fn finish(mut run: RunV1) -> RunV1 {
    run.settle(|_, _| None);
    assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
    assert!(run.invariance.is_empty(), "{:?}", run.invariance);
    run
}

/// The live decision of `run`, encoded with `change` made to the game.
fn encoded(run: &RunV1, change: impl Fn(&mut GameState)) -> String {
    let mut state = run.state().clone();
    change(&mut state);
    let (objects, _) = renumbering_v1(&state, 0);
    let rebuilt = rebuilt_at_v1(&run.session, state, &objects, &[]).unwrap();
    imported_digest_v1(&rebuilt).unwrap()
}

/// After Gifts Ungiven the opponent's network knows the two cards that went
/// to the hand: its input changes when that knowledge is taken away. A card
/// that was never shown makes no difference (`check`).
#[test]
fn popular_gifts_ungiven_the_opponents_network_knows_the_cards_in_the_hand() {
    for (actor, cube) in SEATS
        .into_iter()
        .flat_map(|actor| KINDS.map(|cube| (actor, cube)))
    {
        let other = actor.opponent();
        let mut state = ready(actor, cube);
        let cards = ["Brainstorm", "Dark Ritual", "Sol Ring", "Swamp"]
            .map(|name| put(&mut state, actor, name, Zone::Library));
        let gifts = put(&mut state, actor, "Gifts Ungiven", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 3)]);
        // Something to do for the other seat, so it is asked afterwards.
        put(&mut state, other, "Lightning Bolt", Zone::Hand);
        put(&mut state, other, "Mountain", Zone::Battlefield);

        let mut run = play("gifts-known", actor, cube, state);
        run.take("cast Gifts Ungiven", cast_v1(gifts));
        run.take("the opponent", player_target_v1(other));
        run.finish_if_offered();
        run.pass_until("the search", |menu| effect_source_v1(menu) == Some(gifts));
        choose_cards(&mut run, actor, &cards);
        choose_cards(&mut run, other, &cards[..2]);
        for _ in 0..50 {
            if decision_v1(&run.session).acting_player == PlayerSeatV1::from(other) {
                break;
            }
            let index = run.menu().iter().position(is_pass_v1).unwrap_or(0);
            run.answer(index);
        }
        check(&mut run, other);
        let mut known = run
            .state()
            .known_hand_cards(other, actor)
            .iter()
            .map(|entry| entry.object)
            .collect::<Vec<_>>();
        known.sort();
        assert_eq!(known, cards[2..].to_vec(), "{}", run.text());
        let live = encoded(&run, |_| {});
        let forgotten = encoded(&run, |state| state.clear_nonowner_hand_knowledge(actor));
        assert_ne!(live, forgotten, "{}", run.text());
    }
}

#[test]
fn popular_gifts_ungiven_encodes_for_both_seats_in_a_cube_session() {
    for (actor, cube) in SEATS
        .into_iter()
        .flat_map(|actor| KINDS.map(|cube| (actor, cube)))
    {
        for found in [2_usize, 3, 4] {
            let mut state = ready(actor, cube);
            let cards = ["Brainstorm", "Dark Ritual", "Sol Ring", "Swamp"]
                .map(|name| put(&mut state, actor, name, Zone::Library));
            put(&mut state, actor, "Swamp", Zone::Library);
            let gifts = put(&mut state, actor, "Gifts Ungiven", Zone::Hand);
            add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 3)]);
            let hand = state.players[actor.index()].hand.len();

            let mut run = play("gifts-ungiven", actor, cube, state);
            run.take("cast Gifts Ungiven", cast_v1(gifts));
            run.take("the opponent", player_target_v1(actor.opponent()));
            run.finish_if_offered();
            run.pass_until("the search", |menu| effect_source_v1(menu) == Some(gifts));
            choose_cards(&mut run, actor, &cards[..found]);
            if found < 4 {
                check(&mut run, actor);
                run.take("no more cards", is_finish_v1);
            }
            if found > 2 {
                choose_cards(&mut run, actor.opponent(), &cards[..2]);
            }
            let run = finish(run);
            let seat = &run.state().players[actor.index()];
            assert_eq!(seat.graveyard.len(), 3, "{}", run.text());
            assert_eq!(seat.hand.len(), hand - 1 + (found - 2), "{}", run.text());
        }
    }
}

/// Answers with Pass, else with the first row, until `stop` holds.
#[track_caller]
fn play_on(run: &mut RunV1, stop: impl Fn(&GameState) -> bool) {
    for _ in 0..200 {
        if stop(run.state()) {
            return;
        }
        let index = run.menu().iter().position(is_pass_v1).unwrap_or(0);
        run.answer(index);
    }
    panic!("{}: never got there\n{}", run.label, run.text());
}

/// Three activations, the cards face down in exile before both seats, the
/// return trigger, the discard at cleanup and its trigger, and the next own
/// turn without a draw step.
#[test]
fn popular_necropotence_encodes_for_both_seats_in_a_cube_session() {
    for (actor, cube) in SEATS
        .into_iter()
        .flat_map(|actor| KINDS.map(|cube| (actor, cube)))
    {
        let mut state = ready(actor, cube);
        for name in ["Sol Ring", "Brainstorm", "Dark Ritual"] {
            let card = put(&mut state, actor, name, Zone::Library);
            let library = &mut state.players[actor.index()].library;
            library.retain(|&other| other != card);
            library.insert(0, card);
        }
        while state.players[actor.index()].hand.len() < 7 {
            put(&mut state, actor, "Forest", Zone::Hand);
        }
        let necropotence = put(&mut state, actor, "Necropotence", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::B, 3)]);
        // Something to do for the other seat, so it is asked too.
        put(
            &mut state,
            actor.opponent(),
            "Consign to Memory",
            Zone::Hand,
        );
        put(&mut state, actor.opponent(), "Island", Zone::Battlefield);
        let mut run = play("necropotence", actor, cube, state);
        run.take("cast Necropotence", cast_v1(necropotence));
        play_on(&mut run, |state| {
            state.objects.get(necropotence).zone == Zone::Battlefield && state.stack.is_empty()
        });
        let top = run.state().players[actor.index()].library[..3].to_vec();
        for card in &top {
            check(&mut run, actor);
            run.take("pay 1 life", activate_v1(necropotence, Some(0)));
            play_on(&mut run, |state| state.stack.is_empty());
            let face = run.state().objects.get(*card).v4.face_down_v1;
            assert_eq!(face.map(|face| face.lookers), Some(0));
        }
        check(&mut run, actor);
        play_on(&mut run, |state| {
            state.step == Step::End && !state.stack.is_empty()
        });
        check(&mut run, actor);
        // The other seat may counter the trigger. It doesn't see the cards.
        run.take("pass", is_pass_v1);
        check(&mut run, actor.opponent());
        play_on(&mut run, |state| {
            state.active_player == actor.opponent() && state.step == Step::Main1
        });
        let seat = &run.state().players[actor.index()];
        assert_eq!(seat.hand.len(), 7, "{}", run.text());
        assert_eq!(seat.life, 17);
        assert!(seat.graveyard.is_empty(), "{}", run.text());
        assert_eq!(run.state().exile.len(), 3, "{}", run.text());
        play_on(&mut run, |state| {
            state.active_player == actor && state.step == Step::Main1
        });
        assert_eq!(run.state().players[actor.index()].hand.len(), 7);
        finish(run);
    }
}

/// Transmute Artifact from the sacrifice to the entry: paid, declined, with
/// Phyrexian Metamorph's copy menu after the payment (once from the pool and
/// once from Ancient Tomb and Black Lotus), and with the questions of Pithing
/// Needle, Mox Diamond and Chrome Mox.
#[test]
fn popular_transmute_artifact_encodes_for_both_seats_in_a_cube_session() {
    for (actor, cube) in SEATS
        .into_iter()
        .flat_map(|actor| KINDS.map(|cube| (actor, cube)))
    {
        for (found, difference, pays, floating) in [
            ("Time Vault", 2_u8, true, true),
            ("Time Vault", 2, false, true),
            ("Phyrexian Metamorph", 4, true, true),
            ("Phyrexian Metamorph", 4, true, false),
            ("Pithing Needle", 1, true, true),
            ("Mox Diamond", 0, true, true),
            ("Chrome Mox", 0, true, true),
        ] {
            let mut state = ready(actor, cube);
            let mox = put(&mut state, actor, "Mox Sapphire", Zone::Battlefield);
            if floating {
                put(&mut state, actor, "Sol Ring", Zone::Battlefield);
            } else {
                put(&mut state, actor, "Ancient Tomb", Zone::Battlefield);
                put(&mut state, actor, "Black Lotus", Zone::Battlefield);
                put(&mut state, actor.opponent(), "Sol Ring", Zone::Battlefield);
            }
            put(&mut state, actor, "Brainstorm", Zone::Hand);
            let card = put(&mut state, actor, found, Zone::Library);
            put(&mut state, actor, "Mana Vault", Zone::Library);
            let spell = put(&mut state, actor, "Transmute Artifact", Zone::Hand);
            add_mana_v1(&mut state, actor, &[(ManaColor::U, 2)]);
            if floating {
                add_mana_v1(&mut state, actor, &[(ManaColor::C, difference)]);
            }
            let library = state.players[actor.index()].library.len();
            let name = format!(
                "transmute-{}-{}{}",
                found.to_lowercase().replace(' ', "-"),
                if pays { "paid" } else { "declined" },
                if floating { "" } else { "-tomb-lotus" }
            );
            let mut run = play(&name, actor, cube, state);
            run.take("cast Transmute Artifact", cast_v1(spell));
            run.finish_if_offered();
            run.pass_until("the sacrifice", |menu| {
                effect_source_v1(menu) == Some(spell)
            });
            choose_cards(&mut run, actor, &[mox, card]);
            if difference > 0 {
                check(&mut run, actor);
                if pays {
                    run.take("pay", object_target_v1(card));
                } else {
                    run.take("don't pay", is_finish_v1);
                }
            }
            if found == "Phyrexian Metamorph" {
                run.expect("the copy menu", |menu| effect_source_v1(menu) == Some(card));
            }
            // The entry questions take their first answer, a copy included.
            let run = finish(run);
            let state = run.state();
            assert_eq!(
                state.players[actor.index()].library.len(),
                library - 1,
                "{}",
                run.text()
            );
            let expected = if pays && found != "Mox Diamond" {
                Zone::Battlefield
            } else {
                Zone::Graveyard
            };
            assert_eq!(state.objects.get(card).zone, expected, "{}", run.text());
        }
    }
}
