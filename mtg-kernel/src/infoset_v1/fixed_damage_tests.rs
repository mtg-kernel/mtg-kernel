use super::*;

/// The first card in the hand of `player` goes back into the library and is
/// drawn again. Gives a card called `name`: that one, or another one.
pub(super) fn after_a_redraw(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    redrawn: bool,
) -> ObjectId {
    let first = state.players[player.index()].hand[0];
    put(state, first, Zone::Library);
    propose_and_commit(state, ProposedEvent::draw(player));
    assert_eq!(state.objects.get(first).zone, Zone::Hand);
    *state.players[player.index()]
        .hand
        .iter()
        .find(|&&id| shown(state, id) == name && (id == first) == redrawn)
        .unwrap()
}

/// Checks each position of `worlds`, which look the same to `viewer`.
pub(super) fn check_worlds(
    worlds: &[Vec<Game>],
    lists: &[Vec<u16>; 2],
    viewer: PlayerId,
    label: &str,
) {
    for (position, (when, _)) in worlds[0].iter().enumerate() {
        let games: Vec<_> = worlds.iter().map(|world| &world[position].1).collect();
        check_alike(&games, lists, viewer, &format!("{label}, {when}"));
    }
}
