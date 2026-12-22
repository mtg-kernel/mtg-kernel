//! Throwaway: single games for cells of the table that no other row reaches.

use super::*;

const BEANSTALK: &str = "Up the Beanstalk";

/// Runs `play` for both players and prints how each game ends.
fn report(name: &str, play: impl Fn(PlayerId)) {
    std::panic::set_hook(Box::new(|_| {}));
    for actor in [P0, P1] {
        at("setup");
        let end = match caught(|| play(actor)) {
            Ok(()) => "goes on".to_owned(),
            Err(text) => text,
        };
        println!("CELL|{name}|{actor:?}|{end}");
    }
}

/// Saheeli's copy ends at cleanup, so Rancor falls off and its trigger gives priority there.
/// The opponent returns a Metamorph that copies the Mind Stone.
fn in_cleanup(actor: PlayerId, with_aegis: bool) {
    let mut state = main_phase_of(actor);
    let state = &mut state;
    if with_aegis {
        put(state, actor, "Assimilation Aegis", Zone::Battlefield);
    }
    let elves = put(state, actor, ELVES, Zone::Battlefield);
    let stone = put(state, actor, "Mind Stone", Zone::Battlefield);
    saheeli_copies(state, actor, false, stone, elves);
    let rancor = put(state, actor, "Rancor", Zone::Hand);
    pool(state, actor, &[ManaColor::G], 0);
    cast(state, rancor, &[stone]);
    settle_first(state);
    at("cleanup");
    pass_until(state, |s| s.step == Step::Cleanup && !s.stack.is_empty());
    assert_eq!(card(state, stone), id("Mind Stone"), "her copy stays");
    at("Metamorph");
    metamorph_returns_at_once(state, actor.opponent(), stone);
    at("entered");
    goes_on(state);
    to_next_main(state, actor);
    at("next turn");
    goes_on(state);
}

/// A Shifting Woodland that Nissa animated is an enchantment until end of turn. A returned
/// Metamorph copies that, and the Woodland leaves in the same turn, in the next one, or never.
fn as_an_enchantment(actor: PlayerId, leaves_in: Option<usize>) {
    let mut state = main_phase_of(actor);
    let state = &mut state;
    let (_, land) = animated_land(state, actor, WOODLAND);
    for name in ["Lightning Bolt", "Island", STRIX] {
        put(state, actor, name, Zone::Graveyard);
    }
    let copied = put(state, actor, BEANSTALK, Zone::Graveyard);
    state.objects.get_mut(land).tapped = false;
    pool(state, actor, &[ManaColor::G, ManaColor::G], 2);
    activate(state, land, 0, &[copied]);
    settle_first(state);
    assert_eq!(card(state, land), id(BEANSTALK), "Woodland's copy");
    at("Metamorph");
    metamorph_returns_as(state, actor, land);
    at("entered");
    goes_on(state);
    for turn in 0..2 {
        if leaves_in == Some(turn) {
            leaves(state, land);
            at("Woodland left");
            goes_on(state);
        }
        to_next_main(state, actor);
        at("next turn");
        goes_on(state);
    }
}

#[test]
fn copy_cell_probe() {
    report("cleanup", |actor| in_cleanup(actor, false));
    report("cleanup, an Aegis in the game", |actor| {
        in_cleanup(actor, true)
    });
    report("enchantment, stays", |actor| as_an_enchantment(actor, None));
    report("enchantment, leaves now", |actor| {
        as_an_enchantment(actor, Some(0))
    });
    report("enchantment, leaves next turn", |actor| {
        as_an_enchantment(actor, Some(1))
    });
    panic!("red on purpose, so that the log keeps the rows");
}
