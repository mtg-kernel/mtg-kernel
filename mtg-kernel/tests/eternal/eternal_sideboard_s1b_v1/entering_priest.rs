//! A Containment Priest that enters together with other cards (#1718). Only a Priest that was
//! already on the battlefield exiles them (CR 614.12).

use super::*;

const PRIEST: &str = "Containment Priest";
const METAMORPH: &str = "Phyrexian Metamorph";

/// Who acts, and who has the Priest that enters. The active player chooses first.
pub(super) const SEATS: [(PlayerId, PlayerId); 4] = [(P0, P0), (P0, P1), (P1, P0), (P1, P1)];

pub(super) fn turn_of(player: PlayerId) -> GameState {
    let mut state = islands();
    state.active_player = player;
    state.priority_player = player;
    state
}

/// Plays on in the game and in a saved and loaded copy of it. Both must stay equal.
pub(super) fn both(state: &mut GameState, play: impl Fn(&mut GameState)) {
    let mut loaded = roundtrip_snapshot(state);
    play(&mut loaded);
    play(state);
    assert_eq!(
        engine::advance_until_decision(&mut loaded),
        engine::advance_until_decision(state)
    );
    assert_eq!(loaded.state_hash(), state.state_hash());
}

/// Both players choose a card, the active player first. `owner` chooses `own`.
pub(super) fn choose(state: &mut GameState, owner: PlayerId, own: ObjectId, other: ObjectId) {
    for player in [state.active_player, state.active_player.opponent()] {
        let card = Target::Object(if player == owner { own } else { other });
        assert!(matches!(
            settle(state),
            Some(Decision::ChooseEffectTargets { player: chooser, legal_targets, .. })
            if chooser == player && legal_targets.contains(&card)
        ));
        both(state, |state| act(state, Action::ChooseEffectTarget(card)));
    }
}

/// `caster` casts Exhume. `owner` returns the card named `own`, the other player the one named
/// `other`. Both have a second creature card to choose from.
pub(super) fn exhume(
    state: &mut GameState,
    caster: PlayerId,
    owner: PlayerId,
    own: &str,
    other: &str,
) -> (ObjectId, ObjectId) {
    let own = put(state, owner, own, Zone::Graveyard);
    let other = put(state, owner.opponent(), other, Zone::Graveyard);
    for player in [P0, P1] {
        put(state, player, "Llanowar Elves", Zone::Graveyard);
    }
    let spell = put(state, caster, "Exhume", Zone::Hand);
    pool(state, caster, &[ManaColor::B], 1);
    cast(state, spell, &[]);
    choose(state, owner, own, other);
    (own, other)
}

/// The Priest that Exhume returns doesn't exile the other player's creature. A Priest that was
/// there before exiles both.
#[test]
fn exhume_returns_a_creature_beside_a_containment_priest() {
    for (caster, owner) in SEATS {
        for there_before in [false, true] {
            let mut state = turn_of(caster);
            if there_before {
                put(&mut state, caster, PRIEST, Zone::Battlefield);
            }
            let (priest, griselbrand) = exhume(&mut state, caster, owner, PRIEST, "Griselbrand");
            both(&mut state, settled);
            let expected = if there_before {
                Zone::Exile
            } else {
                Zone::Battlefield
            };
            assert_eq!(
                [priest, griselbrand].map(|card| zone(&state, card)),
                [expected; 2],
                "Exhume by {caster:?}, the Priest of {owner:?}, another before: {there_before}"
            );
            both(&mut state, |state| {
                pass_until(state, |state| {
                    state.active_player != caster && state.step == Step::Main1
                })
            });
        }
    }
}

