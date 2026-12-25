//! Spider-Woman, Archon of Emeria and Root Maze as they enter together with other cards (#1756).
//! Only one that was already on the battlefield makes them enter tapped (CR 614.4, 614.12).

use super::entering_priest::{both, choose, exhume, turn_of, SEATS};
use super::*;

const SPIDER_WOMAN: &str = "Spider-Woman, Stunning Savior";
const ARCHON: &str = "Archon of Emeria";
const MAZE: &str = "Root Maze";
const CONFIDANT: &str = "Dark Confidant";

fn tapped(state: &GameState, object: ObjectId) -> bool {
    assert_eq!(zone(state, object), Zone::Battlefield);
    state.objects.get(object).tapped
}

/// The Spider-Woman that Exhume returns doesn't tap the other player's creature, whichever card
/// moves first. One that was there before does.
#[test]
fn issue1756_exhume_returns_a_creature_beside_spider_woman() {
    for (caster, owner) in SEATS {
        for there_before in [false, true] {
            let mut state = turn_of(caster);
            let own = if there_before {
                put(&mut state, owner, SPIDER_WOMAN, Zone::Battlefield);
                "Griselbrand"
            } else {
                SPIDER_WOMAN
            };
            let (own, confidant) = exhume(&mut state, caster, owner, own, CONFIDANT);
            both(&mut state, settled);
            assert_eq!(
                [own, confidant].map(|card| tapped(&state, card)),
                [false, there_before],
                "Exhume by {caster:?}, Spider-Woman of {owner:?}"
            );
            both(&mut state, |state| act(state, Action::Pass));
        }
    }
}

/// The same with Show and Tell, also for an artifact, and for a nonbasic land beside Archon of
/// Emeria and an artifact or a land beside Root Maze.
#[test]
fn issue1756_show_and_tell_puts_a_permanent_beside_one_that_taps() {
    for (caster, owner) in SEATS {
        for (source, other) in [
            (SPIDER_WOMAN, CONFIDANT),
            (SPIDER_WOMAN, "Mind Stone"),
            (ARCHON, "Volcanic Island"),
            (MAZE, "Mind Stone"),
            (MAZE, "Volcanic Island"),
        ] {
            for there_before in [false, true] {
                let mut state = turn_of(caster);
                let own = if there_before {
                    put(&mut state, owner, source, Zone::Battlefield);
                    "Griselbrand"
                } else {
                    source
                };
                let own = put(&mut state, owner, own, Zone::Hand);
                let other_card = put(&mut state, owner.opponent(), other, Zone::Hand);
                for player in [P0, P1] {
                    put(&mut state, player, "Llanowar Elves", Zone::Hand);
                }
                let show = put(&mut state, caster, "Show and Tell", Zone::Hand);
                pool(&mut state, caster, &[ManaColor::U], 2);
                cast(&mut state, show, &[]);
                choose(&mut state, owner, own, other_card);
                both(&mut state, settled);
                assert_eq!(
                    [own, other_card].map(|card| tapped(&state, card)),
                    [false, there_before],
                    "Show and Tell by {caster:?}, {source} of {owner:?} beside {other}"
                );
                both(&mut state, |state| act(state, Action::Pass));
            }
        }
    }
}

/// Parallax Wave returns the cards it exiled at once, whatever their order.
#[test]
fn issue1756_parallax_wave_returns_a_creature_beside_spider_woman() {
    for (player, owner) in SEATS {
        for spider_first in [true, false] {
            let mut state = turn_of(player);
            let spider = put(&mut state, owner, SPIDER_WOMAN, Zone::Battlefield);
            let confidant = put(&mut state, owner.opponent(), CONFIDANT, Zone::Battlefield);
            let seal = put(&mut state, player, "Seal of Cleansing", Zone::Battlefield);
            let wave = put(&mut state, player, "Parallax Wave", Zone::Hand);
            pool(&mut state, player, &[ManaColor::W; 2], 2);
            cast(&mut state, wave, &[]);
            settled(&mut state);
            let mut cards = [spider, confidant];
            if !spider_first {
                cards.reverse();
            }
            for card in cards {
                activate(&mut state, wave, 0, &[Target::Object(card)]);
                settled(&mut state);
                assert_eq!(zone(&state, card), Zone::Exile);
            }
            activate(&mut state, seal, 0, &[Target::Object(wave)]);
            both(&mut state, settled);
            assert_eq!(
                cards.map(|card| tapped(&state, card)),
                [false; 2],
                "the Wave of {player:?}, Spider-Woman of {owner:?}, exiled first: {spider_first}"
            );
        }
    }
}

/// Goblin Welder sacrifices one card and returns another at the same time. A Root Maze that was
/// there until then still makes the artifact enter tapped (CR 614.4).
#[test]
fn issue1756_goblin_welder_returns_an_artifact_for_a_sacrificed_root_maze() {
    for (player, owner) in SEATS {
        for (sacrificed, enters_tapped) in [(MAZE, true), ("Mind Stone", false)] {
            let mut state = turn_of(player);
            let welder = put(&mut state, player, "Goblin Welder", Zone::Battlefield);
            let coating = put(&mut state, player, "Liquimetal Coating", Zone::Battlefield);
            let leaving = put(&mut state, owner, sacrificed, Zone::Battlefield);
            let enforcer = put(&mut state, owner, "Myr Enforcer", Zone::Graveyard);
            activate(&mut state, coating, 0, &[Target::Object(leaving)]);
            settled(&mut state);
            activate(
                &mut state,
                welder,
                0,
                &[Target::Object(leaving), Target::Object(enforcer)],
            );
            both(&mut state, settled);
            assert_eq!(zone(&state, leaving), Zone::Graveyard);
            assert_eq!(
                tapped(&state, enforcer),
                enters_tapped,
                "the Welder of {player:?}, {sacrificed} of {owner:?}"
            );
        }
    }
}

/// Mockingbird chooses what it copies after Exhume has put it onto the battlefield. The
/// Spider-Woman that entered with it doesn't tap it then either.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1756_mockingbird_copies_a_token_beside_spider_woman() {
    for (caster, owner) in SEATS {
        for there_before in [false, true] {
            let copier = owner.opponent();
            let mut state = turn_of(caster);
            let servo = put(&mut state, caster, "Servo Token", Zone::Battlefield);
            state.objects.get_mut(servo).v4.is_token = true;
            let own = if there_before {
                put(&mut state, owner, SPIDER_WOMAN, Zone::Battlefield);
                "Griselbrand"
            } else {
                SPIDER_WOMAN
            };
            let (own, bird) = exhume(&mut state, caster, owner, own, "Mockingbird");
            let question = settle(&mut state);
            assert!(
                matches!(
                    question,
                    Some(Decision::ChooseEffectOption { player, source, option_count: 2 })
                    if player == copier && source == bird
                ),
                "{question:?}"
            );
            both(&mut state, |state| {
                act(state, Action::ChooseEffectOption(1))
            });
            both(&mut state, settled);
            assert_eq!(state.objects.get(bird).card_def, id("Servo Token"));
            assert_eq!(
                [own, bird].map(|card| tapped(&state, card)),
                [false, there_before],
                "Exhume by {caster:?}, Spider-Woman of {owner:?}"
            );
        }
    }
}
