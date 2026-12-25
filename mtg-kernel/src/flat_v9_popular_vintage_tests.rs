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
