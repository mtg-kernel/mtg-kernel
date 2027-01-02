//! The card that gave a player the initiative has left (#1838). Each room of
//! the Undercity that the player entered has two history rows, and both name
//! that card. Before the next room, the engine compares the two rows of the
//! first one.
use super::fixed_damage::{after_a_redraw, check_worlds};
use super::*;
use crate::state::UndercityRoomV1;

const HUNTER: &str = "Avenging Hunter";
const BOLT: &str = "Lightning Bolt";

fn room(state: &GameState, player: PlayerId) -> Option<UndercityRoomV1> {
    let id = state.players[player.index()].dungeon.room_id?;
    UndercityRoomV1::from_stable_id(id)
}

/// `me` casts `hunter`, takes the initiative and enters the first room.
fn enter_the_undercity(state: &mut GameState, me: PlayerId, hunter: ObjectId) {
    let mana = [(ManaColor::G, 1), (ManaColor::C, 4)];
    announce(state, me, Action::CastSpell(hunter), &mana, &[]);
    settle(state, &[]);
    assert_eq!(state.initiative, Some(me));
    assert_eq!(room(state, me), Some(UndercityRoomV1::SecretEntrance));
    keep_a_response(state, me);
}

/// As in the issue, and up to three rooms later. The replies always choose the
/// second room of two: Lost Well, then Stash. The basic lands enter first, so
/// that nobody has to discard.
#[test]
fn issue1838_the_undercity_goes_on_in_every_export() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &[HUNTER], &[BOLT]);
        for player in BOTH {
            for card in state.players[player.index()].hand.clone() {
                if ["Forest", "Island"].contains(&shown(&state, card)) {
                    put(&mut state, card, Zone::Battlefield);
                }
            }
        }
        let hunter = in_hand(&state, me, HUNTER);
        enter_the_undercity(&mut state, me, hunter);

        let died = moved_and_settled(&state, me, hunter, Zone::Graveyard);
        let mut waits = died.clone();
        reply_until(&mut waits, &[], |state| {
            state.step == Step::Upkeep && state.active_player == me && !state.stack.is_empty()
        });
        assert_eq!(waits.stack[0].source, hunter);
        keep_a_response(&mut waits, me);
        let second = two_turns_later(&died, me);
        assert_eq!(room(&second, me), Some(UndercityRoomV1::LostWell));
        let third = two_turns_later(&second, me);
        assert_eq!(room(&third, me), Some(UndercityRoomV1::Stash));
        let games = [
            ("the trigger of the upkeep waits", waits),
            ("in the second room", second),
            ("in the third room", third),
            (
                "it was exiled",
                moved_and_settled(&state, me, hunter, Zone::Exile),
            ),
            (
                "on the battlefield again",
                moved_and_settled(&died, me, hunter, Zone::Battlefield),
            ),
            ("it died", died),
            ("it is still there", state),
        ];
        check_games(&games, &lists, &format!("{HUNTER}, {me:?}"), &[]);
    }
}

/// The opponent does not learn which of two equal cards gave the initiative,
/// whether the other one is still in the hand, or how often the card had moved.
#[test]
fn issue1838_the_rooms_show_no_hidden_card() {
    for me in BOTH {
        let both = [HUNTER, HUNTER];
        let one = [HUNTER, "Forest", "Forest", "Forest", "Forest", HUNTER];
        let lists = deal(me, &both, &[BOLT]).1;
        let world = |mine: &[&str], redrawn: bool| -> Vec<Game> {
            let (mut state, _) = deal(me, mine, &[BOLT]);
            let hunter = after_a_redraw(&mut state, me, HUNTER, redrawn);
            enter_the_undercity(&mut state, me, hunter);
            let died = moved_and_settled(&state, me, hunter, Zone::Graveyard);
            let second = two_turns_later(&died, me);
            vec![("it died", died), ("in the second room", second)]
        };
        let worlds = [world(&both, false), world(&both, true), world(&one, true)];
        let label = format!("{HUNTER}, owner {me:?}");
        check_worlds(&worlds, &lists, me.opponent(), &label);
    }
}