/// A Metamorph beside the Priest enters as what it copies, and a Meddling Mage has its name. A
/// Priest that was there before exiles it, unless it would enter as a noncreature artifact.
#[test]
fn exhume_returns_a_metamorph_beside_a_containment_priest() {
    for (caster, owner) in SEATS {
        for there_before in [false, true] {
            let copier = owner.opponent();
            let mut state = paid_meddling_against(caster, "Lava Dart", &["Island"; 20]);
            let mage = named(&state, caster.opponent(), "Meddling Mage")[0];
            let wall = put(&mut state, caster, "Wall of Blossoms", Zone::Battlefield);
            let stone = put(&mut state, caster, "Mind Stone", Zone::Battlefield);
            let mut donors = vec![mage, wall, stone];
            if there_before {
                donors.push(put(&mut state, caster, PRIEST, Zone::Battlefield));
            }
            let (priest, metamorph) = exhume(&mut state, caster, owner, PRIEST, METAMORPH);
            let Decision::ChooseEffectTargets {
                player,
                source,
                legal_targets,
                ..
            } = next(&mut state)
            else {
                panic!("expected the copy question");
            };
            assert_eq!((player, source), (copier, metamorph));
            // The Priest that enters with it can't be copied.
            assert_eq!(legal_targets.len(), donors.len());
            assert!(donors
                .iter()
                .all(|&donor| legal_targets.contains(&Target::Object(donor))));

            for (donor, copied) in [
                (Some(wall), "Wall of Blossoms"),
                (Some(mage), "Meddling Mage"),
                (Some(stone), "Mind Stone"),
                (None, METAMORPH),
            ] {
                let (to, name) = if there_before && donor != Some(stone) {
                    (Zone::Exile, METAMORPH)
                } else if donor.is_none() {
                    // It enters as itself, a 0/0, and dies.
                    (Zone::Graveyard, METAMORPH)
                } else {
                    (Zone::Battlefield, copied)
                };
                let asks_name = name == "Meddling Mage";
                let mut state = state.clone();
                both(&mut state, |state| {
                    act(
                        state,
                        donor.map_or(Action::FinishEffectSelection, |donor| {
                            Action::ChooseEffectTarget(Target::Object(donor))
                        }),
                    )
                });
                if asks_name {
                    both(&mut state, |state| {
                        choose_mage_name(state, copier, "Lightning Bolt")
                    });
                }
                both(&mut state, settled);
                assert_eq!(
                    zone(&state, metamorph),
                    to,
                    "copy of {copied}, Exhume by {caster:?}, the Priest of {owner:?}, another \
                     before: {there_before}"
                );
                assert_eq!(state.objects.get(metamorph).card_def, id(name));
                assert_eq!(zone(&state, priest) == Zone::Exile, there_before);
                assert_eq!(
                    state.eternal_v1.as_ref().unwrap().s1b.mage_names.len(),
                    1 + usize::from(asks_name)
                );
                // The first step after a load checks the recorded copies.
                both(&mut state, |state| act(state, Action::Pass));
            }
        }
    }
}

/// Both cards of a Show and Tell enter at once, and so do those of its copy. The original
/// resolves after the copy, so its creatures are exiled by the Priest that is there by then.
#[test]
fn show_and_tell_and_its_copy_put_a_creature_beside_a_containment_priest() {
    for (caster, owner) in SEATS {
        for copied in [false, true] {
            let mut state = turn_of(caster);
            let priest = put(&mut state, owner, PRIEST, Zone::Hand);
            let griselbrand = put(&mut state, owner.opponent(), "Griselbrand", Zone::Hand);
            let elves =
                [P0, P1].map(|player| put(&mut state, player, "Llanowar Elves", Zone::Hand));
            let show = put(&mut state, caster, "Show and Tell", Zone::Hand);
            pool(&mut state, caster, &[ManaColor::U], 2);
            cast(&mut state, show, &[]);
            if copied {
                let lutri = put(&mut state, caster, "Lutri, the Spellchaser", Zone::Hand);
                pool(&mut state, caster, &[ManaColor::U; 2], 1);
                cast(&mut state, lutri, &[]);
                assert!(settle(&mut state).is_some());
                choose_target(&mut state, Target::Object(show));
                assert!(settle(&mut state).is_some());
                assert!(state.stack.last().is_some_and(|item| item.is_copy));
            }
            choose(&mut state, owner, priest, griselbrand);
            assert_eq!(
                [priest, griselbrand].map(|card| zone(&state, card)),
                [Zone::Battlefield; 2],
                "Show and Tell by {caster:?}, the Priest of {owner:?}, copied: {copied}"
            );
            if copied {
                choose(&mut state, P0, elves[0], elves[1]);
                assert_eq!(elves.map(|card| zone(&state, card)), [Zone::Exile; 2]);
            }
            both(&mut state, settled);
        }
    }
}

/// Parallax Wave returns the cards it exiled at once, whatever their order.
#[test]
fn parallax_wave_returns_a_creature_beside_a_containment_priest() {
    for (player, owner) in SEATS {
        for priest_first in [true, false] {
            let mut state = turn_of(player);
            let priest = put(&mut state, owner, PRIEST, Zone::Battlefield);
            let griselbrand = put(
                &mut state,
                owner.opponent(),
                "Griselbrand",
                Zone::Battlefield,
            );
            let seal = put(&mut state, player, "Seal of Cleansing", Zone::Battlefield);
            let wave = put(&mut state, player, "Parallax Wave", Zone::Hand);
            pool(&mut state, player, &[ManaColor::W; 2], 2);
            cast(&mut state, wave, &[]);
            settled(&mut state);
            let mut cards = [priest, griselbrand];
            if !priest_first {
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
                cards.map(|card| zone(&state, card)),
                [Zone::Battlefield; 2],
                "the Wave of {player:?}, the Priest of {owner:?}, exiled first: {priest_first}"
            );
        }
    }
}

/// Goblin Welder sacrifices one card and returns another at the same time. A Priest that was there
/// until then still exiles the creature.
#[test]
fn goblin_welder_returns_a_creature_for_a_sacrificed_containment_priest() {
    for (player, owner) in SEATS {
        for (sacrificed, to) in [(PRIEST, Zone::Exile), ("Llanowar Elves", Zone::Battlefield)] {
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
            assert_eq!(
                [leaving, enforcer].map(|card| zone(&state, card)),
                [Zone::Graveyard, to],
                "the Welder of {player:?}, {sacrificed} of {owner:?}"
            );
        }
    }
}
